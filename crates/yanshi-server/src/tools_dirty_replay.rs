//! 原子日志重放 + 脏矩形补丁与观察工具（一期地基 / 二期离线回放包 / 三期 MCP 局部观察 / 四期回归与故障反查）。
//!
//! 复用既有 `Document::commit_segment_as`、`dirty_bbox`、`render_region_raw` 与 `yanshi_render::png::encode_png`，
//! 补齐湿墨活跃区安全外扩、关键帧最小步数下限、Agent 上下文边距（`context_pad_px`）、载荷预算响亮截断、
//! 逐像素一致性校验与 `.yanshi-replay` 离线回放包落盘。

use std::io::{Read, Write};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use yanshi_core::{Atom, Bbox, Result};

use super::tools_export_guard::{guarded_output_path, DeleteTargetOnFailure};
use super::{
    open_doc, optional_bool, optional_count, parse_bbox, require_str, ToolContext,
};
use crate::base64;
use crate::document::Document;
use crate::timings::CommitPhases;

const AREA_MERGE_RATIO: f64 = 0.60;
const DEFAULT_KEYFRAME_INTERVAL: usize = 256;
const DEFAULT_MIN_KEYFRAME_STEPS: usize = 16;
const DEFAULT_CONTEXT_PAD_PX: u32 = 96;
const DEFAULT_MAX_DIM_PX: u32 = 768;
const DEFAULT_MAX_PAYLOAD_BYTES: usize = 262_144;

/// 固定整数像素坐标的脏矩形（左上含、右下不含：`[x, x+w) × [y, y+h)`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DirtyRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl DirtyRect {
    pub(crate) fn full(doc_w: u32, doc_h: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            w: doc_w,
            h: doc_h,
        }
    }

    pub(crate) fn area(&self) -> u64 {
        (self.w as u64).saturating_mul(self.h as u64)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    pub(crate) fn clamp_from_bbox(bbox: Bbox, doc_w: u32, doc_h: u32, pad_px: f64) -> Self {
        if doc_w == 0 || doc_h == 0 {
            return Self {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            };
        }
        let x0 = (bbox.x - pad_px).floor().clamp(0.0, doc_w as f64) as u32;
        let y0 = (bbox.y - pad_px).floor().clamp(0.0, doc_h as f64) as u32;
        let x1 = (bbox.x + bbox.w + pad_px)
            .ceil()
            .clamp(x0 as f64, doc_w as f64) as u32;
        let y1 = (bbox.y + bbox.h + pad_px)
            .ceil()
            .clamp(y0 as f64, doc_h as f64) as u32;
        Self {
            x: x0,
            y: y0,
            w: x1.saturating_sub(x0),
            h: y1.saturating_sub(y0),
        }
    }

    pub(crate) fn expand(&self, pad_px: u32, doc_w: u32, doc_h: u32) -> Self {
        let x0 = self.x.saturating_sub(pad_px);
        let y0 = self.y.saturating_sub(pad_px);
        let x1 = self.x.saturating_add(self.w).saturating_add(pad_px).min(doc_w);
        let y1 = self.y.saturating_add(self.h).saturating_add(pad_px).min(doc_h);
        Self {
            x: x0,
            y: y0,
            w: x1.saturating_sub(x0),
            h: y1.saturating_sub(y0),
        }
    }

    pub(crate) fn union(&self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return *self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self
            .x
            .saturating_add(self.w)
            .max(other.x.saturating_add(other.w));
        let y1 = self
            .y
            .saturating_add(self.h)
            .max(other.y.saturating_add(other.h));
        Self {
            x: x0,
            y: y0,
            w: x1.saturating_sub(x0),
            h: y1.saturating_sub(y0),
        }
    }

    pub(crate) fn intersect(&self, other: Self) -> Self {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self
            .x
            .saturating_add(self.w)
            .min(other.x.saturating_add(other.w));
        let y1 = self
            .y
            .saturating_add(self.h)
            .min(other.y.saturating_add(other.h));
        if x1 <= x0 || y1 <= y0 {
            return Self {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            };
        }
        Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }

    pub(crate) fn to_bbox(self) -> Bbox {
        Bbox::new(self.x as f64, self.y as f64, self.w as f64, self.h as f64)
    }

    pub(crate) fn to_json(self) -> Value {
        json!({ "x": self.x, "y": self.y, "w": self.w, "h": self.h })
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct KeyframePolicy {
    pub interval_steps: usize,
    pub area_threshold_ratio: f64,
    pub min_steps_between_keyframes: usize,
}

impl Default for KeyframePolicy {
    fn default() -> Self {
        Self {
            interval_steps: DEFAULT_KEYFRAME_INTERVAL,
            area_threshold_ratio: 1.0,
            min_steps_between_keyframes: DEFAULT_MIN_KEYFRAME_STEPS,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct DirtyPatchStep {
    pub atom_seq: u64,
    pub timestamp_ms: i64,
    pub kind: String,
    pub rect: DirtyRect,
    pub reason: String,
    pub is_keyframe: bool,
    pub doc_w: u32,
    pub doc_h: u32,
    pub raw_bytes: usize,
    pub rgba_zlib: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct DirtyAtomRecord {
    pub atom_seq: u64,
    pub timestamp_ms: i64,
    pub kind: String,
    pub rect: DirtyRect,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct PixelDiffStats {
    pub diff_pixels: u64,
    pub total_pixels: u64,
    pub max_channel_delta: u8,
    pub mean_abs_delta: f64,
}

fn atom_wet_bloom_pad(atom: &Atom) -> Option<f64> {
    let data = atom
        .payload
        .get("object")
        .and_then(|o| o.get("data"))
        .or_else(|| atom.payload.get("data"))
        .or_else(|| atom.payload.get("source"));
    let Some(obj) = data else {
        return None;
    };
    let has_wet = obj.get("wet_ink").is_some_and(|v| !v.is_null() && v != &Value::Bool(false))
        || obj.get("po_mo").is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()));
    if !has_wet {
        return None;
    }
    let size = obj.get("size").and_then(Value::as_f64).unwrap_or(24.0);
    Some((size * 0.35).max(24.0))
}

fn classify_step_dirty(
    atom: &Atom,
    dirty_bbox: Option<[f64; 4]>,
    doc_w: u32,
    doc_h: u32,
    size_changed: bool,
) -> (DirtyRect, &'static str) {
    let full = DirtyRect::full(doc_w, doc_h);
    if size_changed || full.is_empty() {
        return (full, "global");
    }
    let Some([x, y, w, h]) = dirty_bbox else {
        return (full, "global");
    };
    let (pad, base_reason) = match atom_wet_bloom_pad(atom) {
        Some(wet_pad) => (wet_pad + 2.0, "fluid_wet"),
        None => (2.0, "geometry"),
    };
    let rect = DirtyRect::clamp_from_bbox(Bbox::new(x, y, w, h), doc_w, doc_h, pad);
    if rect.is_empty() {
        return (full, "global");
    }
    let full_area = full.area().max(1) as f64;
    if (rect.area() as f64) / full_area >= AREA_MERGE_RATIO {
        (full, "area_merge")
    } else {
        (rect, base_reason)
    }
}

fn zlib_compress(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::with_capacity(bytes.len() / 3), Compression::fast());
    enc.write_all(bytes)
        .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("补丁压缩失败：{e}")))?;
    enc.finish()
        .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("补丁压缩收尾失败：{e}")))
}

fn zlib_decompress(bytes: &[u8], expected_len: usize) -> Result<Vec<u8>> {
    let mut dec = ZlibDecoder::new(bytes);
    let mut out = Vec::with_capacity(expected_len);
    dec.read_to_end(&mut out)
        .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("补丁解压失败：{e}")))?;
    Ok(out)
}

pub(crate) fn paste_rgba_patch(
    canvas: &mut [u8],
    canvas_w: u32,
    rect: DirtyRect,
    patch_rgba: &[u8],
) {
    let dst_stride = (canvas_w as usize) * 4;
    let src_stride = (rect.w as usize) * 4;
    for row in 0..(rect.h as usize) {
        let dst_off = ((rect.y as usize + row) * dst_stride) + (rect.x as usize) * 4;
        let src_off = row * src_stride;
        if dst_off + src_stride <= canvas.len() && src_off + src_stride <= patch_rgba.len() {
            canvas[dst_off..dst_off + src_stride]
                .copy_from_slice(&patch_rgba[src_off..src_off + src_stride]);
        }
    }
}

pub(crate) fn compute_rgba_diff(a: &[u8], b: &[u8]) -> PixelDiffStats {
    let n_px = (a.len().min(b.len())) / 4;
    let mut diff_pixels: u64 = 0;
    let mut max_delta: u8 = 0;
    let mut sum_abs: u64 = 0;
    for i in 0..n_px {
        let off = i * 4;
        let mut px_diff = false;
        for c in 0..4 {
            let d = a[off + c].abs_diff(b[off + c]);
            if d > 0 {
                px_diff = true;
                if d > max_delta {
                    max_delta = d;
                }
                sum_abs += d as u64;
            }
        }
        if px_diff {
            diff_pixels += 1;
        }
    }
    let mean_abs = if n_px == 0 {
        0.0
    } else {
        (sum_abs as f64) / ((n_px * 4) as f64)
    };
    PixelDiffStats {
        diff_pixels,
        total_pixels: n_px as u64,
        max_channel_delta: max_delta,
        mean_abs_delta: mean_abs,
    }
}

fn downscale_rgba_bilinear(
    src: &[u8],
    sw: u32,
    sh: u32,
    max_dim: u32,
) -> (u32, u32, f64, Vec<u8>) {
    if sw == 0 || sh == 0 || (sw <= max_dim && sh <= max_dim) {
        return (sw, sh, 1.0, src.to_vec());
    }
    let scale = (max_dim as f64) / (sw.max(sh) as f64);
    let dw = ((sw as f64) * scale).round().max(1.0) as u32;
    let dh = ((sh as f64) * scale).round().max(1.0) as u32;
    let mut out = vec![0u8; (dw as usize) * (dh as usize) * 4];
    for dy in 0..dh {
        let sy = ((dy as f64 + 0.5) / scale - 0.5).clamp(0.0, (sh - 1) as f64);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - (y0 as f64);
        for dx in 0..dw {
            let sx = ((dx as f64 + 0.5) / scale - 0.5).clamp(0.0, (sw - 1) as f64);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - (x0 as f64);
            let i00 = ((y0 * sw + x0) * 4) as usize;
            let i10 = ((y0 * sw + x1) * 4) as usize;
            let i01 = ((y1 * sw + x0) * 4) as usize;
            let i11 = ((y1 * sw + x1) * 4) as usize;
            let dst = ((dy * dw + dx) * 4) as usize;
            for c in 0..4 {
                let top = src[i00 + c] as f64 * (1.0 - fx) + src[i10 + c] as f64 * fx;
                let bot = src[i01 + c] as f64 * (1.0 - fx) + src[i11 + c] as f64 * fx;
                out[dst + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    (dw, dh, scale, out)
}

fn parse_rect_arg(args: &Value, key: &str, doc_w: u32, doc_h: u32) -> Result<DirtyRect> {
    let val = args.get(key).ok_or_else(|| {
        crate::tools::err_detail!(InvalidArgument, "缺少参数 `{key}`（格式 {{x,y,w,h}} 或 [x,y,w,h]）")
    })?;
    let bbox = if val.is_object() {
        parse_bbox(val)?
    } else if let Some(arr) = val.as_array() {
        if arr.len() != 4 {
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                "`{key}` 数组必须包含 4 个数字 [x, y, w, h]"
            ));
        }
        let nums: Vec<f64> = arr
            .iter()
            .map(|v| v.as_f64())
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                crate::tools::err_detail!(InvalidArgument, "`{key}` 数组元素必须为数字")
            })?;
        Bbox::new(nums[0], nums[1], nums[2], nums[3])
    } else {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "`{key}` 必须为对象 {{x,y,w,h}} 或 4 元数组 [x,y,w,h]"
        ));
    };
    let rect = DirtyRect::clamp_from_bbox(bbox, doc_w, doc_h, 0.0);
    if rect.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "`{key}` 裁剪到画布 ({doc_w}×{doc_h}) 后为空区域"
        ));
    }
    Ok(rect)
}

/// 确定性逐步重放 `[from_atom..=to_atom]`，产出每步脏矩形与合成后补丁像素（zlib-rs 压缩）。
pub(crate) fn replay_dirty_patch_stream(
    store: &std::sync::Arc<dyn yanshi_core::BlobStore>,
    atoms: &[Atom],
    from_atom: u64,
    to_atom: u64,
    settings: crate::document::DocumentSettings,
    policy: KeyframePolicy,
) -> Result<(Vec<DirtyPatchStep>, (u32, u32, Vec<u8>))> {
    let scratch_id = format!("dirty_replay_{}", std::process::id());
    let mut scratch = Document::open(store.clone(), scratch_id, Vec::new(), settings)?;
    let mut steps: Vec<DirtyPatchStep> = Vec::new();
    let mut prev_size: (u32, u32) = (0, 0);
    let mut steps_since_kf: usize = 0;
    let mut accum_dirty_area: u64 = 0;

    for atom in atoms {
        if atom.seq > to_atom {
            break;
        }
        let atom_seq = atom.seq;
        let atom_ts = atom.timestamp;
        let atom_kind = atom.kind.as_str().to_owned();
        let committed = scratch.commit_segment_as(
            vec![atom.clone()],
            true,
            &mut CommitPhases::default(),
        )?;
        let (doc_w, doc_h) = (scratch.state().width, scratch.state().height);
        let size_changed = prev_size != (doc_w, doc_h);
        prev_size = (doc_w, doc_h);

        if atom_seq < from_atom || doc_w == 0 || doc_h == 0 {
            continue;
        }
        let seg_outcome = committed.atoms.first();
        if seg_outcome.is_some_and(|o| o.duplicate || o.error.is_some()) {
            continue;
        }
        let dirty_bbox = seg_outcome.and_then(|o| o.dirty_bbox);
        let (mut rect, mut reason) =
            classify_step_dirty(atom, dirty_bbox, doc_w, doc_h, size_changed);

        let full_area = (doc_w as u64).saturating_mul(doc_h as u64).max(1);
        let is_first = steps.is_empty();
        let hit_interval = steps_since_kf >= policy.interval_steps;
        let hit_area = steps_since_kf >= policy.min_steps_between_keyframes
            && ((accum_dirty_area + rect.area()) as f64) / (full_area as f64)
                >= policy.area_threshold_ratio;
        let is_keyframe = is_first || size_changed || hit_interval || hit_area;
        if is_keyframe {
            rect = DirtyRect::full(doc_w, doc_h);
            if !size_changed && !is_first {
                reason = "keyframe";
            }
            steps_since_kf = 0;
            accum_dirty_area = 0;
        } else {
            steps_since_kf += 1;
            accum_dirty_area = accum_dirty_area.saturating_add(rect.area());
        }

        let (rw, rh, rgba) = scratch.render_region_raw(rect.to_bbox())?;
        let actual_rect = DirtyRect {
            x: rect.x,
            y: rect.y,
            w: rw,
            h: rh,
        };
        let raw_bytes = rgba.len();
        let rgba_zlib = zlib_compress(&rgba)?;
        steps.push(DirtyPatchStep {
            atom_seq,
            timestamp_ms: atom_ts,
            kind: atom_kind,
            rect: actual_rect,
            reason: reason.to_owned(),
            is_keyframe,
            doc_w,
            doc_h,
            raw_bytes,
            rgba_zlib,
        });
    }

    let (fw, fh) = (scratch.state().width, scratch.state().height);
    let final_full = if fw > 0 && fh > 0 {
        scratch.render_region_raw(DirtyRect::full(fw, fh).to_bbox())?
    } else {
        (0, 0, Vec::new())
    };
    Ok((steps, final_full))
}

/// 从补丁序列按序贴合还原最终画布，用于一期逐像素正确性验证与离线消费。
pub(crate) fn reconstruct_canvas_from_patches(
    steps: &[DirtyPatchStep],
) -> Result<(u32, u32, Vec<u8>)> {
    let mut cur_w = 0u32;
    let mut cur_h = 0u32;
    let mut canvas: Vec<u8> = Vec::new();
    for step in steps {
        if step.doc_w != cur_w || step.doc_h != cur_h || canvas.is_empty() {
            cur_w = step.doc_w;
            cur_h = step.doc_h;
            canvas = vec![0u8; (cur_w as usize) * (cur_h as usize) * 4];
        }
        let rgba = zlib_decompress(&step.rgba_zlib, step.raw_bytes)?;
        paste_rgba_patch(&mut canvas, cur_w, step.rect, &rgba);
    }
    Ok((cur_w, cur_h, canvas))
}

/// 轻量扫描原子日志脏矩形（不编码补丁像素），用于 `observe_dirty` 与 `locate_dirty_atoms`。
fn scan_dirty_records(
    store: &std::sync::Arc<dyn yanshi_core::BlobStore>,
    atoms: &[Atom],
    from_atom: u64,
    to_atom: u64,
    settings: crate::document::DocumentSettings,
) -> Result<(Vec<DirtyAtomRecord>, Document)> {
    let scratch_id = format!("dirty_scan_{}", std::process::id());
    let mut scratch = Document::open(store.clone(), scratch_id, Vec::new(), settings)?;
    let mut records: Vec<DirtyAtomRecord> = Vec::new();
    let mut prev_size: (u32, u32) = (0, 0);

    for atom in atoms {
        if atom.seq > to_atom {
            break;
        }
        let committed = scratch.commit_segment_as(
            vec![atom.clone()],
            true,
            &mut CommitPhases::default(),
        )?;
        let (doc_w, doc_h) = (scratch.state().width, scratch.state().height);
        let size_changed = prev_size != (doc_w, doc_h);
        prev_size = (doc_w, doc_h);
        if atom.seq < from_atom || doc_w == 0 || doc_h == 0 {
            continue;
        }
        let seg_outcome = committed.atoms.first();
        if seg_outcome.is_some_and(|o| o.duplicate || o.error.is_some()) {
            continue;
        }
        let dirty_bbox = seg_outcome.and_then(|o| o.dirty_bbox);
        let (rect, reason) = classify_step_dirty(atom, dirty_bbox, doc_w, doc_h, size_changed);
        records.push(DirtyAtomRecord {
            atom_seq: atom.seq,
            timestamp_ms: atom.timestamp,
            kind: atom.kind.as_str().to_owned(),
            rect,
            reason: reason.to_owned(),
        });
    }
    Ok((records, scratch))
}

/// 三期：`observe_dirty` — 返回最近 N 步的脏矩形小图 + 坐标 + 原子序号（支持上下文外扩与载荷预算响亮截断）。
pub(super) fn read_observe_dirty(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let max_steps = optional_count(args, "max_steps")?.unwrap_or(10).clamp(1, 64) as usize;
    let context_pad_px = optional_count(args, "context_pad_px")?
        .unwrap_or(DEFAULT_CONTEXT_PAD_PX as u64)
        .min(512) as u32;
    let merge_recent = optional_bool(args, "merge_recent").unwrap_or(true);
    let max_dim_px = optional_count(args, "max_dim_px")?
        .unwrap_or(DEFAULT_MAX_DIM_PX as u64)
        .clamp(64, 2048) as u32;
    let max_payload_bytes = optional_count(args, "max_payload_bytes")?
        .unwrap_or(DEFAULT_MAX_PAYLOAD_BYTES as u64)
        .max(4096) as usize;

    let (head_seq, doc_w, doc_h, atoms, settings) = {
        let doc = open_doc(ctx)?;
        (
            doc.head_seq(),
            doc.state().width,
            doc.state().height,
            doc.log().iter().cloned().collect::<Vec<_>>(),
            doc.settings().clone(),
        )
    };
    let since_atom = optional_count(args, "since_atom")?
        .unwrap_or_else(|| head_seq.saturating_sub(max_steps as u64));
    let from_atom = since_atom.saturating_add(1);
    let store = ctx.workspace.store().clone();
    let (mut records, mut scratch) = scan_dirty_records(&store, &atoms, from_atom, head_seq, settings)?;

    // 只保留最近 max_steps 步
    if records.len() > max_steps {
        let drop_n = records.len() - max_steps;
        records.drain(0..drop_n);
    }

    let step_summaries: Vec<Value> = records
        .iter()
        .map(|r| {
            json!({
                "atom_seq": r.atom_seq,
                "timestamp_ms": r.timestamp_ms,
                "kind": r.kind,
                "dirty_rect": r.rect.to_json(),
                "reason": r.reason,
            })
        })
        .collect();

    let mut payload_bytes: usize = 0;
    let mut truncated = false;
    let mut truncated_steps: usize = 0;
    let mut truncation_reason: Option<String> = None;

    if records.is_empty() {
        return Ok(json!({
            "ok": true,
            "head_seq": head_seq,
            "since_atom": since_atom,
            "steps_count": 0,
            "canvas": {"w": doc_w, "h": doc_h},
            "merge_recent": merge_recent,
            "steps": [],
            "patches": [],
            "payload_bytes": 0,
            "truncated": false,
            "truncated_steps": 0,
            "truncation_reason": Value::Null,
        }));
    }

    let full_area = (doc_w as u64).saturating_mul(doc_h as u64).max(1) as f64;
    if merge_recent {
        let mut union_rect = records[0].rect;
        for r in &records[1..] {
            union_rect = union_rect.union(r.rect);
        }
        let ctx_rect = union_rect.expand(context_pad_px, doc_w, doc_h);
        let (rw, rh, rgba) = scratch.render_region_raw(ctx_rect.to_bbox())?;
        let (sw, sh, scale, scaled) = downscale_rgba_bilinear(&rgba, rw, rh, max_dim_px);
        let png = yanshi_render::png::encode_png(sw, sh, &scaled)
            .ok_or_else(|| crate::tools::err_detail!(PreconditionFailed, "observe_dirty PNG 编码失败"))?;
        let b64 = base64::encode(&png);
        payload_bytes = b64.len();
        let merged_patch = if payload_bytes > max_payload_bytes {
            truncated = true;
            truncated_steps = records.len();
            truncation_reason = Some(format!(
                "合并补丁 base64 字节数 ({payload_bytes}) 超过载荷上限 ({max_payload_bytes})，请调小 max_dim_px 或缩小 since_atom 区间"
            ));
            Value::Null
        } else {
            json!({
                "rect": ctx_rect.to_json(),
                "dirty_union_rect": union_rect.to_json(),
                "context_pad_px": context_pad_px,
                "width": sw,
                "height": sh,
                "scale": scale,
                "png_bytes": png.len(),
                "full_canvas_ratio": (ctx_rect.area() as f64) / full_area,
                "png_base64": b64,
            })
        };
        return Ok(json!({
            "ok": true,
            "head_seq": head_seq,
            "since_atom": since_atom,
            "steps_count": records.len(),
            "canvas": {"w": doc_w, "h": doc_h},
            "merge_recent": true,
            "merged_patch": merged_patch,
            "steps": step_summaries,
            "payload_bytes": payload_bytes,
            "truncated": truncated,
            "truncated_steps": truncated_steps,
            "truncation_reason": truncation_reason,
        }));
    }

    // Per-step patches (merge_recent = false)
    let mut patches: Vec<Value> = Vec::new();
    for (idx, r) in records.iter().enumerate() {
        let ctx_rect = r.rect.expand(context_pad_px, doc_w, doc_h);
        let (rw, rh, rgba) = scratch.render_region_raw(ctx_rect.to_bbox())?;
        let (sw, sh, scale, scaled) = downscale_rgba_bilinear(&rgba, rw, rh, max_dim_px);
        let png = yanshi_render::png::encode_png(sw, sh, &scaled)
            .ok_or_else(|| crate::tools::err_detail!(PreconditionFailed, "observe_dirty 单步 PNG 编码失败"))?;
        let b64 = base64::encode(&png);
        if payload_bytes + b64.len() > max_payload_bytes {
            truncated = true;
            truncated_steps = records.len().saturating_sub(idx);
            truncation_reason = Some(format!(
                "已达载荷上限 ({max_payload_bytes} 字节)，已返回 {} 步，截断剩余 {truncated_steps} 步",
                patches.len()
            ));
            break;
        }
        payload_bytes += b64.len();
        patches.push(json!({
            "atom_seq": r.atom_seq,
            "kind": r.kind,
            "reason": r.reason,
            "dirty_rect": r.rect.to_json(),
            "rect": ctx_rect.to_json(),
            "width": sw,
            "height": sh,
            "scale": scale,
            "png_bytes": png.len(),
            "png_base64": b64,
        }));
    }

    Ok(json!({
        "ok": true,
        "head_seq": head_seq,
        "since_atom": since_atom,
        "steps_count": records.len(),
        "canvas": {"w": doc_w, "h": doc_h},
        "merge_recent": false,
        "patches": patches,
        "steps": step_summaries,
        "payload_bytes": payload_bytes,
        "truncated": truncated,
        "truncated_steps": truncated_steps,
        "truncation_reason": truncation_reason,
    }))
}

/// 三期：`observe_region` — 任意时刻（`at_atom`）任意区域（`rect`）的局部观察，不全幅导出。
pub(super) fn read_observe_region(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let max_dim_px = optional_count(args, "max_dim_px")?
        .unwrap_or(DEFAULT_MAX_DIM_PX as u64)
        .clamp(64, 2048) as u32;
    let max_payload_bytes = optional_count(args, "max_payload_bytes")?
        .unwrap_or(DEFAULT_MAX_PAYLOAD_BYTES as u64)
        .max(4096) as usize;

    let (head_seq, doc_w, doc_h, atoms, settings) = {
        let doc = open_doc(ctx)?;
        (
            doc.head_seq(),
            doc.state().width,
            doc.state().height,
            doc.log().iter().cloned().collect::<Vec<_>>(),
            doc.settings().clone(),
        )
    };
    let at_atom = optional_count(args, "at_atom")?.unwrap_or(head_seq).min(head_seq);
    let rect = parse_rect_arg(args, "rect", doc_w, doc_h)?;

    let (rw, rh, rgba) = if at_atom >= head_seq {
        // 实时快路径：直接局部渲染当前文档，零重放开销
        ctx.workspace
            .render_region_raw_active(&ctx.doc_id, rect.to_bbox(), None)?
    } else {
        let store = ctx.workspace.store().clone();
        let (_, mut scratch) = scan_dirty_records(&store, &atoms, 1, at_atom, settings)?;
        scratch.render_region_raw(rect.to_bbox())?
    };

    let (sw, sh, scale, scaled) = downscale_rgba_bilinear(&rgba, rw, rh, max_dim_px);
    let png = yanshi_render::png::encode_png(sw, sh, &scaled)
        .ok_or_else(|| crate::tools::err_detail!(PreconditionFailed, "observe_region PNG 编码失败"))?;
    let b64 = base64::encode(&png);
    let payload_bytes = b64.len();
    let (truncated, truncation_reason, png_out) = if payload_bytes > max_payload_bytes {
        (
            true,
            Some(format!(
                "区域 PNG base64 ({payload_bytes}) 超过载荷上限 ({max_payload_bytes})，请调小 max_dim_px 或缩小 rect"
            )),
            Value::Null,
        )
    } else {
        (false, None, Value::String(b64))
    };

    Ok(json!({
        "ok": true,
        "at_atom": at_atom,
        "head_seq": head_seq,
        "rect": rect.to_json(),
        "width": sw,
        "height": sh,
        "scale": scale,
        "png_bytes": png.len(),
        "payload_bytes": payload_bytes,
        "png_base64": png_out,
        "truncated": truncated,
        "truncation_reason": truncation_reason,
    }))
}

/// 四期：`locate_dirty_atoms` — 给定坏区域反查相交原子列表，并支持与参考原子序号做逐像素脏区回归比对。
pub(super) fn read_locate_dirty_atoms(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let (head_seq, doc_w, doc_h, atoms, settings) = {
        let doc = open_doc(ctx)?;
        (
            doc.head_seq(),
            doc.state().width,
            doc.state().height,
            doc.log().iter().cloned().collect::<Vec<_>>(),
            doc.settings().clone(),
        )
    };
    let rect = parse_rect_arg(args, "rect", doc_w, doc_h)?;
    let from_atom = optional_count(args, "from_atom")?.unwrap_or(1).max(1);
    let to_atom = optional_count(args, "to_atom")?.unwrap_or(head_seq).min(head_seq);
    let compare_atom = optional_count(args, "compare_atom")?;
    let tolerance = optional_count(args, "tolerance")?.unwrap_or(0).min(255) as u8;

    let store = ctx.workspace.store().clone();
    let (records, mut scratch_to) = scan_dirty_records(&store, &atoms, from_atom, to_atom, settings.clone())?;
    let matching: Vec<Value> = records
        .iter()
        .filter_map(|r| {
            let inter = r.rect.intersect(rect);
            if inter.is_empty() {
                return None;
            }
            Some(json!({
                "atom_seq": r.atom_seq,
                "timestamp_ms": r.timestamp_ms,
                "kind": r.kind,
                "dirty_rect": r.rect.to_json(),
                "reason": r.reason,
                "intersect_area": inter.area(),
            }))
        })
        .collect();

    let regression = if let Some(cmp_seq) = compare_atom {
        let cmp_seq = cmp_seq.min(head_seq);
        let (_, mut scratch_cmp) = scan_dirty_records(&store, &atoms, 1, cmp_seq, settings)?;
        let (_, _, rgba_to) = scratch_to.render_region_raw(rect.to_bbox())?;
        let (_, _, rgba_cmp) = scratch_cmp.render_region_raw(rect.to_bbox())?;
        let stats = compute_rgba_diff(&rgba_cmp, &rgba_to);
        json!({
            "compare_atom": cmp_seq,
            "to_atom": to_atom,
            "tolerance": tolerance,
            "passed": stats.max_channel_delta <= tolerance,
            "diff_pixels": stats.diff_pixels,
            "total_pixels": stats.total_pixels,
            "max_channel_delta": stats.max_channel_delta,
            "mean_abs_delta": stats.mean_abs_delta,
        })
    } else {
        Value::Null
    };

    Ok(json!({
        "ok": true,
        "head_seq": head_seq,
        "from_atom": from_atom,
        "to_atom": to_atom,
        "rect": rect.to_json(),
        "total_scanned": records.len(),
        "matching_count": matching.len(),
        "matching_atoms": matching,
        "regression": regression,
    }))
}

/// 二期：`export_replay_package` — 导出确定性脏矩形补丁回放包（`.yanshi-replay`），支持逐像素正确性自检。
pub(super) fn write_export_replay_package(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let raw_path = require_str(args, "path")?;
    let out_path = guarded_output_path(ctx, &raw_path)?;
    let keyframe_interval = optional_count(args, "keyframe_interval")?
        .unwrap_or(DEFAULT_KEYFRAME_INTERVAL as u64)
        .max(1) as usize;
    let min_keyframe_steps = optional_count(args, "min_keyframe_steps")?
        .unwrap_or(DEFAULT_MIN_KEYFRAME_STEPS as u64)
        .max(1) as usize;
    let area_ratio = args.get("area_threshold_ratio").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.25, 4.0);
    let verify_pixel_exact = optional_bool(args, "verify_pixel_exact").unwrap_or(false);

    let (head_seq, doc_w, doc_h, atoms, settings) = {
        let doc = open_doc(ctx)?;
        (
            doc.head_seq(),
            doc.state().width,
            doc.state().height,
            doc.log().iter().cloned().collect::<Vec<_>>(),
            doc.settings().clone(),
        )
    };
    let from_atom = optional_count(args, "from_atom")?.unwrap_or(1).max(1);
    let to_atom = optional_count(args, "to_atom")?.unwrap_or(head_seq).min(head_seq);

    let policy = KeyframePolicy {
        interval_steps: keyframe_interval,
        area_threshold_ratio: area_ratio,
        min_steps_between_keyframes: min_keyframe_steps,
    };
    let store = ctx.workspace.store().clone();
    let (steps, final_full) =
        replay_dirty_patch_stream(&store, &atoms, from_atom, to_atom, settings, policy)?;

    let pixel_exact_check = if verify_pixel_exact && !steps.is_empty() {
        let (rw, rh, recon) = reconstruct_canvas_from_patches(&steps)?;
        let stats = compute_rgba_diff(&recon, &final_full.2);
        let exact = rw == final_full.0 && rh == final_full.1 && stats.diff_pixels == 0;
        Some(json!({
            "verified": exact,
            "diff_pixels": stats.diff_pixels,
            "max_channel_delta": stats.max_channel_delta,
        }))
    } else {
        None
    };

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("创建回放包目录失败：{e}")))?;
    }
    let mut guard = DeleteTargetOnFailure::new(Some(out_path.clone()));
    let file = std::fs::File::create(&out_path)
        .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("创建回放包文件失败：{e}")))?;
    let mut zip_w = zip::ZipWriter::new(file);
    let stored = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored);

    let mut manifest_steps: Vec<Value> = Vec::with_capacity(steps.len());
    let mut keyframe_count: usize = 0;
    let mut global_fallback_steps: usize = 0;
    let mut total_compressed_bytes: usize = 0;
    let mut total_raw_patch_bytes: usize = 0;

    for step in &steps {
        if step.is_keyframe {
            keyframe_count += 1;
        }
        if step.reason == "global" {
            global_fallback_steps += 1;
        }
        total_compressed_bytes += step.rgba_zlib.len();
        total_raw_patch_bytes += step.raw_bytes;

        let entry_name = format!("patches/seq_{:08}.rgba.zlib", step.atom_seq);
        zip_w
            .start_file(&entry_name, stored)
            .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("写入回放包条目失败：{e}")))?;
        zip_w
            .write_all(&step.rgba_zlib)
            .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("写入补丁数据失败：{e}")))?;

        manifest_steps.push(json!({
            "atom_seq": step.atom_seq,
            "timestamp_ms": step.timestamp_ms,
            "kind": step.kind,
            "rect": step.rect.to_json(),
            "reason": step.reason,
            "is_keyframe": step.is_keyframe,
            "doc_w": step.doc_w,
            "doc_h": step.doc_h,
            "raw_bytes": step.raw_bytes,
            "compressed_bytes": step.rgba_zlib.len(),
            "file": entry_name,
        }));
    }

    let manifest = json!({
        "format": "yanshi-dirty-replay-v1",
        "pixel_format": "RGBA8",
        "compression": "zlib-rs-fast",
        "canvas": {"w": doc_w, "h": doc_h},
        "from_atom": from_atom,
        "to_atom": to_atom,
        "keyframe_policy": {
            "interval_steps": keyframe_interval,
            "min_steps_between_keyframes": min_keyframe_steps,
            "area_threshold_ratio": area_ratio,
        },
        "steps": manifest_steps,
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("序列化 manifest 失败：{e}")))?;
    zip_w
        .start_file("manifest.json", stored)
        .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("写入 manifest 失败：{e}")))?;
    zip_w
        .write_all(&manifest_bytes)
        .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("写入 manifest 内容失败：{e}")))?;
    zip_w
        .finish()
        .map_err(|e| crate::tools::err_detail!(PreconditionFailed, format!("封装回放包失败：{e}")))?;
    guard.disarm();

    let file_bytes = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    let est_full_raw = (doc_w as u64)
        .saturating_mul(doc_h as u64)
        .saturating_mul(4)
        .saturating_mul(steps.len() as u64);
    let ratio = if file_bytes > 0 {
        (est_full_raw as f64) / (file_bytes as f64)
    } else {
        0.0
    };

    Ok(json!({
        "ok": true,
        "path": out_path.to_string_lossy(),
        "from_atom": from_atom,
        "to_atom": to_atom,
        "steps": steps.len(),
        "keyframes": keyframe_count,
        "global_fallback_steps": global_fallback_steps,
        "patch_compressed_bytes": total_compressed_bytes,
        "patch_raw_bytes": total_raw_patch_bytes,
        "package_bytes": file_bytes,
        "estimated_full_raw_bytes": est_full_raw,
        "vs_full_raw_ratio": (ratio * 10.0).round() / 10.0,
        "pixel_exact_check": pixel_exact_check,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use crate::document::DocumentSettings;
    use crate::service::Workspace;
    use crate::tools::{ToolContext, ToolRegistry};

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "yanshi_dirty_test_{tag}_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &std::path::Path { &self.0 }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn test_ws(tag: &str) -> (TempDirGuard, Workspace) {
        let dir = TempDirGuard::new(tag);
        let ws = Workspace::with_file_store(dir.path(), DocumentSettings::default()).unwrap();
        (dir, ws)
    }

    fn call(ws: &mut Workspace, doc_id: &str, tool: &str, args: Value) -> Value {
        let reg = ToolRegistry::full();
        let mut ctx = ToolContext::new(ws, doc_id.to_owned(), "test_agent".to_owned(), "sess".to_owned());
        let res = reg.call(&mut ctx, tool, &args);
        assert_eq!(res.get("ok"), Some(&json!(true)), "tool {tool} failed: {res}");
        res
    }

    #[test]
    fn dirty_patch_replay_matches_full_render_pixel_exact_and_deterministic() {
        let (_dir, mut ws) = test_ws("exact");
        let doc = "dirty_exact";
        call(&mut ws, doc, "new_document", json!({"width": 320, "height": 240, "background": {"r": 240, "g": 234, "b": 220, "a": 255}}));
        call(&mut ws, doc, "create_layer", json!({"layer_id": "L1", "name": "paint", "kind": "raster"}));
        // 1. Brush stroke
        call(&mut ws, doc, "draw_stroke", json!({
            "layer_id": "L1", "data": {"color": "#221E1A", "width": 12.0,
            "points": [[40.0, 40.0], [140.0, 90.0]]}
        }));
        // 2. Shape
        call(&mut ws, doc, "draw_shape", json!({
            "layer_id": "L1", "data": {"geometry": {"kind": "rect", "bbox": {"x": 180.0, "y": 110.0, "w": 80.0, "h": 60.0}},
            "fill": "#A84A32"}
        }));
        // 3. Another stroke + undo
        let s3 = call(&mut ws, doc, "draw_stroke", json!({
            "layer_id": "L1", "data": {"color": "#3A5F6F", "width": 18.0,
            "points": [[50.0, 180.0], [220.0, 200.0]]}
        }));
        let _ = s3;
        call(&mut ws, doc, "undo", json!({}));

        let (head, atoms, settings) = {
            let d = ws.document_mut(doc).unwrap();
            (d.head_seq(), d.log().iter().cloned().collect::<Vec<_>>(), d.settings().clone())
        };
        let store = ws.store().clone();
        let policy = KeyframePolicy {
            interval_steps: 256,
            area_threshold_ratio: 1.0,
            min_steps_between_keyframes: 16,
        };
        let (steps_a, full_a) =
            replay_dirty_patch_stream(&store, &atoms, 1, head, settings.clone(), policy).unwrap();
        let (steps_b, _) =
            replay_dirty_patch_stream(&store, &atoms, 1, head, settings, policy).unwrap();

        // 确定性：两次重放逐字节一致
        assert_eq!(steps_a.len(), steps_b.len());
        for (a, b) in steps_a.iter().zip(steps_b.iter()) {
            assert_eq!(a.atom_seq, b.atom_seq);
            assert_eq!(a.rect, b.rect);
            assert_eq!(a.reason, b.reason);
            assert_eq!(a.is_keyframe, b.is_keyframe);
            assert_eq!(a.rgba_zlib, b.rgba_zlib, "patch bytes must be deterministic");
        }

        // 正确性：补丁合成 == 全幅渲染，逐像素 0 误差
        let (rw, rh, recon) = reconstruct_canvas_from_patches(&steps_a).unwrap();
        assert_eq!((rw, rh), (full_a.0, full_a.1));
        let diff = compute_rgba_diff(&recon, &full_a.2);
        assert_eq!(diff.diff_pixels, 0, "reconstructed canvas must match full render pixel-for-pixel");
        assert_eq!(diff.max_channel_delta, 0);
    }

    #[test]
    fn observe_dirty_and_observe_region_and_locate_and_export_work_end_to_end() {
        let (dir, mut ws) = test_ws("e2e");
        let doc = "dirty_e2e";
        call(&mut ws, doc, "new_document", json!({"width": 400, "height": 300, "background": {"r": 240, "g": 234, "b": 220, "a": 255}}));
        call(&mut ws, doc, "create_layer", json!({"layer_id": "L1", "name": "paint", "kind": "raster"}));
        let pre_bad_head = ws.document_mut(doc).unwrap().head_seq();
        // Good stroke in top-left
        call(&mut ws, doc, "draw_stroke", json!({
            "layer_id": "L1", "data": {"color": "#202020", "width": 10.0,
            "points": [[30.0, 30.0], [90.0, 50.0]]}
        }));
        // Injected "bad" stroke in bottom-right
        call(&mut ws, doc, "draw_stroke", json!({
            "layer_id": "L1", "data": {"color": "#CC2222", "width": 14.0,
            "points": [[280.0, 210.0], [350.0, 250.0]]}
        }));
        let bad_seq = ws.document_mut(doc).unwrap().head_seq();

        // 1. observe_dirty (merged + context_pad_px)
        let obs = call(&mut ws, doc, "observe_dirty", json!({
            "since_atom": pre_bad_head, "max_steps": 5, "context_pad_px": 24, "merge_recent": true
        }));
        assert_eq!(obs["ok"], true);
        assert_eq!(obs["truncated"], false);
        assert!(obs["merged_patch"]["png_base64"].as_str().is_some_and(|s| !s.is_empty()));

        // 2. observe_dirty loud truncation when budget is tiny
        let obs_trunc = call(&mut ws, doc, "observe_dirty", json!({
            "since_atom": pre_bad_head, "max_steps": 5, "merge_recent": false, "max_payload_bytes": 4096
        }));
        assert_eq!(obs_trunc["ok"], true);
        if obs_trunc["truncated"] == true {
            assert!(obs_trunc["truncation_reason"].as_str().is_some());
        }

        // 3. observe_region at historical atom vs current atom
        let reg_hist = call(&mut ws, doc, "observe_region", json!({
            "rect": [260, 190, 120, 90], "at_atom": pre_bad_head
        }));
        assert_eq!(reg_hist["ok"], true);
        assert_eq!(reg_hist["at_atom"], pre_bad_head);

        // 4. locate_dirty_atoms pinpoints injected bad stroke + pixel diff > 0
        let loc = call(&mut ws, doc, "locate_dirty_atoms", json!({
            "rect": [260, 190, 120, 90], "compare_atom": pre_bad_head
        }));
        assert_eq!(loc["ok"], true);
        let matches = loc["matching_atoms"].as_array().unwrap();
        assert!(matches.iter().any(|m| m["atom_seq"] == bad_seq), "must locate exact bad stroke seq");
        assert!(loc["regression"]["diff_pixels"].as_u64().unwrap() > 0);
        assert_eq!(loc["regression"]["passed"], false);

        // 5. export_replay_package with pixel-exact verification
        let pkg_path = dir.path().join("exports").join("test.yanshi-replay");
        let exp = call(&mut ws, doc, "export_replay_package", json!({
            "path": pkg_path.to_string_lossy(),
            "verify_pixel_exact": true
        }));
        assert_eq!(exp["ok"], true);
        assert_eq!(exp["pixel_exact_check"]["verified"], true);
        assert!(pkg_path.exists());
    }
}
