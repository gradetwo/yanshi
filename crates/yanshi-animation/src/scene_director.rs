//! 偃师多角色互动导演编排器（`scene_director`）：
//!
//! 将单角色自动分件 + DQS 软蒙皮 + 表情口型替换 + 多动作状态机升级为**多角色互动场景导演系统**：
//! - 支持在一个场景中同时编排任意数量的 Yanshi 画作角色（自动分件、自动左右镜像朝向、各自独立多动作状态机、
//!   各自独立接地阴影轨与真实 WAV 音频驱动的 5 音素对口型）；
//! - 内置 3 种电影级虚拟摄影机导演模式（`StaticWide` / `FollowLead` 平滑跟随主角 / `TwoShotZoom` 推镜特写）；
//! - 纯 Rust 读取 16-bit PCM WAV 并接入 `broadcast_cinema::classify_phoneme_visemes_from_pcm`（-1 帧视觉提前量）。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::broadcast_cinema::{classify_phoneme_visemes_from_pcm, PhonemeViseme};
use crate::camera::Camera2D;
use crate::keyframe::{AnimTrack, Easing, Keyframe, Transform2D};
use crate::text_and_fx::LayerEffects;
use crate::media::load_image_rgba;
use crate::part_splitter::{
    auto_split_character_parts, build_sequenced_skinned_rig_project_ex, generate_facial_swap_frames,
    parse_action_sequence_spec, save_split_parts_to_dir, ActionSegment, CharacterProfile,
    PartSplitConfig, RigActionPreset,
};
use crate::timeline::{
    AnimationProject, BlendMode, ExposureMode, PostProcess, PostProcessKeyframe, Track, TrackKind,
};

/// 场景虚拟摄影机导演模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraDirectorMode {
    StaticWide,
    FollowLead,
    TwoShotZoom,
    /// 多角色动态自动构图：实时计算全部角色的包围中心与跨度，平滑摇移并自动微调景别让双人/多人始终处于三分法黄金安全框内。
    TwoShotAutoFrame,
}

impl Default for CameraDirectorMode {
    fn default() -> Self {
        Self::FollowLead
    }
}

/// 场景中单个可动角色的导演配置。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActorRigSpec {
    pub id: String,
    pub image_path: String,
    #[serde(default)]
    pub profile: CharacterProfile,
    #[serde(default)]
    pub flip_x: bool,
    pub start_x: f32,
    pub ground_y: f32,
    #[serde(default = "default_scale")]
    pub scale: f32,
    #[serde(default = "default_actions")]
    pub actions: String,
    #[serde(default = "default_true")]
    pub facial_acting: bool,
    #[serde(default)]
    pub audio_wav_path: Option<String>,
}

fn default_scale() -> f32 {
    1.0
}
fn default_actions() -> String {
    "idle_wave:72".to_string()
}
fn default_true() -> bool {
    true
}

/// 电影级成片胶片/赛璐璐调色预设。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilmFinishPreset {
    None,
    Technicolor1940s,
    InkWashScroll,
    AnimeCel,
}

impl Default for FilmFinishPreset {
    fn default() -> Self {
        Self::Technicolor1940s
    }
}

impl FilmFinishPreset {
    pub fn to_post_process(self) -> PostProcess {
        match self {
            Self::None => PostProcess::default(),
            Self::Technicolor1940s => PostProcess {
                vignette_strength: 0.14,
                vignette_softness: 0.65,
                contrast: 1.04,
                saturation: 1.05,
                warmth: 0.05,
                grain_strength: 0.022,
                filmic_tone_map: true,
                ..PostProcess::default()
            },
            Self::InkWashScroll => PostProcess {
                vignette_strength: 0.18,
                vignette_softness: 0.68,
                contrast: 1.02,
                saturation: 0.88,
                warmth: 0.09,
                grain_strength: 0.020,
                ..PostProcess::default()
            },
            Self::AnimeCel => PostProcess {
                vignette_strength: 0.08,
                vignette_softness: 0.60,
                contrast: 1.05,
                saturation: 1.08,
                bloom_strength: 0.12,
                bloom_threshold: 0.78,
                bloom_radius: 6,
                ..PostProcess::default()
            },
        }
    }
}

/// 多角色互动场景导演工程规格。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StudioSceneSpec {
    #[serde(default = "default_title")]
    pub title: String,
    #[serde(default = "default_w")]
    pub width: u32,
    #[serde(default = "default_h")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default)]
    pub bg_image_path: Option<String>,
    /// 可选多平面前景视差层路径（如前景桌沿、门框、竹枝，自动以 1.32x 前景视差叠于最上层）。
    #[serde(default)]
    pub fg_image_path: Option<String>,
    #[serde(default)]
    pub camera_mode: CameraDirectorMode,
    /// 多角色最小防重叠间距（像素，默认 295.0，防止追逐时后方角色穿模叠到前方角色身上）。
    #[serde(default = "default_spacing")]
    pub min_actor_spacing_px: f32,
    /// 是否自动在奔跑脚步/跳跃起落帧生成手绘赛璐璐扬尘特效（默认开启）。
    #[serde(default = "default_true")]
    pub fx_dust_puffs: bool,
    /// 是否自动在高速冲刺段生成手绘速度线（默认开启）。
    #[serde(default = "default_true")]
    pub fx_speed_lines: bool,
    /// 是否自动在受惊起跳瞬间于头顶生成手绘漫画感惊叹星芒（默认开启）。
    #[serde(default = "default_true")]
    pub fx_action_sparks: bool,
    /// 电影级成片调色与胶片颗粒预设（默认 `technicolor1940s`）。
    #[serde(default)]
    pub film_finish: FilmFinishPreset,
    pub actors: Vec<ActorRigSpec>,
}

fn default_title() -> String {
    "Yanshi Multi-Actor Studio Scene".to_string()
}
fn default_w() -> u32 {
    1280
}
fn default_h() -> u32 {
    720
}
fn default_fps() -> u32 {
    24
}
fn default_spacing() -> f32 {
    295.0
}

/// 纯 Rust 读取标准 16-bit PCM WAV 文件为单声道 `-1.0..=1.0` 浮点采样与采样率。
pub fn read_wav_mono_f32(path: &Path) -> Result<(Vec<f32>, u32), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取 WAV 失败: {e}"))?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("无效的 RIFF/WAVE 音频头".into());
    }
    let mut pos = 12usize;
    let mut channels = 1u16;
    let mut sample_rate = 24_000u32;
    let mut bits_per_sample = 16u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let cid = &bytes[pos..pos + 4];
        let clen = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        pos += 8;
        if pos + clen > bytes.len() {
            break;
        }
        if cid == b"fmt " && clen >= 16 {
            channels = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]).max(1);
            sample_rate = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]).max(8000);
            bits_per_sample = u16::from_le_bytes([bytes[pos + 14], bytes[pos + 15]]);
        } else if cid == b"data" {
            data_slice = Some(&bytes[pos..pos + clen]);
        }
        pos += clen + (clen & 1);
    }

    let data = data_slice.ok_or_else(|| "WAV 文件缺少 data 块".to_string())?;
    if bits_per_sample != 16 {
        return Err(format!("目前仅支持 16-bit PCM WAV，实际为 {bits_per_sample}-bit"));
    }
    let frame_bytes = (channels as usize) * 2;
    let n_frames = data.len() / frame_bytes;
    let mut pcm = Vec::with_capacity(n_frames);
    for i in 0..n_frames {
        let mut acc = 0.0f32;
        for ch in 0..(channels as usize) {
            let o = i * frame_bytes + ch * 2;
            let s = i16::from_le_bytes([data[o], data[o + 1]]) as f32 / 32768.0;
            acc += s;
        }
        pcm.push(acc / channels as f32);
    }
    Ok((pcm, sample_rate))
}

/// 从 WAV 文件提取逐帧 Preston Blair 音素口型序列（-1 帧视觉提前量）。
pub fn extract_wav_visemes(wav_path: &Path, fps: u32) -> Result<Vec<PhonemeViseme>, String> {
    let (pcm, sr) = read_wav_mono_f32(wav_path)?;
    Ok(classify_phoneme_visemes_from_pcm(&pcm, sr, fps, 1))
}

/// 程序化生成手绘赛璐璐风格扬尘云团贴图（96x64 RGBA PNG，暖米白蓬松云团+暖赭底影）。
pub fn write_cel_dust_puff_png(path: &Path) -> Result<(u32, u32), String> {
    let (w, h) = (96usize, 64usize);
    let mut buf = vec![0u8; w * h * 4];
    // 4 overlapping soft puffs forming a classic MGM hand-drawn footstep dust cloud
    let lobes: [(f32, f32, f32, f32); 4] = [
        (30.0, 38.0, 18.0, 14.0),
        (50.0, 31.0, 22.0, 18.0),
        (69.0, 39.0, 17.0, 13.0),
        (46.0, 42.0, 24.0, 13.0),
    ];
    for y in 0..h {
        for x in 0..w {
            let mut field = 0.0f32;
            for &(cx, cy, rx, ry) in &lobes {
                let dx = (x as f32 - cx) / rx;
                let dy = (y as f32 - cy) / ry;
                let d2 = dx * dx + dy * dy;
                if d2 < 1.35 {
                    let v = (1.0 - d2 / 1.35).powf(1.55);
                    if v > field {
                        field = v;
                    }
                }
            }
            if field > 0.03 {
                // Soft cel-painted falloff with warm cream highlight top & warm taupe underside
                let alpha = ((field * 1.45).clamp(0.0, 1.0) * 235.0) as u8;
                let shade = ((y as f32 - 18.0) / 36.0).clamp(0.0, 1.0);
                let rim = if field < 0.16 { 0.86 } else { 1.0 };
                let r = ((250.0 - 32.0 * shade) * rim).clamp(0.0, 255.0) as u8;
                let g = ((243.0 - 40.0 * shade) * rim).clamp(0.0, 255.0) as u8;
                let b = ((226.0 - 46.0 * shade) * rim).clamp(0.0, 255.0) as u8;
                let i = (y * w + x) * 4;
                buf[i] = r;
                buf[i + 1] = g;
                buf[i + 2] = b;
                buf[i + 3] = alpha;
            }
        }
    }
    let png = yanshi_render::png::encode_png(w as u32, h as u32, &buf)
        .ok_or_else(|| "编码 fx_dust_puff.png 失败".to_string())?;
    std::fs::write(path, png).map_err(|e| format!("写入 fx_dust_puff.png 失败: {e}"))?;
    Ok((w as u32, h as u32))
}

/// 程序化生成手绘赛璐璐风格冲刺速度线贴图（128x48 RGBA PNG，3 条锥形暖白运动拖尾线）。
pub fn write_cel_speed_lines_png(path: &Path) -> Result<(u32, u32), String> {
    let (w, h) = (128usize, 48usize);
    let mut buf = vec![0u8; w * h * 4];
    let streaks: [(f32, f32, f32, f32); 3] = [
        (12.0, 22.0, 118.0, 2.6),
        (24.0, 8.0, 124.0, 3.2),
        (36.0, 28.0, 114.0, 2.4),
    ];
    for y in 0..h {
        for x in 0..w {
            let xf = x as f32;
            let yf = y as f32;
            let mut max_a = 0.0f32;
            for &(cy, x0, x1, half_t) in &streaks {
                if xf < x0 || xf > x1 {
                    continue;
                }
                let u = (xf - x0) / (x1 - x0).max(1.0); // 0=tail, 1=head
                let taper = (u * (1.0 - (u - 0.85).max(0.0) * 6.0)).clamp(0.0, 1.0);
                let dist = (yf - cy).abs();
                let rad = half_t * (0.25 + 0.75 * taper);
                if dist < rad {
                    let v = (1.0 - dist / rad).powf(1.3) * taper;
                    if v > max_a {
                        max_a = v;
                    }
                }
            }
            if max_a > 0.04 {
                let i = (y * w + x) * 4;
                buf[i] = 252;
                buf[i + 1] = 248;
                buf[i + 2] = 234;
                buf[i + 3] = (max_a * 215.0).clamp(0.0, 255.0) as u8;
            }
        }
    }
    let png = yanshi_render::png::encode_png(w as u32, h as u32, &buf)
        .ok_or_else(|| "编码 fx_speed_lines.png 失败".to_string())?;
    std::fs::write(path, png).map_err(|e| format!("写入 fx_speed_lines.png 失败: {e}"))?;
    Ok((w as u32, h as u32))
}

/// 程序化生成经典手绘漫画受惊/起跳星芒射线贴图（64x64 RGBA PNG，5 道暖金放射短线+细墨描边）。
pub fn write_cel_action_spark_png(path: &Path) -> Result<(u32, u32), String> {
    let (w, h) = (64usize, 64usize);
    let mut buf = vec![0u8; w * h * 4];
    let (cx, cy) = (32.0f32, 42.0f32);
    // 5 fan rays radiating upward (-145deg .. -35deg)
    let angles_deg: [f32; 5] = [-145.0, -118.0, -90.0, -62.0, -35.0];
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let r = (dx * dx + dy * dy).sqrt();
            if r < 9.0 || r > 30.0 {
                continue;
            }
            let ang = dy.atan2(dx).to_degrees();
            let mut best = 0.0f32;
            for &a0 in &angles_deg {
                let da = (ang - a0).abs();
                let u = ((r - 9.0) / 21.0).clamp(0.0, 1.0);
                let half_deg = 4.2 * (1.0 - (u - 0.55).abs() * 1.4).max(0.2);
                if da < half_deg {
                    let v = (1.0 - da / half_deg).powf(1.2);
                    if v > best {
                        best = v;
                    }
                }
            }
            if best > 0.06 {
                let i = (y * w + x) * 4;
                if best < 0.28 {
                    // Subtle warm ink outline
                    buf[i] = 74;
                    buf[i + 1] = 54;
                    buf[i + 2] = 38;
                    buf[i + 3] = ((best / 0.28) * 210.0) as u8;
                } else {
                    buf[i] = 255;
                    buf[i + 1] = 236;
                    buf[i + 2] = 152;
                    buf[i + 3] = 240;
                }
            }
        }
    }
    let png = yanshi_render::png::encode_png(w as u32, h as u32, &buf)
        .ok_or_else(|| "编码 fx_action_spark.png 失败".to_string())?;
    std::fs::write(path, png).map_err(|e| format!("写入 fx_action_spark.png 失败: {e}"))?;
    Ok((w as u32, h as u32))
}

/// 纯 Rust 根据多角色动作序列自动合成逐帧对齐的 24kHz 16-bit PCM 拟音音轨（潜行拨弦、奔跑脚步、跳跃升调呼啸+落地闷响），
/// 可选与已有对白 WAV 自动混音并对人声段执行智能避让压低（Ducking）。
pub fn synthesize_scene_foley_wav(
    spec: &StudioSceneSpec,
    total_frames: u32,
    dialogue_wav: Option<&Path>,
    out_wav: &Path,
) -> Result<usize, String> {
    let sr = 24_000u32;
    let fps = spec.fps.max(1) as f32;
    let dur_sec = total_frames.max(1) as f32 / fps;
    let n_samples = (dur_sec * sr as f32).ceil() as usize;
    let mut foley = vec![0.0f32; n_samples];
    let mut event_count = 0usize;

    let add_pluck = |buf: &mut [f32], start_s: f32, freq0: f32, freq1: f32, dur_s: f32, amp: f32| {
        let i0 = (start_s * sr as f32) as usize;
        let len = (dur_s * sr as f32) as usize;
        let mut phase = 0.0f32;
        for k in 0..len {
            let idx = i0 + k;
            if idx >= buf.len() {
                break;
            }
            let u = k as f32 / len.max(1) as f32;
            let f = freq0 + (freq1 - freq0) * u;
            phase += std::f32::consts::TAU * f / sr as f32;
            let env = (1.0 - u).powf(2.4) * (u * 25.0).min(1.0);
            buf[idx] += (phase.sin() + 0.35 * (phase * 2.0).sin()) * env * amp;
        }
    };

    for (a_idx, actor) in spec.actors.iter().enumerate() {
        let segs = parse_action_sequence_spec(&actor.actions);
        let pitch_mul = if actor.scale >= 1.15 { 0.84 } else { 1.18 };
        let mut cur_f = 0u32;
        for seg in &segs {
            match seg.action {
                RigActionPreset::SneakTiptoe => {
                    let mut f = cur_f + 3;
                    let mut step_i = 0usize;
                    while f < cur_f + seg.duration_frames && f < total_frames {
                        let base_f = if step_i % 2 == 0 { 290.0 } else { 370.0 } * pitch_mul;
                        add_pluck(&mut foley, f as f32 / fps, base_f, base_f * 1.18, 0.09, 0.24);
                        event_count += 1;
                        step_i += 1;
                        f += 12;
                    }
                }
                RigActionPreset::WalkCycle => {
                    let mut f = cur_f + 4;
                    while f < cur_f + seg.duration_frames && f < total_frames {
                        add_pluck(&mut foley, f as f32 / fps, 155.0 * pitch_mul, 85.0 * pitch_mul, 0.07, 0.22);
                        event_count += 1;
                        f += 12;
                    }
                }
                RigActionPreset::RunSprint => {
                    let mut f = cur_f + 2;
                    let mut step_i = 0usize;
                    while f < cur_f + seg.duration_frames && f < total_frames {
                        let base_f = (if step_i % 2 == 0 { 210.0 } else { 255.0 }) * pitch_mul;
                        add_pluck(&mut foley, f as f32 / fps, base_f, base_f * 0.58, 0.055, 0.26);
                        event_count += 1;
                        step_i += 1;
                        f += 8;
                    }
                }
                RigActionPreset::JumpAnticipate => {
                    let takeoff_f = cur_f + 3;
                    let land_f = cur_f + seg.duration_frames.saturating_sub(5);
                    if takeoff_f < total_frames {
                        add_pluck(&mut foley, takeoff_f as f32 / fps, 280.0 * pitch_mul, 760.0 * pitch_mul, 0.22, 0.28);
                        event_count += 1;
                    }
                    if land_f < total_frames {
                        add_pluck(&mut foley, land_f as f32 / fps, 125.0 * pitch_mul, 48.0, 0.14, 0.38);
                        event_count += 1;
                    }
                }
                _ => {}
            }
            cur_f += seg.duration_frames;
        }
        let _ = a_idx;
    }

    // Mix optional dialogue WAV with voice-priority ducking
    let mut mixed = vec![0.0f32; n_samples];
    if let Some(d_path) = dialogue_wav {
        let (dlg_pcm, dlg_sr) = read_wav_mono_f32(d_path)?;
        let ratio = dlg_sr as f32 / sr as f32;
        for i in 0..n_samples {
            let src_i = ((i as f32) * ratio) as usize;
            let v = dlg_pcm.get(src_i).copied().unwrap_or(0.0);
            let duck = if v.abs() > 0.025 { 0.42 } else { 0.85 };
            mixed[i] = (v * 0.92 + foley[i] * duck).clamp(-0.98, 0.98);
        }
    } else {
        for i in 0..n_samples {
            mixed[i] = foley[i].clamp(-0.98, 0.98);
        }
    }

    // Encode standard 16-bit mono PCM WAV
    let mut pcm_bytes = Vec::with_capacity(n_samples * 2);
    for s in mixed {
        pcm_bytes.extend_from_slice(&((s * 32767.0) as i16).to_le_bytes());
    }
    let dlen = pcm_bytes.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm_bytes.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + dlen).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&dlen.to_le_bytes());
    wav.extend_from_slice(&pcm_bytes);
    std::fs::write(out_wav, &wav).map_err(|e| format!("写入自动拟音 WAV 失败: {e}"))?;
    Ok(event_count)
}

/// 将 `StudioSceneSpec` 一键编排为完整的 `AnimationProject`。
pub fn build_multi_actor_studio_project(
    spec: &StudioSceneSpec,
    work_dir: &Path,
) -> Result<AnimationProject, String> {
    if spec.actors.is_empty() {
        return Err("StudioSceneSpec 至少需要 1 个角色".into());
    }
    std::fs::create_dir_all(work_dir).map_err(|e| format!("创建导演工作目录失败: {e}"))?;

    let mut master_tracks = Vec::new();
    let mut max_total_frames = 24u32;
    let mut lead_x_samples: Vec<(f32, f32)> = Vec::new();

    for (idx, actor) in spec.actors.iter().enumerate() {
        let loaded = load_image_rgba(&actor.image_path)
            .map_err(|e| format!("读取角色 '{}' 原画失败: {e}", actor.id))?;
        let w = loaded.width as usize;
        let h = loaded.height as usize;

        let mut rgba = loaded.pixels.clone();
        if actor.flip_x {
            for y in 0..h {
                for x in 0..(w / 2) {
                    let li = (y * w + x) * 4;
                    let ri = (y * w + (w - 1 - x)) * 4;
                    for c in 0..4 {
                        rgba.swap(li + c, ri + c);
                    }
                }
            }
        }

        let split = auto_split_character_parts(
            &rgba,
            w,
            h,
            PartSplitConfig {
                profile: actor.profile,
                seam_bleed_px: 6,
                ..Default::default()
            },
        );
        let actor_dir = work_dir.join(format!("actor_{}_{}", idx, actor.id));
        let (metas, _) = save_split_parts_to_dir(&rgba, &split, &actor_dir)?;
        let facial_lib = if actor.facial_acting {
            generate_facial_swap_frames(&metas, &actor_dir)?
        } else {
            None
        };

        let wav_visemes = if let Some(ref wp) = actor.audio_wav_path {
            Some(extract_wav_visemes(Path::new(wp), spec.fps)?)
        } else {
            None
        };

        let segs: Vec<ActionSegment> = parse_action_sequence_spec(&actor.actions);
        let char_y = actor.ground_y - (h as f32 * actor.scale);
        let mut sub_proj = build_sequenced_skinned_rig_project_ex(
            &actor.id,
            spec.width,
            spec.height,
            spec.fps,
            if idx == 0 { spec.bg_image_path.as_deref() } else { None },
            &metas,
            actor.start_x,
            char_y,
            actor.scale,
            &segs,
            facial_lib.as_ref(),
        );
        max_total_frames = max_total_frames.max(sub_proj.total_frames);

        if let (Some(ref fac), Some(ref visemes)) = (&facial_lib, &wav_visemes) {
            for tr in &mut sub_proj.tracks {
                if let TrackKind::Rigged { ref mut rig, .. } = tr.content {
                    for att in &mut rig.attachments {
                        if att.bone_id == "head" {
                            if let crate::rig::BoneAttachmentShape::TexturedMesh {
                                ref mut frame_texture_paths,
                                ..
                            } = att.visual
                            {
                                let n = sub_proj.total_frames as usize + 1;
                                let mut paths = Vec::with_capacity(n);
                                for f in 0..n {
                                    let is_blink = (f % 56) >= 24 && (f % 56) <= 26;
                                    let p = if is_blink {
                                        &fac.blink_path
                                    } else {
                                        match visemes.get(f).copied().unwrap_or(PhonemeViseme::Mbp) {
                                            PhonemeViseme::Ah => &fac.talk_ah_path,
                                            PhonemeViseme::Oh => &fac.talk_oh_path,
                                            PhonemeViseme::Eh | PhonemeViseme::Fv => &fac.talk_eh_path,
                                            PhonemeViseme::Mbp => &fac.neutral_path,
                                        }
                                    };
                                    paths.push(p.clone());
                                }
                                *frame_texture_paths = paths;
                            }
                        }
                    }
                }
            }
        }

        let z_base = 10 + (idx as i32) * 15;
        for mut tr in sub_proj.tracks {
            if tr.id == "bg_scene" {
                master_tracks.push(tr);
                continue;
            }
            if tr.id == "hero_ground_shadow" {
                tr.id = format!("shadow_{}", actor.id);
                tr.name = format!("接地阴影:{}", actor.id);
                tr.z_index = z_base;
            } else {
                tr.id = format!("rig_{}", actor.id);
                tr.name = format!("角色:{}", actor.id);
                tr.z_index = z_base + 5;
                if idx == 0 {
                    for f in (0..=sub_proj.total_frames).step_by(6) {
                        let tf = tr.transform.sample(f as f32);
                        lead_x_samples.push((f as f32, tf.tx + (w as f32 * actor.scale * 0.5)));
                    }
                }
            }
            master_tracks.push(tr);
        }
    }

    // Multi-actor anti-overlap chase spacing pass: prevent trailing actors from overtaking & clipping through lead actor!
    if spec.actors.len() >= 2 && spec.min_actor_spacing_px > 10.0 {
        let lead_id = format!("rig_{}", spec.actors[0].id);
        let lead_track = master_tracks.iter().find(|t| t.id == lead_id).cloned();
        if let Some(lead_tr) = lead_track {
            let lead_start_x = spec.actors[0].start_x;
            for actor in spec.actors.iter().skip(1) {
                let starts_behind_left = actor.start_x < lead_start_x;
                let rig_id = format!("rig_{}", actor.id);
                let sh_id = format!("shadow_{}", actor.id);
                // Compute clamped tx adjustments per keyframe
                let mut deltas: Vec<(f32, f32)> = Vec::new();
                if let Some(tr) = master_tracks.iter_mut().find(|t| t.id == rig_id) {
                    for kf in &mut tr.transform.keyframes {
                        let lead_tx = lead_tr.transform.sample(kf.frame).tx;
                        let orig_tx = kf.value.tx;
                        let clamped_tx = if starts_behind_left {
                            orig_tx.min(lead_tx - spec.min_actor_spacing_px)
                        } else {
                            orig_tx.max(lead_tx + spec.min_actor_spacing_px)
                        };
                        deltas.push((kf.frame, clamped_tx - orig_tx));
                        kf.value.tx = clamped_tx;
                    }
                }
                // Keep trailing actor's ground shadow 100% locked to the clamped tx!
                if let Some(sh_tr) = master_tracks.iter_mut().find(|t| t.id == sh_id) {
                    for (idx, kf) in sh_tr.transform.keyframes.iter_mut().enumerate() {
                        if let Some(&(_, dx)) = deltas.get(idx) {
                            kf.value.tx += dx;
                        }
                    }
                }
            }
        }
    }

    // Collect per-actor contact dust puffs (Run strides + Jump takeoff/landing) & landing camera impact frames!
    let mut landing_impact_frames: Vec<u32> = Vec::new();
    if spec.fx_dust_puffs {
        let dust_path = work_dir.join("fx_dust_puff.png");
        let (dw, dh) = write_cel_dust_puff_png(&dust_path)?;
        let dust_path_str = dust_path.to_string_lossy().to_string();
        let mut puff_idx = 0usize;

        for (idx, actor) in spec.actors.iter().enumerate() {
            let rig_id = format!("rig_{}", actor.id);
            let rig_track = match master_tracks.iter().find(|t| t.id == rig_id) {
                Some(t) => t.clone(),
                None => continue,
            };
            let segs = parse_action_sequence_spec(&actor.actions);
            let z_base = 10 + (idx as i32) * 15;
            let drift_dir = if actor.flip_x { 1.0f32 } else { -1.0f32 };
            let mut cur_f = 0u32;
            let mut spawn_events: Vec<(u32, f32)> = Vec::new();
            for seg in &segs {
                match seg.action {
                    RigActionPreset::JumpAnticipate => {
                        let takeoff_f = cur_f + 3;
                        let land_f = cur_f + seg.duration_frames.saturating_sub(5);
                        if takeoff_f < max_total_frames {
                            spawn_events.push((takeoff_f, 0.85 * actor.scale));
                        }
                        if land_f < max_total_frames {
                            spawn_events.push((land_f, 1.20 * actor.scale));
                            landing_impact_frames.push(land_f);
                        }
                    }
                    RigActionPreset::RunSprint => {
                        let mut f = cur_f + 4;
                        while f + 4 < cur_f + seg.duration_frames && f < max_total_frames {
                            spawn_events.push((f, 0.72 * actor.scale));
                            f += 10;
                        }
                    }
                    _ => {}
                }
                cur_f += seg.duration_frames;
            }

            let loaded_w = load_image_rgba(&actor.image_path)
                .map(|im| im.width as f32)
                .unwrap_or(240.0);
            for (spawn_f, smul) in spawn_events {
                let tf = rig_track.transform.sample(spawn_f as f32);
                let foot_x = tf.tx + loaded_w * actor.scale * 0.45;
                let end_f = (spawn_f + 11).min(max_total_frames);
                let k0 = Transform2D {
                    tx: foot_x - dw as f32 * 0.5,
                    ty: actor.ground_y - dh as f32 * 0.65,
                    sx: 0.35 * smul,
                    sy: 0.30 * smul,
                    rot_deg: 0.0,
                    opacity: 0.0,
                    pivot_x: dw as f32 * 0.5,
                    pivot_y: dh as f32 * 0.5,
                    ..Transform2D::default()
                };
                let k1 = Transform2D {
                    tx: k0.tx + drift_dir * 9.0,
                    ty: k0.ty - 7.0,
                    sx: 0.86 * smul,
                    sy: 0.78 * smul,
                    rot_deg: drift_dir * 6.0,
                    opacity: 0.72,
                    pivot_x: k0.pivot_x,
                    pivot_y: k0.pivot_y,
                    ..Transform2D::default()
                };
                let k2 = Transform2D {
                    tx: k0.tx + drift_dir * 30.0,
                    ty: k0.ty - 22.0,
                    sx: 1.28 * smul,
                    sy: 1.12 * smul,
                    rot_deg: drift_dir * 16.0,
                    opacity: 0.0,
                    pivot_x: k0.pivot_x,
                    pivot_y: k0.pivot_y,
                    ..Transform2D::default()
                };
                master_tracks.push(Track {
                    id: format!("fx_dust_{}_{}", actor.id, puff_idx),
                    name: format!("脚步扬尘:{}:{}", actor.id, puff_idx),
                    parent_id: None,
                    z_index: z_base + 2,
                    depth: 0.0,
                    parallax_factor: 1.0,
                    screen_space: false,
                    blend_mode: BlendMode::SrcOver,
                    exposure: ExposureMode::OnOnes,
                    transform: AnimTrack::from_keyframes(
                        k0,
                        vec![
                            Keyframe { frame: spawn_f as f32, value: k0, easing: Easing::EaseOutQuad },
                            Keyframe { frame: (spawn_f + 2) as f32, value: k1, easing: Easing::EaseOutQuad },
                            Keyframe { frame: end_f as f32, value: k2, easing: Easing::EaseOutQuad },
                        ],
                    ),
                    visible: true,
                    in_frame: Some(spawn_f),
                    out_frame: Some(end_f),
                    motion_path: None,
                    reveal_mask: None,
                    effects: LayerEffects::default(),
                    oscillate: None,
                    matte_track_id: None,
                    matte_inverted: false,
                    matte_feather_px: 0.0,
                    matte_mode: Default::default(),
                    time_remap: None,
                    wind_warp: None,
                    content: TrackKind::BitmapRgba {
                        width: dw,
                        height: dh,
                        rgba_b64: String::new(),
                        file_path: Some(dust_path_str.clone()),
                        source_layer_id: None,
                    },
                });
                puff_idx += 1;
            }
        }
    }

    // Hand-drawn speed lines during RunSprint & comic shock sparks on JumpAnticipate takeoff!
    if spec.fx_speed_lines || spec.fx_action_sparks {
        let speed_path = work_dir.join("fx_speed_lines.png");
        let spark_path = work_dir.join("fx_action_spark.png");
        let (sw, sh) = if spec.fx_speed_lines { write_cel_speed_lines_png(&speed_path)? } else { (128, 48) };
        let (kw, kh) = if spec.fx_action_sparks { write_cel_action_spark_png(&spark_path)? } else { (64, 64) };
        let speed_path_str = speed_path.to_string_lossy().to_string();
        let spark_path_str = spark_path.to_string_lossy().to_string();
        let mut fx_counter = 0usize;

        for (idx, actor) in spec.actors.iter().enumerate() {
            let rig_id = format!("rig_{}", actor.id);
            let rig_track = match master_tracks.iter().find(|t| t.id == rig_id) {
                Some(t) => t.clone(),
                None => continue,
            };
            let loaded = load_image_rgba(&actor.image_path).ok();
            let aw = loaded.as_ref().map(|im| im.width as f32).unwrap_or(240.0) * actor.scale;
            let ah = loaded.as_ref().map(|im| im.height as f32).unwrap_or(240.0) * actor.scale;
            let segs = parse_action_sequence_spec(&actor.actions);
            let z_base = 10 + (idx as i32) * 15;
            let drift_dir = if actor.flip_x { 1.0f32 } else { -1.0f32 };
            let mut cur_f = 0u32;

            for seg in &segs {
                if spec.fx_speed_lines && seg.action == RigActionPreset::RunSprint {
                    let mut f = cur_f + 3;
                    while f + 5 < cur_f + seg.duration_frames && f < max_total_frames {
                        let tf = rig_track.transform.sample(f as f32);
                        let end_f = (f + 6).min(max_total_frames);
                        let sx_mul = (0.85 * actor.scale) * if actor.flip_x { -1.0 } else { 1.0 };
                        let base_x = tf.tx + if actor.flip_x { aw * 0.88 } else { aw * 0.02 } - sw as f32 * 0.5;
                        let base_y = actor.ground_y - ah * 0.56 - sh as f32 * 0.5;
                        let k0 = Transform2D {
                            tx: base_x,
                            ty: base_y,
                            sx: sx_mul * 0.7,
                            sy: 0.80 * actor.scale,
                            opacity: 0.0,
                            pivot_x: sw as f32 * 0.5,
                            pivot_y: sh as f32 * 0.5,
                            ..Transform2D::default()
                        };
                        let k1 = Transform2D {
                            tx: base_x + drift_dir * 12.0,
                            ty: base_y,
                            sx: sx_mul,
                            sy: 0.88 * actor.scale,
                            opacity: 0.62,
                            pivot_x: k0.pivot_x,
                            pivot_y: k0.pivot_y,
                            ..Transform2D::default()
                        };
                        let k2 = Transform2D {
                            tx: base_x + drift_dir * 34.0,
                            ty: base_y,
                            sx: sx_mul * 1.15,
                            sy: 0.72 * actor.scale,
                            opacity: 0.0,
                            pivot_x: k0.pivot_x,
                            pivot_y: k0.pivot_y,
                            ..Transform2D::default()
                        };
                        master_tracks.push(Track {
                            id: format!("fx_speed_{}_{}", actor.id, fx_counter),
                            name: format!("冲刺速度线:{}:{}", actor.id, fx_counter),
                            parent_id: None,
                            z_index: z_base + 1,
                            depth: 0.0,
                            parallax_factor: 1.0,
                            screen_space: false,
                            blend_mode: BlendMode::SrcOver,
                            exposure: ExposureMode::OnOnes,
                            transform: AnimTrack::from_keyframes(
                                k0,
                                vec![
                                    Keyframe { frame: f as f32, value: k0, easing: Easing::EaseOutQuad },
                                    Keyframe { frame: (f + 2) as f32, value: k1, easing: Easing::Linear },
                                    Keyframe { frame: end_f as f32, value: k2, easing: Easing::EaseOutQuad },
                                ],
                            ),
                            visible: true,
                            in_frame: Some(f),
                            out_frame: Some(end_f),
                            motion_path: None,
                            reveal_mask: None,
                            effects: LayerEffects::default(),
                            oscillate: None,
                            matte_track_id: None,
                            matte_inverted: false,
                            matte_feather_px: 0.0,
                            matte_mode: Default::default(),
                            time_remap: None,
                            wind_warp: None,
                            content: TrackKind::BitmapRgba {
                                width: sw,
                                height: sh,
                                rgba_b64: String::new(),
                                file_path: Some(speed_path_str.clone()),
                                source_layer_id: None,
                            },
                        });
                        fx_counter += 1;
                        f += 12;
                    }
                }
                if spec.fx_action_sparks && seg.action == RigActionPreset::JumpAnticipate {
                    let f = cur_f + 4;
                    if f + 6 < max_total_frames {
                        let tf = rig_track.transform.sample(f as f32);
                        let end_f = (f + 8).min(max_total_frames);
                        let sx_base = tf.tx + aw * 0.50 - kw as f32 * 0.5;
                        let sy_base = tf.ty - kh as f32 * 0.15;
                        let k0 = Transform2D {
                            tx: sx_base,
                            ty: sy_base + 8.0,
                            sx: 0.35 * actor.scale,
                            sy: 0.35 * actor.scale,
                            opacity: 0.0,
                            pivot_x: kw as f32 * 0.5,
                            pivot_y: kh as f32 * 0.65,
                            ..Transform2D::default()
                        };
                        let k1 = Transform2D {
                            tx: sx_base,
                            ty: sy_base - 6.0,
                            sx: 1.05 * actor.scale,
                            sy: 1.05 * actor.scale,
                            opacity: 0.92,
                            pivot_x: k0.pivot_x,
                            pivot_y: k0.pivot_y,
                            ..Transform2D::default()
                        };
                        let k2 = Transform2D {
                            tx: sx_base,
                            ty: sy_base - 14.0,
                            sx: 1.22 * actor.scale,
                            sy: 1.22 * actor.scale,
                            opacity: 0.0,
                            pivot_x: k0.pivot_x,
                            pivot_y: k0.pivot_y,
                            ..Transform2D::default()
                        };
                        master_tracks.push(Track {
                            id: format!("fx_spark_{}_{}", actor.id, fx_counter),
                            name: format!("起跳惊叹星芒:{}:{}", actor.id, fx_counter),
                            parent_id: None,
                            z_index: z_base + 8,
                            depth: 0.0,
                            parallax_factor: 1.0,
                            screen_space: false,
                            blend_mode: BlendMode::SrcOver,
                            exposure: ExposureMode::OnOnes,
                            transform: AnimTrack::from_keyframes(
                                k0,
                                vec![
                                    Keyframe { frame: f as f32, value: k0, easing: Easing::EaseOutQuad },
                                    Keyframe { frame: (f + 2) as f32, value: k1, easing: Easing::EaseOutQuad },
                                    Keyframe { frame: end_f as f32, value: k2, easing: Easing::EaseOutQuad },
                                ],
                            ),
                            visible: true,
                            in_frame: Some(f),
                            out_frame: Some(end_f),
                            motion_path: None,
                            reveal_mask: None,
                            effects: LayerEffects::default(),
                            oscillate: None,
                            matte_track_id: None,
                            matte_inverted: false,
                            matte_feather_px: 0.0,
                            matte_mode: Default::default(),
                            time_remap: None,
                            wind_warp: None,
                            content: TrackKind::BitmapRgba {
                                width: kw,
                                height: kh,
                                rgba_b64: String::new(),
                                file_path: Some(spark_path_str.clone()),
                                source_layer_id: None,
                            },
                        });
                        fx_counter += 1;
                    }
                }
                cur_f += seg.duration_frames;
            }
        }
    }

    // Optional multiplane foreground parallax layer (1.32x parallax above all characters)
    if let Some(ref fg_path) = spec.fg_image_path {
        let fg_img = load_image_rgba(fg_path)
            .map_err(|e| format!("读取前景多平面图层失败: {e}"))?;
        let sx = spec.width as f32 / fg_img.width.max(1) as f32;
        let sy = spec.height as f32 / fg_img.height.max(1) as f32;
        let fg_tf = Transform2D { sx, sy, ..Transform2D::default() };
        master_tracks.push(Track {
            id: "fg_multiplane".into(),
            name: "多平面前景视差层".into(),
            parent_id: None,
            z_index: 200,
            depth: 1.0,
            parallax_factor: 1.32,
            screen_space: false,
            blend_mode: BlendMode::SrcOver,
            exposure: ExposureMode::OnOnes,
            transform: AnimTrack::constant(fg_tf),
            visible: true,
            in_frame: None,
            out_frame: None,
            motion_path: None,
            reveal_mask: None,
            effects: LayerEffects::default(),
            oscillate: None,
            matte_track_id: None,
            matte_inverted: false,
            matte_feather_px: 0.0,
            matte_mode: Default::default(),
            time_remap: None,
            wind_warp: None,
            content: TrackKind::BitmapRgba {
                width: fg_img.width,
                height: fg_img.height,
                rgba_b64: String::new(),
                file_path: Some(fg_path.clone()),
                source_layer_id: None,
            },
        });
    }

    let base_pp = spec.film_finish.to_post_process();
    let mut pp_keyframes: Vec<PostProcessKeyframe> = Vec::new();
    if spec.film_finish != FilmFinishPreset::None && !landing_impact_frames.is_empty() {
        landing_impact_frames.sort_unstable();
        landing_impact_frames.dedup();
        pp_keyframes.push(PostProcessKeyframe {
            frame: 0.0,
            value: base_pp,
            easing: Easing::Linear,
        });
        for lf in landing_impact_frames {
            let pre_f = lf.saturating_sub(1) as f32;
            let impact_pp = PostProcess {
                shake_amplitude: 4.2,
                shake_frequency: 18.0,
                ..base_pp
            };
            pp_keyframes.push(PostProcessKeyframe {
                frame: pre_f,
                value: base_pp,
                easing: Easing::Linear,
            });
            pp_keyframes.push(PostProcessKeyframe {
                frame: lf as f32,
                value: impact_pp,
                easing: Easing::EaseOutQuad,
            });
            pp_keyframes.push(PostProcessKeyframe {
                frame: (lf + 5).min(max_total_frames) as f32,
                value: base_pp,
                easing: Easing::EaseOutQuad,
            });
        }
    }

    let mut camera = Camera2D::centered(spec.width, spec.height);
    let cx0 = spec.width as f32 * 0.5;
    let cy0 = spec.height as f32 * 0.5;
    match spec.camera_mode {
        CameraDirectorMode::StaticWide => {}
        CameraDirectorMode::TwoShotZoom => {
            camera.zoom = AnimTrack::from_keyframes(
                1.02,
                vec![
                    Keyframe { frame: 0.0, value: 1.02, easing: Easing::EaseInOutQuad },
                    Keyframe { frame: max_total_frames as f32, value: 1.16, easing: Easing::EaseInOutQuad },
                ],
            );
        }
        CameraDirectorMode::FollowLead => {
            if !lead_x_samples.is_empty() {
                let mut x_kfs = Vec::with_capacity(lead_x_samples.len());
                let mut z_kfs = Vec::with_capacity(lead_x_samples.len());
                for (f, lx) in &lead_x_samples {
                    let cam_x = (cx0 * 0.65 + lx * 0.35).clamp(cx0 * 0.84, cx0 * 1.16);
                    let u = (*f / max_total_frames.max(1) as f32).clamp(0.0, 1.0);
                    x_kfs.push(Keyframe { frame: *f, value: cam_x, easing: Easing::Linear });
                    z_kfs.push(Keyframe { frame: *f, value: 1.06 + 0.08 * (u * std::f32::consts::PI).sin(), easing: Easing::Linear });
                }
                camera.x = AnimTrack::from_keyframes(cx0, x_kfs);
                camera.y = AnimTrack::constant(cy0 + 14.0);
                camera.zoom = AnimTrack::from_keyframes(1.06, z_kfs);
            }
        }
        CameraDirectorMode::TwoShotAutoFrame => {
            let mut x_kfs = Vec::new();
            let mut z_kfs = Vec::new();
            for f in (0..=max_total_frames).step_by(6) {
                let mut min_ax = f32::MAX;
                let mut max_ax = f32::MIN;
                for actor in &spec.actors {
                    let rig_id = format!("rig_{}", actor.id);
                    if let Some(tr) = master_tracks.iter().find(|t| t.id == rig_id) {
                        let cx = tr.transform.sample(f as f32).tx + 120.0 * actor.scale;
                        min_ax = min_ax.min(cx);
                        max_ax = max_ax.max(cx);
                    }
                }
                if min_ax <= max_ax {
                    let mid_x = (min_ax + max_ax) * 0.5;
                    let span = (max_ax - min_ax).max(180.0);
                    let cam_x = (cx0 * 0.45 + mid_x * 0.55).clamp(cx0 * 0.80, cx0 * 1.20);
                    let ideal_zoom = ((spec.width as f32 * 0.62) / (span + 260.0)).clamp(1.04, 1.20);
                    x_kfs.push(Keyframe { frame: f as f32, value: cam_x, easing: Easing::Linear });
                    z_kfs.push(Keyframe { frame: f as f32, value: ideal_zoom, easing: Easing::Linear });
                }
            }
            if !x_kfs.is_empty() {
                camera.x = AnimTrack::from_keyframes(cx0, x_kfs);
                camera.y = AnimTrack::constant(cy0 + 18.0);
                camera.zoom = AnimTrack::from_keyframes(1.08, z_kfs);
            }
        }
    }

    Ok(AnimationProject {
        title: spec.title.clone(),
        width: spec.width,
        height: spec.height,
        fps: spec.fps,
        total_frames: max_total_frames,
        background_rgba: [248, 244, 236, 255],
        paper_lock: crate::timeline::PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera,
        tracks: master_tracks,
        transitions: Vec::new(),
        markers: Vec::new(),
        post_process: base_pp,
        post_process_keyframes: pp_keyframes,
        variables: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_reader_and_viseme_extractor_parse_valid_pcm16_wav() {
        let tmp = std::env::temp_dir().join("yanshi_director_test_voice.wav");
        let sr = 24_000u32;
        let n = sr as usize;
        let mut pcm_bytes = Vec::with_capacity(n * 2);
        for i in 0..n {
            let t = i as f32 / sr as f32;
            let v = if t < 0.5 { 0.0 } else { (std::f32::consts::TAU * 440.0 * t).sin() * 0.45 };
            pcm_bytes.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
        }
        let mut wav = Vec::new();
        let dlen = pcm_bytes.len() as u32;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + dlen).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&sr.to_le_bytes());
        wav.extend_from_slice(&(sr * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&dlen.to_le_bytes());
        wav.extend_from_slice(&pcm_bytes);
        std::fs::write(&tmp, &wav).unwrap();

        let visemes = extract_wav_visemes(&tmp, 24).expect("extract visemes");
        assert_eq!(visemes.len(), 24);
        assert_eq!(visemes[2], PhonemeViseme::Mbp, "silence must map to Mbp");
        assert_ne!(visemes[16], PhonemeViseme::Mbp, "vowel tone must open mouth");
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn cel_dust_puff_png_and_film_finish_presets_work() {
        let tmp = std::env::temp_dir().join("yanshi_test_dust_puff.png");
        let (w, h) = write_cel_dust_puff_png(&tmp).expect("write dust puff");
        assert_eq!((w, h), (96, 64));
        let bytes = std::fs::read(&tmp).expect("read png");
        assert!(bytes.len() > 200);
        let _ = std::fs::remove_file(&tmp);

        let pp = FilmFinishPreset::Technicolor1940s.to_post_process();
        assert!(pp.vignette_strength > 0.1 && pp.grain_strength > 0.01 && pp.filmic_tone_map);
        let pp_none = FilmFinishPreset::None.to_post_process();
        assert_eq!(pp_none.vignette_strength, 0.0);
    }

    #[test]
    fn speed_lines_action_sparks_and_auto_foley_synthesizer_work() {
        let sp = std::env::temp_dir().join("yanshi_test_speed.png");
        let sk = std::env::temp_dir().join("yanshi_test_spark.png");
        let fw = std::env::temp_dir().join("yanshi_test_foley.wav");
        assert_eq!(write_cel_speed_lines_png(&sp).expect("speed"), (128, 48));
        assert_eq!(write_cel_action_spark_png(&sk).expect("spark"), (64, 64));

        let spec = StudioSceneSpec {
            title: "foley_test".into(),
            width: 1280,
            height: 720,
            fps: 24,
            bg_image_path: None,
            fg_image_path: None,
            camera_mode: CameraDirectorMode::TwoShotAutoFrame,
            min_actor_spacing_px: 295.0,
            fx_dust_puffs: true,
            fx_speed_lines: true,
            fx_action_sparks: true,
            film_finish: FilmFinishPreset::Technicolor1940s,
            actors: vec![ActorRigSpec {
                id: "hero".into(),
                image_path: String::new(),
                profile: CharacterProfile::CartoonMascot,
                flip_x: false,
                start_x: 100.0,
                ground_y: 650.0,
                scale: 1.0,
                actions: "sneak:24,jump:24,run:24".into(),
                facial_acting: false,
                audio_wav_path: None,
            }],
        };
        let evs = synthesize_scene_foley_wav(&spec, 72, None, &fw).expect("foley wav");
        assert!(evs >= 6, "expected >=6 foley cues, got {evs}");
        let (pcm, sr) = read_wav_mono_f32(&fw).expect("read foley wav");
        assert_eq!(sr, 24_000);
        assert!(pcm.iter().any(|v| v.abs() > 0.05), "foley waveform must be non-silent");
        let _ = std::fs::remove_file(&sp);
        let _ = std::fs::remove_file(&sk);
        let _ = std::fs::remove_file(&fw);
    }
}
