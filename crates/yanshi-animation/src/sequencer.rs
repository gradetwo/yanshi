//! 多镜头分镜串片引擎（Multi-Shot Sequencer）与镜头级磁盘缓存。
//!
//! 解决长片（数十至数百镜头）在单条全局扁平时间轴上难以管理与返工的问题：
//! - 每个 `ShotClip` 拥有独立的 `AnimationProject`（独立摄影机、独立调色/震屏、独立局部帧号 `0..total_frames`）；
//! - 镜头之间支持过渡转场（`FadeColor` / `BlurSlide` / `ZoomBlur` / `FilmBurn` / `FlashCut` / `InkWashWipe` 等）；
//! - 支持可选全局双语字幕轨（跨镜头连续渲染）；
//! - 启用 `cache_dir` 时自动按镜头内容哈希缓存 PNG 序列，修改单个镜头时其余镜头直接复用缓存，零重复渲染。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::compositor::{apply_transitions_slice_in_place, AnimationEngine};
use crate::export::{append_ffmpeg_audio_args, AudioClip, ExportError, ExportFormat, ExportOptions};
use crate::media::{load_subtitles, SubtitleCue};
use crate::text_and_fx::rasterize_subtitle_rgba;
use crate::timeline::{AnimationProject, TransitionClip};

/// 单个镜头分镜条目。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShotClip {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// 内嵌镜头工程（与 `project_path` 二选一，优先使用内嵌）。
    #[serde(default)]
    pub project: Option<AnimationProject>,
    /// 外部镜头工程 JSON 路径（适合大项目拆分为单镜头文件协作）。
    #[serde(default)]
    pub project_path: Option<String>,
    /// 本镜头末尾与下一镜头衔接的转场（帧号相对于本镜头末尾，例如持续 12 帧）。
    #[serde(default)]
    pub transition_out: Option<TransitionClip>,
}

/// 全局双语字幕配置（覆盖整个多镜头串片）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlobalSubtitleConfig {
    #[serde(default)]
    pub srt_path: Option<String>,
    #[serde(default)]
    pub srt_content: Option<String>,
    #[serde(default = "default_sub_font_size")]
    pub font_size: f32,
    #[serde(default = "default_sub_sec_font_size")]
    pub secondary_font_size: f32,
    #[serde(default)]
    pub font_family: Option<String>,
    #[serde(default)]
    pub font_path: Option<String>,
    #[serde(default = "default_white")]
    pub color: [u8; 4],
    #[serde(default = "default_sub_sec_color")]
    pub secondary_color: [u8; 4],
    #[serde(default = "default_black")]
    pub stroke_color: [u8; 4],
    #[serde(default = "default_sub_stroke")]
    pub stroke_width: f32,
    #[serde(default)]
    pub bg_box_color: Option<[u8; 4]>,
    #[serde(default = "default_sub_margin")]
    pub bottom_margin_px: f32,
}

fn default_sub_font_size() -> f32 {
    34.0
}
fn default_sub_sec_font_size() -> f32 {
    24.0
}
fn default_white() -> [u8; 4] {
    [255, 255, 255, 255]
}
fn default_sub_sec_color() -> [u8; 4] {
    [235, 238, 245, 255]
}
fn default_black() -> [u8; 4] {
    [10, 12, 16, 255]
}
fn default_sub_stroke() -> f32 {
    3.5
}
fn default_sub_margin() -> f32 {
    26.0
}

/// 多镜头串片工程。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShotSequence {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub shots: Vec<ShotClip>,
    #[serde(default)]
    pub global_subtitle: Option<GlobalSubtitleConfig>,
    /// 多镜头串片全局音轨（BGM / 音效，按时间轴混音并封装进最终视频）。
    #[serde(default)]
    pub audio_tracks: Vec<AudioClip>,
}

/// 多镜头串片导出统计报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShotSequenceReport {
    pub output_path: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub total_shots: usize,
    pub cached_shots: usize,
    pub rendered_shots: usize,
    pub total_frames: u32,
    pub elapsed_ms: u64,
}

fn fnv1a_hex(data: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

impl ShotClip {
    /// 解析镜头对应的 `AnimationProject` 并返回 `(project, content_hash)`。
    pub fn resolve_project(&self) -> Result<(AnimationProject, String), ExportError> {
        let proj = if let Some(p) = &self.project {
            p.clone()
        } else if let Some(path) = &self.project_path {
            let txt = std::fs::read_to_string(path).map_err(ExportError::Io)?;
            AnimationProject::from_json_str(&txt)
                .map_err(|e| ExportError::Png(format!("解析镜头 {} 失败: {e}", self.id)))?
        } else {
            return Err(ExportError::Png(format!(
                "镜头 {} 既未提供 project 也未提供 project_path",
                self.id
            )));
        };
        let canonical = serde_json::to_vec(&proj)
            .map_err(|e| ExportError::Png(format!("序列化镜头哈希失败: {e}")))?;
        Ok((proj, fnv1a_hex(&canonical)))
    }
}

/// 渲染并导出多镜头串片视频（支持镜头级磁盘缓存、跨镜转场与全局双语字幕）。
pub fn export_shot_sequence(
    seq: &ShotSequence,
    output_path: &Path,
    opts: ExportOptions,
    cache_dir: Option<&Path>,
) -> Result<ShotSequenceReport, ExportError> {
    if seq.shots.is_empty() {
        return Err(ExportError::Png("ShotSequence 至少需要 1 个镜头".into()));
    }
    let started = std::time::Instant::now();
    let scale = opts.scale.clamp(0.1, 2.0);
    let out_w = ((seq.width as f32 * scale).round() as u32).max(2) & !1;
    let out_h = ((seq.height as f32 * scale).round() as u32).max(2) & !1;
    let fps = seq.fps.max(1);

    let global_cues: Vec<SubtitleCue> = seq
        .global_subtitle
        .as_ref()
        .map(|cfg| load_subtitles(cfg.srt_path.as_deref(), cfg.srt_content.as_deref()))
        .unwrap_or_default();

    // 1. 逐镜头准备帧数据（命中镜头级缓存则跳过重算）
    let mut all_frames: Vec<Vec<u8>> = Vec::new();
    let mut transitions_global: Vec<TransitionClip> = Vec::new();
    let mut cached_shots = 0usize;
    let mut rendered_shots = 0usize;

    for shot in &seq.shots {
        let (mut proj, hash) = shot.resolve_project()?;
        proj.width = out_w;
        proj.height = out_h;
        proj.fps = fps;
        let frame_count = proj.total_frames.max(1);

        let shot_cache_dir: Option<PathBuf> = cache_dir.map(|d| {
            d.join(format!(
                "{}_{}_{}x{}",
                shot.id.replace(['/', '\\', ' '], "_"),
                hash,
                out_w,
                out_h
            ))
        });

        let mut shot_frames: Vec<Vec<u8>> = Vec::with_capacity(frame_count as usize);
        let mut cache_hit = false;

        if let Some(ref cdir) = shot_cache_dir {
            let expected_last = cdir.join(format!("frame_{:06}.png", frame_count - 1));
            if expected_last.exists() {
                let mut ok = true;
                for f in 0..frame_count {
                    let p = cdir.join(format!("frame_{:06}.png", f));
                    match std::fs::read(&p).ok().and_then(|b| yanshi_render::png::decode_png(&b)) {
                        Some((w, h, px)) if w == out_w && h == out_h => shot_frames.push(px),
                        _ => {
                            ok = false;
                            shot_frames.clear();
                            break;
                        }
                    }
                }
                if ok && shot_frames.len() == frame_count as usize {
                    cache_hit = true;
                    cached_shots += 1;
                }
            }
        }

        if !cache_hit {
            rendered_shots += 1;
            let mut engine = AnimationEngine::new(proj);
            let can_parallel = !engine.has_ink_physics();
            if can_parallel {
                let threads = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
                    .min(frame_count as usize)
                    .max(1);
                let mut results: Vec<Option<Vec<u8>>> = vec![None; frame_count as usize];
                let chunk = (frame_count as usize).div_ceil(threads);
                std::thread::scope(|scope| {
                    let mut handles = Vec::new();
                    for t in 0..threads {
                        let s = t * chunk;
                        let e = ((t + 1) * chunk).min(frame_count as usize);
                        if s >= e {
                            continue;
                        }
                        let eng_ref = &engine;
                        handles.push(scope.spawn(move || {
                            let mut local = Vec::with_capacity(e - s);
                            for f in s..e {
                                local.push((f, eng_ref.render_frame_at_readonly(f as f32)));
                            }
                            local
                        }));
                    }
                    for h in handles {
                        if let Ok(list) = h.join() {
                            for (idx, buf) in list {
                                results[idx] = Some(buf);
                            }
                        }
                    }
                });
                shot_frames = results.into_iter().flatten().collect();
            } else {
                for f in 0..frame_count {
                    shot_frames.push(engine.render_frame(f));
                }
            }

            // 写入镜头级磁盘缓存
            if let Some(ref cdir) = shot_cache_dir {
                let _ = std::fs::create_dir_all(cdir);
                for (f, px) in shot_frames.iter().enumerate() {
                    if let Some(png) = yanshi_render::png::encode_png_fast(out_w, out_h, px) {
                        let _ = std::fs::write(cdir.join(format!("frame_{:06}.png", f)), png);
                    }
                }
            }
        }

        let shot_end_global = (all_frames.len() + shot_frames.len()) as f32;
        if let Some(tr) = &shot.transition_out {
            let dur = (tr.end_frame - tr.start_frame).max(2.0);
            transitions_global.push(TransitionClip {
                start_frame: (shot_end_global - dur * 0.5).max(0.0),
                end_frame: shot_end_global + dur * 0.5,
                kind: tr.kind,
                color: tr.color,
            });
        }
        all_frames.extend(shot_frames);
    }

    let total_frames = all_frames.len() as u32;

    // 2. 应用跨镜头转场 + 全局双语字幕
    for (idx, frame_buf) in all_frames.iter_mut().enumerate() {
        if !transitions_global.is_empty() {
            apply_transitions_slice_in_place(
                frame_buf,
                out_w,
                out_h,
                &transitions_global,
                idx as f32,
            );
        }
        if let Some(sub_cfg) = &seq.global_subtitle {
            if !global_cues.is_empty() {
                rasterize_subtitle_rgba(
                    frame_buf,
                    out_w,
                    out_h,
                    &global_cues,
                    idx as f32 / fps as f32,
                    sub_cfg.font_size,
                    sub_cfg.secondary_font_size,
                    sub_cfg.font_family.as_deref(),
                    sub_cfg.font_path.as_deref(),
                    sub_cfg.color,
                    sub_cfg.secondary_color,
                    Some(sub_cfg.stroke_color),
                    sub_cfg.stroke_width,
                    sub_cfg.bg_box_color,
                    sub_cfg.bottom_margin_px,
                    6.0,
                );
            }
        }
    }

    // 3. 输出目标格式（PNG 序列或 ffmpeg 封装视频）
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(ExportError::Io)?;
        }
    }

    match opts.format {
        ExportFormat::PngSequence => {
            std::fs::create_dir_all(output_path).map_err(ExportError::Io)?;
            for (i, px) in all_frames.iter().enumerate() {
                let png = yanshi_render::png::encode_png_fast(out_w, out_h, px)
                    .ok_or_else(|| ExportError::Png("PNG 编码失败".into()))?;
                std::fs::write(output_path.join(format!("frame_{:06}.png", i + 1)), png)
                    .map_err(ExportError::Io)?;
            }
        }
        ExportFormat::Mp4H264 | ExportFormat::WebmVp9Alpha | ExportFormat::ProRes4444Alpha => {
            let mut cmd = Command::new("ffmpeg");
            cmd.args([
                "-y",
                "-v",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &format!("{out_w}x{out_h}"),
                "-r",
                &fps.to_string(),
                "-i",
                "-",
            ]);
            let total_dur_sec = total_frames as f32 / fps.max(1) as f32;
            let _has_audio = append_ffmpeg_audio_args(&mut cmd, &seq.audio_tracks, total_dur_sec, opts.format);
            match opts.format {
                ExportFormat::Mp4H264 => {
                    cmd.args([
                        "-c:v",
                        "libx264",
                        "-preset",
                        "medium",
                        "-crf",
                        &opts.crf.clamp(10, 32).to_string(),
                        "-pix_fmt",
                        "yuv420p",
                        "-movflags",
                        "+faststart",
                    ]);
                }
                ExportFormat::WebmVp9Alpha => {
                    cmd.args([
                        "-c:v",
                        "libvpx-vp9",
                        "-pix_fmt",
                        "yuva420p",
                        "-b:v",
                        "0",
                        "-crf",
                        &opts.crf.clamp(12, 40).to_string(),
                    ]);
                }
                ExportFormat::ProRes4444Alpha => {
                    cmd.args(["-c:v", "prores_ks", "-profile:v", "4", "-pix_fmt", "yuva444p10le"]);
                }
                _ => unreachable!(),
            }
            cmd.arg(output_path)
                .stdin(Stdio::piped())
                .stderr(Stdio::piped());

            let mut child = cmd.spawn().map_err(|_| ExportError::FfmpegSpawn("ffmpeg not found".into()))?;
            if let Some(mut stdin) = child.stdin.take() {
                for px in &all_frames {
                    stdin.write_all(px).map_err(ExportError::Io)?;
                }
            }
            let out = child.wait_with_output().map_err(ExportError::Io)?;
            if !out.status.success() {
                return Err(ExportError::Png(
                    String::from_utf8_lossy(&out.stderr).to_string(),
                ));
            }
        }
        _ => {
            return Err(ExportError::Png(
                "多镜头串片当前支持 MP4 / WebM Alpha / ProRes 4444 / PNG 序列".into(),
            ));
        }
    }

    Ok(ShotSequenceReport {
        output_path: output_path.to_string_lossy().to_string(),
        width: out_w,
        height: out_h,
        fps,
        total_shots: seq.shots.len(),
        cached_shots,
        rendered_shots,
        total_frames,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}


impl ShotClip {
    /// 快捷创建内嵌镜头片段。
    pub fn new(id: impl Into<String>, project: AnimationProject) -> Self {
        let id_s = id.into();
        Self {
            id: id_s.clone(),
            name: id_s,
            project: Some(project),
            project_path: None,
            transition_out: None,
        }
    }

    /// 为镜头末尾配置衔接下一镜头的转场。
    pub fn with_transition(
        mut self,
        kind: crate::timeline::TransitionKind,
        duration_frames: u32,
        color: [u8; 4],
    ) -> Self {
        self.transition_out = Some(TransitionClip {
            start_frame: 0.0,
            end_frame: duration_frames as f32,
            kind,
            color,
        });
        self
    }
}

impl ShotSequence {
    /// 快捷创建多镜头串片工程，支持链式 `.with_shot(...)` 与 `.with_audio(...)`。
    pub fn new(title: impl Into<String>, width: u32, height: u32, fps: u32) -> Self {
        Self {
            title: title.into(),
            width,
            height,
            fps,
            shots: Vec::new(),
            global_subtitle: None,
            audio_tracks: Vec::new(),
        }
    }

    pub fn with_shot(mut self, shot: ShotClip) -> Self {
        self.shots.push(shot);
        self
    }

    pub fn with_audio(mut self, clip: AudioClip) -> Self {
        self.audio_tracks.push(clip);
        self
    }
}

impl ShotSequence {
    /// 按各镜头边界与转场类型自动生成帧精准的 Foley 音效提示（无需手算秒数时间戳）。
    #[must_use]
    pub fn auto_generate_foley_cues(
        &self,
        ambience: Option<crate::foley::FoleyKind>,
    ) -> Vec<crate::foley::FoleyCue> {
        let fps = self.fps.max(1) as f32;
        let mut cues = Vec::new();
        let mut cursor_frames = 0u32;
        for (idx, clip) in self.shots.iter().enumerate() {
            let frames = clip
                .project
                .as_ref()
                .map(|p| p.total_frames)
                .unwrap_or(self.fps * 3);
            cursor_frames += frames;
            if idx + 1 < self.shots.len() {
                if let Some(tr) = &clip.transition_out {
                    let dur_f = (tr.end_frame - tr.start_frame).max(2.0);
                    let t_sec = ((cursor_frames as f32) - dur_f * 0.5).max(0.0) / fps;
                    let kind = match tr.kind {
                        crate::timeline::TransitionKind::InkWashWipe => crate::foley::FoleyKind::InkSplash,
                        _ => crate::foley::FoleyKind::WhooshTransition,
                    };
                    cues.push(crate::foley::FoleyCue {
                        kind,
                        time_sec: t_sec,
                        duration_sec: (dur_f / fps).clamp(0.25, 1.2),
                        gain: 0.72,
                        pitch: 1.0,
                        pan: 0.0,
                    });
                }
            }
        }
        let total_sec = (cursor_frames as f32 / fps).max(0.5);
        if let Some(amb) = ambience {
            cues.insert(
                0,
                crate::foley::FoleyCue {
                    kind: amb,
                    time_sec: 0.0,
                    duration_sec: total_sec,
                    gain: 0.32,
                    pitch: 1.0,
                    pan: 0.0,
                },
            );
        }
        cues
    }
}
