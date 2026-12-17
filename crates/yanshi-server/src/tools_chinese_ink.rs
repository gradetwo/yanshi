//! 中国水墨画物理引擎扩展（单笔复合蘸墨、倾角中侧锋足迹、生宣湿墨渗化与破墨、多股笔毛开叉飞白、五墨预设、书法藏锋运笔与传统皴法）。
//!
//! 性能设计：
//! - `apply_chinese_ink_fused_rgba`：单趟融合 `ink_load` + 侧锋水滴足迹 + 多股笔毛开叉飞白，`nearest_station` 每像素仅算 1 次，大包围盒自动多线程并行；
//! - `apply_wet_ink_diffusion_rgba`：紧包围盒裁剪 + 一次性预计算宣纸纤维噪声缓存 + 多线程并行扩散；
//! - `LayerWetnessMap`：O(1) 懒衰减缩放因子（`global_scale`），避免 4K 网格逐笔全表扫描；
//! - `tight_crop_rgba_region`：落盘 CAS 前紧裁四周全透明边距，缩小存储与合成脏区。

use super::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use yanshi_core::Result;

const PARALLEL_PIXEL_THRESHOLD: usize = 16_384;

#[inline]
fn ink_worker_count(total_pixels: usize, rows: usize) -> usize {
    if total_pixels < PARALLEL_PIXEL_THRESHOLD || rows < 8 {
        return 1;
    }
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8))
        .unwrap_or(1)
        .min(rows / 4)
        .max(1)
}

// ---------------------------------------------------------------------------
// 1. 逐点倾角解析与重采样 (P0-2)
// ---------------------------------------------------------------------------

/// 解析 `points` 中每点的 `(tilt_x, tilt_y)`（`-1.0..=1.0`）。
///
/// 支持：
/// - 5 元组 `[x, y, pressure, tilt_x, tilt_y]`
/// - 6 元组 `[x, y, pressure, tilt_x, tilt_y, time_ms]`
/// - 对象 `{x, y, pressure, tilt_x, tilt_y}`
///
/// 若全部点均未提供倾角，返回 `Ok(None)`（回退到 `sensors.xtilt / ytilt`）。
pub(super) fn parse_brush_point_tilts(
    args: &Value,
    default_sensors: BrushSensors,
) -> Result<Option<Vec<(f32, f32)>>> {
    let Some(raw_points) = args.get("points").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut tilts = Vec::with_capacity(raw_points.len());
    let mut any_explicit = false;
    for (index, raw) in raw_points.iter().enumerate() {
        let (tx, ty) = if let Some(arr) = raw.as_array() {
            if arr.len() >= 5 {
                let tx = arr[3].as_f64().ok_or_else(|| {
                    err_detail!(
                        InvalidArgument,
                        format!("points[{index}][3] (tilt_x) 必须是 -1..1 的数字")
                    )
                })?;
                let ty = arr[4].as_f64().ok_or_else(|| {
                    err_detail!(
                        InvalidArgument,
                        format!("points[{index}][4] (tilt_y) 必须是 -1..1 的数字")
                    )
                })?;
                if !(-1.0..=1.0).contains(&tx) || !(-1.0..=1.0).contains(&ty) {
                    bail_invalid!(
                        "points[{index}] 的倾角 (tilt_x={tx}, tilt_y={ty}) 必须在 -1.0..=1.0"
                    );
                }
                any_explicit = true;
                (tx as f32, ty as f32)
            } else {
                (default_sensors.xtilt, default_sensors.ytilt)
            }
        } else if let Some(obj) = raw.as_object() {
            let tx_opt = obj
                .get("tilt_x")
                .or_else(|| obj.get("xtilt"))
                .and_then(Value::as_f64);
            let ty_opt = obj
                .get("tilt_y")
                .or_else(|| obj.get("ytilt"))
                .and_then(Value::as_f64);
            if tx_opt.is_some() || ty_opt.is_some() {
                let tx = tx_opt.unwrap_or(f64::from(default_sensors.xtilt));
                let ty = ty_opt.unwrap_or(f64::from(default_sensors.ytilt));
                if !(-1.0..=1.0).contains(&tx) || !(-1.0..=1.0).contains(&ty) {
                    bail_invalid!(
                        "points[{index}] 的倾角 (tilt_x={tx}, tilt_y={ty}) 必须在 -1.0..=1.0"
                    );
                }
                any_explicit = true;
                (tx as f32, ty as f32)
            } else {
                (default_sensors.xtilt, default_sensors.ytilt)
            }
        } else {
            (default_sensors.xtilt, default_sensors.ytilt)
        };
        tilts.push((tx, ty));
    }
    if any_explicit {
        Ok(Some(tilts))
    } else {
        Ok(None)
    }
}

/// 将逐点倾角数组按归一化索引线性重采样到目标长度（用于 smooth / densify / dwell / glaze 后对齐）。
pub(super) fn resample_tilts_to_len(tilts: &[(f32, f32)], target_len: usize) -> Vec<(f32, f32)> {
    if tilts.is_empty() || target_len == 0 {
        return Vec::new();
    }
    if tilts.len() == target_len {
        return tilts.to_vec();
    }
    if tilts.len() == 1 || target_len == 1 {
        return vec![tilts[0]; target_len];
    }
    let mut out = Vec::with_capacity(target_len);
    let last_src = (tilts.len() - 1) as f64;
    let last_dst = (target_len - 1) as f64;
    for i in 0..target_len {
        let pos = (i as f64 / last_dst) * last_src;
        let idx0 = (pos.floor() as usize).min(tilts.len() - 1);
        let idx1 = (idx0 + 1).min(tilts.len() - 1);
        let frac = (pos - idx0 as f64) as f32;
        let tx = tilts[idx0].0 + (tilts[idx1].0 - tilts[idx0].0) * frac;
        let ty = tilts[idx0].1 + (tilts[idx1].1 - tilts[idx0].1) * frac;
        out.push((tx, ty));
    }
    out
}

/// 解析 5/6 元组或对象点中的 `time_ms`（兼容原有 4 元组 `[x, y, pressure, time_ms]`）。
pub(super) fn extract_point_time_ms(item: &Value) -> Option<f64> {
    if let Some(arr) = item.as_array() {
        if arr.len() == 4 {
            arr.get(3).and_then(Value::as_f64)
        } else if arr.len() >= 6 {
            arr.get(5).and_then(Value::as_f64)
        } else {
            None
        }
    } else if let Some(obj) = item.as_object() {
        obj.get("time_ms")
            .or_else(|| obj.get("t"))
            .and_then(Value::as_f64)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// 2. P0-4: 笔刷实际边界扩展 + 紧裁剪（消除 64×64 裁切同时避免 CAS 膨胀）
// ---------------------------------------------------------------------------

fn setting_max_value(brush: &hokusai::Brush, setting: hokusai::BrushSetting) -> f64 {
    let sv = brush.get(setting);
    let mut max_val = f64::from(sv.base_value);
    for mapping in &sv.inputs {
        let curve_max = mapping
            .points
            .iter()
            .map(|(_, y)| f64::from(*y))
            .fold(0.0_f64, f64::max);
        max_val += curve_max;
    }
    max_val
}

/// 根据笔刷实际动态曲线计算安全外扩边距，消除 64×64 瓦片矩形裁切。
pub(super) fn brush_effective_padding(
    brush: &hokusai::Brush,
    size: Option<f64>,
    extra_pad_px: f64,
) -> f64 {
    let base_radius = size.map(|s| (s * 0.5).max(1.0)).unwrap_or_else(|| {
        let r = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
        if r.is_finite() && r > 0.0 {
            r
        } else {
            32.0
        }
    });

    let radius_log_boost = {
        let sv = brush.get(hokusai::BrushSetting::Radius);
        let curve_max: f64 = sv
            .inputs
            .iter()
            .map(|m| {
                m.points
                    .iter()
                    .map(|(_, y)| f64::from(*y))
                    .fold(0.0_f64, f64::max)
            })
            .sum();
        let by_rand = setting_max_value(brush, hokusai::BrushSetting::RadiusByRandom).max(0.0);
        (curve_max + by_rand * 2.0).clamp(0.0, 1.1)
    };
    let max_radius = base_radius * radius_log_boost.exp();

    let max_offset_random =
        setting_max_value(brush, hokusai::BrushSetting::OffsetByRandom).max(0.0);
    let max_offset_speed = setting_max_value(brush, hokusai::BrushSetting::OffsetBySpeed).max(0.0);
    let max_tracking_noise =
        setting_max_value(brush, hokusai::BrushSetting::TrackingNoise).max(0.0);
    let smudge_len = setting_max_value(brush, hokusai::BrushSetting::SmudgeLength).max(0.0);

    let min_pad = size.unwrap_or(128.0) * 0.5 + 4.0;
    // 无散射/随机半径放大且无额外水墨扩散余量时，严格沿用 size/2 + 4 经典包围盒（与 WASM 内核/重放口径一致）
    if extra_pad_px <= 0.0
        && max_offset_random <= 0.05
        && max_offset_speed <= 0.05
        && max_tracking_noise <= 0.05
        && radius_log_boost <= 0.05
    {
        return min_pad;
    }
    let scatter_pad =
        max_radius * (max_offset_random * 3.5 + max_offset_speed * 1.5 + max_tracking_noise * 2.0);
    let smudge_pad = (smudge_len * base_radius).min(64.0);
    let total = max_radius + scatter_pad + smudge_pad + extra_pad_px.max(0.0) + 8.0;

    total
        .max(min_pad)
        .min(base_radius * 8.0 + extra_pad_px.max(0.0) + 192.0)
}

/// 使用动态安全边距计算笔刷区域边界。
pub(super) fn brush_stroke_region_padded(
    points: &[(f64, f64, f64)],
    padding: f64,
) -> (i32, i32, i32, i32, usize, usize) {
    let mut min_x = f64::MAX;
    let mut min_y = f64::MAX;
    let mut max_x = f64::MIN;
    let mut max_y = f64::MIN;
    for (x, y, _) in points {
        min_x = min_x.min(*x);
        min_y = min_y.min(*y);
        max_x = max_x.max(*x);
        max_y = max_y.max(*y);
    }
    let pad = padding.max(4.0);
    let x0 = (min_x - pad).floor() as i32;
    let y0 = (min_y - pad).floor() as i32;
    let x1 = (max_x + pad).ceil() as i32;
    let y1 = (max_y + pad).ceil() as i32;
    let width = (x1 - x0).max(1) as usize;
    let height = (y1 - y0).max(1) as usize;
    (x0, y0, x1, y1, width, height)
}

/// 紧裁剪四周全透明边（保留 1px 安全余量），减小 CAS 写入体积与后续合成脏区。
/// 仅当可缩减面积达到 12% 以上时执行拷贝，避免无谓内存分配。
pub(super) fn tight_crop_rgba_region(
    rgba: Vec<u8>,
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
) -> (Vec<u8>, i32, i32, usize, usize) {
    if width < 4 || height < 4 || rgba.len() < width * height * 4 {
        return (rgba, x0, y0, width, height);
    }
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut any = false;
    for sy in 0..height {
        let row = &rgba[sy * width * 4..(sy + 1) * width * 4];
        let mut row_min = width;
        let mut row_max = 0usize;
        for sx in 0..width {
            if row[sx * 4 + 3] != 0 {
                if row_min == width {
                    row_min = sx;
                }
                row_max = sx;
            }
        }
        if row_min < width {
            any = true;
            min_x = min_x.min(row_min);
            max_x = max_x.max(row_max);
            min_y = min_y.min(sy);
            max_y = max_y.max(sy);
        }
    }
    if !any {
        return (rgba, x0, y0, width, height);
    }
    let cx0 = min_x.saturating_sub(1);
    let cy0 = min_y.saturating_sub(1);
    let cx1 = (max_x + 2).min(width);
    let cy1 = (max_y + 2).min(height);
    let cw = cx1 - cx0;
    let ch = cy1 - cy0;
    if cw * ch * 100 >= width * height * 88 {
        return (rgba, x0, y0, width, height);
    }
    let mut cropped = vec![0u8; cw * ch * 4];
    for sy in 0..ch {
        let src_start = ((cy0 + sy) * width + cx0) * 4;
        let dst_start = sy * cw * 4;
        cropped[dst_start..dst_start + cw * 4]
            .copy_from_slice(&rgba[src_start..src_start + cw * 4]);
    }
    (cropped, x0 + cx0 as i32, y0 + cy0 as i32, cw, ch)
}

// ---------------------------------------------------------------------------
// 3. 内部噪声与折线投影工具
// ---------------------------------------------------------------------------

#[inline]
fn ink_hash2d(x: i32, y: i32, seed: u64) -> f64 {
    let mut h = (x as i64 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (y as i64 as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)
        ^ seed.wrapping_mul(0x94d0_49bb_1331_11eb);
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 31;
    (h & 0x00ff_ffff) as f64 / 16_777_215.0
}

#[inline]
fn ink_value_noise(x: f64, y: f64, seed: u64) -> f64 {
    let xi = x.floor() as i32;
    let yi = y.floor() as i32;
    let xf = x - f64::from(xi);
    let yf = y - f64::from(yi);
    let u = xf * xf * (3.0 - 2.0 * xf);
    let v = yf * yf * (3.0 - 2.0 * yf);
    let n00 = ink_hash2d(xi, yi, seed);
    let n10 = ink_hash2d(xi + 1, yi, seed);
    let n01 = ink_hash2d(xi, yi + 1, seed);
    let n11 = ink_hash2d(xi + 1, yi + 1, seed);
    let nx0 = n00 + (n10 - n00) * u;
    let nx1 = n01 + (n11 - n01) * u;
    nx0 + (nx1 - nx0) * v
}

/// 宣纸各向异性长纤维噪声（返回 0..1）。
#[inline]
fn xuan_fiber_noise(doc_x: f64, doc_y: f64, anisotropy: f64, seed: u64) -> f64 {
    let a = anisotropy.clamp(0.0, 1.0);
    let scale_x = 0.08 / (1.0 + a * 2.2);
    let scale_y = 0.08 * (1.0 + a * 1.4);
    let n1 = ink_value_noise(doc_x * scale_x, doc_y * scale_y, seed ^ 0x41c6_4e6d);
    let rx = doc_x * 0.866 + doc_y * 0.5;
    let ry = -doc_x * 0.5 + doc_y * 0.866;
    let n2 = ink_value_noise(rx * scale_y * 1.3, ry * scale_x * 1.3, seed ^ 0x9e37_79b9);
    let fine = ink_value_noise(doc_x * 0.35, doc_y * 0.35, seed ^ 0x7f4a_7c15);
    (n1 * 0.50 + n2 * 0.35 + fine * 0.15).clamp(0.0, 1.0)
}

#[derive(Clone, Copy)]
struct StrokeStation {
    x: f64,
    y: f64,
    pressure: f64,
    t: f64,
    arc_px: f64,
    tx: f64,
    ty: f64,
    nx: f64,
    ny: f64,
    tilt_x: f64,
    tilt_y: f64,
    tilt_mag: f64,
    width_px: f64,
}

fn build_stroke_stations(
    points: &[(f64, f64, f64)],
    tilts: Option<&[(f32, f32)]>,
    widths: Option<&[f64]>,
    default_sensors: BrushSensors,
    max_stations: usize,
) -> Vec<StrokeStation> {
    if points.is_empty() {
        return Vec::new();
    }
    let mut cum = Vec::with_capacity(points.len());
    let mut total_len = 0.0_f64;
    cum.push(0.0_f64);
    for pair in points.windows(2) {
        let dx = pair[1].0 - pair[0].0;
        let dy = pair[1].1 - pair[0].1;
        total_len += (dx * dx + dy * dy).sqrt();
        cum.push(total_len);
    }
    let safe_total = total_len.max(1e-6);
    let count = points.len().min(max_stations.max(2));
    let mut out = Vec::with_capacity(count);
    for k in 0..count {
        let idx = if points.len() <= count {
            k
        } else {
            k * (points.len() - 1) / (count - 1)
        };
        let p = points[idx];
        let prev = points[idx.saturating_sub(1)];
        let next = points[(idx + 1).min(points.len() - 1)];
        let dx = next.0 - prev.0;
        let dy = next.1 - prev.1;
        let len = (dx * dx + dy * dy).sqrt();
        let (tx, ty) = if len > 1e-6 {
            (dx / len, dy / len)
        } else {
            (1.0, 0.0)
        };
        let (nx, ny) = (-ty, tx);
        let (tilt_x, tilt_y) = tilts
            .and_then(|arr| arr.get(idx).copied())
            .map(|(a, b)| (f64::from(a), f64::from(b)))
            .unwrap_or((
                f64::from(default_sensors.xtilt),
                f64::from(default_sensors.ytilt),
            ));
        let tilt_mag = (tilt_x * tilt_x + tilt_y * tilt_y).sqrt().min(1.0);
        out.push(StrokeStation {
            x: p.0,
            y: p.1,
            pressure: p.2.clamp(0.05, 1.0),
            t: (cum[idx] / safe_total).clamp(0.0, 1.0),
            arc_px: cum[idx],
            tx,
            ty,
            nx,
            ny,
            tilt_x,
            tilt_y,
            tilt_mag,
            width_px: widths.and_then(|w| w.get(idx).copied()).unwrap_or(0.0),
        });
    }
    out
}

#[derive(Clone, Copy)]
struct StrokeSegment {
    ax: f64,
    ay: f64,
    sx: f64,
    sy: f64,
    inv_len2: f64,
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

fn build_stroke_segments(stations: &[StrokeStation]) -> Vec<StrokeSegment> {
    if stations.len() < 2 {
        return Vec::new();
    }
    let mut segs = Vec::with_capacity(stations.len() - 1);
    for i in 0..stations.len() - 1 {
        let a = &stations[i];
        let b = &stations[i + 1];
        let sx = b.x - a.x;
        let sy = b.y - a.y;
        let len2 = sx * sx + sy * sy;
        segs.push(StrokeSegment {
            ax: a.x,
            ay: a.y,
            sx,
            sy,
            inv_len2: if len2 > 1e-9 { 1.0 / len2 } else { 0.0 },
            min_x: a.x.min(b.x),
            max_x: a.x.max(b.x),
            min_y: a.y.min(b.y),
            max_y: a.y.max(b.y),
        });
    }
    segs
}

#[inline]
fn nearest_station_fast(
    stations: &[StrokeStation],
    segments: &[StrokeSegment],
    doc_x: f64,
    doc_y: f64,
) -> StrokeStation {
    if segments.is_empty() {
        return stations[0];
    }
    let mut best_d2 = f64::INFINITY;
    let mut best_seg = 0usize;
    let mut best_u = 0.0_f64;
    for (i, seg) in segments.iter().enumerate() {
        // AABB 下界快速剪枝：远段直接跳过，避免无谓投影计算
        let dx_box = if doc_x < seg.min_x {
            seg.min_x - doc_x
        } else if doc_x > seg.max_x {
            doc_x - seg.max_x
        } else {
            0.0
        };
        let dy_box = if doc_y < seg.min_y {
            seg.min_y - doc_y
        } else if doc_y > seg.max_y {
            doc_y - seg.max_y
        } else {
            0.0
        };
        if dx_box * dx_box + dy_box * dy_box >= best_d2 {
            continue;
        }
        let u = if seg.inv_len2 > 0.0 {
            (((doc_x - seg.ax) * seg.sx + (doc_y - seg.ay) * seg.sy) * seg.inv_len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dx = doc_x - (seg.ax + seg.sx * u);
        let dy = doc_y - (seg.ay + seg.sy * u);
        let d2 = dx * dx + dy * dy;
        if d2 < best_d2 {
            best_d2 = d2;
            best_seg = i;
            best_u = u;
        }
    }
    let a = &stations[best_seg];
    let b = &stations[best_seg + 1];
    let u = best_u;
    let one_m_u = 1.0 - u;
    let raw_tx = a.tx * one_m_u + b.tx * u;
    let raw_ty = a.ty * one_m_u + b.ty * u;
    let tlen = (raw_tx * raw_tx + raw_ty * raw_ty).sqrt();
    let (tx, ty) = if tlen > 1e-6 {
        let inv = 1.0 / tlen;
        (raw_tx * inv, raw_ty * inv)
    } else {
        (a.tx, a.ty)
    };
    let (nx, ny) = (-ty, tx);
    let tilt_x = a.tilt_x * one_m_u + b.tilt_x * u;
    let tilt_y = a.tilt_y * one_m_u + b.tilt_y * u;
    let tilt_mag = (tilt_x * tilt_x + tilt_y * tilt_y).sqrt().min(1.0);
    StrokeStation {
        x: a.x + (b.x - a.x) * u,
        y: a.y + (b.y - a.y) * u,
        pressure: a.pressure * one_m_u + b.pressure * u,
        t: a.t * one_m_u + b.t * u,
        arc_px: a.arc_px + (b.arc_px - a.arc_px) * u,
        tx,
        ty,
        nx,
        ny,
        tilt_x,
        tilt_y,
        tilt_mag,
        width_px: a.width_px + (b.width_px - a.width_px) * u,
    }
}

// ---------------------------------------------------------------------------
// 4. P0-1 / P0-2 / P0-4 配置解析与单趟并行融合内核
// ---------------------------------------------------------------------------

pub(super) struct InkLoadConfig {
    pub(super) tip_rgb: [f64; 3],
    pub(super) belly_rgb: [f64; 3],
    pub(super) lateral_blend: f64,
    pub(super) longitudinal_dry_shift: f64,
    pub(super) direction: String,
    pub(super) pigment_mix: bool,
}

pub(super) struct BristleSplitConfig {
    pub(super) count: usize,
    pub(super) split: f64,
    pub(super) dry_threshold: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DabProfile {
    Round,
    Teardrop,
    Almond,
}

impl DabProfile {
    pub(super) fn parse(raw: Option<&str>) -> Result<Self> {
        let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::Round);
        };
        match s.to_ascii_lowercase().as_str() {
            "round" | "圆" | "默认" => Ok(Self::Round),
            "teardrop" | "水滴" | "点厾" => Ok(Self::Teardrop),
            "almond" | "杏仁" | "兰叶" | "竹叶" => Ok(Self::Almond),
            other => Err(err_detail!(
                InvalidArgument,
                format!("未知 dab_profile「{other}」⇒ 可用：round（默认）/ teardrop（水滴点厾）/ almond（杏仁兰叶）")
            )),
        }
    }

    /// 预计算 257 点横向包络表（热循环内零 powf / sin 开销）。
    fn build_lut(self) -> Option<[f64; 257]> {
        match self {
            Self::Round => None,
            Self::Teardrop => {
                // w(t) = t^0.45 * (1 - t)^0.22，归一化到最大值为 1.0（前端尖锐、后端丰满圆润）
                let mut lut = [0.0_f64; 257];
                let mut max_v = 1e-6_f64;
                for (i, slot) in lut.iter_mut().enumerate() {
                    let t = i as f64 / 256.0;
                    let v = if t <= 0.0 || t >= 1.0 {
                        0.0
                    } else {
                        t.powf(0.45) * (1.0 - t).powf(0.22)
                    };
                    *slot = v;
                    if v > max_v {
                        max_v = v;
                    }
                }
                for slot in &mut lut {
                    *slot = (*slot / max_v).clamp(0.0, 1.0);
                }
                Some(lut)
            }
            Self::Almond => {
                // w(t) = sin(pi * t)^0.55（两头尖锐、中腹饱满）
                let mut lut = [0.0_f64; 257];
                for (i, slot) in lut.iter_mut().enumerate() {
                    let t = i as f64 / 256.0;
                    let s = (std::f64::consts::PI * t).sin().max(0.0);
                    *slot = s.powf(0.55).clamp(0.0, 1.0);
                }
                Some(lut)
            }
        }
    }
}

/// 五墨快捷预设（焦 / 浓 / 重 / 淡 / 清）→ `(推荐色 Value, 默认不透明度建议, 默认耗墨建议)`。
pub(super) fn resolve_ink_tone_preset(tone: &str) -> Result<(Value, f64, f64)> {
    match tone.trim().to_ascii_lowercase().as_str() {
        "jiao" | "焦" | "焦墨" => Ok((json!("#0C0D0E"), 0.98, 0.25)),
        "nong" | "浓" | "浓墨" => Ok((json!("#1B1D1F"), 0.92, 0.15)),
        "zhong" | "重" | "重墨" => Ok((json!("#3F4346"), 0.80, 0.10)),
        "dan" | "淡" | "淡墨" => Ok((json!("#7B8082"), 0.56, 0.06)),
        "qing" | "清" | "清墨" => Ok((json!("#B3B8B6"), 0.36, 0.04)),
        other => Err(err_detail!(
            InvalidArgument,
            format!(
                "未知 ink_tone「{other}」⇒ 可用：jiao（焦墨）/ nong（浓墨）/ zhong（重墨）/ dan（淡墨）/ qing（清墨）"
            )
        )),
    }
}

pub(super) fn parse_ink_load_config(
    args: &Value,
    color_space: Option<yanshi_render::color::ColorSpace>,
) -> Result<Option<InkLoadConfig>> {
    let raw = args
        .get("ink_load")
        .or_else(|| args.get("color_gradient"))
        .filter(|v| !v.is_null());
    let Some(val) = raw else {
        return Ok(None);
    };
    let obj = val.as_object().ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "ink_load / color_gradient 须为对象：{tip_color, belly_color, lateral_blend?, longitudinal_dry_shift?}"
        )
    })?;
    let tip_val = obj.get("tip_color").ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "ink_load 缺少 tip_color（笔尖色，如 \"#111111\"）"
        )
    })?;
    let belly_val = obj.get("belly_color").ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "ink_load 缺少 belly_color（笔肚色，如 \"#8A8D8A\"）"
        )
    })?;
    let tip_norm = super::tools_chinese_ink_ext::normalize_chinese_color_value(tip_val).0;
    let tip_bytes = brush_color_to_srgb_bytes_with_space(&tip_norm, color_space)?;
    let belly_norm = super::tools_chinese_ink_ext::normalize_chinese_color_value(belly_val).0;
    let belly_bytes = brush_color_to_srgb_bytes_with_space(&belly_norm, color_space)?;
    let lateral_blend = obj
        .get("lateral_blend")
        .and_then(Value::as_f64)
        .unwrap_or(0.75)
        .clamp(0.0, 1.0);
    let longitudinal_dry_shift = obj
        .get("longitudinal_dry_shift")
        .and_then(Value::as_f64)
        .unwrap_or(0.35)
        .clamp(0.0, 1.0);
    let direction = obj
        .get("direction")
        .and_then(Value::as_str)
        .unwrap_or("auto")
        .to_ascii_lowercase();
    if !matches!(direction.as_str(), "auto" | "left" | "right" | "tilt") {
        bail_invalid!(
            "ink_load.direction 只支持 auto / left / right / tilt（收到「{direction}」）"
        );
    }
    Ok(Some(InkLoadConfig {
        tip_rgb: [
            f64::from(tip_bytes[0]),
            f64::from(tip_bytes[1]),
            f64::from(tip_bytes[2]),
        ],
        belly_rgb: [
            f64::from(belly_bytes[0]),
            f64::from(belly_bytes[1]),
            f64::from(belly_bytes[2]),
        ],
        lateral_blend,
        longitudinal_dry_shift,
        direction,
        pigment_mix: obj
            .get("pigment_mix")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                args.get("color_mixing")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.eq_ignore_ascii_case("pigment"))
            }),
    }))
}

pub(super) fn parse_bristle_split_config(
    args: &Value,
    brush_name: &str,
    depletion: f64,
    longitudinal_dry_shift: f64,
) -> Result<Option<BristleSplitConfig>> {
    if let Some(val) = args.get("bristle_split").filter(|v| !v.is_null()) {
        if let Some(b) = val.as_bool() {
            return Ok(b.then_some(BristleSplitConfig {
                count: 8,
                split: 0.72,
                dry_threshold: 0.22,
            }));
        }
        if let Some(n) = val.as_f64() {
            let s = n.clamp(0.0, 1.0);
            return Ok((s > 0.0).then_some(BristleSplitConfig {
                count: 8,
                split: s,
                dry_threshold: 0.20,
            }));
        }
        if let Some(obj) = val.as_object() {
            let count = obj
                .get("count")
                .and_then(Value::as_u64)
                .unwrap_or(8)
                .clamp(5, 12) as usize;
            let split = obj
                .get("split")
                .and_then(Value::as_f64)
                .unwrap_or(0.75)
                .clamp(0.0, 1.0);
            let dry_threshold = obj
                .get("dry_threshold")
                .and_then(Value::as_f64)
                .unwrap_or(0.20)
                .clamp(0.0, 0.95);
            return Ok((split > 0.0).then_some(BristleSplitConfig {
                count,
                split,
                dry_threshold,
            }));
        }
        bail_invalid!(
            "bristle_split 须为布尔、0..1 数值或对象 {{count: 5..12, split: 0..1, dry_threshold?: 0..1}}"
        );
    }

    let lower = brush_name.to_ascii_lowercase();
    if lower.contains("kubi") || lower.contains("feibai") {
        return Ok(Some(BristleSplitConfig {
            count: 9,
            split: (0.68 + depletion * 0.28).clamp(0.55, 0.96),
            dry_threshold: 0.12,
        }));
    }
    if longitudinal_dry_shift >= 0.45 && depletion >= 0.35 {
        return Ok(Some(BristleSplitConfig {
            count: 7,
            split: (depletion * longitudinal_dry_shift).clamp(0.25, 0.85),
            dry_threshold: 0.35,
        }));
    }
    Ok(None)
}

/// 单趟并行融合执行：
/// 1) P0-1 单笔横向双色蘸墨（`ink_load`）
/// 2) P0-2 侧锋倾角非对称水滴足迹
/// 3) P0-4 多股笔毛开叉飞白（`bristle_split`）
///
/// 每非透明像素仅查一次 `nearest_station`，大包围盒自动按行分片多线程并行。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_chinese_ink_fused_rgba(
    rgba: &mut [u8],
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    points: &[(f64, f64, f64)],
    tilts: Option<&[(f32, f32)]>,
    widths: Option<&[f64]>,
    sensors: BrushSensors,
    radius_px: f64,
    depletion: f64,
    ink_load: Option<&InkLoadConfig>,
    bristle_split: Option<&BristleSplitConfig>,
    dab_profile: DabProfile,
    seed: u64,
) {
    if points.is_empty() || width == 0 || height == 0 {
        return;
    }
    let has_tilt = tilts
        .is_some_and(|arr| arr.iter().any(|(tx, ty)| tx * tx + ty * ty > 0.08 * 0.08))
        || (sensors.xtilt * sensors.xtilt + sensors.ytilt * sensors.ytilt > 0.08 * 0.08);
    let do_bristle = bristle_split.is_some_and(|b| b.split > 0.0) && points.len() >= 2;
    let dab_lut = dab_profile.build_lut();
    if ink_load.is_none() && !has_tilt && !do_bristle && dab_lut.is_none() {
        return;
    }

    #[derive(Clone, Copy)]
    enum InkLoadDir {
        Left,
        Right,
        Tilt,
        Auto,
    }
    #[derive(Clone, Copy)]
    struct PreparedInkLoad {
        dir: InkLoadDir,
        tip_rgb: [f64; 3],
        belly_delta: [f64; 3],
        edge0: f64,
        inv_edge_span: f64,
        lateral_blend: f64,
        longitudinal_dry_shift: f64,
        km_grad: Option<super::tools_chinese_ink_ext::KubelkaMunkGradient>,
    }

    let prepared_ink = ink_load.map(|cfg| {
        let half_span = (0.12 + 0.48 * cfg.lateral_blend).clamp(0.08, 0.5);
        let edge0 = (0.5 - half_span).clamp(0.0, 0.49);
        let edge1 = (0.5 + half_span).clamp(0.51, 1.0);
        let dir = match cfg.direction.as_str() {
            "left" => InkLoadDir::Left,
            "right" => InkLoadDir::Right,
            "tilt" => InkLoadDir::Tilt,
            _ => InkLoadDir::Auto,
        };
        let km_grad = if cfg.pigment_mix {
            Some(super::tools_chinese_ink_ext::KubelkaMunkGradient::new(
                [
                    cfg.tip_rgb[0].round().clamp(0.0, 255.0) as u8,
                    cfg.tip_rgb[1].round().clamp(0.0, 255.0) as u8,
                    cfg.tip_rgb[2].round().clamp(0.0, 255.0) as u8,
                ],
                [
                    cfg.belly_rgb[0].round().clamp(0.0, 255.0) as u8,
                    cfg.belly_rgb[1].round().clamp(0.0, 255.0) as u8,
                    cfg.belly_rgb[2].round().clamp(0.0, 255.0) as u8,
                ],
            ))
        } else {
            None
        };
        PreparedInkLoad {
            dir,
            tip_rgb: cfg.tip_rgb,
            belly_delta: [
                cfg.belly_rgb[0] - cfg.tip_rgb[0],
                cfg.belly_rgb[1] - cfg.tip_rgb[1],
                cfg.belly_rgb[2] - cfg.tip_rgb[2],
            ],
            edge0,
            inv_edge_span: 1.0 / (edge1 - edge0),
            lateral_blend: cfg.lateral_blend,
            longitudinal_dry_shift: cfg.longitudinal_dry_shift,
            km_grad,
        }
    });

    let stations = build_stroke_stations(points, tilts, widths, sensors, 56);
    let segments = build_stroke_segments(&stations);
    let r_base = radius_px.max(2.0);
    let row_bytes = width * 4;
    let workers = ink_worker_count(width * height, height);

    let process_band = |band: &mut [u8], start_row: usize| {
        let rows_in_band = band.len() / row_bytes;
        for local_y in 0..rows_in_band {
            let sy = start_row + local_y;
            let doc_y = f64::from(y0 + sy as i32);
            let row = &mut band[local_y * row_bytes..(local_y + 1) * row_bytes];
            for sx in 0..width {
                let idx = sx * 4;
                let a_raw = row[idx + 3];
                if a_raw == 0 {
                    continue;
                }
                let doc_x = f64::from(x0 + sx as i32);
                let st = nearest_station_fast(&stations, &segments, doc_x, doc_y);
                let vx = doc_x - st.x;
                let vy = doc_y - st.y;
                // P0-2：与新版 1:10 尖锋压力曲线对齐（优先使用逐点显式 width_px，否则用非线性 p^1.5 映射）
                let local_r = if st.width_px > 0.5 {
                    (st.width_px * 0.5).max(1.0)
                } else {
                    let p = st.pressure.clamp(0.0, 1.0);
                    (r_base * (0.08 + 0.92 * p * p.sqrt())).max(1.2)
                };
                let inv_local_r = 1.0 / local_r;
                let mut af = f64::from(a_raw) * (1.0 / 255.0);

                // P1-1：非对称点厾/按笔水滴/杏仁足迹包络裁剪（预计算 LUT 零 powf）
                if let Some(ref lut) = dab_lut {
                    let lut_idx = ((st.t.clamp(0.0, 1.0) * 256.0).round() as usize).min(256);
                    let env_w = lut[lut_idx];
                    let u_lat = (vx * st.nx + vy * st.ny).abs() * inv_local_r;
                    let soft = 0.14;
                    if u_lat > env_w {
                        let edge_t = ((u_lat - env_w) / soft).clamp(0.0, 1.0);
                        af *= 1.0 - edge_t * edge_t * (3.0 - 2.0 * edge_t);
                    }
                    if af <= 0.002 {
                        row[idx] = 0;
                        row[idx + 1] = 0;
                        row[idx + 2] = 0;
                        row[idx + 3] = 0;
                        continue;
                    }
                }

                // 1) P0-1: 横向双色蘸墨 + 纵向耗墨过渡（零 powf + 预计算 KM 渐变）
                if let Some(cfg) = prepared_ink {
                    let (ax, ay) = match cfg.dir {
                        InkLoadDir::Left => (st.nx, st.ny),
                        InkLoadDir::Right => (-st.nx, -st.ny),
                        InkLoadDir::Tilt if st.tilt_mag > 0.05 => {
                            let inv = 1.0 / st.tilt_mag;
                            (st.tilt_x * inv, st.tilt_y * inv)
                        }
                        _ => {
                            if st.tilt_mag > 0.08 {
                                let inv = 1.0 / st.tilt_mag;
                                (st.tilt_x * inv, st.tilt_y * inv)
                            } else {
                                (st.nx, st.ny)
                            }
                        }
                    };
                    let raw_u = ((vx * ax + vy * ay) * inv_local_r).clamp(-1.0, 1.0);
                    let fiber =
                        (xuan_fiber_noise(doc_x, doc_y, 0.5, seed ^ 0x1357_9bdf) - 0.5) * 0.16;
                    let u01 = ((raw_u * 0.5 + 0.5) + fiber).clamp(0.0, 1.0);
                    let w_raw = ((u01 - cfg.edge0) * cfg.inv_edge_span).clamp(0.0, 1.0);
                    let mut mix_t = w_raw * w_raw * (3.0 - 2.0 * w_raw);
                    let t_sqrt = st.t.max(0.0).sqrt();
                    let t_125 = st.t * t_sqrt.sqrt();
                    let long_shift = cfg.longitudinal_dry_shift * t_125 * 0.65;
                    mix_t = (mix_t + long_shift * (1.0 - mix_t)).clamp(0.0, 1.0);

                    if let Some(km_grad) = cfg.km_grad {
                        let km = km_grad.sample(mix_t as f32);
                        row[idx] = km[0];
                        row[idx + 1] = km[1];
                        row[idx + 2] = km[2];
                    } else {
                        row[idx] = (cfg.tip_rgb[0] + cfg.belly_delta[0] * mix_t)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        row[idx + 1] = (cfg.tip_rgb[1] + cfg.belly_delta[1] * mix_t)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        row[idx + 2] = (cfg.tip_rgb[2] + cfg.belly_delta[2] * mix_t)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    }

                    let belly_alpha_mul = 1.0 - mix_t * 0.18 * cfg.lateral_blend;
                    let tail_alpha_mul = 1.0 - cfg.longitudinal_dry_shift * (st.t * t_sqrt) * 0.28;
                    af *= belly_alpha_mul * tail_alpha_mul;
                }

                // 2) P0-2: 侧锋非对称水滴 / 圆锥足迹（低压提笔出锋时同步衰减侧锋展宽）
                let tilt_taper = if st.pressure < 0.18 {
                    (st.pressure / 0.18).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let eff_tilt_mag = st.tilt_mag * tilt_taper;
                if has_tilt && eff_tilt_mag > 0.08 {
                    let inv_tm = 1.0 / st.tilt_mag;
                    let ax = st.tilt_x * inv_tm;
                    let ay = st.tilt_y * inv_tm;
                    let u = (vx * ax + vy * ay) * inv_local_r;
                    af = if u < 0.0 {
                        let sharp_limit = (0.72 - 0.25 * eff_tilt_mag).max(0.25);
                        let dist_tip = (-u / sharp_limit).clamp(0.0, 1.5);
                        if dist_tip > 1.0 {
                            af * (1.0 - (dist_tip - 1.0) * 2.4).clamp(0.0, 1.0)
                        } else {
                            (af * (1.0 + 0.15 * eff_tilt_mag)).min(1.0)
                        }
                    } else {
                        let bu = (u / (1.05 + 0.35 * eff_tilt_mag)).max(0.0);
                        let belly_falloff =
                            (1.0 - (bu * bu.sqrt()) * 0.42 * eff_tilt_mag).clamp(0.18, 1.0);
                        af * belly_falloff
                    };
                }

                // 3) P0-4: 多股笔毛开叉飞白 (Multi-Bristle Rake)
                if do_bristle && af > 0.004 {
                    if let Some(bcfg) = bristle_split {
                        let r_br = local_r.max(3.0);
                        let u = ((vx * st.nx + vy * st.ny) / r_br).clamp(-1.2, 1.2);
                        let s_along = st.arc_px + (vx * st.tx + vy * st.ty);
                        let pressure_dry = (1.0 - st.pressure).clamp(0.0, 1.0) * 0.45;
                        let progress_dry = st.t * (0.35 + 0.65 * depletion);
                        let u_abs = u.abs();
                        let edge_dry = (u_abs * u_abs.sqrt()) * 0.25;
                        let dryness = ((progress_dry + pressure_dry + edge_dry
                            - bcfg.dry_threshold)
                            / (1.0 - bcfg.dry_threshold).max(0.1))
                        .clamp(0.0, 1.0)
                            * bcfg.split;
                        if dryness > 0.02 {
                            // 多频 2D 非周期笔毫聚散噪声：打破机械等距五线谱，形成粗细错落的天然飞白
                            let bristles = bcfg.count.clamp(5, 12) as f64;
                            let entry_solid = ((st.t - 0.06) / 0.16).clamp(0.0, 1.0);
                            let eff_dry = dryness * (0.28 + 0.72 * entry_solid);
                            // 低频横向聚散扭曲（相邻笔毫自然并股/分叉）
                            let clump_warp = (ink_value_noise(
                                u * bristles * 0.32,
                                s_along * 0.0085,
                                seed ^ 0x243f_6a88,
                            ) - 0.5)
                                * 1.35;
                            let lat = u * bristles * 0.78 + clump_warp;
                            // 粗笔毫主股（不均匀宽窄）
                            let coarse_strand =
                                ink_value_noise(lat * 0.65, s_along * 0.007, seed ^ 0x85a3_08d3);
                            // 细笔毫分丝（高频随机聚散）
                            let fine_strand =
                                ink_value_noise(lat * 1.55, s_along * 0.019, seed ^ 0x517c_c1b7);
                            // 沿行笔方向的干笔断续（避免拉出僵直长铁轨）
                            let streak_break =
                                ink_value_noise(lat * 0.9, s_along * 0.055, seed ^ 0x9e37_79b9);
                            let paper = xuan_fiber_noise(doc_x, doc_y, 0.75, seed ^ 0x1319_8a2e);
                            let strand_density = coarse_strand * 0.44
                                + fine_strand * 0.28
                                + streak_break * 0.14
                                + paper * 0.14;
                            let threshold = (eff_dry * 0.86 + 0.06).clamp(0.05, 0.92);
                            let mask = if strand_density < threshold {
                                let gap = (strand_density / threshold.max(1e-4)).clamp(0.0, 1.0);
                                (gap * gap * gap * 0.12).clamp(0.0, 1.0)
                            } else {
                                let soft = ((strand_density - threshold)
                                    / (1.0 - threshold).max(0.08))
                                .clamp(0.0, 1.0);
                                (0.62 + 0.38 * soft.sqrt()).clamp(0.0, 1.0)
                            };
                            af *= mask;
                        }
                    }
                }

                let new_a = (af * 255.0).round().clamp(0.0, 255.0) as u8;
                row[idx + 3] = new_a;
                if new_a == 0 {
                    row[idx] = 0;
                    row[idx + 1] = 0;
                    row[idx + 2] = 0;
                }
            }
        }
    };

    if workers <= 1 {
        process_band(rgba, 0);
    } else {
        let rows_per_chunk = height.div_ceil(workers);
        let chunk_bytes = rows_per_chunk * row_bytes;
        std::thread::scope(|s| {
            for (chunk_idx, band) in rgba.chunks_mut(chunk_bytes).enumerate() {
                let start_row = chunk_idx * rows_per_chunk;
                s.spawn(move || process_band(band, start_row));
            }
        });
    }
}

// ---------------------------------------------------------------------------
// 5. P0-3: 生宣湿墨渗化、水痕与趁湿破墨 (紧包围盒 + 预计算噪声 + O(1) 湿度衰减 + 并行)
// ---------------------------------------------------------------------------

#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaperType {
    XuanRaw,
    XuanSemi,
    XuanSized,
}

impl PaperType {
    pub(super) fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "xuan_raw" | "raw_xuan" | "生宣" => Ok(Self::XuanRaw),
            "xuan_semi" | "semi_xuan" | "半生熟" | "半熟宣" => Ok(Self::XuanSemi),
            "xuan_sized" | "sized_xuan" | "熟宣" => Ok(Self::XuanSized),
            other => Err(err_detail!(
                InvalidArgument,
                format!("未知 paper_type「{other}」⇒ 可用：xuan_raw（生宣）/ xuan_semi（半生熟）/ xuan_sized（熟宣）")
            )),
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::XuanRaw => "xuan_raw",
            Self::XuanSemi => "xuan_semi",
            Self::XuanSized => "xuan_sized",
        }
    }

    fn absorbency_scale(self) -> (f64, f64, f64) {
        match self {
            Self::XuanRaw => (1.0, 1.0, 0.72),
            Self::XuanSemi => (0.55, 0.70, 0.45),
            Self::XuanSized => (0.12, 0.25, 0.15),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PoMoMode {
    Auto,
    NongPoDan,
    DanPoNong,
    ShuiPoMo,
    ZhuangShui,
    ZhuangFen,
    JiMo,
}

impl PoMoMode {
    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "nong_po_dan" | "浓破淡" => Ok(Self::NongPoDan),
            "dan_po_nong" | "淡破浓" => Ok(Self::DanPoNong),
            "shui_po_mo" | "水破墨" => Ok(Self::ShuiPoMo),
            "zhuang_shui" | "撞水" => Ok(Self::ZhuangShui),
            "zhuang_fen" | "撞粉" => Ok(Self::ZhuangFen),
            "ji_mo" | "积墨" => Ok(Self::JiMo),
            other => Err(err_detail!(
                InvalidArgument,
                format!("未知 po_mo「{other}」⇒ 可用：auto / nong_po_dan（浓破淡）/ dan_po_nong（淡破浓）/ shui_po_mo（水破墨）/ zhuang_shui（撞水）/ zhuang_fen（撞粉）/ ji_mo（积墨）")
            )),
        }
    }
}

pub(super) struct WetInkConfig {
    pub(super) _paper_type: PaperType,
    pub(super) water: f64,
    pub(super) bleed_radius_px: f64,
    pub(super) edge_darkening: f64,
    pub(super) fiber_anisotropy: f64,
    pub(super) core_preserve: f64,
    pub(super) po_mo: PoMoMode,
}

pub(super) fn resolve_paper_type(
    ctx: &ToolContext<'_>,
    args: &Value,
    layer_id: &str,
) -> Result<Option<PaperType>> {
    if let Some(raw) = optional_str(args, "paper_type") {
        return Ok(Some(PaperType::parse(&raw)?));
    }
    if let Some(doc) = ctx.workspace.document(&ctx.doc_id) {
        let state = doc.state();
        if let Some(raw) = state
            .layers
            .get(layer_id)
            .and_then(|l| l.metadata.get("paper_type"))
            .and_then(Value::as_str)
        {
            return Ok(Some(PaperType::parse(raw)?));
        }
    }
    Ok(None)
}

pub(super) fn parse_wet_ink_config(
    ctx: &ToolContext<'_>,
    args: &Value,
    layer_id: &str,
) -> Result<Option<WetInkConfig>> {
    let paper_opt = resolve_paper_type(ctx, args, layer_id)?;
    let paper_type = paper_opt.unwrap_or(PaperType::XuanRaw);
    let (bleed_mul, edge_mul, default_aniso) = paper_type.absorbency_scale();

    let Some(raw) = args.get("wet_ink").filter(|v| !v.is_null()) else {
        if let Some(po_mo_str) = optional_str(args, "po_mo") {
            let po_mo = PoMoMode::parse(&po_mo_str)?;
            return Ok(Some(WetInkConfig {
                _paper_type: paper_type,
                water: 0.72,
                bleed_radius_px: (8.0 * bleed_mul).clamp(1.0, 24.0),
                edge_darkening: 0.32 * edge_mul,
                fiber_anisotropy: default_aniso,
                core_preserve: 0.72,
                po_mo,
            }));
        }
        return Ok(None);
    };

    if let Some(b) = raw.as_bool() {
        return Ok(b.then_some(WetInkConfig {
            _paper_type: paper_type,
            water: 0.70,
            bleed_radius_px: (8.0 * bleed_mul).clamp(1.0, 24.0),
            edge_darkening: 0.30 * edge_mul,
            fiber_anisotropy: default_aniso,
            core_preserve: 0.72,
            po_mo: PoMoMode::Auto,
        }));
    }

    let obj = raw.as_object().ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "wet_ink 须为布尔或对象 {{water, bleed_radius_px, edge_darkening, fiber_anisotropy, po_mo?}}"
        )
    })?;
    let water = obj
        .get("water")
        .and_then(Value::as_f64)
        .unwrap_or(0.68)
        .clamp(0.0, 1.0);
    if water <= 0.0 {
        return Ok(None);
    }
    let bleed_radius_px = obj
        .get("bleed_radius_px")
        .and_then(Value::as_f64)
        .unwrap_or(8.0 * bleed_mul)
        .clamp(0.0, 32.0);
    let edge_darkening = obj
        .get("edge_darkening")
        .and_then(Value::as_f64)
        .unwrap_or(0.32 * edge_mul)
        .clamp(0.0, 1.0);
    let fiber_anisotropy = obj
        .get("fiber_anisotropy")
        .and_then(Value::as_f64)
        .unwrap_or(default_aniso)
        .clamp(0.0, 1.0);
    let core_preserve = obj
        .get("core_preserve")
        .and_then(Value::as_f64)
        .unwrap_or(0.72)
        .clamp(0.0, 1.0);
    let po_mo = match obj
        .get("po_mo")
        .and_then(Value::as_str)
        .or_else(|| args.get("po_mo").and_then(Value::as_str))
    {
        Some(s) => PoMoMode::parse(s)?,
        None => PoMoMode::Auto,
    };
    Ok(Some(WetInkConfig {
        _paper_type: paper_type,
        water,
        bleed_radius_px: (bleed_radius_px * bleed_mul.max(0.25)).clamp(0.0, 32.0),
        edge_darkening,
        fiber_anisotropy,
        core_preserve,
        po_mo,
    }))
}

const WETNESS_SCALE: usize = 4;
const MAX_WETNESS_LAYERS: usize = 16;

struct LayerWetnessMap {
    grid_w: usize,
    grid_h: usize,
    cells: Vec<f32>,
    /// O(1) 懒衰减缩放因子：避免每笔全表遍历 51.8 万个 4K 网格单元。
    global_scale: f32,
    stamp: u64,
}

impl LayerWetnessMap {
    fn new(doc_w: u32, doc_h: u32, stamp: u64) -> Self {
        let grid_w = (doc_w as usize).div_ceil(WETNESS_SCALE).max(1);
        let grid_h = (doc_h as usize).div_ceil(WETNESS_SCALE).max(1);
        Self {
            grid_w,
            grid_h,
            cells: vec![0.0_f32; grid_w * grid_h],
            global_scale: 1.0,
            stamp,
        }
    }

    /// O(1) 衰减：仅当缩放因子低于 1e-4 时执行一次重归一化（约每 60 笔一次）。
    fn decay(&mut self, factor: f32) {
        self.global_scale *= factor;
        if self.global_scale < 1e-4 {
            let s = self.global_scale;
            for v in &mut self.cells {
                let scaled = *v * s;
                *v = if scaled < 0.01 { 0.0 } else { scaled };
            }
            self.global_scale = 1.0;
        }
    }

    #[inline]
    fn sample(&self, doc_x: i32, doc_y: i32) -> f32 {
        if doc_x < 0 || doc_y < 0 {
            return 0.0;
        }
        let gx = (doc_x as usize / WETNESS_SCALE).min(self.grid_w - 1);
        let gy = (doc_y as usize / WETNESS_SCALE).min(self.grid_h - 1);
        (self.cells[gy * self.grid_w + gx] * self.global_scale).clamp(0.0, 1.0)
    }

    #[inline]
    fn deposit(&mut self, doc_x: i32, doc_y: i32, wetness: f32) {
        if doc_x < 0 || doc_y < 0 {
            return;
        }
        let gx = (doc_x as usize / WETNESS_SCALE).min(self.grid_w - 1);
        let gy = (doc_y as usize / WETNESS_SCALE).min(self.grid_h - 1);
        let stored = (wetness.clamp(0.0, 1.0)) / self.global_scale.max(1e-6);
        let cell = &mut self.cells[gy * self.grid_w + gx];
        if stored > *cell {
            *cell = stored;
        }
    }
}

#[derive(Clone)]
struct WetnessSnapshot {
    seq: u64,
    grid_w: usize,
    grid_h: usize,
    global_scale: f32,
    sparse_cells: Vec<(u32, f32)>,
}

struct WetnessRegistry {
    maps: HashMap<(String, String), LayerWetnessMap>,
    history: HashMap<(String, String), Vec<WetnessSnapshot>>,
    clock: u64,
}

static WETNESS_REGISTRY: OnceLock<Mutex<WetnessRegistry>> = OnceLock::new();

fn wetness_registry() -> &'static Mutex<WetnessRegistry> {
    WETNESS_REGISTRY.get_or_init(|| {
        Mutex::new(WetnessRegistry {
            maps: HashMap::new(),
            history: HashMap::new(),
            clock: 0,
        })
    })
}

/// 烘干指定图层的湿度场（用于传统**积墨**干后叠画）。
pub(super) fn clear_layer_wetness(doc_id: &str, layer_id: &str) {
    if let Ok(mut reg) = wetness_registry().lock() {
        reg.maps.remove(&(doc_id.to_owned(), layer_id.to_owned()));
    }
}

/// 执行毫秒级生宣湿墨毛细渗化、纤维各向异性边缘、水痕沉积与趁湿破墨（`wetness_map`）。
///
/// 性能优化：
/// 1. 仅在非透明紧包围盒外扩 `margin` 的有效子矩形上计算；
/// 2. 迭代前一次性预计算宣纸纤维噪声缓存 `fiber_cache`（零重复噪声计算）；
/// 3. 迭代与写回均支持 `std::thread::scope` 按行多线程并行。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_wet_ink_diffusion_rgba(
    doc_id: &str,
    layer_id: &str,
    doc_w: u32,
    doc_h: u32,
    rgba: &mut [u8],
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    cfg: &WetInkConfig,
    seed: u64,
) -> (usize, usize) {
    if width < 3 || height < 3 || doc_w == 0 || doc_h == 0 {
        return (0, 0);
    }

    // 1. 寻找非透明紧包围盒，避免在四周空白边距上空跑扩散迭代
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut any_ink = false;
    for sy in 0..height {
        let row_off = sy * width * 4;
        for sx in 0..width {
            if rgba[row_off + sx * 4 + 3] != 0 {
                any_ink = true;
                min_x = min_x.min(sx);
                max_x = max_x.max(sx);
                min_y = min_y.min(sy);
                max_y = max_y.max(sy);
            }
        }
    }
    if !any_ink {
        return (0, 0);
    }

    let base_iters = ((cfg.bleed_radius_px * cfg.water) / 2.2)
        .round()
        .clamp(1.0, 10.0) as usize;
    let margin = (cfg.bleed_radius_px.ceil() as usize + base_iters * 2 + 8).min(64);
    let rx0 = min_x.saturating_sub(margin);
    let ry0 = min_y.saturating_sub(margin);
    let rx1 = (max_x + margin + 1).min(width);
    let ry1 = (max_y + margin + 1).min(height);
    let rw = rx1 - rx0;
    let rh = ry1 - ry0;
    if rw < 3 || rh < 3 {
        return (0, 0);
    }
    let sub_n = rw * rh;
    let sub_x0 = x0 + rx0 as i32;
    let sub_y0 = y0 + ry0 as i32;

    // 2. 读取子矩形内已有湿度场（O(1) 衰减）
    let mut existing_wet = vec![0.0_f32; sub_n];
    let mut wet_overlap_pixels = 0usize;
    if cfg.po_mo != PoMoMode::JiMo {
        if let Ok(mut reg) = wetness_registry().lock() {
            let key = (doc_id.to_owned(), layer_id.to_owned());
            if let Some(map) = reg.maps.get_mut(&key) {
                map.decay(0.86);
                for sy in 0..rh {
                    let dy = sub_y0 + sy as i32;
                    let src_row = (ry0 + sy) * width;
                    for sx in 0..rw {
                        let w = map.sample(sub_x0 + sx as i32, dy);
                        existing_wet[sy * rw + sx] = w;
                        if w > 0.08 && rgba[(src_row + rx0 + sx) * 4 + 3] > 0 {
                            wet_overlap_pixels += 1;
                        }
                    }
                }
            }
        }
    }

    // 3. 拷贝子矩形预乘浮点缓冲 + 原始清晰内核备份 + 一次性预计算内核保护权重与宣纸纤维噪声（并行）
    let mut orig_alpha = vec![0u8; sub_n];
    let mut orig_core_rgba = vec![[0u8; 4]; sub_n];
    let mut core_w_cache = vec![0.0_f32; sub_n];
    let mut buf = vec![[0.0_f32; 4]; sub_n];
    let mut tmp = vec![[0.0_f32; 4]; sub_n];
    let mut fiber_cache = vec![0.0_f32; sub_n];
    for sy in 0..rh {
        let src_row = (ry0 + sy) * width;
        for sx in 0..rw {
            let dst_i = sy * rw + sx;
            let src_i = (src_row + rx0 + sx) * 4;
            let a_u8 = rgba[src_i + 3];
            orig_alpha[dst_i] = a_u8;
            if a_u8 != 0 {
                orig_core_rgba[dst_i] = [rgba[src_i], rgba[src_i + 1], rgba[src_i + 2], a_u8];
                let a = f32::from(a_u8) * (1.0 / 255.0);
                // a^1.5 近似 a^1.4，预计算一次零 powf
                core_w_cache[dst_i] = a * a.sqrt();
                buf[dst_i] = [
                    (f32::from(rgba[src_i]) * (1.0 / 255.0)) * a,
                    (f32::from(rgba[src_i + 1]) * (1.0 / 255.0)) * a,
                    (f32::from(rgba[src_i + 2]) * (1.0 / 255.0)) * a,
                    a,
                ];
            }
        }
    }

    let workers = ink_worker_count(sub_n, rh);
    let fiber_aniso = cfg.fiber_anisotropy;
    if workers <= 1 {
        for sy in 0..rh {
            let doc_y = f64::from(sub_y0 + sy as i32);
            for sx in 0..rw {
                fiber_cache[sy * rw + sx] =
                    xuan_fiber_noise(f64::from(sub_x0 + sx as i32), doc_y, fiber_aniso, seed)
                        as f32;
            }
        }
    } else {
        let rows_per = rh.div_ceil(workers);
        std::thread::scope(|s| {
            for (ci, chunk) in fiber_cache.chunks_mut(rows_per * rw).enumerate() {
                let start_y = ci * rows_per;
                s.spawn(move || {
                    let local_rows = chunk.len() / rw;
                    for ly in 0..local_rows {
                        let doc_y = f64::from(sub_y0 + (start_y + ly) as i32);
                        let row = &mut chunk[ly * rw..(ly + 1) * rw];
                        for (sx, slot) in row.iter_mut().enumerate() {
                            *slot = xuan_fiber_noise(
                                f64::from(sub_x0 + sx as i32),
                                doc_y,
                                fiber_aniso,
                                seed,
                            ) as f32;
                        }
                    }
                });
            }
        });
    }

    // 4. 多轮各向异性毛细渗化（零重复噪声计算 + 并行行更新）
    let in_wet_merge = wet_overlap_pixels > 0 && cfg.po_mo != PoMoMode::JiMo;
    let strong_pomo_bloom =
        in_wet_merge && matches!(cfg.po_mo, PoMoMode::NongPoDan | PoMoMode::Auto);
    let extra_high_water = ((cfg.water - 0.70).max(0.0) * 20.0).round() as usize;
    let iters = if strong_pomo_bloom {
        (base_iters * 2 + 6 + extra_high_water).min(24)
    } else if in_wet_merge {
        (base_iters + 5 + extra_high_water / 2).min(18)
    } else {
        (base_iters + extra_high_water / 2).min(14)
    };
    let aniso = cfg.fiber_anisotropy as f32;
    let water_f = cfg.water as f32;
    let core_preserve = cfg.core_preserve as f32;
    let po_mo = cfg.po_mo;
    let step_rate = (0.30 + 0.38 * water_f).clamp(0.20, 0.68);

    for iter in 0..iters {
        let buf_ref: &[[f32; 4]] = &buf;
        let fiber_ref: &[f32] = &fiber_cache;
        let wet_ref: &[f32] = &existing_wet;
        let orig_ref: &[u8] = &orig_alpha;
        let core_w_ref: &[f32] = &core_w_cache;

        let step_band = |dst_band: &mut [[f32; 4]], start_y: usize| {
            let local_rows = dst_band.len() / rw;
            for ly in 0..local_rows {
                let sy = start_y + ly;
                let y_up = sy.saturating_sub(1);
                let y_dn = (sy + 1).min(rh - 1);
                let dst_row = &mut dst_band[ly * rw..(ly + 1) * rw];
                for sx in 0..rw {
                    let idx = sy * rw + sx;
                    let center = buf_ref[idx];
                    let x_lt = sx.saturating_sub(1);
                    let x_rt = (sx + 1).min(rw - 1);

                    let n_lt = buf_ref[sy * rw + x_lt];
                    let n_rt = buf_ref[sy * rw + x_rt];
                    let n_up = buf_ref[y_up * rw + sx];
                    let n_dn = buf_ref[y_dn * rw + sx];

                    if center[3] <= 1e-4
                        && n_lt[3] <= 1e-4
                        && n_rt[3] <= 1e-4
                        && n_up[3] <= 1e-4
                        && n_dn[3] <= 1e-4
                    {
                        dst_row[sx] = [0.0; 4];
                        continue;
                    }

                    let fiber = fiber_ref[idx];
                    let wet_here = wet_ref[idx];
                    // 强化宣纸纤维导流差异 + P0-1 锐核保护（非破墨重叠加区抑制内核热传导，保墨骨清脆不发糊）
                    let fiber_drive = (fiber * fiber * (3.0 - 2.0 * fiber)).clamp(0.0, 1.0);
                    let mut local_rate = step_rate * (0.22 + (1.35 + 0.45 * aniso) * fiber_drive);
                    if !strong_pomo_bloom && core_preserve > 0.01 {
                        local_rate *= (1.0 - core_preserve * 0.80 * core_w_ref[idx]).max(0.06);
                    }
                    if in_wet_merge {
                        let hw_boost = (water_f - 0.70).max(0.0) * 1.4;
                        if wet_here > 0.14 {
                            // 浓破淡命中湿润区：water>0.7 时进一步放大向湿区外围的羽化晕开幅度
                            let bloom_mul = if strong_pomo_bloom {
                                1.65 + 1.25 * wet_here + hw_boost
                            } else {
                                1.25 + 0.80 * wet_here + hw_boost * 0.6
                            };
                            local_rate = (local_rate * bloom_mul).min(0.94);
                        } else if wet_here > 0.05 {
                            local_rate =
                                (local_rate * (1.10 + 0.55 * wet_here + hw_boost * 0.5)).min(0.86);
                        } else if orig_ref[idx] == 0 && iter >= 2 {
                            local_rate *= 0.08;
                        }
                    } else if orig_ref[idx] == 0 && fiber < 0.34 + 0.20 * (1.0 - water_f) {
                        local_rate *= 0.09;
                    }

                    let wx = (1.0 + aniso * 1.45 * (fiber - 0.38)).max(0.25);
                    let wy = (1.0 - aniso * 0.55 * (fiber - 0.38)).max(0.25);
                    let inv_w_sum = 0.5 / (wx + wy);
                    let push = if po_mo == PoMoMode::ShuiPoMo && wet_here > 0.15 {
                        0.88
                    } else {
                        1.0
                    };
                    let keep = 1.0 - local_rate;
                    let mut out_px = [0.0_f32; 4];
                    for c in 0..4 {
                        let avg = (wx * (n_lt[c] + n_rt[c]) + wy * (n_up[c] + n_dn[c])) * inv_w_sum;
                        out_px[c] = (center[c] * keep + avg * local_rate) * push;
                    }
                    dst_row[sx] = out_px;
                }
            }
        };

        if workers <= 1 {
            step_band(&mut tmp, 0);
        } else {
            let rows_per = rh.div_ceil(workers);
            std::thread::scope(|s| {
                for (ci, chunk) in tmp.chunks_mut(rows_per * rw).enumerate() {
                    let start_y = ci * rows_per;
                    s.spawn(move || step_band(chunk, start_y));
                }
            });
        }
        std::mem::swap(&mut buf, &mut tmp);
    }

    // 5. 多线程并行写回子矩形 + P0-1 锐核回融 + 生宣绒边 + P0-3 淡墨水痕暗边（3px 梯度 + 等值带峰值响应）
    let edge_strength = cfg.edge_darkening as f32;
    let buf_ref: &[[f32; 4]] = &buf;
    let fiber_ref: &[f32] = &fiber_cache;
    let wet_ref: &[f32] = &existing_wet;
    let orig_a_ref: &[u8] = &orig_alpha;
    let orig_core_ref: &[[u8; 4]] = &orig_core_rgba;
    let core_w_ref: &[f32] = &core_w_cache;

    let write_band = |dst_rows: &mut [u8], start_sy: usize| -> usize {
        let local_rows = dst_rows.len() / (width * 4);
        let mut local_diffused = 0usize;
        for ly in 0..local_rows {
            let sy = start_sy + ly;
            let row_slice = &mut dst_rows[ly * width * 4..(ly + 1) * width * 4];
            for sx in 0..rw {
                let idx = sy * rw + sx;
                let dst_off = (rx0 + sx) * 4;
                let p = buf_ref[idx];
                let mut a = p[3].clamp(0.0, 1.0);
                if a < 0.006 {
                    row_slice[dst_off] = 0;
                    row_slice[dst_off + 1] = 0;
                    row_slice[dst_off + 2] = 0;
                    row_slice[dst_off + 3] = 0;
                    continue;
                }
                let inv_a = 1.0 / a;
                let mut r = (p[0] * inv_a).clamp(0.0, 1.0);
                let mut g = (p[1] * inv_a).clamp(0.0, 1.0);
                let mut b = (p[2] * inv_a).clamp(0.0, 1.0);

                // P0-1 锐核回融：对原始实心笔触内核保留清晰的墨骨与横向 ink_load 浓淡对比
                let oa_u8 = orig_a_ref[idx];
                if !strong_pomo_bloom && core_preserve > 0.01 && oa_u8 >= 48 {
                    let orig_px = orig_core_ref[idx];
                    let orig_a = f32::from(oa_u8) * (1.0 / 255.0);
                    let preserve = (core_preserve * 0.72 * core_w_ref[idx]).clamp(0.0, 0.85);
                    let inv_p = 1.0 - preserve;
                    r = r * inv_p + (f32::from(orig_px[0]) * (1.0 / 255.0)) * preserve;
                    g = g * inv_p + (f32::from(orig_px[1]) * (1.0 / 255.0)) * preserve;
                    b = b * inv_p + (f32::from(orig_px[2]) * (1.0 / 255.0)) * preserve;
                    a = (a * inv_p + orig_a * preserve).clamp(0.0, 1.0);
                }

                // 生宣绒边毛刺调制：在半透明扩散外缘按纸纤维噪声切出微观绒毛，消除均匀喷枪感
                let fiber_here = fiber_ref[idx];
                if aniso > 0.08 && oa_u8 < 180 && a < 0.62 {
                    let edge_zone = ((0.62 - a) / 0.62).clamp(0.0, 1.0);
                    let barb = ink_value_noise(
                        f64::from(sub_x0 + sx as i32) * 0.42,
                        f64::from(sub_y0 + sy as i32) * 0.42,
                        seed ^ 0x7171_3333,
                    ) as f32;
                    let fuzz = (fiber_here * 0.65 + barb * 0.35 - 0.45) * aniso * edge_zone;
                    a = (a + fuzz * 0.54).clamp(0.0, 1.0);
                    if a < 0.012 {
                        row_slice[dst_off] = 0;
                        row_slice[dst_off + 1] = 0;
                        row_slice[dst_off + 2] = 0;
                        row_slice[dst_off + 3] = 0;
                        continue;
                    }
                }

                // P0-3 毛细边缘水痕暗边（5px 邻域梯度：内部平涂 grad≈0 自动豁免，外缘过渡带同步析出色素聚集与墨色微沉）
                if edge_strength > 0.01 && a > 0.12 {
                    let x_lt = sx.saturating_sub(5);
                    let x_rt = (sx + 5).min(rw - 1);
                    let y_up = sy.saturating_sub(5);
                    let y_dn = (sy + 5).min(rh - 1);
                    let min_nb = buf_ref[sy * rw + x_lt][3]
                        .min(buf_ref[sy * rw + x_rt][3])
                        .min(buf_ref[y_up * rw + sx][3])
                        .min(buf_ref[y_dn * rw + sx][3]);
                    let grad = (a - min_nb).clamp(0.0, 1.0);
                    if grad > 0.025 {
                        // 淡墨笔触叠点后 alpha 常接近 0.85..1.0，按 5px 邻域梯度驱动毛细边沿水痕环，
                        // 使 edge_darkening=0.35 时于纸面形成 10–18 灰阶清雅水痕
                        let iso_band = (a / 0.40).clamp(0.25, 1.0);
                        let rel_grad = (grad / a.max(0.20)).clamp(0.0, 1.0);
                        let pool = ((grad * 2.4 + rel_grad * 0.60)
                            * edge_strength
                            * iso_band
                            * (0.82 + 0.36 * fiber_here))
                            .clamp(0.0, 0.78);
                        let darken = (1.0 - pool * 0.56).clamp(0.30, 1.0);
                        r *= darken;
                        g *= darken;
                        b *= darken;
                        a = (a + pool * 0.52).min(1.0);
                    }
                }

                if po_mo == PoMoMode::DanPoNong && wet_ref[idx] > 0.12 {
                    let lift = 0.08 * wet_ref[idx];
                    r = (r + lift).min(1.0);
                    g = (g + lift).min(1.0);
                    b = (b + lift).min(1.0);
                }

                if oa_u8 == 0 && a > 0.01 {
                    local_diffused += 1;
                }
                row_slice[dst_off] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
                row_slice[dst_off + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
                row_slice[dst_off + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
                row_slice[dst_off + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
        local_diffused
    };

    let sub_rgba = &mut rgba[ry0 * width * 4..(ry0 + rh) * width * 4];
    let diffused_pixels = if workers <= 1 {
        write_band(sub_rgba, 0)
    } else {
        let rows_per = rh.div_ceil(workers);
        std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(workers);
            for (ci, band) in sub_rgba.chunks_mut(rows_per * width * 4).enumerate() {
                let start_sy = ci * rows_per;
                handles.push(s.spawn(move || write_band(band, start_sy)));
            }
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or(0))
                .sum::<usize>()
        })
    };

    // 6. 仅更新子矩形内的图层湿度场
    if let Ok(mut reg) = wetness_registry().lock() {
        reg.clock = reg.clock.wrapping_add(1);
        let now = reg.clock;
        let key = (doc_id.to_owned(), layer_id.to_owned());
        if !reg.maps.contains_key(&key) && reg.maps.len() >= MAX_WETNESS_LAYERS {
            if let Some(oldest_key) = reg
                .maps
                .iter()
                .min_by_key(|(_, m)| m.stamp)
                .map(|(k, _)| k.clone())
            {
                reg.maps.remove(&oldest_key);
            }
        }
        let map = reg
            .maps
            .entry(key)
            .or_insert_with(|| LayerWetnessMap::new(doc_w, doc_h, now));
        map.stamp = now;
        for sy in (0..rh).step_by(2) {
            let dy = sub_y0 + sy as i32;
            let dst_row = (ry0 + sy) * width;
            for sx in (0..rw).step_by(2) {
                let a = f32::from(rgba[(dst_row + rx0 + sx) * 4 + 3]) / 255.0;
                if a > 0.05 {
                    map.deposit(sub_x0 + sx as i32, dy, (a * water_f).clamp(0.0, 1.0));
                }
            }
        }
    }

    (wet_overlap_pixels, diffused_pixels)
}

// ---------------------------------------------------------------------------
// 6. 扩展功能：书法运笔动态（起笔藏锋/露锋、收笔回锋/出锋）
// ---------------------------------------------------------------------------

pub(super) fn apply_calligraphy_dynamics(
    points: &mut Vec<(f64, f64, f64)>,
    tilts: &mut Option<Vec<(f32, f32)>>,
    mode: &str,
) -> Result<()> {
    if points.len() < 2 {
        return Ok(());
    }
    match mode.trim().to_ascii_lowercase().as_str() {
        "standard" | "none" => Ok(()),
        "cangfeng" | "藏锋" => {
            let p0 = points[0];
            let p1 = points[1];
            let dx = p1.0 - p0.0;
            let dy = p1.1 - p0.1;
            let len = (dx * dx + dy * dy).sqrt().max(1e-6);
            let ux = dx / len;
            let uy = dy / len;
            let entry_hook = (
                p0.0 - ux * 3.0,
                p0.1 - uy * 3.0,
                (p0.2 * 0.65).clamp(0.2, 0.8),
            );
            points[0].2 = (p0.2 * 1.18).clamp(0.45, 1.0);
            points.insert(0, entry_hook);

            let last = points.len() - 1;
            let pe = points[last];
            let pp = points[last - 1];
            let edx = pe.0 - pp.0;
            let edy = pe.1 - pp.1;
            let elen = (edx * edx + edy * edy).sqrt().max(1e-6);
            points[last].2 = (pe.2 * 1.15).clamp(0.4, 1.0);
            points.push((
                pe.0 - (edx / elen) * 2.5,
                pe.1 - (edy / elen) * 2.5,
                (pe.2 * 0.55).clamp(0.15, 0.75),
            ));
            if let Some(t) = tilts.as_mut() {
                if let Some(&first_t) = t.first() {
                    t.insert(0, first_t);
                }
                if let Some(&last_t) = t.last() {
                    t.push(last_t);
                }
            }
            Ok(())
        }
        "lufeng" | "露锋" => {
            let n = points.len();
            points[0].2 = (points[0].2 * 0.28).clamp(0.08, 0.45);
            if n >= 3 {
                points[1].2 = (points[1].2 * 1.1).clamp(0.45, 1.0);
            }
            points[n - 1].2 = (points[n - 1].2 * 0.18).clamp(0.06, 0.32);
            Ok(())
        }
        "huifeng" | "回锋" => {
            let last = points.len() - 1;
            let pe = points[last];
            let pp = points[last - 1];
            let edx = pe.0 - pp.0;
            let edy = pe.1 - pp.1;
            let elen = (edx * edx + edy * edy).sqrt().max(1e-6);
            points[last].2 = (pe.2 * 1.18).clamp(0.45, 1.0);
            points.push((
                pe.0 - (edx / elen) * 3.5,
                pe.1 - (edy / elen) * 3.5,
                (pe.2 * 0.45).clamp(0.12, 0.7),
            ));
            if let Some(t) = tilts.as_mut() {
                if let Some(&last_t) = t.last() {
                    t.push(last_t);
                }
            }
            Ok(())
        }
        other => Err(err_detail!(
            InvalidArgument,
            format!("未知 calligraphy 模式「{other}」⇒ 可用：cangfeng（藏锋）/ lufeng（露锋）/ huifeng（回锋）/ standard")
        )),
    }
}

// ---------------------------------------------------------------------------
// 7. 扩展功能：传统中国山水画皴法参数模板（供 hatch_region 使用）
// ---------------------------------------------------------------------------

pub(super) struct CunfaDefaults {
    pub(super) angle_deg: f64,
    pub(super) cross_angle_deg: Option<f64>,
    pub(super) spacing: f64,
    pub(super) wrist_arc: f64,
    pub(super) jitter: f64,
    pub(super) depletion: f64,
    pub(super) pressure: f64,
    pub(super) tilt: Option<(f32, f32)>,
}

pub(super) fn resolve_cunfa_defaults(cunfa: &str) -> Result<CunfaDefaults> {
    match cunfa.trim().to_ascii_lowercase().as_str() {
        "fupi" | "斧劈皴" => Ok(CunfaDefaults {
            angle_deg: 32.0,
            cross_angle_deg: None,
            spacing: 14.0,
            wrist_arc: 0.08,
            jitter: 0.18,
            depletion: 0.72,
            pressure: 0.85,
            tilt: Some((0.72, -0.45)),
        }),
        "pima" | "披麻皴" => Ok(CunfaDefaults {
            angle_deg: 68.0,
            cross_angle_deg: Some(82.0),
            spacing: 10.0,
            wrist_arc: 0.24,
            jitter: 0.22,
            depletion: 0.55,
            pressure: 0.65,
            tilt: Some((0.25, 0.15)),
        }),
        "zhedai" | "折带皴" => Ok(CunfaDefaults {
            angle_deg: 4.0,
            cross_angle_deg: Some(86.0),
            spacing: 16.0,
            wrist_arc: 0.04,
            jitter: 0.12,
            depletion: 0.65,
            pressure: 0.78,
            tilt: Some((0.60, 0.20)),
        }),
        "midian" | "米点皴" => Ok(CunfaDefaults {
            angle_deg: 6.0,
            cross_angle_deg: None,
            spacing: 12.0,
            wrist_arc: 0.12,
            jitter: 0.42,
            depletion: 0.25,
            pressure: 0.88,
            tilt: Some((0.50, 0.55)),
        }),
        "diantai" | "点苔" => Ok(CunfaDefaults {
            angle_deg: 25.0,
            cross_angle_deg: None,
            spacing: 18.0,
            wrist_arc: 0.15,
            jitter: 0.55,
            depletion: 0.15,
            pressure: 0.92,
            tilt: Some((0.35, -0.35)),
        }),
        other => Err(err_detail!(
            InvalidArgument,
            format!("未知 cunfa 皴法「{other}」⇒ 可用：fupi（斧劈皴）/ pima（披麻皴）/ zhedai（折带皴）/ midian（米点皴）/ diantai（点苔）")
        )),
    }
}

// ---------------------------------------------------------------------------
// 8. 撤销安全湿度快照（Undo-Safe WetnessMap）
// ---------------------------------------------------------------------------

pub(super) fn record_wetness_snapshot_for_seq(doc_id: &str, layer_id: &str, seq: u64) {
    let Ok(mut reg) = wetness_registry().lock() else {
        return;
    };
    let key = (doc_id.to_owned(), layer_id.to_owned());
    let Some(map) = reg.maps.get(&key) else {
        return;
    };
    let sparse_cells: Vec<(u32, f32)> = map
        .cells
        .iter()
        .enumerate()
        .filter_map(|(idx, &v)| {
            if v * map.global_scale > 0.015 {
                Some((idx as u32, v))
            } else {
                None
            }
        })
        .collect();
    let snap = WetnessSnapshot {
        seq,
        grid_w: map.grid_w,
        grid_h: map.grid_h,
        global_scale: map.global_scale,
        sparse_cells,
    };
    let hist = reg.history.entry(key).or_default();
    hist.push(snap);
    if hist.len() > 16 {
        let drop_n = hist.len() - 16;
        hist.drain(0..drop_n);
    }
}

pub(super) fn rollback_wetness_to_seq(doc_id: &str, max_surviving_seq: u64) {
    let Ok(mut reg) = wetness_registry().lock() else {
        return;
    };
    let keys: Vec<(String, String)> = reg
        .maps
        .keys()
        .filter(|(d, _)| d == doc_id)
        .cloned()
        .collect();
    for key in keys {
        let restored = reg.history.get_mut(&key).and_then(|hist| {
            hist.retain(|s| s.seq <= max_surviving_seq);
            hist.last().cloned()
        });
        if let Some(snap) = restored {
            if let Some(map) = reg.maps.get_mut(&key) {
                if map.grid_w == snap.grid_w && map.grid_h == snap.grid_h {
                    map.cells.fill(0.0);
                    map.global_scale = snap.global_scale;
                    for (idx, val) in snap.sparse_cells {
                        if let Some(cell) = map.cells.get_mut(idx as usize) {
                            *cell = val;
                        }
                    }
                }
            }
        } else {
            reg.maps.remove(&key);
        }
    }
}

pub(super) fn sample_wetness_patch(
    doc_id: &str,
    layer_id: &str,
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
) -> Vec<f32> {
    let mut out = vec![0.0_f32; width * height];
    let Ok(reg) = wetness_registry().lock() else {
        return out;
    };
    let Some(map) = reg.maps.get(&(doc_id.to_owned(), layer_id.to_owned())) else {
        return out;
    };
    let scale = map.global_scale;
    let gw = map.grid_w;
    let gh = map.grid_h;
    for sy in 0..height {
        let dy = y0 + sy as i32;
        if dy < 0 {
            continue;
        }
        let gy = (dy as usize) / WETNESS_SCALE;
        if gy >= gh {
            continue;
        }
        let grid_row = gy * gw;
        let out_row = sy * width;
        for sx in 0..width {
            let dx = x0 + sx as i32;
            if dx < 0 {
                continue;
            }
            let gx = (dx as usize) / WETNESS_SCALE;
            if gx < gw {
                out[out_row + sx] = (map.cells[grid_row + gx] * scale).min(1.0);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 9. 会话级「砚台蘸墨」跨笔连续耗墨状态机（`ink_dip`）
// ---------------------------------------------------------------------------

struct InkDipState {
    remaining: f64,
    strokes_per_dip: f64,
}

static INK_DIP_REGISTRY: OnceLock<Mutex<HashMap<(String, String), InkDipState>>> = OnceLock::new();

pub(super) fn resolve_ink_dip_depletion(
    doc_id: &str,
    layer_id: &str,
    args: &Value,
) -> Result<Option<f64>> {
    let Some(raw) = args.get("ink_dip").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let (mode, strokes_per_dip) = if let Some(s) = raw.as_str() {
        (s.trim().to_ascii_lowercase(), 5.0_f64)
    } else if let Some(obj) = raw.as_object() {
        let m = obj
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("continue")
            .trim()
            .to_ascii_lowercase();
        let spd = obj
            .get("strokes_per_dip")
            .and_then(Value::as_f64)
            .unwrap_or(5.0)
            .clamp(2.0, 20.0);
        (m, spd)
    } else {
        return Err(err_detail!(
            InvalidArgument,
            "ink_dip 须为字符串（dip/continue/reset）或对象 {mode, strokes_per_dip?}"
        ));
    };

    let reg = INK_DIP_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut guard) = reg.lock() else {
        return Ok(None);
    };
    let key = (doc_id.to_owned(), layer_id.to_owned());
    match mode.as_str() {
        "reset" => {
            guard.remove(&key);
            Ok(Some(0.0))
        }
        "dip" | "蘸墨" => {
            guard.insert(
                key,
                InkDipState {
                    remaining: 1.0,
                    strokes_per_dip,
                },
            );
            Ok(Some(0.04))
        }
        "continue" | "连笔" => {
            let st = guard.entry(key).or_insert(InkDipState {
                remaining: 1.0,
                strokes_per_dip,
            });
            let dep = (1.0 - st.remaining).clamp(0.0, 0.92);
            st.remaining = (st.remaining - (1.0 / st.strokes_per_dip.max(2.0))).max(0.08);
            Ok(Some(dep))
        }
        other => Err(err_detail!(
            InvalidArgument,
            format!(
                "未知 ink_dip 模式「{other}」⇒ 可用：dip（重新蘸墨）/ continue（连续耗墨）/ reset"
            )
        )),
    }
}

// ---------------------------------------------------------------------------
// 10. 沉墨颗粒感（松烟 / 油烟 / 矿物石色）与路径转折动力学
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_ink_granulation_rgba(
    rgba: &mut [u8],
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    ink_type: Option<&str>,
    pigment_granulation: f64,
    seed: u64,
) -> Result<()> {
    let base_gran = match ink_type.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None => pigment_granulation,
        Some("youyan" | "油烟") => 0.06,
        Some("songyan" | "松烟") => 0.58,
        Some("mineral" | "石色" | "矿物") => 0.72,
        Some("plant" | "草色" | "植物") => 0.14,
        Some(other) => {
            return Err(err_detail!(
                InvalidArgument,
                format!("未知 ink_type「{other}」⇒ 可用：songyan（松烟沉墨）/ youyan（油烟乌亮）/ mineral（矿物石色颗粒）/ plant（透明草色）")
            ));
        }
    };
    if base_gran < 0.12 || width == 0 || height == 0 {
        return Ok(());
    }
    let strength = base_gran.clamp(0.0, 0.85);
    let is_songyan = matches!(
        ink_type.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("songyan" | "松烟")
    );
    let row_bytes = width * 4;
    let workers = ink_worker_count(width * height, height);
    let process_band = |band: &mut [u8], y_start: usize| {
        let rows = band.len() / row_bytes;
        for local_y in 0..rows {
            let dy = f64::from(y0 + (y_start + local_y) as i32);
            let row = &mut band[local_y * row_bytes..(local_y + 1) * row_bytes];
            for sx in 0..width {
                let off = sx * 4;
                let a = row[off + 3];
                if a == 0 {
                    continue;
                }
                let dx = f64::from(x0 + sx as i32);
                let tooth = xuan_fiber_noise(dx, dy, 0.45, seed ^ 0x6789);
                let inv_t = (1.0 - tooth).max(0.0);
                let valley = inv_t * inv_t.sqrt();
                let mod_a = (1.0 - strength * 0.45 + strength * 0.55 * valley).clamp(0.25, 1.15);
                row[off + 3] = (f64::from(a) * mod_a).round().clamp(0.0, 255.0) as u8;
                if is_songyan {
                    let m_rg = 0.94 + 0.08 * tooth;
                    let m_b = 0.96 + 0.08 * tooth;
                    row[off] = (f64::from(row[off]) * m_rg).round().clamp(0.0, 255.0) as u8;
                    row[off + 1] = (f64::from(row[off + 1]) * m_rg).round().clamp(0.0, 255.0) as u8;
                    row[off + 2] = (f64::from(row[off + 2]) * m_b).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    };
    if workers <= 1 {
        process_band(rgba, 0);
    } else {
        let rows_per = height.div_ceil(workers);
        std::thread::scope(|s| {
            for (ci, band) in rgba.chunks_mut(rows_per * row_bytes).enumerate() {
                let y_start = ci * rows_per;
                s.spawn(move || process_band(band, y_start));
            }
        });
    }
    Ok(())
}

pub(super) fn apply_curvature_turn_dynamics(points: &mut [(f64, f64, f64)]) {
    if points.len() < 3 {
        return;
    }
    let orig: Vec<(f64, f64, f64)> = points.to_vec();
    for i in 1..orig.len() - 1 {
        let v1x = orig[i].0 - orig[i - 1].0;
        let v1y = orig[i].1 - orig[i - 1].1;
        let v2x = orig[i + 1].0 - orig[i].0;
        let v2y = orig[i + 1].1 - orig[i].1;
        let l1 = v1x.hypot(v1y);
        let l2 = v2x.hypot(v2y);
        if l1 < 2.0 || l2 < 2.0 {
            continue;
        }
        let cos_theta = ((v1x * v2x + v1y * v2y) / (l1 * l2)).clamp(-1.0, 1.0);
        if cos_theta < 0.65 {
            let turn = ((0.65 - cos_theta) / 1.65).clamp(0.0, 1.0);
            points[i].2 = (orig[i].2 * (1.0 + 0.24 * turn)).clamp(0.15, 1.0);
        }
    }
}

// ---------------------------------------------------------------------------
// 11. P1-2：逐点显式笔宽（`width` / `widths`）与中锋细线宣纸阻力“涩笔微颤”
// ---------------------------------------------------------------------------

/// 解析逐点显式像素直径：支持点对象 `{x, y, width}` / `{x, y, width_px}` 或顶层 `widths: [f64, ...]`。
pub(super) fn parse_brush_point_widths(
    args: &Value,
    target_len: usize,
) -> Result<Option<Vec<f64>>> {
    if target_len == 0 {
        return Ok(None);
    }
    if let Some(arr) = args.get("widths").and_then(Value::as_array) {
        if !arr.is_empty() {
            let mut out = Vec::with_capacity(arr.len());
            for (i, item) in arr.iter().enumerate() {
                let Some(w) = item.as_f64() else {
                    return Err(err_detail!(
                        InvalidArgument,
                        format!("widths[{i}] 必须是正数像素直径")
                    ));
                };
                if !w.is_finite() || w <= 0.0 {
                    return Err(err_detail!(
                        InvalidArgument,
                        format!("widths[{i}] 必须 > 0（给了 {w}）")
                    ));
                }
                out.push(w.clamp(1.0, 512.0));
            }
            return Ok(Some(resample_widths_to_len(&out, target_len)));
        }
    }

    let Some(points) = args.get("points").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut raw_widths: Vec<Option<f64>> = Vec::with_capacity(points.len());
    let mut any_width = false;
    for (i, item) in points.iter().enumerate() {
        let w_opt = item
            .as_object()
            .and_then(|o| o.get("width").or_else(|| o.get("width_px")))
            .and_then(Value::as_f64);
        if let Some(w) = w_opt {
            if !w.is_finite() || w <= 0.0 {
                return Err(err_detail!(
                    InvalidArgument,
                    format!("points[{i}].width 必须 > 0（给了 {w}）")
                ));
            }
            any_width = true;
            raw_widths.push(Some(w.clamp(1.0, 512.0)));
        } else {
            raw_widths.push(None);
        }
    }
    if !any_width {
        return Ok(None);
    }
    // 缺省宽度点按前后已知宽度线性插值（兜底取默认 size 或 8.0）
    let fallback = args
        .get("size")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(8.0);
    let mut filled = vec![fallback; raw_widths.len()];
    let mut last_known: Option<(usize, f64)> = None;
    for i in 0..raw_widths.len() {
        if let Some(w) = raw_widths[i] {
            filled[i] = w;
            if let Some((prev_i, prev_w)) = last_known {
                if i > prev_i + 1 {
                    let span = (i - prev_i) as f64;
                    for (offset, slot) in filled[(prev_i + 1)..i].iter_mut().enumerate() {
                        let t = (offset + 1) as f64 / span;
                        *slot = prev_w + (w - prev_w) * t;
                    }
                }
            } else {
                for slot in filled.iter_mut().take(i) {
                    *slot = w;
                }
            }
            last_known = Some((i, w));
        }
    }
    if let Some((last_i, last_w)) = last_known {
        for slot in filled.iter_mut().skip(last_i + 1) {
            *slot = last_w;
        }
    }
    Ok(Some(resample_widths_to_len(&filled, target_len)))
}

pub(super) fn resample_widths_to_len(widths: &[f64], target_len: usize) -> Vec<f64> {
    if target_len == 0 || widths.is_empty() {
        return Vec::new();
    }
    if widths.len() == target_len {
        return widths.to_vec();
    }
    if widths.len() == 1 || target_len == 1 {
        return vec![widths[0]; target_len];
    }
    let last_src = (widths.len() - 1) as f64;
    let last_dst = (target_len - 1) as f64;
    let mut out = Vec::with_capacity(target_len);
    for i in 0..target_len {
        let pos = (i as f64 / last_dst) * last_src;
        let idx = (pos.floor() as usize).min(widths.len() - 1);
        let next = (idx + 1).min(widths.len() - 1);
        let frac = pos - idx as f64;
        out.push(widths[idx] + (widths[next] - widths[idx]) * frac);
    }
    out
}

/// 中锋细线“涩笔微颤”：为长细毛笔线（虾须、枯枝、工笔游丝）施加低幅高频宣纸阻力法向微扰（±0.4–1.2px）与墨色呼吸。
pub(super) fn apply_paper_resistance_tremor(
    points: &mut Vec<(f64, f64, f64)>,
    tilts: &mut Option<Vec<(f32, f32)>>,
    widths: &mut Option<Vec<f64>>,
    tremor: f64,
    seed: u64,
) {
    if points.len() < 2 || tremor <= 0.005 {
        return;
    }
    let amp = (0.4 + 0.8 * tremor.clamp(0.0, 1.0)).clamp(0.4, 1.2);
    let mut dense_pts: Vec<(f64, f64, f64)> = Vec::with_capacity(points.len() * 3);
    let mut dense_tilts: Option<Vec<(f32, f32)>> = tilts.as_ref().map(|_| Vec::new());
    let mut dense_widths: Option<Vec<f64>> = widths.as_ref().map(|_| Vec::new());

    let mut arc = 0.0_f64;
    for seg in 0..points.len() - 1 {
        let a = points[seg];
        let b = points[seg + 1];
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let len = (dx * dx + dy * dy).sqrt();
        let steps = ((len / 6.0).ceil() as usize).clamp(1, 64);
        let (nx, ny) = if len > 1e-6 {
            (-dy / len, dx / len)
        } else {
            (0.0, 1.0)
        };
        let ta = tilts
            .as_ref()
            .and_then(|arr| arr.get(seg).copied())
            .unwrap_or((0.0, 0.0));
        let tb = tilts
            .as_ref()
            .and_then(|arr| arr.get(seg + 1).copied())
            .unwrap_or(ta);
        let wa = widths
            .as_ref()
            .and_then(|arr| arr.get(seg).copied())
            .unwrap_or(0.0);
        let wb = widths
            .as_ref()
            .and_then(|arr| arr.get(seg + 1).copied())
            .unwrap_or(wa);

        let start_k = if seg == 0 { 0 } else { 1 };
        for k in start_k..=steps {
            let t = k as f64 / steps as f64;
            let s_here = arc + len * t;
            let is_endpoint = (seg == 0 && k == 0) || (seg + 1 == points.len() - 1 && k == steps);
            let n_lat = (ink_value_noise(s_here * 0.14, 1.7, seed ^ 0x5EED_1234) - 0.5) * 2.0;
            let n_hi = (ink_value_noise(s_here * 0.36, 5.3, seed ^ 0x5EED_5678) - 0.5) * 2.0;
            let offset = if is_endpoint {
                0.0
            } else {
                (n_lat * 0.65 + n_hi * 0.35) * amp
            };
            let breath = 1.0 + n_lat * 0.05 * tremor.clamp(0.0, 1.0);
            let px = a.0 + dx * t + nx * offset;
            let py = a.1 + dy * t + ny * offset;
            let pp = ((a.2 + (b.2 - a.2) * t) * breath).clamp(0.05, 1.0);
            dense_pts.push((px, py, pp));
            if let Some(ref mut dt) = dense_tilts {
                let tf = t as f32;
                dt.push((ta.0 + (tb.0 - ta.0) * tf, ta.1 + (tb.1 - ta.1) * tf));
            }
            if let Some(ref mut dw) = dense_widths {
                dw.push(wa + (wb - wa) * t);
            }
        }
        arc += len;
    }

    *points = dense_pts;
    if let Some(dt) = dense_tilts {
        *tilts = Some(dt);
    }
    if let Some(dw) = dense_widths {
        *widths = Some(dw);
    }
}
