//! 外部媒体加载（磁盘位图、位图帧序列、外部视频片段抽帧缓存）与 SRT/ASS 双语字幕解析。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::timeline::{decode_base64, LoopMode};

/// 内存缓存的 RGBA8 位图数据。
#[derive(Debug, Clone)]
pub struct LoadedRgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

static IMAGE_CACHE: OnceLock<Mutex<HashMap<String, Arc<LoadedRgba>>>> = OnceLock::new();
static VIDEO_CACHE: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();

/// 从磁盘路径加载 RGBA8 图像（原生解码 PNG，其他格式回退 ffmpeg 解码），带进程级内存缓存。
pub fn load_image_rgba(path: &str) -> Result<Arc<LoadedRgba>, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("图像路径为空".to_owned());
    }
    let meta_sig = std::fs::metadata(trimmed)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let cache_key = format!("{trimmed}@{meta_sig}");

    let cache = IMAGE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&cache_key) {
            return Ok(Arc::clone(hit));
        }
    }

    let raw_bytes =
        std::fs::read(trimmed).map_err(|e| format!("读取图像文件失败 ({trimmed}): {e}"))?;

    let loaded = if raw_bytes.len() >= 8 && &raw_bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let (w, h, pixels) = yanshi_render::png::decode_png(&raw_bytes)
            .ok_or_else(|| format!("PNG 解码失败 ({trimmed})"))?;
        Arc::new(LoadedRgba {
            width: w,
            height: h,
            pixels,
        })
    } else {
        // 回退使用 ffmpeg 将 JPEG/WebP/BMP 等转码为内存 PNG 后解码
        let out = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-i",
                trimmed,
                "-frames:v",
                "1",
                "-f",
                "image2pipe",
                "-vcodec",
                "png",
                "-",
            ])
            .output()
            .map_err(|e| format!("调用 ffmpeg 解码图像失败 ({trimmed}): {e}"))?;
        if !out.status.success() || out.stdout.is_empty() {
            return Err(format!(
                "ffmpeg 解码图像失败 ({trimmed}): {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let (w, h, pixels) = yanshi_render::png::decode_png(&out.stdout)
            .ok_or_else(|| format!("ffmpeg 转码 PNG 解析失败 ({trimmed})"))?;
        Arc::new(LoadedRgba {
            width: w,
            height: h,
            pixels,
        })
    };

    if let Ok(mut guard) = cache.lock() {
        // 控制缓存规模防止长片内存无限增长
        if guard.len() > 256 {
            guard.clear();
        }
        guard.insert(cache_key, Arc::clone(&loaded));
    }
    Ok(loaded)
}

/// 从文件路径或 Base64（支持 PNG 压缩字节或原始 RGBA8）解码图像。
pub fn load_bitmap_source(
    file_path: Option<&str>,
    rgba_b64: Option<&str>,
    width: u32,
    height: u32,
) -> Option<Arc<LoadedRgba>> {
    if let Some(p) = file_path {
        if !p.trim().is_empty() {
            if let Ok(img) = load_image_rgba(p) {
                return Some(img);
            }
        }
    }
    let b64 = rgba_b64?;
    if b64.trim().is_empty() {
        return None;
    }
    let bytes = decode_base64(b64).ok()?;
    if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let (w, h, pixels) = yanshi_render::png::decode_png(&bytes)?;
        return Some(Arc::new(LoadedRgba {
            width: w,
            height: h,
            pixels,
        }));
    }
    let expected = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    if expected > 0 && bytes.len() == expected {
        return Some(Arc::new(LoadedRgba {
            width,
            height,
            pixels: bytes,
        }));
    }
    None
}

/// 扫描位图帧序列路径（优先使用显式 `frame_paths`，否则扫描 `frames_dir` 并按文件名排序）。
pub fn resolve_sequence_paths(frames_dir: Option<&str>, frame_paths: &[String]) -> Vec<String> {
    if !frame_paths.is_empty() {
        return frame_paths.to_vec();
    }
    let Some(dir) = frames_dir else {
        return Vec::new();
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && matches!(
                    p.extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .as_deref(),
                    Some("png" | "jpg" | "jpeg" | "webp" | "bmp")
                )
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|p| p.to_str().map(str::to_owned))
        .collect()
}

/// 根据帧号、`hold`、偏移量与循环模式选择序列中的目标帧索引。
#[must_use]
pub fn select_sequence_index(
    total_items: usize,
    frame: u32,
    hold: u32,
    start_frame_offset: u32,
    loop_mode: LoopMode,
) -> Option<usize> {
    if total_items == 0 {
        return None;
    }
    let step = hold.max(1) as usize;
    let raw_idx = (frame.saturating_add(start_frame_offset) as usize) / step;
    let idx = match loop_mode {
        LoopMode::HoldLast => raw_idx.min(total_items - 1),
        LoopMode::Loop => raw_idx % total_items,
        LoopMode::PingPong => {
            if total_items == 1 {
                0
            } else {
                let period = (total_items - 1) * 2;
                let m = raw_idx % period;
                if m < total_items {
                    m
                } else {
                    period - m
                }
            }
        }
    };
    Some(idx)
}

/// 使用 ffmpeg 将外部视频片段按目标帧率抽帧缓存到临时目录，返回排序后的 PNG 帧路径列表。
pub fn extract_video_frames_cached(
    video_path: &str,
    target_fps: u32,
    trim_in_sec: f32,
    max_frames: u32,
) -> Result<Vec<String>, String> {
    let trimmed = video_path.trim();
    if trimmed.is_empty() || !Path::new(trimmed).exists() {
        return Err(format!("视频文件不存在: {trimmed}"));
    }
    let fps = target_fps.clamp(1, 60);
    let trim_ms = (trim_in_sec.max(0.0) * 1000.0).round() as u64;
    let max_f = max_frames.clamp(1, 3600);
    let mtime = std::fs::metadata(trimmed)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let key = format!("{trimmed}|{mtime}|{fps}|{trim_ms}|{max_f}");
    let vcache = VIDEO_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = vcache.lock() {
        if let Some(hit) = guard.get(&key) {
            return Ok(hit.clone());
        }
    }

    // FNV-1a 64-bit 哈希生成稳定缓存目录名
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    let cache_dir = std::env::temp_dir()
        .join("yanshi_video_cache")
        .join(format!("clip_{h:016x}"));

    let existing = resolve_sequence_paths(cache_dir.to_str(), &[]);
    if !existing.is_empty() {
        if let Ok(mut guard) = vcache.lock() {
            guard.insert(key, existing.clone());
        }
        return Ok(existing);
    }

    std::fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("创建视频帧缓存目录失败: {e}"))?;
    let pattern = cache_dir.join("frame_%06d.png");
    let pattern_str = pattern.to_string_lossy().to_string();

    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-v", "error"]);
    if trim_in_sec > 0.001 {
        cmd.args(["-ss", &format!("{:.3}", trim_in_sec)]);
    }
    cmd.args([
        "-i",
        trimmed,
        "-vf",
        &format!("fps={fps}"),
        "-frames:v",
        &max_f.to_string(),
        &pattern_str,
    ]);
    let out = cmd
        .output()
        .map_err(|e| format!("调用 ffmpeg 抽帧失败 ({trimmed}): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffmpeg 抽帧失败 ({trimmed}): {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }

    let frames = resolve_sequence_paths(cache_dir.to_str(), &[]);
    if let Ok(mut guard) = vcache.lock() {
        guard.insert(key, frames.clone());
    }
    Ok(frames)
}

/// 单条字幕时间段（支持双语多行）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub start_sec: f32,
    pub end_sec: f32,
    pub lines: Vec<String>,
}

/// 解析 SRT 时间戳 `HH:MM:SS,mmm` 或 `HH:MM:SS.mmm`。
fn parse_srt_timestamp(s: &str) -> Option<f32> {
    let s = s.trim();
    let (hms, ms_str) = s.split_once(',').or_else(|| s.split_once('.'))?;
    let mut parts = hms.split(':');
    let hh: f32 = parts.next()?.trim().parse().ok()?;
    let mm: f32 = parts.next()?.trim().parse().ok()?;
    let ss: f32 = parts.next()?.trim().parse().ok()?;
    let ms: f32 = ms_str.trim().parse().ok()?;
    let ms_scale = if ms_str.trim().len() <= 2 { 100.0 } else { 1000.0 };
    Some(hh * 3600.0 + mm * 60.0 + ss + ms / ms_scale)
}

/// 解析标准 SRT 字幕文本。
#[must_use]
pub fn parse_srt(content: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    for block in normalized.split("\n\n") {
        let mut lines_iter = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty());
        let Some(first) = lines_iter.next() else {
            continue;
        };
        let timing_line = if first.contains("-->") {
            first
        } else if let Some(second) = lines_iter.next() {
            if second.contains("-->") {
                second
            } else {
                continue;
            }
        } else {
            continue;
        };
        let Some((start_s, end_s)) = timing_line.split_once("-->") else {
            continue;
        };
        let end_clean = end_s.split_whitespace().next().unwrap_or(end_s);
        let (Some(start_sec), Some(end_sec)) =
            (parse_srt_timestamp(start_s), parse_srt_timestamp(end_clean))
        else {
            continue;
        };
        let text_lines: Vec<String> = lines_iter.map(str::to_owned).collect();
        if !text_lines.is_empty() {
            cues.push(SubtitleCue {
                start_sec,
                end_sec,
                lines: text_lines,
            });
        }
    }
    cues
}

/// 解析 ASS/SSA 字幕中的 `Dialogue:` 行（自动剥离 `{...}` 样式标签并按 `\N` 拆分为双语行）。
#[must_use]
pub fn parse_ass(content: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        let Some(rest) = line.strip_prefix("Dialogue:") else {
            continue;
        };
        let parts: Vec<&str> = rest.splitn(10, ',').collect();
        if parts.len() < 10 {
            continue;
        }
        let (Some(start_sec), Some(end_sec)) =
            (parse_srt_timestamp(parts[1]), parse_srt_timestamp(parts[2]))
        else {
            continue;
        };
        // 剥离 ASS `{...}` 标签
        let mut cleaned = String::new();
        let mut in_brace = false;
        for ch in parts[9].chars() {
            match ch {
                '{' => in_brace = true,
                '}' => in_brace = false,
                _ if !in_brace => cleaned.push(ch),
                _ => {}
            }
        }
        let lines: Vec<String> = cleaned
            .replace("\\n", "\\N")
            .split("\\N")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        if !lines.is_empty() {
            cues.push(SubtitleCue {
                start_sec,
                end_sec,
                lines,
            });
        }
    }
    cues
}

/// 加载并解析 SRT/ASS 字幕（支持文件路径或内联字幕文本）。
#[must_use]
pub fn load_subtitles(srt_path: Option<&str>, srt_content: Option<&str>) -> Vec<SubtitleCue> {
    let raw = if let Some(txt) = srt_content {
        if !txt.trim().is_empty() {
            Some(txt.to_owned())
        } else {
            None
        }
    } else {
        None
    }
    .or_else(|| srt_path.and_then(|p| std::fs::read_to_string(p).ok()));

    let Some(text) = raw else {
        return Vec::new();
    };
    if text.contains("Dialogue:") {
        parse_ass(&text)
    } else {
        parse_srt(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bilingual_srt_and_ass_cleanly() {
        let srt = "1\n00:00:01,500 --> 00:00:04,250\n领域展开。\nDomain Expansion.\n\n2\n00:00:05,000 --> 00:00:07,000\n你完了！\n";
        let cues = parse_srt(srt);
        assert_eq!(cues.len(), 2);
        assert!((cues[0].start_sec - 1.5).abs() < 1e-3);
        assert!((cues[0].end_sec - 4.25).abs() < 1e-3);
        assert_eq!(cues[0].lines, vec!["领域展开。", "Domain Expansion."]);

        let ass = "Dialogue: 0,0:00:02.50,0:00:05.00,Default,,0,0,0,,{\\b1}横纲降临{\\b0}\\NYokozuna Descends";
        let acues = parse_ass(ass);
        assert_eq!(acues.len(), 1);
        assert!((acues[0].start_sec - 2.5).abs() < 1e-3);
        assert_eq!(acues[0].lines, vec!["横纲降临", "Yokozuna Descends"]);
    }

    #[test]
    fn sequence_index_respects_hold_and_loop_modes() {
        assert_eq!(select_sequence_index(4, 0, 2, 0, LoopMode::Loop), Some(0));
        assert_eq!(select_sequence_index(4, 2, 2, 0, LoopMode::Loop), Some(1));
        assert_eq!(select_sequence_index(4, 10, 2, 0, LoopMode::HoldLast), Some(3));
        assert_eq!(select_sequence_index(4, 8, 2, 0, LoopMode::PingPong), Some(2));
    }
}
