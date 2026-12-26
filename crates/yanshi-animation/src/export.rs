//! 多格式动画导出管线（MP4 H.264 / WebM VP9 Alpha / ProRes 4444 Alpha / GIF / APNG / PNG 序列）。

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use thiserror::Error;

use crate::compositor::AnimationEngine;
use crate::timeline::OnionSkinConfig;

/// 导出封装格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// 标准 H.264 MP4（`yuv420p`，通用兼容性最佳）。
    Mp4H264,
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
            _ => Self::PngSequence,
        }
    }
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

/// 渲染并导出整个动画工程。
pub fn export_animation(
    engine: &mut AnimationEngine,
    output_path: &Path,
    opts: ExportOptions,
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
        ExportFormat::Mp4H264 | ExportFormat::WebmVp9Alpha | ExportFormat::ProRes4444Alpha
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

    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgba",
        "-video_size",
        &format!("{out_w}x{out_h}"),
        "-framerate",
        &fps.to_string(),
        "-i",
        "-",
    ]);

    match opts.format {
        ExportFormat::Mp4H264 => {
            cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                &opts.crf.clamp(0, 51).to_string(),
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
        ExportFormat::WebmVp9Alpha => {
            cmd.args([
                "-c:v",
                "libvpx-vp9",
                "-crf",
                &opts.crf.clamp(4, 63).to_string(),
                "-b:v",
                "0",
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
        ExportFormat::Apng => {
            cmd.args(["-f", "apng", "-plays", "0"]);
        }
        ExportFormat::PngSequence => unreachable!(),
    }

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
        let can_parallel = !engine.has_ink_physics() && !opts.onion_skin.enabled && frames_to_render > 1;
        if can_parallel {
            let threads = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2)
                .clamp(2, 8);
            let batch_size = (threads * 2).min(16) as u32;
            let mut start = 0u32;
            while start < total_frames {
                let end = (start + batch_size).min(total_frames);
                let frames = render_batch_parallel(engine, start, end, out_w, out_h, opts, threads);
                for rgba in frames {
                    stdin.write_all(&rgba)?;
                }
                start = end;
            }
        } else {
            for frame in range_start..range_end_excl {
                let rgba = render_frame_maybe_scaled(engine, frame, out_w, out_h, opts);
                stdin.write_all(&rgba)?;
            }
        }
        stdin.flush()?;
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
    let sx_ratio = sw as f32 / dw.max(1) as f32;
    let sy_ratio = sh as f32 / dh.max(1) as f32;
    for y in 0..dh {
        let fy = (y as f32 + 0.5) * sy_ratio - 0.5;
        let y0 = (fy.floor() as i32).clamp(0, sh as i32 - 1) as usize;
        let y1 = (y0 + 1).min(sh as usize - 1);
        let wy = (fy - fy.floor()).clamp(0.0, 1.0);
        for x in 0..dw {
            let fx = (x as f32 + 0.5) * sx_ratio - 0.5;
            let x0 = (fx.floor() as i32).clamp(0, sw as i32 - 1) as usize;
            let x1 = (x0 + 1).min(sw as usize - 1);
            let wx = (fx - fx.floor()).clamp(0.0, 1.0);

            let i00 = (y0 * sw as usize + x0) * 4;
            let i10 = (y0 * sw as usize + x1) * 4;
            let i01 = (y1 * sw as usize + x0) * 4;
            let i11 = (y1 * sw as usize + x1) * 4;
            let out_i = (y as usize * dw as usize + x as usize) * 4;

            for c in 0..4 {
                let top = src[i00 + c] as f32 * (1.0 - wx) + src[i10 + c] as f32 * wx;
                let bot = src[i01 + c] as f32 * (1.0 - wx) + src[i11 + c] as f32 * wx;
                dst[out_i + c] = (top * (1.0 - wy) + bot * wy).clamp(0.0, 255.0).round() as u8;
            }
        }
    }
    dst
}
