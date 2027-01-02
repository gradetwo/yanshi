//! 多格式动画导出管线（MP4 H.264 / WebM VP9 Alpha / ProRes 4444 Alpha / GIF / APNG / PNG 序列）。

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use thiserror::Error;

use crate::compositor::AnimationEngine;
use crate::timeline::{AnimationProject, OnionSkinConfig};

/// 导出封装格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// 标准 H.264 MP4（`yuv420p`，通用兼容性最佳）。
    Mp4H264,
    /// 10-bit H.265/HEVC MP4（`yuv420p10le` + `hvc1`，极佳渐变防色带与高压缩率）。
    Mp4Hevc10Bit,
    /// 透明动画 WebP（`libwebp_anim`，适合网页/表情包高质量动图）。
    AnimatedWebp,
    /// 带透明通道的 WebM VP9（`yuva420p`，适合网页叠加）。
    WebmVp9Alpha,
    /// 带透明通道的 ProRes 4444（`yuva444p10le`，专业后期母带）。
    ProRes4444Alpha,
    /// 调色板优化 GIF 动图。
    Gif,
    /// 无损透明 APNG 动图。
    Apng,
    /// 逐帧 PNG 图像序列（写入输出目录）。
    PngSequence,
    /// OpenTimelineIO 标准工程时间线 JSON（`.otio`，兼容 DaVinci Resolve / Premiere / After Effects）。
    OpenTimelineIo,
    /// 剪映专业版可编辑草稿工程 JSON（`draft_content.json`，拆解镜头/文字轨道供二次精修）。
    JianYingDraft,
}

impl ExportFormat {
    /// 根据输出路径后缀自动推断导出格式。
    #[must_use]
    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("mp4" | "m4v") => Self::Mp4H264,
            Some("webm") => Self::WebmVp9Alpha,
            Some("mov") => Self::ProRes4444Alpha,
            Some("gif") => Self::Gif,
            Some("apng") => Self::Apng,
            Some("webp") => Self::AnimatedWebp,
            Some("hevc" | "h265") => Self::Mp4Hevc10Bit,
            Some("otio") => Self::OpenTimelineIo,
            Some("json") => Self::JianYingDraft,
            _ => Self::PngSequence,
        }
    }
}

/// 视频硬件编码器选择模式（不支持时自动安全回退到软件 `libx264` / `libx265`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum HardwareEncoderMode {
    /// 仅使用软件编码器（`libx264` / `libx265`，默认，画质最稳定可复现）。
    #[default]
    SoftwareOnly,
    /// 自动探测本机 FFmpeg 可用硬件编码器（依次尝试 `videotoolbox` → `nvenc` → `qsv` → `vaapi`，均不可用时回退软件）。
    Auto,
    /// NVIDIA NVENC（`h264_nvenc` / `hevc_nvenc`）。
    Nvenc,
    /// Apple VideoToolbox（`h264_videotoolbox` / `hevc_videotoolbox`）。
    VideoToolbox,
    /// Linux VAAPI（`h264_vaapi` / `hevc_vaapi`）。
    Vaapi,
    /// Intel QuickSync（`h264_qsv` / `hevc_qsv`）。
    Qsv,
}

static DETECTED_HW_ENCODERS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// 探测当前系统 `ffmpeg` 支持的硬件视频编码器列表（进程内仅探测一次并缓存）。
#[must_use]
pub fn detect_available_hw_encoders() -> &'static [String] {
    DETECTED_HW_ENCODERS.get_or_init(|| {
        let Ok(out) = Command::new("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
        else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let candidates = [
            "h264_videotoolbox",
            "hevc_videotoolbox",
            "h264_nvenc",
            "hevc_nvenc",
            "h264_qsv",
            "hevc_qsv",
            "h264_vaapi",
            "hevc_vaapi",
        ];
        candidates
            .iter()
            .filter(|name| text.contains(**name))
            .map(|name| (*name).to_owned())
            .collect()
    })
}

/// 根据目标格式、硬件加速模式及可用编码器列表解析最终 FFmpeg 视频编码器名（始终可安全回退到软件编码器）。
#[must_use]
pub fn resolve_video_encoder_with_list(
    format: ExportFormat,
    mode: HardwareEncoderMode,
    available: &[String],
) -> &'static str {
    let has = |enc: &str| available.iter().any(|s| s == enc);
    match format {
        ExportFormat::Mp4H264 => match mode {
            HardwareEncoderMode::SoftwareOnly => "libx264",
            HardwareEncoderMode::VideoToolbox if has("h264_videotoolbox") => "h264_videotoolbox",
            HardwareEncoderMode::Nvenc if has("h264_nvenc") => "h264_nvenc",
            HardwareEncoderMode::Qsv if has("h264_qsv") => "h264_qsv",
            HardwareEncoderMode::Vaapi if has("h264_vaapi") => "h264_vaapi",
            HardwareEncoderMode::Auto => {
                for cand in ["h264_videotoolbox", "h264_nvenc", "h264_qsv", "h264_vaapi"] {
                    if has(cand) {
                        return cand;
                    }
                }
                "libx264"
            }
            _ => "libx264",
        },
        ExportFormat::Mp4Hevc10Bit => match mode {
            HardwareEncoderMode::SoftwareOnly => "libx265",
            HardwareEncoderMode::VideoToolbox if has("hevc_videotoolbox") => "hevc_videotoolbox",
            HardwareEncoderMode::Nvenc if has("hevc_nvenc") => "hevc_nvenc",
            HardwareEncoderMode::Qsv if has("hevc_qsv") => "hevc_qsv",
            HardwareEncoderMode::Vaapi if has("hevc_vaapi") => "hevc_vaapi",
            HardwareEncoderMode::Auto => {
                for cand in ["hevc_videotoolbox", "hevc_nvenc", "hevc_qsv", "hevc_vaapi"] {
                    if has(cand) {
                        return cand;
                    }
                }
                "libx265"
            }
            _ => "libx265",
        },
        ExportFormat::WebmVp9Alpha => "libvpx-vp9",
        ExportFormat::ProRes4444Alpha => "prores_ks",
        ExportFormat::AnimatedWebp => "libwebp_anim",
        _ => "libx264",
    }
}

/// 解析本机最终使用的 FFmpeg 视频编码器名。
#[must_use]
pub fn resolve_video_encoder(format: ExportFormat, mode: HardwareEncoderMode) -> &'static str {
    if mode == HardwareEncoderMode::SoftwareOnly {
        return resolve_video_encoder_with_list(format, mode, &[]);
    }
    resolve_video_encoder_with_list(format, mode, detect_available_hw_encoders())
}

/// 音轨片段（支持 BGM 与多条 SFX 混音、裁剪、淡入淡出与循环封装进 MP4/WebM）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioClip {
    /// 音频文件路径（WAV / MP3 / AAC / FLAC / OGG 等 FFmpeg 支持格式）。
    pub path: String,
    /// 在成片时间轴上的起播时间（秒，默认 0.0）。
    #[serde(default)]
    pub start_sec: f32,
    /// 音频素材内部裁剪起点（秒，默认 0.0）。
    #[serde(default)]
    pub trim_in_sec: f32,
    /// 可选最大播放时长（秒；None 表示播至素材或成片末尾）。
    #[serde(default)]
    pub duration_sec: Option<f32>,
    /// 音量倍率（0.0..=3.0，默认 1.0）。
    #[serde(default = "default_audio_vol")]
    pub volume: f32,
    /// 淡入时长（秒，默认 0.0）。
    #[serde(default)]
    pub fade_in_sec: f32,
    /// 淡出时长（秒，默认 0.0）。
    #[serde(default)]
    pub fade_out_sec: f32,
    /// 是否循环铺满整个视频时长（适合 BGM）。
    #[serde(default)]
    pub loop_audio: bool,
    /// 立体声声像（`-1.0` 全左，`0.0` 居中，`1.0` 全右，默认 `0.0`）。
    #[serde(default)]
    pub pan: f32,
    /// 播放倍速（`0.5..=2.0`，默认 `1.0`）。
    #[serde(default = "default_audio_speed")]
    pub speed: f32,
    /// 当存在人声/旁白触发轨（`is_dialogue=true`）时自动侧链闪避压低本 BGM 音量。
    #[serde(default)]
    pub duck_on_dialogue: bool,
    /// 标记为人声/旁白/关键拟音轨，作为侧链闪避触发源。
    #[serde(default)]
    pub is_dialogue: bool,
    /// 可选高通滤波截止频率（Hz，`20..=2000`，如 90Hz 切掉人声低频轰鸣）。
    #[serde(default)]
    pub highpass_hz: Option<f32>,
    /// 可选低通滤波截止频率（Hz，`100..=20000`，如 1800Hz 模拟隔墙/电台/水下闷音）。
    #[serde(default)]
    pub lowpass_hz: Option<f32>,
    /// 可选空间混响干湿比（`0.0..=1.0`，映射到 FFmpeg `aecho` 室内反射）。
    #[serde(default)]
    pub reverb_mix: Option<f32>,
    /// 可选保时变调（半音数 `-12.0..=12.0`，不改变音频时长）。
    #[serde(default)]
    pub pitch_semitones: Option<f32>,
}

fn default_audio_vol() -> f32 { 1.0 }
fn default_audio_speed() -> f32 { 1.0 }

impl Default for AudioClip {
    fn default() -> Self {
        Self {
            path: String::new(),
            start_sec: 0.0,
            trim_in_sec: 0.0,
            duration_sec: None,
            volume: 1.0,
            fade_in_sec: 0.0,
            fade_out_sec: 0.0,
            loop_audio: false,
            pan: 0.0,
            speed: 1.0,
            duck_on_dialogue: false,
            is_dialogue: false,
            highpass_hz: None,
            lowpass_hz: None,
            reverb_mix: None,
            pitch_semitones: None,
        }
    }
}

/// 构建多音轨 FFmpeg `filter_complex` 混音图（支持声像、倍速、淡入淡出与人声侧链闪避），
/// 返回 `(filter_complex, output_label)`。
pub(crate) fn build_ffmpeg_audio_filter_graph(
    valid: &[&AudioClip],
    total_duration_sec: f32,
    target_lufs: Option<f32>,
) -> (String, String) {
    let mut filters = Vec::new();
    let mut base_labels = Vec::with_capacity(valid.len());
    for (idx, clip) in valid.iter().enumerate() {
        let in_idx = idx + 1;
        let lbl = format!("a{idx}");
        let mut chain = Vec::new();
        let max_dur = clip
            .duration_sec
            .unwrap_or((total_duration_sec - clip.start_sec.max(0.0)).max(0.1))
            .max(0.05);
        chain.push(format!("atrim=0:{max_dur:.3}"));
        chain.push("asetpts=PTS-STARTPTS".to_string());
        if let Some(hp) = clip.highpass_hz.filter(|v| v.is_finite() && *v > 10.0) {
            chain.push(format!("highpass=f={:.1}", hp.clamp(20.0, 2000.0)));
        }
        if let Some(lp) = clip.lowpass_hz.filter(|v| v.is_finite() && *v > 50.0) {
            chain.push(format!("lowpass=f={:.1}", lp.clamp(100.0, 20000.0)));
        }
        let mut eff_tempo = if clip.speed > 0.01 { clip.speed.clamp(0.5, 2.0) } else { 1.0 };
        if let Some(semi) = clip.pitch_semitones.filter(|v| v.is_finite() && v.abs() > 0.05) {
            let ratio = 2.0_f32.powf(semi.clamp(-12.0, 12.0) / 12.0);
            chain.push(format!("asetrate=48000*{ratio:.5}"));
            chain.push("aresample=48000".to_string());
            eff_tempo /= ratio;
        }
        // FFmpeg atempo 单级范围为 [0.5, 2.0]，超出时自动拆分为多级级联
        while eff_tempo > 2.005 {
            chain.push("atempo=2.000".to_string());
            eff_tempo *= 0.5;
        }
        while eff_tempo < 0.495 {
            chain.push("atempo=0.500".to_string());
            eff_tempo *= 2.0;
        }
        if (eff_tempo - 1.0).abs() > 0.01 {
            chain.push(format!("atempo={eff_tempo:.3}"));
        }
        if let Some(mix) = clip.reverb_mix.filter(|v| v.is_finite() && *v > 0.01) {
            let m = mix.clamp(0.0, 1.0);
            let d1 = (0.45 * m).clamp(0.05, 0.75);
            let d2 = (0.25 * m).clamp(0.03, 0.55);
            chain.push(format!("aecho=0.80:0.88:45|90:{d1:.2}|{d2:.2}"));
        }
        if (clip.volume - 1.0).abs() > 0.01 {
            chain.push(format!("volume={:.3}", clip.volume.clamp(0.0, 4.0)));
        }
        if clip.pan.abs() > 0.01 {
            let p = clip.pan.clamp(-1.0, 1.0);
            let angle = (p + 1.0) * std::f32::consts::FRAC_PI_4;
            let l_gain = angle.cos();
            let r_gain = angle.sin();
            chain.push(format!("pan=stereo|c0={l_gain:.3}*c0|c1={r_gain:.3}*c1"));
        }
        if clip.fade_in_sec > 0.01 {
            chain.push(format!("afade=t=in:st=0:d={:.3}", clip.fade_in_sec.min(max_dur)));
        }
        if clip.fade_out_sec > 0.01 {
            let st = (max_dur - clip.fade_out_sec).max(0.0);
            chain.push(format!("afade=t=out:st={st:.3}:d={:.3}", clip.fade_out_sec.min(max_dur)));
        }
        if clip.start_sec > 0.005 {
            let ms = (clip.start_sec * 1000.0).round() as u64;
            chain.push(format!("adelay={ms}|{ms}"));
        }
        filters.push(format!("[{in_idx}:a]{}[{lbl}]", chain.join(",")));
        base_labels.push(format!("[{lbl}]"));
    }

    let append_loudnorm = |filters: &mut Vec<String>, in_lbl: String| -> (String, String) {
        if let Some(lufs) = target_lufs {
            let clamped = lufs.clamp(-30.0, -5.0);
            filters.push(format!("{in_lbl}loudnorm=I={clamped:.1}:TP=-1.5:LRA=11[anorm]"));
            (filters.join(";"), "[anorm]".to_owned())
        } else {
            (filters.join(";"), in_lbl)
        }
    };

    if valid.len() == 1 {
        return append_loudnorm(&mut filters, base_labels[0].clone());
    }

    let duck_indices: Vec<usize> = valid
        .iter()
        .enumerate()
        .filter_map(|(i, c)| (c.duck_on_dialogue && !c.is_dialogue).then_some(i))
        .collect();
    let trigger_indices: Vec<usize> = valid
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.is_dialogue.then_some(i))
        .collect();

    if !duck_indices.is_empty() && !trigger_indices.is_empty() {
        // 汇总触发轨（人声/旁白）并分流给每条待闪避 BGM 轨 + 最终混音总线
        let sc_src = if trigger_indices.len() == 1 {
            base_labels[trigger_indices[0]].clone()
        } else {
            let ins: String = trigger_indices.iter().map(|&i| base_labels[i].as_str()).collect();
            filters.push(format!(
                "{ins}amix=inputs={}:duration=longest:normalize=0[sc_bus]",
                trigger_indices.len()
            ));
            "[sc_bus]".to_owned()
        };
        let split_n = duck_indices.len() + 1;
        let mut split_outs = vec!["[sc_mix]".to_owned()];
        for k in 0..duck_indices.len() {
            split_outs.push(format!("[sc_{k}]"));
        }
        filters.push(format!("{sc_src}asplit={split_n}{}", split_outs.join("")));

        let mut final_labels = vec!["[sc_mix]".to_owned()];
        for (k, &di) in duck_indices.iter().enumerate() {
            let d_lbl = format!("[d{di}]");
            filters.push(format!(
                "{}[sc_{k}]sidechaincompress=threshold=0.03:ratio=5:attack=40:release=320{d_lbl}",
                base_labels[di]
            ));
            final_labels.push(d_lbl);
        }
        for (i, lbl) in base_labels.iter().enumerate() {
            if !duck_indices.contains(&i) && !trigger_indices.contains(&i) {
                final_labels.push(lbl.clone());
            }
        }
        filters.push(format!(
            "{}amix=inputs={}:duration=longest:normalize=0[aout]",
            final_labels.join(""),
            final_labels.len()
        ));
        return append_loudnorm(&mut filters, "[aout]".to_owned());
    }

    filters.push(format!(
        "{}amix=inputs={}:duration=longest:normalize=0[aout]",
        base_labels.join(""),
        valid.len()
    ));
    append_loudnorm(&mut filters, "[aout]".to_owned())
}

/// 为 FFmpeg 命令附加多音轨输入与滤镜混音封装参数（支持 MP4 AAC / WebM Opus / ProRes PCM）。
pub(crate) fn append_ffmpeg_audio_args(
    cmd: &mut Command,
    audio_tracks: &[AudioClip],
    total_duration_sec: f32,
    format: ExportFormat,
    target_lufs: Option<f32>,
) -> bool {
    let valid: Vec<&AudioClip> = audio_tracks
        .iter()
        .filter(|a| !a.path.trim().is_empty() && Path::new(&a.path).exists())
        .collect();
    if valid.is_empty() {
        return false;
    }
    for clip in &valid {
        if clip.loop_audio {
            cmd.args(["-stream_loop", "-1"]);
        }
        if clip.trim_in_sec > 0.01 {
            cmd.args(["-ss", &format!("{:.3}", clip.trim_in_sec)]);
        }
        cmd.args(["-i", &clip.path]);
    }
    let (filter_graph, out_label) = build_ffmpeg_audio_filter_graph(&valid, total_duration_sec, target_lufs);
    cmd.args(["-filter_complex", &filter_graph]);
    cmd.args(["-map", "0:v:0", "-map", &out_label]);
    match format {
        ExportFormat::WebmVp9Alpha => {
            cmd.args(["-c:a", "libopus", "-b:a", "160k", "-shortest"]);
        }
        ExportFormat::ProRes4444Alpha => {
            cmd.args(["-c:a", "pcm_s16le", "-shortest"]);
        }
        _ => {
            cmd.args(["-c:a", "aac", "-b:a", "192k", "-shortest"]);
        }
    }
    true
}

/// 导出配置。
#[derive(Debug, Clone, Copy)]
pub struct ExportOptions {
    pub format: ExportFormat,
    /// 代理预览缩放倍率（1.0 为原始分辨率，0.5 为半分辨率快速预演）。
    pub scale: f32,
    /// H.264 / VP9 CRF 质量参数（越小越清晰，默认 18）。
    pub crf: u32,
    /// 可选洋葱皮叠加（便于逐帧动画调试导出）。
    pub onion_skin: OnionSkinConfig,
    /// PNG 序列是否启用快速压缩（`DEFLATE_LEVEL_FAST`）。
    pub fast_png: bool,
    /// 子帧运动模糊采样数（`1` 关闭，`3..=6` 电影级运动模糊）。
    pub motion_blur_samples: u32,
    /// 虚拟快门角度（度，电影标准 `180.0`）。
    pub shutter_angle_deg: f32,
    /// 可选导出起始帧（含，缺省 0）。
    pub start_frame: Option<u32>,
    /// 可选导出结束帧（含，缺省 total_frames - 1）。
    pub end_frame: Option<u32>,
    /// 可选 EBU R128 响度归一化目标 LUFS（如 `-14.0` 流媒体标准，`-16.0` 播客标准；`None` 关闭）。
    pub target_lufs: Option<f32>,
    /// 视频硬件编码器选择（默认 `SoftwareOnly`，可选 `Auto` / `Nvenc` / `VideoToolbox` / `Vaapi` / `Qsv`）。
    pub hw_encoder: HardwareEncoderMode,
    /// 可选目标视频码率（kbps，设置后启用 `-b:v` + `-maxrate`/`-bufsize` 约束码率；`None` 时走 CRF 质量优先）。
    pub video_bitrate_kbps: Option<u32>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: ExportFormat::Mp4H264,
            scale: 1.0,
            crf: 18,
            onion_skin: OnionSkinConfig::default(),
            fast_png: true,
            motion_blur_samples: 1,
            shutter_angle_deg: 180.0,
            start_frame: None,
            end_frame: None,
            target_lufs: None,
            hw_encoder: HardwareEncoderMode::SoftwareOnly,
            video_bitrate_kbps: None,
        }
    }
}

/// 导出结果统计。
#[derive(Debug, Clone)]
pub struct ExportReport {
    pub frames_rendered: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub fps: u32,
    pub format: ExportFormat,
}

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("PNG 编码失败: {0}")]
    Png(String),
    #[error("启动 ffmpeg 失败（请确认已安装 ffmpeg 并在 PATH 中）: {0}")]
    FfmpegSpawn(String),
    #[error("ffmpeg 编码退出失败（状态码 {0:?}）: {1}")]
    FfmpegFailed(Option<i32>, String),
    #[error("无效画布尺寸或帧数")]
    InvalidDimensions,
}

/// 为 FFmpeg 命令附加视频编码器参数（支持硬件编码自动探测/回退与可选码率控制），返回最终选用的编码器名。
pub(crate) fn append_ffmpeg_video_args(cmd: &mut Command, opts: ExportOptions) -> &'static str {
    let enc = resolve_video_encoder(opts.format, opts.hw_encoder);
    let crf = opts.crf.clamp(0, 51);
    match opts.format {
        ExportFormat::Mp4H264 => {
            cmd.args(["-c:v", enc]);
            if enc == "libx264" {
                cmd.args(["-preset", "veryfast"]);
                if let Some(kbps) = opts.video_bitrate_kbps.filter(|&b| b > 0) {
                    let max_k = (kbps as f32 * 1.5).round() as u32;
                    let buf_k = kbps.saturating_mul(2);
                    cmd.args([
                        "-b:v", &format!("{kbps}k"),
                        "-maxrate", &format!("{max_k}k"),
                        "-bufsize", &format!("{buf_k}k"),
                    ]);
                } else {
                    cmd.args(["-crf", &crf.to_string()]);
                }
            } else if enc == "h264_nvenc" {
                cmd.args(["-preset", "p4"]);
                if let Some(kbps) = opts.video_bitrate_kbps.filter(|&b| b > 0) {
                    cmd.args(["-b:v", &format!("{kbps}k")]);
                } else {
                    cmd.args(["-cq", &crf.to_string()]);
                }
            } else if let Some(kbps) = opts.video_bitrate_kbps.filter(|&b| b > 0) {
                cmd.args(["-b:v", &format!("{kbps}k")]);
            } else {
                let q = (100u32.saturating_sub(crf * 2)).clamp(35, 90);
                cmd.args(["-q:v", &q.to_string()]);
            }
            cmd.args([
                "-pix_fmt",
                "yuv420p",
                "-colorspace",
                "bt709",
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
                "-color_range",
                "tv",
                "-movflags",
                "+faststart",
            ]);
        }
        ExportFormat::Mp4Hevc10Bit => {
            cmd.args(["-c:v", enc]);
            if enc == "libx265" {
                cmd.args(["-preset", "medium"]);
                if let Some(kbps) = opts.video_bitrate_kbps.filter(|&b| b > 0) {
                    let max_k = (kbps as f32 * 1.5).round() as u32;
                    let buf_k = kbps.saturating_mul(2);
                    cmd.args([
                        "-b:v", &format!("{kbps}k"),
                        "-maxrate", &format!("{max_k}k"),
                        "-bufsize", &format!("{buf_k}k"),
                    ]);
                } else {
                    cmd.args(["-crf", &crf.to_string()]);
                }
            } else if enc == "hevc_nvenc" {
                cmd.args(["-preset", "p4"]);
                if let Some(kbps) = opts.video_bitrate_kbps.filter(|&b| b > 0) {
                    cmd.args(["-b:v", &format!("{kbps}k")]);
                } else {
                    cmd.args(["-cq", &crf.to_string()]);
                }
            } else if let Some(kbps) = opts.video_bitrate_kbps.filter(|&b| b > 0) {
                cmd.args(["-b:v", &format!("{kbps}k")]);
            } else {
                let q = (100u32.saturating_sub(crf * 2)).clamp(35, 90);
                cmd.args(["-q:v", &q.to_string()]);
            }
            cmd.args([
                "-pix_fmt",
                "yuv420p10le",
                "-tag:v",
                "hvc1",
                "-colorspace",
                "bt709",
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
                "-color_range",
                "tv",
                "-movflags",
                "+faststart",
            ]);
        }
        ExportFormat::WebmVp9Alpha => {
            cmd.args([
                "-c:v",
                "libvpx-vp9",
                "-crf",
                &opts.crf.clamp(4, 63).to_string(),
                "-b:v",
                &opts
                    .video_bitrate_kbps
                    .filter(|&b| b > 0)
                    .map(|b| format!("{b}k"))
                    .unwrap_or_else(|| "0".to_string()),
                "-pix_fmt",
                "yuva420p",
                "-auto-alt-ref",
                "0",
            ]);
        }
        ExportFormat::ProRes4444Alpha => {
            cmd.args([
                "-c:v",
                "prores_ks",
                "-profile:v",
                "4444",
                "-pix_fmt",
                "yuva444p10le",
            ]);
        }
        ExportFormat::Gif => {
            cmd.args([
                "-vf",
                "split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=3",
                "-loop",
                "0",
            ]);
        }
        ExportFormat::AnimatedWebp => {
            let q = (100u32.saturating_sub(opts.crf.min(51) * 2)).clamp(30, 95);
            cmd.args([
                "-c:v",
                "libwebp_anim",
                "-lossless",
                "0",
                "-q:v",
                &q.to_string(),
                "-loop",
                "0",
                "-pix_fmt",
                "yuva420p",
            ]);
        }
        ExportFormat::Apng => {
            cmd.args(["-f", "apng", "-plays", "0"]);
        }
        ExportFormat::PngSequence | ExportFormat::OpenTimelineIo | ExportFormat::JianYingDraft => unreachable!(),
    }
    enc
}

/// 渲染并导出整个动画工程。
pub fn export_animation(
    engine: &mut AnimationEngine,
    output_path: &Path,
    opts: ExportOptions,
) -> Result<ExportReport, ExportError> {
    export_animation_with_audio(engine, output_path, opts, &[])
}

/// 导出动画工程并可选混入多条 BGM/SFX 音轨。
pub fn export_animation_with_audio(
    engine: &mut AnimationEngine,
    output_path: &Path,
    opts: ExportOptions,
    audio_tracks: &[AudioClip],
) -> Result<ExportReport, ExportError> {
    let total_frames = engine.project().total_frames;
    let fps = engine.project().fps.max(1);
    let src_w = engine.project().width;
    let src_h = engine.project().height;
    if total_frames == 0 || src_w == 0 || src_h == 0 {
        return Err(ExportError::InvalidDimensions);
    }

    let scale = opts.scale.clamp(0.1, 2.0);
    let mut out_w = ((src_w as f32 * scale).round() as u32).max(2);
    let mut out_h = ((src_h as f32 * scale).round() as u32).max(2);
    // H.264 / VP9 yuv420p 要求宽高为偶数
    if matches!(
        opts.format,
        ExportFormat::Mp4H264 | ExportFormat::Mp4Hevc10Bit | ExportFormat::WebmVp9Alpha | ExportFormat::ProRes4444Alpha
    ) {
        out_w = (out_w & !1).max(2);
        out_h = (out_h & !1).max(2);
    }

    let range_start = opts.start_frame.unwrap_or(0).min(total_frames.saturating_sub(1));
    let range_end_incl = opts
        .end_frame
        .unwrap_or(total_frames.saturating_sub(1))
        .min(total_frames.saturating_sub(1))
        .max(range_start);
    let range_end_excl = range_end_incl + 1;
    let frames_to_render = range_end_excl - range_start;

    if opts.format == ExportFormat::OpenTimelineIo {
        if let Some(parent) = output_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let media = write_otio_bitmap_media(engine.project(), output_path)?;
        let json_str = build_otio_timeline_with_media(engine.project(), audio_tracks, &media);
        std::fs::write(output_path, json_str.as_bytes())?;
        return Ok(ExportReport {
            frames_rendered: total_frames,
            output_width: src_w,
            output_height: src_h,
            fps,
            format: opts.format,
        });
    }

    if opts.format == ExportFormat::JianYingDraft {
        let (draft_content, draft_meta) = build_jianying_draft_json(engine.project());
        if output_path.extension().and_then(|e| e.to_str()) == Some("json") {
            if let Some(parent) = output_path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::write(output_path, draft_content.as_bytes())?;
        } else {
            std::fs::create_dir_all(output_path)?;
            std::fs::write(output_path.join("draft_content.json"), draft_content.as_bytes())?;
            std::fs::write(output_path.join("draft_meta_info.json"), draft_meta.as_bytes())?;
        }
        return Ok(ExportReport {
            frames_rendered: total_frames,
            output_width: src_w,
            output_height: src_h,
            fps,
            format: opts.format,
        });
    }

    if opts.format == ExportFormat::PngSequence {
        std::fs::create_dir_all(output_path)?;
        let can_parallel = !engine.has_ink_physics() && !opts.onion_skin.enabled && frames_to_render > 1;
        if can_parallel {
            let threads = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(2, 16);
            let batch_size = (threads * 2).max(8);
            let mut cursor = range_start;
            while cursor < range_end_excl {
                let end = (cursor + batch_size as u32).min(range_end_excl);
                let frames = render_batch_parallel(engine, cursor, end, out_w, out_h, opts, threads);
                for (i, rgba) in frames.into_iter().enumerate() {
                    let frame = cursor + i as u32;
                    let bytes = if opts.fast_png {
                        yanshi_render::png::encode_png_fast(out_w, out_h, &rgba)
                    } else {
                        yanshi_render::png::encode_png(out_w, out_h, &rgba)
                    }
                    .ok_or_else(|| ExportError::Png("编码尺寸或像素缓冲无效".to_owned()))?;
                    let file_path = output_path.join(format!("frame_{:06}.png", frame + 1));
                    std::fs::write(file_path, bytes)?;
                }
                cursor = end;
            }
        } else {
            for frame in range_start..range_end_excl {
                let rgba = render_frame_maybe_scaled(engine, frame, out_w, out_h, opts);
                let bytes = if opts.fast_png {
                    yanshi_render::png::encode_png_fast(out_w, out_h, &rgba)
                } else {
                    yanshi_render::png::encode_png(out_w, out_h, &rgba)
                }
                .ok_or_else(|| ExportError::Png("编码尺寸或像素缓冲无效".to_owned()))?;
                let file_path = output_path.join(format!("frame_{:06}.png", frame + 1));
                std::fs::write(file_path, bytes)?;
            }
        }
        return Ok(ExportReport {
            frames_rendered: frames_to_render,
            output_width: out_w,
            output_height: out_h,
            fps,
            format: opts.format,
        });
    }

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let pipe_yuv420p = opts.format == ExportFormat::Mp4H264 && (out_w & 1) == 0 && (out_h & 1) == 0;
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pixel_format",
        if pipe_yuv420p { "yuv420p" } else { "rgba" },
        "-video_size",
        &format!("{out_w}x{out_h}"),
        "-framerate",
        &fps.to_string(),
        "-i",
        "-",
    ]);

    let total_dur_sec = frames_to_render as f32 / fps.max(1) as f32;
    let _has_audio = append_ffmpeg_audio_args(&mut cmd, audio_tracks, total_dur_sec, opts.format, opts.target_lufs);

    let _enc = append_ffmpeg_video_args(&mut cmd, opts);

    cmd.arg(output_path);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| ExportError::FfmpegSpawn(e.to_string()))?;

    {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| ExportError::FfmpegSpawn("无法获取 ffmpeg stdin".to_owned()))?;
        let yuv_pool: std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::with_capacity(20)));
        let rgba_pool: std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::with_capacity(12)));
        let can_parallel = !engine.has_ink_physics() && !opts.onion_skin.enabled && frames_to_render > 1;
        if can_parallel {
            let total_local = (range_end_excl - range_start) as usize;
            let threads = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2)
                .min(total_local)
                .max(1);
            let next_idx = std::sync::atomic::AtomicUsize::new(0);
            let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(16);
            let (wtx, wrx) = std::sync::mpsc::sync_channel::<(usize, Vec<u8>)>(threads * 4);
            let recycle_pool = if pipe_yuv420p {
                std::sync::Arc::clone(&yuv_pool)
            } else {
                std::sync::Arc::clone(&rgba_pool)
            };
            let src_w = engine.project().width;
            let src_h = engine.project().height;
            let same_size = src_w == out_w && src_h == out_h;

            let write_res: std::io::Result<()> = std::thread::scope(|scope| {
                let writer = scope.spawn(move || -> std::io::Result<()> {
                    while let Ok(frame) = rx.recv() {
                        stdin.write_all(&frame)?;
                        if let Ok(mut pool) = recycle_pool.lock() {
                            if pool.len() < 20 {
                                pool.push(frame);
                            }
                        }
                    }
                    stdin.flush()
                });

                for _ in 0..threads {
                    let counter = &next_idx;
                    let tx_clone = wtx.clone();
                    let pool_ref = std::sync::Arc::clone(&rgba_pool);
                    let eng_ref: &AnimationEngine = engine;
                    scope.spawn(move || {
                        loop {
                            let off = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if off >= total_local {
                                break;
                            }
                            let frame = range_start + off as u32;
                            let buf = if opts.motion_blur_samples <= 1 && same_size {
                                let mut reused = pool_ref.lock().ok().and_then(|mut p| p.pop()).unwrap_or_default();
                                eng_ref.render_frame_at_readonly_into(frame as f32, &mut reused);
                                reused
                            } else {
                                render_frame_maybe_scaled_readonly(eng_ref, frame, out_w, out_h, opts)
                            };
                            if tx_clone.send((off, buf)).is_err() {
                                break;
                            }
                        }
                    });
                }
                drop(wtx);

                let mut reorder: std::collections::BTreeMap<usize, Vec<u8>> =
                    std::collections::BTreeMap::new();
                let mut expected = 0usize;
                let send_frame = |frame_buf: Vec<u8>| -> bool {
                    let payload = if pipe_yuv420p {
                        let mut yuv = yuv_pool.lock().ok().and_then(|mut p| p.pop()).unwrap_or_default();
                        crate::simd_kernels::rgba_to_yuv420p_bt709_tv_into(
                            &frame_buf,
                            out_w as usize,
                            out_h as usize,
                            &mut yuv,
                        );
                        if let Ok(mut pool) = rgba_pool.lock() {
                            if pool.len() < 12 {
                                pool.push(frame_buf);
                            }
                        }
                        yuv
                    } else {
                        frame_buf
                    };
                    tx.send(payload).is_ok()
                };

                while let Ok((off, buf)) = wrx.recv() {
                    if off == expected {
                        if !send_frame(buf) {
                            break;
                        }
                        expected += 1;
                        while let Some(next_buf) = reorder.remove(&expected) {
                            if !send_frame(next_buf) {
                                break;
                            }
                            expected += 1;
                        }
                    } else {
                        reorder.insert(off, buf);
                    }
                }
                let _ = send_frame;
                drop(tx);
                writer
                    .join()
                    .map_err(|_| std::io::Error::other("ffmpeg writer thread panicked"))?
            });
            write_res?;
        } else {
            // 顺序物理轨道（如 ink_physics / onion_skin）也启用 AVX2 YUV420p 直推与双缓冲异步写入
            let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(8);
            let recycle_pool = std::sync::Arc::clone(&yuv_pool);
            let write_res: std::io::Result<()> = std::thread::scope(|scope| {
                let writer = scope.spawn(move || -> std::io::Result<()> {
                    while let Ok(frame) = rx.recv() {
                        stdin.write_all(&frame)?;
                        if pipe_yuv420p {
                            if let Ok(mut pool) = recycle_pool.lock() {
                                if pool.len() < 16 {
                                    pool.push(frame);
                                }
                            }
                        }
                    }
                    stdin.flush()
                });
                for frame in range_start..range_end_excl {
                    let rgba = render_frame_maybe_scaled(engine, frame, out_w, out_h, opts);
                    let payload = if pipe_yuv420p {
                        let mut yuv = yuv_pool.lock().ok().and_then(|mut p| p.pop()).unwrap_or_default();
                        crate::simd_kernels::rgba_to_yuv420p_bt709_tv_into(
                            &rgba,
                            out_w as usize,
                            out_h as usize,
                            &mut yuv,
                        );
                        yuv
                    } else {
                        rgba
                    };
                    if tx.send(payload).is_err() {
                        break;
                    }
                }
                drop(tx);
                writer
                    .join()
                    .map_err(|_| std::io::Error::other("ffmpeg writer thread panicked"))?
            });
            write_res?;
        }
    }

    let output = child.wait_with_output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        return Err(ExportError::FfmpegFailed(output.status.code(), stderr));
    }

    Ok(ExportReport {
        frames_rendered: frames_to_render,
        output_width: out_w,
        output_height: out_h,
        fps,
        format: opts.format,
    })
}

#[allow(dead_code)]
fn render_batch_parallel(
    engine: &AnimationEngine,
    start: u32,
    end: u32,
    out_w: u32,
    out_h: u32,
    opts: ExportOptions,
    threads: usize,
) -> Vec<Vec<u8>> {
    let count = (end - start) as usize;
    let workers = threads.min(count).max(1);
    let mut results: Vec<Vec<u8>> = (0..count).map(|_| Vec::new()).collect();
    let chunk_len = count.div_ceil(workers);
    std::thread::scope(|scope| {
        for (worker_idx, slice) in results.chunks_mut(chunk_len).enumerate() {
            let base_frame = start + (worker_idx * chunk_len) as u32;
            scope.spawn(move || {
                for (i, slot) in slice.iter_mut().enumerate() {
                    let frame = base_frame + i as u32;
                    *slot = render_frame_maybe_scaled_readonly(engine, frame, out_w, out_h, opts);
                }
            });
        }
    });
    results
}

fn render_frame_maybe_scaled_readonly(
    engine: &AnimationEngine,
    frame: u32,
    out_w: u32,
    out_h: u32,
    opts: ExportOptions,
) -> Vec<u8> {
    let full = if opts.motion_blur_samples > 1 {
        engine.render_frame_motion_blur_readonly(
            frame,
            opts.motion_blur_samples,
            opts.shutter_angle_deg,
        )
    } else {
        engine.render_frame_at_readonly(frame as f32)
    };
    let src_w = engine.project().width;
    let src_h = engine.project().height;
    if src_w == out_w && src_h == out_h {
        return full;
    }
    scale_rgba_bilinear(&full, src_w, src_h, out_w, out_h)
}

fn render_frame_maybe_scaled(
    engine: &mut AnimationEngine,
    frame: u32,
    out_w: u32,
    out_h: u32,
    opts: ExportOptions,
) -> Vec<u8> {
    let full = if opts.onion_skin.enabled {
        engine.render_frame_with_onion_skin(frame, opts.onion_skin)
    } else if opts.motion_blur_samples > 1 {
        engine.render_frame_motion_blur(frame, opts.motion_blur_samples, opts.shutter_angle_deg)
    } else {
        engine.render_frame(frame)
    };
    let src_w = engine.project().width;
    let src_h = engine.project().height;
    if src_w == out_w && src_h == out_h {
        return full;
    }
    scale_rgba_bilinear(&full, src_w, src_h, out_w, out_h)
}

fn scale_rgba_bilinear(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dw as usize) * (dh as usize) * 4];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < (sw as usize) * (sh as usize) * 4 {
        return dst;
    }
    let sx_ratio = sw as f32 / dw as f32;
    let sy_ratio = sh as f32 / dh as f32;
    let swi = sw as usize;
    let shi = sh as usize;
    let dwi = dw as usize;
    let max_x_i = sw as i32 - 1;
    let max_y_i = sh as i32 - 1;

    // 预计算水平采样坐标与权重表，避免每行重复计算
    let mut x_lut = Vec::with_capacity(dwi);
    for x in 0..dw {
        let fx = (x as f32 + 0.5) * sx_ratio - 0.5;
        let x0 = (fx.floor() as i32).clamp(0, max_x_i) as usize;
        let x1 = (x0 + 1).min(swi - 1);
        let wx = (fx - fx.floor()).clamp(0.0, 1.0);
        x_lut.push((x0 * 4, x1 * 4, wx, 1.0 - wx));
    }

    for y in 0..dh {
        let fy = (y as f32 + 0.5) * sy_ratio - 0.5;
        let y0 = (fy.floor() as i32).clamp(0, max_y_i) as usize;
        let y1 = (y0 + 1).min(shi - 1);
        let wy = (fy - fy.floor()).clamp(0.0, 1.0);
        let inv_wy = 1.0 - wy;
        let row0 = y0 * swi * 4;
        let row1 = y1 * swi * 4;
        let dst_row = (y as usize) * dwi * 4;

        for (x, &(x0_off, x1_off, wx, inv_wx)) in x_lut.iter().enumerate() {
            let i00 = row0 + x0_off;
            let i10 = row0 + x1_off;
            let i01 = row1 + x0_off;
            let i11 = row1 + x1_off;
            let out_i = dst_row + x * 4;

            for c in 0..4 {
                let top = src[i00 + c] as f32 * inv_wx + src[i10 + c] as f32 * wx;
                let bot = src[i01 + c] as f32 * inv_wx + src[i11 + c] as f32 * wx;
                dst[out_i + c] = (top * inv_wy + bot * wy).clamp(0.0, 255.0).round() as u8;
            }
        }
    }
    dst
}


/// 把本地路径转为 OpenTimelineIO `target_url` 使用的 `file://` URL。
fn otio_file_url(path: &Path) -> String {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = abs.to_string_lossy().replace('\\', "/");
    let mut url = String::from(if raw.starts_with('/') { "file://" } else { "file:///" });
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~' | b':') {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

fn otio_time_range(fps: f64, start: f64, duration: f64) -> serde_json::Value {
    serde_json::json!({
        "OTIO_SCHEMA": "TimeRange.1",
        "start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": fps, "value": start },
        "duration": { "OTIO_SCHEMA": "RationalTime.1", "rate": fps, "value": duration }
    })
}

fn otio_external_reference(name: &str, path: &Path, metadata: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "OTIO_SCHEMA": "ExternalReference.1",
        "name": name,
        "metadata": metadata,
        "available_range": null,
        "target_url": otio_file_url(path)
    })
}

/// 拆出序列帧文件名的 `(前缀, 编号文本, 后缀)`，取主体末尾的连续数字作为帧号。
fn split_sequence_file_name(path: &Path) -> Option<(String, String, String)> {
    let stem = path.file_stem()?.to_str()?;
    let ext = path.extension()?.to_str()?;
    let prefix = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &stem[prefix.len()..];
    if digits.is_empty() {
        return None;
    }
    Some((prefix.to_owned(), digits.to_owned(), format!(".{ext}")))
}

fn otio_sequence_reference(name: &str, paths: &[String], rate: f64) -> Option<serde_json::Value> {
    let first = Path::new(paths.first()?);
    if paths.len() > 1 {
        if let Some((prefix, digits, suffix)) = split_sequence_file_name(first) {
            if let Ok(start) = digits.parse::<u64>() {
                let numbered = paths.iter().enumerate().all(|(i, p)| {
                    let p = Path::new(p);
                    p.parent() == first.parent()
                        && split_sequence_file_name(p).is_some_and(|(pre, d, suf)| {
                            pre == prefix
                                && suf == suffix
                                && d.parse::<u64>().ok() == start.checked_add(i as u64)
                        })
                });
                if numbered {
                    let mut base = otio_file_url(match first.parent() {
                        Some(dir) if !dir.as_os_str().is_empty() => dir,
                        _ => Path::new("."),
                    });
                    if !base.ends_with('/') {
                        base.push('/');
                    }
                    let padding = if digits.len() > 1 && digits.starts_with('0') { digits.len() } else { 0 };
                    return Some(serde_json::json!({
                        "OTIO_SCHEMA": "ImageSequenceReference.1",
                        "name": name,
                        "metadata": {},
                        "available_range": otio_time_range(rate, start as f64, paths.len() as f64),
                        "target_url_base": base,
                        "name_prefix": prefix,
                        "name_suffix": suffix,
                        "start_frame": start,
                        "frame_step": 1,
                        "rate": rate,
                        "frame_zero_padding": padding,
                        "missing_frame_policy": "error"
                    }));
                }
            }
        }
    }
    let urls: Vec<String> = paths.iter().map(|p| otio_file_url(Path::new(p))).collect();
    Some(otio_external_reference(name, first, serde_json::json!({ "yanshi_frame_urls": urls })))
}

/// 为单条轨道生成 OpenTimelineIO 素材引用，并返回 `(引用, 素材内起始帧)`。
fn otio_media_reference(
    track: &crate::timeline::Track,
    kind_label: &str,
    fps: f64,
    bitmap_media: &std::collections::HashMap<String, std::path::PathBuf>,
) -> (serde_json::Value, f64) {
    use crate::timeline::TrackKind;
    let name = track.name.as_str();
    match &track.content {
        TrackKind::VideoClip { path, trim_in_sec, speed, .. } if !path.trim().is_empty() => {
            let meta = serde_json::json!({ "yanshi_speed": speed });
            return (otio_external_reference(name, Path::new(path), meta), f64::from(*trim_in_sec).max(0.0) * fps);
        }
        TrackKind::BitmapRgba { file_path, .. } => {
            if let Some(path) = bitmap_media.get(&track.id) {
                return (otio_external_reference(name, path, serde_json::json!({})), 0.0);
            }
            if let Some(path) = file_path.as_deref().filter(|p| !p.trim().is_empty()) {
                return (otio_external_reference(name, Path::new(path), serde_json::json!({})), 0.0);
            }
        }
        TrackKind::BitmapSequence { frames_dir, frame_paths, hold, start_frame_offset, .. } => {
            let paths = crate::media::resolve_sequence_paths(frames_dir.as_deref(), frame_paths);
            if let Some(reference) = otio_sequence_reference(name, &paths, fps / f64::from((*hold).max(1))) {
                return (reference, f64::from(*start_frame_offset));
            }
        }
        TrackKind::Subtitle { srt_path: Some(path), .. } if !path.trim().is_empty() => {
            return (otio_external_reference(name, Path::new(path), serde_json::json!({})), 0.0);
        }
        _ => {}
    }
    let generator = serde_json::json!({
        "OTIO_SCHEMA": "GeneratorReference.1",
        "name": name,
        "metadata": {},
        "available_range": null,
        "generator_kind": "yanshi.track",
        "parameters": { "yanshi_track_id": track.id, "kind": kind_label }
    });
    (generator, 0.0)
}

/// 把内联位图轨道写成 `.otio` 旁的 PNG 素材，返回 `track_id → 素材路径`。
fn write_otio_bitmap_media(
    project: &crate::timeline::AnimationProject,
    output_path: &Path,
) -> Result<std::collections::HashMap<String, std::path::PathBuf>, ExportError> {
    let stem = output_path.file_stem().and_then(|s| s.to_str()).unwrap_or("timeline");
    let dir = output_path.with_file_name(format!("{stem}_media"));
    let mut media = std::collections::HashMap::new();
    for (idx, track) in project.tracks.iter().enumerate() {
        let crate::timeline::TrackKind::BitmapRgba { width, height, rgba_b64, file_path, .. } = &track.content else {
            continue;
        };
        let on_disk = file_path.as_deref().is_some_and(|p| !p.trim().is_empty() && Path::new(p).is_file());
        if !track.visible || on_disk {
            continue;
        }
        let Some(img) = crate::media::load_bitmap_source(None, Some(rgba_b64.as_str()), *width, *height) else {
            continue;
        };
        let png = yanshi_render::png::encode_png(img.width, img.height, &img.pixels)
            .ok_or_else(|| ExportError::Png(format!("OTIO 位图素材 {} PNG 编码失败", track.id)))?;
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("track_{idx:03}.png"));
        std::fs::write(&path, png)?;
        media.insert(track.id.clone(), path);
    }
    Ok(media)
}

/// 生成符合 OpenTimelineIO 规范的 `.otio` 工程时间线 JSON 字符串。
#[must_use]
pub fn build_otio_timeline_json(project: &crate::timeline::AnimationProject) -> String {
    build_otio_timeline_with_media(project, &[], &std::collections::HashMap::new())
}

fn build_otio_timeline_with_media(
    project: &crate::timeline::AnimationProject,
    audio_tracks: &[AudioClip],
    bitmap_media: &std::collections::HashMap<String, std::path::PathBuf>,
) -> String {
    let fps = project.fps.max(1) as f64;
    let total = project.total_frames as f64;
    let mut video_tracks = Vec::new();
    for track in &project.tracks {
        if !track.visible {
            continue;
        }
        let start = track.in_frame.unwrap_or(0) as f64;
        let end = track
            .out_frame
            .map(|e| (e + 1).min(project.total_frames))
            .unwrap_or(project.total_frames) as f64;
        let dur = (end - start).max(1.0);
        let mut children = Vec::new();
        if start > 0.0 {
            children.push(serde_json::json!({
                "OTIO_SCHEMA": "Gap.1",
                "name": "gap",
                "source_range": {
                    "OTIO_SCHEMA": "TimeRange.1",
                    "start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": fps, "value": 0.0 },
                    "duration": { "OTIO_SCHEMA": "RationalTime.1", "rate": fps, "value": start }
                }
            }));
        }
        let kind_label = match &track.content {
            crate::timeline::TrackKind::Text { text, .. } => format!("text:{text}"),
            crate::timeline::TrackKind::StaticShapes { .. } => "static_shapes".to_string(),
            crate::timeline::TrackKind::Gradient { .. } => "gradient".to_string(),
            crate::timeline::TrackKind::Particles { .. } => "particles".to_string(),
            crate::timeline::TrackKind::BitmapRgba { .. } => "bitmap".to_string(),
            crate::timeline::TrackKind::InkPhysics { .. } => "ink_physics".to_string(),
            crate::timeline::TrackKind::BitmapSequence { .. } => "bitmap_sequence".to_string(),
            crate::timeline::TrackKind::VideoClip { .. } => "video_clip".to_string(),
            crate::timeline::TrackKind::Subtitle { .. } => "subtitle".to_string(),
            _ => "layer".to_string(),
        };
        let (media_reference, source_start) = otio_media_reference(track, &kind_label, fps, bitmap_media);
        children.push(serde_json::json!({
            "OTIO_SCHEMA": "Clip.1",
            "name": track.name,
            "media_reference": media_reference,
            "metadata": {
                "yanshi_track_id": track.id,
                "z_index": track.z_index,
                "kind": kind_label,
                "motion_blur_shutter": track.effects.motion_blur_shutter
            },
            "source_range": otio_time_range(fps, source_start, dur)
        }));
        video_tracks.push(serde_json::json!({
            "OTIO_SCHEMA": "Track.1",
            "name": track.id,
            "kind": "Video",
            "children": children
        }));
    }
    for (idx, clip) in audio_tracks.iter().enumerate() {
        let path = Path::new(&clip.path);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("audio");
        let start = (f64::from(clip.start_sec).max(0.0) * fps).round();
        let remaining = (total - start).max(1.0);
        let dur = clip.duration_sec.map_or(remaining, |d| (f64::from(d) * fps).round().clamp(1.0, remaining));
        let mut children = Vec::new();
        if start > 0.0 {
            children.push(serde_json::json!({
                "OTIO_SCHEMA": "Gap.1",
                "name": "gap",
                "source_range": otio_time_range(fps, 0.0, start)
            }));
        }
        children.push(serde_json::json!({
            "OTIO_SCHEMA": "Clip.1",
            "name": name,
            "metadata": { "yanshi_volume": clip.volume, "yanshi_loop": clip.loop_audio },
            "media_reference": otio_external_reference(name, path, serde_json::json!({})),
            "source_range": otio_time_range(fps, f64::from(clip.trim_in_sec).max(0.0) * fps, dur)
        }));
        video_tracks.push(serde_json::json!({
            "OTIO_SCHEMA": "Track.1",
            "name": format!("audio_{idx}"),
            "kind": "Audio",
            "children": children
        }));
    }
    let markers: Vec<serde_json::Value> = project
        .markers
        .iter()
        .map(|m| {
            serde_json::json!({
                "OTIO_SCHEMA": "Marker.1",
                "name": m.label,
                "color": "CYAN",
                "marked_range": {
                    "OTIO_SCHEMA": "TimeRange.1",
                    "start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": fps, "value": m.frame as f64 },
                    "duration": { "OTIO_SCHEMA": "RationalTime.1", "rate": fps, "value": 1.0 }
                }
            })
        })
        .collect();
    let root = serde_json::json!({
        "OTIO_SCHEMA": "Timeline.1",
        "name": project.title,
        "metadata": {
            "generator": "yanshi-animation",
            "width": project.width,
            "height": project.height,
            "fps": project.fps,
            "total_frames": project.total_frames,
            "transitions": project.transitions.len()
        },
        "global_start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": fps, "value": 0.0 },
        "tracks": {
            "OTIO_SCHEMA": "Stack.1",
            "name": "tracks",
            "markers": markers,
            "source_range": {
                "OTIO_SCHEMA": "TimeRange.1",
                "start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": fps, "value": 0.0 },
                "duration": { "OTIO_SCHEMA": "RationalTime.1", "rate": fps, "value": total }
            },
            "children": video_tracks
        }
    });
    serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".into())
}

/// 生成剪映专业版可编辑草稿工程（`draft_content.json`, `draft_meta_info.json`），
/// 将视觉轨与文字轨按微秒级时间轴拆解，便于在剪映中直接微调文案与剪点。
#[must_use]
pub fn build_jianying_draft_json(project: &crate::timeline::AnimationProject) -> (String, String) {
    let fps = project.fps.max(1) as u64;
    let frame_us = |f: u32| -> u64 { (f as u64 * 1_000_000) / fps };
    let total_us = frame_us(project.total_frames);

    let mut text_materials = Vec::new();
    let mut video_segments = Vec::new();
    let mut text_segments = Vec::new();

    for (idx, track) in project.tracks.iter().enumerate() {
        if !track.visible {
            continue;
        }
        let start_f = track.in_frame.unwrap_or(0);
        let end_f = track
            .out_frame
            .map(|e| (e + 1).min(project.total_frames))
            .unwrap_or(project.total_frames);
        let start_us = frame_us(start_f);
        let dur_us = frame_us(end_f.saturating_sub(start_f).max(1));
        let seg_id = format!("yanshi_seg_{idx:03}");
        let mat_id = format!("yanshi_mat_{idx:03}");

        if let crate::timeline::TrackKind::Text {
            text,
            font_size,
            color,
            ..
        } = &track.content
        {
            text_materials.push(serde_json::json!({
                "id": mat_id,
                "type": "text",
                "content": text,
                "font_size": font_size,
                "text_color": format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2]),
                "track_id": track.id
            }));
            text_segments.push(serde_json::json!({
                "id": seg_id,
                "material_id": mat_id,
                "target_timerange": { "start": start_us, "duration": dur_us },
                "render_index": 14000 + track.z_index
            }));
        } else {
            video_segments.push(serde_json::json!({
                "id": seg_id,
                "material_id": mat_id,
                "name": track.name,
                "track_id": track.id,
                "target_timerange": { "start": start_us, "duration": dur_us },
                "source_timerange": { "start": 0, "duration": dur_us },
                "render_index": track.z_index
            }));
        }
    }

    let draft_content = serde_json::json!({
        "id": "yanshi_jianying_draft",
        "version": 360000,
        "fps": project.fps,
        "duration": total_us,
        "canvas_config": {
            "width": project.width,
            "height": project.height,
            "ratio": format!("{}:{}", project.width, project.height)
        },
        "materials": {
            "texts": text_materials,
            "videos": []
        },
        "tracks": [
            { "id": "track_video_main", "type": "video", "segments": video_segments },
            { "id": "track_text_main", "type": "text", "segments": text_segments }
        ]
    });

    let draft_meta = serde_json::json!({
        "draft_name": project.title,
        "tm_duration": total_us,
        "draft_resolution": format!("{}x{}", project.width, project.height),
        "generator": "yanshi-animation"
    });

    (
        serde_json::to_string_pretty(&draft_content).unwrap_or_else(|_| "{}".into()),
        serde_json::to_string_pretty(&draft_meta).unwrap_or_else(|_| "{}".into()),
    )
}


/// 自动扫描工程中所有关键动作极值帧（如 `Puppet25D` 的眨眼闭合峰值 `EyeOpen <= 0.15`、
/// 最大转头/仰俯/微笑帧、以及镜头首尾与均匀补帧），确保 AI Agent 视觉 QA 永不漏掉关键表情穿帮帧。
pub fn collect_qa_key_frames(project: &AnimationProject, target_count: usize) -> Vec<u32> {
    let total = project.total_frames.max(1);
    let target = target_count.max(1).min(total as usize);
    let mut picked: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();

    picked.insert(0);
    if total > 1 {
        picked.insert(total - 1);
    }

    for tr in &project.tracks {
        match &tr.content {
            crate::TrackKind::ImpactFrame { params } => {
                for &tf in &params.trigger_frames {
                    if tf < total {
                        picked.insert(tf);
                    }
                }
            }
            crate::TrackKind::CelFx { params } => {
                let peak = params.start_frame + (params.duration_frames / 3).max(1);
                if peak < total {
                    picked.insert(peak);
                }
            }
            _ => {}
        }
        if let crate::TrackKind::Puppet25D { puppet } = &tr.content {
            if let Some(track) = puppet.param_tracks_x.get("EyeOpen") {
                for kf in &track.keyframes {
                    let f = kf.frame.round().max(0.0) as u32;
                    if kf.value <= 0.15 && f < total {
                        picked.insert(f);
                    }
                }
            }
            for pname in ["HeadYaw", "HeadPitch", "MouthSmile"] {
                if let Some(track) = puppet.param_tracks_x.get(pname) {
                    if let Some(best) = track
                        .keyframes
                        .iter()
                        .filter(|k| (k.frame.round().max(0.0) as u32) < total)
                        .max_by(|a, b| a.value.abs().total_cmp(&b.value.abs()))
                    {
                        if best.value.abs() > 0.25 {
                            picked.insert(best.frame.round().max(0.0) as u32);
                        }
                    }
                }
            }
        }
    }

    let mut list: Vec<u32> = picked.into_iter().collect();
    if list.len() > target {
        let mut trimmed = Vec::with_capacity(target);
        for i in 0..target {
            let idx = i * (list.len() - 1) / (target - 1).max(1);
            trimmed.push(list[idx]);
        }
        return trimmed;
    }

    let mut step_slots = target;
    while list.len() < target && step_slots <= total as usize * 2 {
        for i in 0..step_slots {
            if list.len() >= target {
                break;
            }
            let f = ((i as f32) / (step_slots.saturating_sub(1).max(1) as f32)
                * (total.saturating_sub(1) as f32))
                .round() as u32;
            if !list.contains(&f) {
                list.push(f);
            }
        }
        step_slots += 2;
    }
    list.sort_unstable();
    list.truncate(target);
    list
}

/// 纯 Rust 一键导出「关键动作自动 QA 接触表 PNG」（零外部 `ffmpeg` 依赖），
/// 自动捕获眨眼峰值、转头极值与首尾帧，返回实际采样的帧号列表供 Agent 日志核对。
pub fn export_qa_contact_sheet(
    project: &AnimationProject,
    output_png: impl AsRef<Path>,
    cols: u32,
    rows: u32,
    tile_w: u32,
) -> Result<Vec<u32>, ExportError> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let tw = tile_w.max(64);
    let th = ((tw as f32) * (project.height as f32) / (project.width.max(1) as f32))
        .round()
        .max(36.0) as u32;

    let frames = collect_qa_key_frames(project, (cols * rows) as usize);
    let mut engine = AnimationEngine::new(project.clone());
    let sheet_w = cols * tw;
    let sheet_h = rows * th;
    let mut sheet = vec![24u8; (sheet_w * sheet_h * 4) as usize];
    for px in sheet.chunks_exact_mut(4) {
        px[3] = 255;
    }

    for (idx, &f) in frames.iter().enumerate() {
        let rgba = engine.render_frame(f);
        let resized = crate::asset_prep::resize_rgba_bilinear(&rgba, project.width, project.height, tw, th);
        let cx = (idx as u32 % cols) * tw;
        let cy = (idx as u32 / cols) * th;
        crate::asset_prep::blit_rgba(&mut sheet, sheet_w, sheet_h, &resized, tw, th, cx, cy);
    }

    if let Some(parent) = output_png.as_ref().parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let png_bytes = yanshi_render::png::encode_png_fast(sheet_w, sheet_h, &sheet).ok_or_else(|| ExportError::Png("QA 接触表 PNG 编码失败".into()))?;
    std::fs::write(output_png.as_ref(), png_bytes)?;
    Ok(frames)
}

/// 纯 Rust 一键导出「全片多镜 + 细节放大 QA 接触表 PNG」（零外部 `ffmpeg` 依赖）：
/// 每个镜头自动生成 4 格：首帧、中帧、尾帧 + **中心/主体 2× 放大特写裁剪**，
/// 让 AI Agent 在一张图里就能同时检查跨镜一致性、脚底接触阴影、脸颊接缝与白洞穿帮。
pub fn export_qa_sequence_sheet(
    sequence: &crate::sequencer::ShotSequence,
    output_png: impl AsRef<Path>,
    tile_w: u32,
) -> Result<Vec<String>, ExportError> {
    let shots: Vec<&crate::sequencer::ShotClip> = sequence
        .shots
        .iter()
        .filter(|s| s.project.is_some() || s.project_path.is_some())
        .collect();
    if shots.is_empty() {
        return Err(ExportError::Png("ShotSequence 中没有可渲染的镜头".into()));
    }
    let cols = 4u32;
    let rows = shots.len() as u32;
    let tw = tile_w.max(160);
    let th = ((tw as f32) * (sequence.height as f32) / (sequence.width.max(1) as f32))
        .round()
        .max(90.0) as u32;
    let sheet_w = cols * tw;
    let sheet_h = rows * th;
    let mut sheet = vec![20u8; (sheet_w * sheet_h * 4) as usize];
    for px in sheet.chunks_exact_mut(4) {
        px[3] = 255;
    }

    let mut labels = Vec::new();
    for (row_idx, clip) in shots.iter().enumerate() {
        let (resolved, _) = clip.resolve_project()?;
        let proj = &resolved;
        let total = proj.total_frames.max(1);
        let key_frames = collect_qa_key_frames(proj, 3);
        let f0 = *key_frames.first().unwrap_or(&0);
        let f1 = *key_frames.get(1).unwrap_or(&(total / 2));
        let f2 = *key_frames.last().unwrap_or(&(total.saturating_sub(1)));

        let mut engine = AnimationEngine::new(proj.clone());
        let mut f0_rgba = Vec::new();
        let mut mid_rgba = Vec::new();
        for (col_idx, f) in [f0, f1, f2].into_iter().enumerate() {
            let rgba = engine.render_frame(f);
            if col_idx == 0 {
                f0_rgba = rgba.clone();
            } else if col_idx == 1 {
                mid_rgba = rgba.clone();
            }
            let resized = crate::asset_prep::resize_rgba_bilinear(&rgba, proj.width, proj.height, tw, th);
            let dx = col_idx as u32 * tw;
            let dy = row_idx as u32 * th;
            crate::asset_prep::blit_rgba(&mut sheet, sheet_w, sheet_h, &resized, tw, th, dx, dy);
            let sec = f as f32 / proj.fps.max(1) as f32;
            let tag = format!("{} f{} {:.2}s", clip.id, f, sec);
            draw_qa_hud_label(&mut sheet, sheet_w, sheet_h, dx + 6, dy + 6, &tag);
            labels.push(format!("{}:f{}", clip.id, f));
        }

        // 第 4 列：对中帧最活跃动态区域做 2× 自适应放大裁剪（基于帧间运动差分质心定位，不再盲裁正中）
        if !mid_rgba.is_empty() {
            let crop_w = (proj.width / 2).max(16);
            let crop_h = (proj.height / 2).max(16);
            let mut sum_x = 0.0f64;
            let mut sum_y = 0.0f64;
            let mut sum_w = 0.0f64;
            if f0_rgba.len() == mid_rgba.len() {
                let step = 4usize;
                for y in (0..proj.height as usize).step_by(step) {
                    for x in (0..proj.width as usize).step_by(step) {
                        let i = (y * proj.width as usize + x) * 4;
                        let dr = (mid_rgba[i] as i32 - f0_rgba[i] as i32).abs();
                        let dg = (mid_rgba[i + 1] as i32 - f0_rgba[i + 1] as i32).abs();
                        let db = (mid_rgba[i + 2] as i32 - f0_rgba[i + 2] as i32).abs();
                        let diff = dr + dg + db;
                        if diff > 42 {
                            let w = diff as f64;
                            sum_x += x as f64 * w;
                            sum_y += y as f64 * w;
                            sum_w += w;
                        }
                    }
                }
            }
            let (focus_x, focus_y) = if sum_w > 1000.0 {
                ((sum_x / sum_w) as f32, (sum_y / sum_w) as f32)
            } else {
                (proj.width as f32 * 0.5, proj.height as f32 * 0.5)
            };
            let max_x0 = proj.width.saturating_sub(crop_w) as f32;
            let max_y0 = proj.height.saturating_sub(crop_h) as f32;
            let cx0 = (focus_x - crop_w as f32 * 0.5).clamp(0.0, max_x0).round() as u32;
            let cy0 = (focus_y - crop_h as f32 * 0.5).clamp(0.0, max_y0).round() as u32;
            let mut crop = vec![0u8; (crop_w * crop_h * 4) as usize];
            for y in 0..crop_h {
                let s0 = (((cy0 + y) * proj.width + cx0) * 4) as usize;
                let d0 = ((y * crop_w) * 4) as usize;
                crop[d0..d0 + (crop_w as usize * 4)].copy_from_slice(&mid_rgba[s0..s0 + (crop_w as usize * 4)]);
            }
            let zoomed = crate::asset_prep::resize_rgba_bilinear(&crop, crop_w, crop_h, tw, th);
            let dx = 3 * tw;
            let dy = row_idx as u32 * th;
            crate::asset_prep::blit_rgba(&mut sheet, sheet_w, sheet_h, &zoomed, tw, th, dx, dy);
            let tag = format!("{} zoom2x", clip.id);
            draw_qa_hud_label(&mut sheet, sheet_w, sheet_h, dx + 6, dy + 6, &tag);
            labels.push(format!("{}:zoom2x", clip.id));
        }
    }

    if let Some(parent) = output_png.as_ref().parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let png_bytes = yanshi_render::png::encode_png_fast(sheet_w, sheet_h, &sheet)
        .ok_or_else(|| ExportError::Png("全片 QA 接触表 PNG 编码失败".into()))?;
    std::fs::write(output_png.as_ref(), png_bytes)?;
    Ok(labels)
}

/// 顶层单镜头 QA 接触表导出便捷函数（无需手动包装 `ShotSequence`）。
pub fn export_qa_sheet(
    project: &crate::timeline::AnimationProject,
    output_png: impl AsRef<Path>,
    tile_w: u32,
) -> Result<Vec<String>, ExportError> {
    let seq = crate::sequencer::ShotSequence::new(
        project.title.clone(),
        project.width,
        project.height,
        project.fps,
    )
    .with_shot(crate::sequencer::ShotClip::new("shot", project.clone()));
    export_qa_sequence_sheet(&seq, output_png, tile_w)
}

/// 零字体依赖的 5×7 点阵像素 HUD 标签绘制（用于在 QA 联系表左上角烧录帧号、时间戳与镜头名）。
fn draw_qa_hud_label(buf: &mut [u8], buf_w: u32, buf_h: u32, x0: u32, y0: u32, text: &str) {
    let ascii: Vec<char> = text.chars().filter(|c| c.is_ascii()).take(28).collect();
    if ascii.is_empty() {
        return;
    }
    let pad_x = 4u32;
    let pad_y = 3u32;
    let glyph_w = 4u32;
    let glyph_h = 5u32;
    let step_x = glyph_w + 1;
    let box_w = ascii.len() as u32 * step_x + pad_x * 2;
    let box_h = glyph_h + pad_y * 2;
    // 半透明深底背板
    for yy in y0..(y0 + box_h).min(buf_h) {
        for xx in x0..(x0 + box_w).min(buf_w) {
            let i = ((yy * buf_w + xx) * 4) as usize;
            buf[i] = ((buf[i] as u32 * 25 + 12 * 75) / 100) as u8;
            buf[i + 1] = ((buf[i + 1] as u32 * 25 + 12 * 75) / 100) as u8;
            buf[i + 2] = ((buf[i + 2] as u32 * 25 + 14 * 75) / 100) as u8;
            buf[i + 3] = 255;
        }
    }
    for (ci, &ch) in ascii.iter().enumerate() {
        let rows = glyph_3x5(ch);
        let gx = x0 + pad_x + ci as u32 * step_x;
        let gy = y0 + pad_y;
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..3u32 {
                if (bits >> (2 - rx)) & 1 == 1 {
                    let px = gx + rx;
                    let py = gy + ry as u32;
                    if px < buf_w && py < buf_h {
                        let i = ((py * buf_w + px) * 4) as usize;
                        buf[i] = 248;
                        buf[i + 1] = 246;
                        buf[i + 2] = 236;
                        buf[i + 3] = 255;
                    }
                }
            }
        }
    }
}

fn glyph_3x5(ch: char) -> [u8; 5] {
    match ch.to_ascii_uppercase() {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b001, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        'A' => [0b010, 0b101, 0b111, 0b101, 0b101],
        'B' => [0b110, 0b101, 0b110, 0b101, 0b110],
        'C' => [0b111, 0b100, 0b100, 0b100, 0b111],
        'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        'F' => [0b111, 0b100, 0b110, 0b100, 0b100],
        'G' => [0b111, 0b100, 0b101, 0b101, 0b111],
        'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        'J' => [0b001, 0b001, 0b001, 0b101, 0b111],
        'K' => [0b101, 0b101, 0b110, 0b101, 0b101],
        'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
        'M' => [0b101, 0b111, 0b111, 0b101, 0b101],
        'N' => [0b111, 0b101, 0b101, 0b101, 0b101],
        'O' => [0b111, 0b101, 0b101, 0b101, 0b111],
        'P' => [0b111, 0b101, 0b111, 0b100, 0b100],
        'Q' => [0b111, 0b101, 0b101, 0b111, 0b001],
        'R' => [0b111, 0b101, 0b110, 0b101, 0b101],
        'S' => [0b111, 0b100, 0b111, 0b001, 0b111],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'V' => [0b101, 0b101, 0b101, 0b101, 0b010],
        'W' => [0b101, 0b101, 0b111, 0b111, 0b101],
        'X' => [0b101, 0b101, 0b010, 0b101, 0b101],
        'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
        'Z' => [0b111, 0b001, 0b010, 0b100, 0b111],
        '.' => [0b000, 0b000, 0b000, 0b000, 0b010],
        ':' => [0b000, 0b010, 0b000, 0b010, 0b000],
        '-' | '_' => [0b000, 0b000, 0b111, 0b000, 0b000],
        _ => [0b000, 0b000, 0b000, 0b000, 0b000],
    }
}


#[cfg(test)]
mod audio_filter_tests {
    use super::*;

    #[test]
    fn audio_filter_graph_supports_pan_speed_and_sidechain_ducking() {
        let bgm = AudioClip {
            path: "bgm.wav".to_owned(),
            volume: 0.8,
            pan: -0.5,
            speed: 1.15,
            duck_on_dialogue: true,
            ..Default::default()
        };
        let voice = AudioClip {
            path: "voice.wav".to_owned(),
            start_sec: 1.0,
            is_dialogue: true,
            ..Default::default()
        };
        let (graph, out) = build_ffmpeg_audio_filter_graph(&[&bgm, &voice], 8.0, Some(-14.0));
        assert_eq!(out, "[anorm]");
        assert!(graph.contains("atempo=1.150"), "missing atempo in {graph}");
        assert!(graph.contains("pan=stereo|"), "missing pan in {graph}");
        assert!(graph.contains("sidechaincompress="), "missing sidechaincompress in {graph}");
        assert!(graph.contains("asplit=2[sc_mix][sc_0]"), "missing asplit in {graph}");
        assert!(graph.contains("loudnorm=I=-14.0:TP=-1.5:LRA=11[anorm]"), "missing loudnorm in {graph}");
    }

    #[test]
    fn audio_filter_graph_supports_eq_reverb_and_pitch_shift() {
        let sfx = AudioClip {
            path: "sfx.wav".to_owned(),
            highpass_hz: Some(120.0),
            lowpass_hz: Some(3200.0),
            reverb_mix: Some(0.6),
            pitch_semitones: Some(7.0),
            ..Default::default()
        };
        let (graph, out) = build_ffmpeg_audio_filter_graph(&[&sfx], 4.0, None);
        assert_eq!(out, "[a0]");
        assert!(graph.contains("highpass=f=120.0"), "missing highpass in {graph}");
        assert!(graph.contains("lowpass=f=3200.0"), "missing lowpass in {graph}");
        assert!(graph.contains("asetrate=48000*"), "missing asetrate in {graph}");
        assert!(graph.contains("aresample=48000"), "missing aresample in {graph}");
        assert!(graph.contains("aecho=0.80:0.88:45|90:"), "missing aecho in {graph}");
    }

    #[test]
    fn hw_encoder_resolution_falls_back_safely() {
        let none: Vec<String> = Vec::new();
        assert_eq!(
            resolve_video_encoder_with_list(ExportFormat::Mp4H264, HardwareEncoderMode::Auto, &none),
            "libx264"
        );
        assert_eq!(
            resolve_video_encoder_with_list(ExportFormat::Mp4Hevc10Bit, HardwareEncoderMode::Nvenc, &none),
            "libx265"
        );
        let nv = vec!["h264_nvenc".to_owned(), "hevc_nvenc".to_owned()];
        assert_eq!(
            resolve_video_encoder_with_list(ExportFormat::Mp4H264, HardwareEncoderMode::Auto, &nv),
            "h264_nvenc"
        );
        assert_eq!(
            resolve_video_encoder_with_list(ExportFormat::Mp4Hevc10Bit, HardwareEncoderMode::Auto, &nv),
            "hevc_nvenc"
        );
        assert_eq!(
            resolve_video_encoder_with_list(ExportFormat::Mp4H264, HardwareEncoderMode::SoftwareOnly, &nv),
            "libx264"
        );
    }

    #[test]
    fn otio_clips_reference_external_and_inlined_media() {
        use crate::timeline::{encode_base64, AnimationProject, LoopMode, Track, TrackKind};
        let track = |id: &str, content: TrackKind| Track { id: id.to_owned(), name: id.to_owned(), content, ..Default::default() };
        let mut project = AnimationProject::new("otio", 16, 16, 24, 48);
        project.tracks = vec![
            track("clip", TrackKind::VideoClip {
                canvas_w: 16,
                canvas_h: 16,
                path: "/media/my clip.mp4".to_owned(),
                trim_in_sec: 0.5,
                speed: 1.0,
                loop_mode: LoopMode::Loop,
                source_fps: None,
                time_remap: None,
            }),
            track("seq", TrackKind::BitmapSequence {
                canvas_w: 16,
                canvas_h: 16,
                frames_dir: None,
                frame_paths: vec!["/media/f_001.png".to_owned(), "/media/f_002.png".to_owned()],
                hold: 2,
                loop_mode: LoopMode::Loop,
                start_frame_offset: 0,
                time_remap: None,
            }),
            track("img", TrackKind::BitmapRgba {
                width: 1,
                height: 1,
                rgba_b64: encode_base64(&[255, 0, 0, 255]),
                file_path: None,
                source_layer_id: None,
            }),
            track("fx", TrackKind::Group),
        ];
        let dir = std::env::temp_dir().join(format!("yanshi_otio_media_{}", std::process::id()));
        let out = dir.join("timeline.otio");
        let audio = AudioClip { path: "/media/bgm.wav".to_owned(), start_sec: 1.0, ..Default::default() };
        let opts = ExportOptions { format: ExportFormat::OpenTimelineIo, ..Default::default() };
        export_animation_with_audio(&mut AnimationEngine::new(project), &out, opts, &[audio]).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
        let tracks = &json["tracks"]["children"];
        let clip = &tracks[0]["children"][0];
        assert_eq!(clip["media_reference"]["OTIO_SCHEMA"], "ExternalReference.1");
        assert!(clip["media_reference"]["target_url"].as_str().unwrap().ends_with("/media/my%20clip.mp4"));
        assert_eq!(clip["source_range"]["start_time"]["value"], 12.0);
        let seq = &tracks[1]["children"][0]["media_reference"];
        assert_eq!(seq["OTIO_SCHEMA"], "ImageSequenceReference.1");
        assert_eq!(seq["start_frame"], 1);
        assert_eq!(seq["frame_zero_padding"], 3);
        assert_eq!(seq["rate"], 12.0);
        assert_eq!(tracks[2]["children"][0]["media_reference"]["OTIO_SCHEMA"], "ExternalReference.1");
        assert!(dir.join("timeline_media").join("track_002.png").is_file());
        assert_eq!(tracks[3]["children"][0]["media_reference"]["OTIO_SCHEMA"], "GeneratorReference.1");
        assert_eq!(tracks[4]["kind"], "Audio");
        assert_eq!(tracks[4]["children"][1]["media_reference"]["OTIO_SCHEMA"], "ExternalReference.1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn qa_sequence_sheet_renders_project_path_shots() {
        use crate::sequencer::{ShotClip, ShotSequence};
        use crate::timeline::AnimationProject;
        let dir = std::env::temp_dir().join(format!("yanshi_qa_seq_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let project = AnimationProject::new("shot", 64, 36, 12, 12);
        let json_path = dir.join("shot.anim.json");
        std::fs::write(&json_path, project.to_json_pretty().unwrap()).unwrap();
        let inline = ShotClip::new("inline", project.clone());
        let mut linked = ShotClip::new("linked", project);
        linked.project = None;
        linked.project_path = Some(json_path.to_string_lossy().into_owned());
        let single = export_qa_sequence_sheet(&ShotSequence::new("s", 64, 36, 12).with_shot(inline.clone()), dir.join("one.png"), 160).unwrap();
        let both = ShotSequence::new("s", 64, 36, 12).with_shot(inline).with_shot(linked);
        let labels = export_qa_sequence_sheet(&both, dir.join("two.png"), 160).unwrap();
        assert_eq!(labels.len(), single.len() * 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
