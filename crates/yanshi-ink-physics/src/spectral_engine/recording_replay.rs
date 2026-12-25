//! Hanmo / Mogu 兼容笔迹录制编解码与光谱水墨回放器 + 纯墨透明底提取。
//!
//! 协议格式（与 Mogu `mogu.font.recording` 及 Hanmo `packages/core/src/recording.ts` 逐字节兼容）：
//! - `version = 1`，`stride = 7`；
//! - 每笔 `samples` 为小端序 `f32` 数组 `[dt, x, y, force, altitude, azimuthX, azimuthY]` 的标准 Base64 编码；
//! - `SpectralInkWorld::replay_stroke_recording` 将录制画布坐标自动映射到物理毫米坐标系，
//!   经由 `apply_leash_teardrop_stroke` 逐笔沉积，并可选启用 `ReplayProbe` 逐笔审计。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::spectral_engine::km8::TileSlotSpec;
use crate::spectral_engine::leash_stamp::{LeashBrushConfig, LeashStrokeSample};
use crate::spectral_engine::replay_probe::{
    composite_transparent_delta_over_srgb, ReplayProbe, ReplayProbeConfig, ReplayProbeSummary,
};
use crate::spectral_engine::SpectralInkWorld;

pub const RECORDING_VERSION: u32 = 1;
pub const STROKE_STRIDE: usize = 7;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct RecordingCanvas {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedStrokeEntry {
    pub count: usize,
    pub samples: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrokeRecordingDoc {
    pub version: u32,
    #[serde(default = "default_stride")]
    pub stride: usize,
    pub canvas: RecordingCanvas,
    #[serde(rename = "brushSize", default = "default_brush_size")]
    pub brush_size: f32,
    pub strokes: Vec<RecordedStrokeEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

fn default_stride() -> usize {
    STROKE_STRIDE
}

fn default_brush_size() -> f32 {
    24.0
}

#[derive(Clone, Debug)]
pub struct DecodedStrokeRecording {
    pub canvas: RecordingCanvas,
    pub brush_size: f32,
    pub strokes: Vec<Vec<[f32; STROKE_STRIDE]>>,
    pub metadata: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordingReplayReport {
    pub stroke_count: usize,
    pub total_stamps: usize,
    pub probe_passed: Option<bool>,
    pub probe_bad_shown: usize,
    pub probe_bad_stale: usize,
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn b64_val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if clean.len() % 4 != 0 {
        return Err(format!("invalid base64 length {}", clean.len()));
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let a = b64_val(chunk[0]).ok_or_else(|| "invalid base64 char".to_string())? as u32;
        let b = b64_val(chunk[1]).ok_or_else(|| "invalid base64 char".to_string())? as u32;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';
        let c = if pad2 {
            0
        } else {
            b64_val(chunk[2]).ok_or_else(|| "invalid base64 char".to_string())? as u32
        };
        let d = if pad3 {
            0
        } else {
            b64_val(chunk[3]).ok_or_else(|| "invalid base64 char".to_string())? as u32
        };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xFF) as u8);
        if !pad2 {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !pad3 {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

/// 将多笔 7 元浮点序列编码为 Hanmo/Mogu 兼容的 `StrokeRecordingDoc`。
pub fn encode_stroke_recording(
    strokes: &[Vec<[f32; STROKE_STRIDE]>],
    canvas_width: f32,
    canvas_height: f32,
    brush_size: f32,
    metadata: Option<Value>,
) -> Result<StrokeRecordingDoc, String> {
    if canvas_width <= 0.0 || canvas_height <= 0.0 {
        return Err("canvas width and height must be positive".to_string());
    }
    let mut entries = Vec::with_capacity(strokes.len());
    for st in strokes {
        if st.is_empty() {
            continue;
        }
        let mut bytes = Vec::with_capacity(st.len() * STROKE_STRIDE * 4);
        for row in st {
            for &v in row {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        entries.push(RecordedStrokeEntry {
            count: st.len(),
            samples: b64_encode(&bytes),
        });
    }
    Ok(StrokeRecordingDoc {
        version: RECORDING_VERSION,
        stride: STROKE_STRIDE,
        canvas: RecordingCanvas {
            width: canvas_width,
            height: canvas_height,
        },
        brush_size,
        strokes: entries,
        metadata,
    })
}

/// 校验并解码 `StrokeRecordingDoc` 为浮点笔迹数组。
pub fn decode_stroke_recording(doc: &StrokeRecordingDoc) -> Result<DecodedStrokeRecording, String> {
    if doc.version != RECORDING_VERSION {
        return Err(format!(
            "unsupported recording version {} (expected {})",
            doc.version, RECORDING_VERSION
        ));
    }
    if doc.stride != STROKE_STRIDE {
        return Err(format!(
            "unsupported recording stride {} (expected {})",
            doc.stride, STROKE_STRIDE
        ));
    }
    if doc.canvas.width <= 0.0 || doc.canvas.height <= 0.0 {
        return Err("invalid recording canvas dimensions".to_string());
    }
    let mut strokes = Vec::with_capacity(doc.strokes.len());
    let row_bytes = STROKE_STRIDE * 4;
    for entry in &doc.strokes {
        let raw = b64_decode(&entry.samples)?;
        if raw.len() % row_bytes != 0 {
            return Err(format!(
                "stroke byte length {} is not a multiple of {}",
                raw.len(),
                row_bytes
            ));
        }
        let n = raw.len() / row_bytes;
        let mut rows = Vec::with_capacity(n);
        for r in 0..n {
            let mut vals = [0.0f32; STROKE_STRIDE];
            for k in 0..STROKE_STRIDE {
                let off = r * row_bytes + k * 4;
                vals[k] = f32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]);
            }
            rows.push(vals);
        }
        strokes.push(rows);
    }
    Ok(DecodedStrokeRecording {
        canvas: doc.canvas,
        brush_size: doc.brush_size,
        strokes,
        metadata: doc.metadata.clone(),
    })
}

/// 跨分辨率缩放录制笔迹（保留时间、压力、倾角与朝向，等比缩放 x/y 与 brushSize）。
pub fn scale_stroke_recording(
    doc: &StrokeRecordingDoc,
    target_width: f32,
    target_height: f32,
) -> Result<StrokeRecordingDoc, String> {
    if target_width <= 0.0 || target_height <= 0.0 {
        return Err("target width and height must be positive".to_string());
    }
    let dec = decode_stroke_recording(doc)?;
    let sx = target_width / dec.canvas.width;
    let sy = target_height / dec.canvas.height;
    let sb = (sx * sy).sqrt();
    let scaled: Vec<Vec<[f32; STROKE_STRIDE]>> = dec
        .strokes
        .into_iter()
        .map(|mut rows| {
            for r in &mut rows {
                r[1] *= sx;
                r[2] *= sy;
            }
            rows
        })
        .collect();
    encode_stroke_recording(
        &scaled,
        target_width,
        target_height,
        dec.brush_size * sb,
        dec.metadata,
    )
}

/// Beer–Lambert 最小 Alpha 纯墨透明底提取（与 Hanmo `Paper.metal` 及 Mogu `extract_bare_transparent_ink` 同公式）：
/// - `a = 1 - min(r, g, b)`；
/// - `premult = max(col - (1 - a), 0)`；
/// - 纯白纸面转为 `alpha = 0`，纯黑墨转为 `(0,0,0,255)`，朱砂印章保持饱和红色与锐利半透边。
pub fn extract_bare_transparent_ink_rgba8(srgb_rgba: &[u8], premultiplied: bool) -> Vec<u8> {
    let mut out = vec![0u8; srgb_rgba.len()];
    for (src, dst) in srgb_rgba.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        let r = (src[0] as f32) / 255.0;
        let g = (src[1] as f32) / 255.0;
        let b = (src[2] as f32) / 255.0;
        let min_c = r.min(g).min(b);
        let a = (1.0 - min_c).clamp(0.0, 1.0);
        let pr = (r - (1.0 - a)).max(0.0);
        let pg = (g - (1.0 - a)).max(0.0);
        let pb = (b - (1.0 - a)).max(0.0);
        let (or, og, ob) = if premultiplied {
            (pr, pg, pb)
        } else if a > 1e-6 {
            ((pr / a).clamp(0.0, 1.0), (pg / a).clamp(0.0, 1.0), (pb / a).clamp(0.0, 1.0))
        } else {
            (0.0, 0.0, 0.0)
        };
        dst[0] = (or * 255.0).round().clamp(0.0, 255.0) as u8;
        dst[1] = (og * 255.0).round().clamp(0.0, 255.0) as u8;
        dst[2] = (ob * 255.0).round().clamp(0.0, 255.0) as u8;
        dst[3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    out
}

impl SpectralInkWorld {
    /// 将 Mogu / Hanmo 笔迹录制文档直接回放到光谱水墨世界（自动完成画布到毫米坐标映射），
    /// 可选开启 `ReplayProbe` 逐笔审计局部增量渲染与全量真值一致性。
    #[allow(clippy::too_many_arguments)]
    pub fn replay_stroke_recording(
        &mut self,
        doc: &StrokeRecordingDoc,
        mut base_cfg: LeashBrushConfig,
        pigment: TileSlotSpec,
        evolve_steps_per_stroke: usize,
        fluid_dt_s: f32,
        evaporation_enabled: bool,
        with_probe: bool,
    ) -> Result<RecordingReplayReport, String> {
        let dec = decode_stroke_recording(doc)?;
        let world_w_mm = self.canvas.width_mm;
        let world_h_mm = self.canvas.height_mm;
        let sx = world_w_mm / dec.canvas.width;
        let sy = world_h_mm / dec.canvas.height;
        base_cfg.max_width_mm = (dec.brush_size * (sx * sy).sqrt()).max(0.4);

        let w = self.width_px;
        let h = self.height_px;
        let mut shown = if with_probe {
            Some(self.render_rect_srgb_rgba8(0, 0, w, h))
        } else {
            None
        };
        let mut probe = if with_probe {
            Some(ReplayProbe::new(ReplayProbeConfig::default()))
        } else {
            None
        };

        let mut total_stamps = 0usize;
        for (idx, rows) in dec.strokes.iter().enumerate() {
            let pre = if with_probe {
                Some(self.snapshot_rect_linear_srgb(0, 0, w, h))
            } else {
                None
            };
            let samples: Vec<LeashStrokeSample> = rows
                .iter()
                .map(|r| LeashStrokeSample {
                    x_mm: r[1] * sx,
                    y_mm: r[2] * sy,
                    pressure: r[3].clamp(0.0, 1.0),
                    altitude_rad: r[4],
                    azimuth: [r[5], r[6]],
                    dt_s: if r[0] > 0.0 { r[0] } else { 0.016 },
                })
                .collect();
            let mut stroke_cfg = base_cfg;
            stroke_cfg.seed = (base_cfg.seed + (idx as f32) * 0.137).fract();
            total_stamps += self.apply_leash_teardrop_stroke(
                &samples,
                stroke_cfg,
                pigment,
                evolve_steps_per_stroke,
                fluid_dt_s,
                evaporation_enabled,
            );

            if let (Some(shown_buf), Some(pr), Some(pre_buf)) =
                (shown.as_mut(), probe.as_mut(), pre.as_ref())
            {
                let delta =
                    self.render_rect_transparent_delta_rgba8(0, 0, w, h, Some(pre_buf), false);
                composite_transparent_delta_over_srgb(
                    shown_buf,
                    w as usize,
                    0,
                    0,
                    w as usize,
                    h as usize,
                    &delta,
                );
                let truth = self.render_rect_srgb_rgba8(0, 0, w, h);
                pr.inspect_frame(shown_buf, &truth, w as usize, h as usize);
            }
        }

        let summary: Option<ReplayProbeSummary> = probe.map(|p| p.summary());
        Ok(RecordingReplayReport {
            stroke_count: dec.strokes.len(),
            total_stamps,
            probe_passed: summary.as_ref().map(|s| s.passed),
            probe_bad_shown: summary.as_ref().map(|s| s.bad_shown).unwrap_or(0),
            probe_bad_stale: summary.as_ref().map(|s| s.bad_stale).unwrap_or(0),
        })
    }
}
