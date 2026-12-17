//! 中国水墨画物理引擎扩展（单笔复合蘸墨、倾角中侧锋足迹、生宣湿墨渗化与破墨、多股笔毛开叉飞白、五墨预设、书法藏锋运笔与传统皴法）。

use super::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use yanshi_core::Result;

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
        // 4 元组: [x, y, pressure, time_ms]
        // 5 元组: [x, y, pressure, tilt_x, tilt_y] -> 无 time_ms
        // 6 元组: [x, y, pressure, tilt_x, tilt_y, time_ms]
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
// 2. P0-4: 笔刷实际边界扩展（彻底消除 64x64 瓦片/包围盒裁切）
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

/// 根据笔刷实际动态曲线（`offset_by_random`、`offset_by_speed`、`radius_by_random`、
/// `radius_logarithmic` 曲线、`tracking_noise`、涂抹拖曳、湿墨渗化半径等）计算安全外扩边距，
/// 彻底避免 `dry_brush` / `textured_ink` / `Flat2#1` 在 `size >= 22` 时于 64×64 瓦片边缘出现矩形裁切。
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

    // 考虑半径随机/曲线增益上限（限制倍数避免极端曲线爆内存）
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

    // offset_by_random 在 hokusai/libmypaint 中是高斯散射 N(0, offset * radius)，3.5σ 覆盖 99.95%
    let max_offset_random =
        setting_max_value(brush, hokusai::BrushSetting::OffsetByRandom).max(0.0);
    let max_offset_speed = setting_max_value(brush, hokusai::BrushSetting::OffsetBySpeed).max(0.0);
    let max_tracking_noise =
        setting_max_value(brush, hokusai::BrushSetting::TrackingNoise).max(0.0);
    let smudge_len = setting_max_value(brush, hokusai::BrushSetting::SmudgeLength).max(0.0);

    let scatter_pad =
        max_radius * (max_offset_random * 3.5 + max_offset_speed * 1.5 + max_tracking_noise * 2.0);
    let smudge_pad = (smudge_len * base_radius).min(64.0);
    let total = max_radius + scatter_pad + smudge_pad + extra_pad_px.max(0.0) + 8.0;

    // 至少保留原有 size/2 + 4，封顶防止畸形参数 OOM
    let min_pad = size.unwrap_or(128.0) * 0.5 + 4.0;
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
    // 交叉斜向纤维，模拟手工捞纸竹帘与青檀皮交织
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
}

fn build_stroke_stations(
    points: &[(f64, f64, f64)],
    tilts: Option<&[(f32, f32)]>,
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
        });
    }
    out
}

#[inline]
fn nearest_station(stations: &[StrokeStation], doc_x: f64, doc_y: f64) -> (StrokeStation, f64) {
    let mut best_d2 = f64::INFINITY;
    let mut best = stations[0];
    for &st in stations {
        let dx = doc_x - st.x;
        let dy = doc_y - st.y;
        let d2 = dx * dx + dy * dy;
        if d2 < best_d2 {
            best_d2 = d2;
            best = st;
        }
    }
    (best, best_d2.sqrt())
}

// ---------------------------------------------------------------------------
// 4. P0-1: 单笔复合蘸墨模型（一笔分五色 / 笔尖浓、笔肚淡）+ 五墨预设
// ---------------------------------------------------------------------------

pub(super) struct InkLoadConfig {
    pub(super) tip_rgb: [f64; 3],
    pub(super) belly_rgb: [f64; 3],
    pub(super) lateral_blend: f64,
    pub(super) longitudinal_dry_shift: f64,
    pub(super) direction: String,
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
    let tip_bytes = brush_color_to_srgb_bytes_with_space(tip_val, color_space)?;
    let belly_bytes = brush_color_to_srgb_bytes_with_space(belly_val, color_space)?;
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
    }))
}

/// 在单笔 RGBA 上施加**横向双色蘸墨（笔尖浓、笔肚淡）**与**纵向耗墨淡化**。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_ink_load_rgba(
    rgba: &mut [u8],
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    points: &[(f64, f64, f64)],
    tilts: Option<&[(f32, f32)]>,
    sensors: BrushSensors,
    radius_px: f64,
    cfg: &InkLoadConfig,
    seed: u64,
) {
    if points.is_empty() || width == 0 || height == 0 {
        return;
    }
    let stations = build_stroke_stations(points, tilts, sensors, 48);
    let r_base = radius_px.max(2.0);
    for sy in 0..height {
        let doc_y = f64::from(y0 + sy as i32);
        for sx in 0..width {
            let idx = (sy * width + sx) * 4;
            let a = rgba[idx + 3];
            if a == 0 {
                continue;
            }
            let doc_x = f64::from(x0 + sx as i32);
            let (st, _dist) = nearest_station(&stations, doc_x, doc_y);
            let vx = doc_x - st.x;
            let vy = doc_y - st.y;

            // 决定横向主轴：优先沿 tilt 向量（侧锋卧笔方向为笔肚，反侧为笔尖），否则沿法向
            let tilt_mag = (st.tilt_x * st.tilt_x + st.tilt_y * st.tilt_y).sqrt();
            let (ax, ay) = match cfg.direction.as_str() {
                "left" => (st.nx, st.ny),
                "right" => (-st.nx, -st.ny),
                "tilt" if tilt_mag > 0.05 => (st.tilt_x / tilt_mag, st.tilt_y / tilt_mag),
                _ => {
                    if tilt_mag > 0.08 {
                        (st.tilt_x / tilt_mag, st.tilt_y / tilt_mag)
                    } else {
                        (st.nx, st.ny)
                    }
                }
            };

            let local_r = (r_base * (0.45 + 0.65 * st.pressure)).max(2.0);
            // u = -1 在笔尖浓墨骨边，u = +1 在笔肚淡墨晕染侧
            let raw_u = ((vx * ax + vy * ay) / local_r).clamp(-1.0, 1.0);
            let fiber = (xuan_fiber_noise(doc_x, doc_y, 0.5, seed ^ 0x1357_9bdf) - 0.5) * 0.16;
            let u01 = ((raw_u * 0.5 + 0.5) + fiber).clamp(0.0, 1.0);

            // lateral_blend 控制渐变过渡宽度：越大过渡越柔和，越小笔尖浓墨边越清晰
            let half_span = (0.12 + 0.48 * cfg.lateral_blend).clamp(0.08, 0.5);
            let edge0 = (0.5 - half_span).clamp(0.0, 0.49);
            let edge1 = (0.5 + half_span).clamp(0.51, 1.0);
            let w_raw = ((u01 - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
            let mut mix_t = w_raw * w_raw * (3.0 - 2.0 * w_raw);

            // 纵向耗墨：行笔后段逐渐从笔尖浓墨过渡到笔肚淡墨
            let long_shift = cfg.longitudinal_dry_shift * st.t.powf(1.15) * 0.65;
            mix_t = (mix_t + long_shift * (1.0 - mix_t)).clamp(0.0, 1.0);

            let r = cfg.tip_rgb[0] + (cfg.belly_rgb[0] - cfg.tip_rgb[0]) * mix_t;
            let g = cfg.tip_rgb[1] + (cfg.belly_rgb[1] - cfg.tip_rgb[1]) * mix_t;
            let b = cfg.tip_rgb[2] + (cfg.belly_rgb[2] - cfg.tip_rgb[2]) * mix_t;
            rgba[idx] = r.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.round().clamp(0.0, 255.0) as u8;

            // 笔肚一侧略微透薄（符合水墨淡彩含水规律），纵向后段随耗墨略降 alpha
            let belly_alpha_mul = 1.0 - mix_t * 0.18 * cfg.lateral_blend;
            let tail_alpha_mul = 1.0 - cfg.longitudinal_dry_shift * st.t.powf(1.4) * 0.28;
            let new_a = (f64::from(a) * belly_alpha_mul * tail_alpha_mul)
                .round()
                .clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = new_a;
        }
    }
}

// ---------------------------------------------------------------------------
// 5. P0-2: 侧锋非对称水滴 / 圆锥足迹调制（笔尖锐利、笔肚饱满）
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_teardrop_tilt_footprint_rgba(
    rgba: &mut [u8],
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    points: &[(f64, f64, f64)],
    tilts: Option<&[(f32, f32)]>,
    sensors: BrushSensors,
    radius_px: f64,
) {
    if points.is_empty() || width == 0 || height == 0 {
        return;
    }
    let has_tilt = tilts
        .is_some_and(|arr| arr.iter().any(|(tx, ty)| tx * tx + ty * ty > 0.08 * 0.08))
        || (sensors.xtilt * sensors.xtilt + sensors.ytilt * sensors.ytilt > 0.08 * 0.08);
    if !has_tilt {
        return;
    }
    let stations = build_stroke_stations(points, tilts, sensors, 48);
    let r_base = radius_px.max(2.0);
    for sy in 0..height {
        let doc_y = f64::from(y0 + sy as i32);
        for sx in 0..width {
            let idx = (sy * width + sx) * 4;
            let a = rgba[idx + 3];
            if a == 0 {
                continue;
            }
            let doc_x = f64::from(x0 + sx as i32);
            let (st, _) = nearest_station(&stations, doc_x, doc_y);
            let tilt_mag = (st.tilt_x * st.tilt_x + st.tilt_y * st.tilt_y)
                .sqrt()
                .min(1.0);
            if tilt_mag <= 0.08 {
                continue;
            }
            let ax = st.tilt_x / tilt_mag;
            let ay = st.tilt_y / tilt_mag;
            let local_r = (r_base * (0.45 + 0.65 * st.pressure)).max(2.0);
            // u < 0 为笔尖侧（需要收尖锐化），u > 0 为卧笔笔肚侧（饱满柔和衰减）
            let u = ((doc_x - st.x) * ax + (doc_y - st.y) * ay) / local_r;
            let af = f64::from(a) / 255.0;
            let modulated = if u < 0.0 {
                // 笔尖侧：在 -0.55..0 保持锐利高不透明度，超出 -0.65 快速收束成锋锐骨边
                let sharp_limit = 0.72 - 0.25 * tilt_mag;
                let dist_tip = (-u / sharp_limit.max(0.25)).clamp(0.0, 1.5);
                if dist_tip > 1.0 {
                    af * (1.0 - (dist_tip - 1.0) * 2.4).clamp(0.0, 1.0)
                } else {
                    (af * (1.0 + 0.15 * tilt_mag)).min(1.0)
                }
            } else {
                // 笔肚侧：宽阔、由内向外柔和淡出（水滴状卧锋）
                let belly_falloff = (1.0
                    - (u / (1.05 + 0.35 * tilt_mag)).powf(1.6) * 0.42 * tilt_mag)
                    .clamp(0.18, 1.0);
                af * belly_falloff
            };
            let new_a = (modulated * 255.0).round().clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = new_a;
            if new_a == 0 {
                rgba[idx] = 0;
                rgba[idx + 1] = 0;
                rgba[idx + 2] = 0;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 6. P0-4: 多股笔毛开叉飞白模型 (Multi-Bristle Rake)
// ---------------------------------------------------------------------------

pub(super) struct BristleSplitConfig {
    pub(super) count: usize,
    pub(super) split: f64,
    pub(super) dry_threshold: f64,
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

    // 对 `maobi-kubi-feibai` 默认启用多股开叉飞白；或当耗墨/枯笔较强时自动联动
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

/// 沿切线方向排布 `5..=12` 股微笔毛：高墨量/高压时并拢实色，随耗墨或轻压自动开叉出纤维状飞白。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_multi_bristle_feibai_rgba(
    rgba: &mut [u8],
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    points: &[(f64, f64, f64)],
    tilts: Option<&[(f32, f32)]>,
    sensors: BrushSensors,
    radius_px: f64,
    depletion: f64,
    cfg: &BristleSplitConfig,
    seed: u64,
) {
    if points.len() < 2 || width == 0 || height == 0 || cfg.split <= 0.0 {
        return;
    }
    let stations = build_stroke_stations(points, tilts, sensors, 64);
    let r_base = radius_px.max(3.0);
    let bristles = cfg.count.clamp(5, 12) as f64;

    for sy in 0..height {
        let doc_y = f64::from(y0 + sy as i32);
        for sx in 0..width {
            let idx = (sy * width + sx) * 4;
            let a = rgba[idx + 3];
            if a == 0 {
                continue;
            }
            let doc_x = f64::from(x0 + sx as i32);
            let (st, _) = nearest_station(&stations, doc_x, doc_y);
            let vx = doc_x - st.x;
            let vy = doc_y - st.y;
            let local_r = (r_base * (0.45 + 0.65 * st.pressure)).max(3.0);

            // 横向位置 u ∈ [-1, 1] 与沿笔画弧长位置 s_along
            let u = ((vx * st.nx + vy * st.ny) / local_r).clamp(-1.2, 1.2);
            let s_along = st.arc_px + (vx * st.tx + vy * st.ty);

            // 干枯度：行笔越后、压力越轻、边缘越靠外，笔毛越容易开叉露白
            let pressure_dry = (1.0 - st.pressure).clamp(0.0, 1.0) * 0.45;
            let progress_dry = st.t.powf(1.1) * (0.35 + 0.65 * depletion);
            let edge_dry = u.abs().powf(1.4) * 0.25;
            let dryness = ((progress_dry + pressure_dry + edge_dry - cfg.dry_threshold)
                / (1.0 - cfg.dry_threshold).max(0.1))
            .clamp(0.0, 1.0)
                * cfg.split;
            if dryness <= 0.02 {
                continue;
            }

            // 沿弧长缓慢漂移的笔毛相位，避免生硬等距直线条纹
            let drift =
                (ink_value_noise(s_along * 0.018, u * 1.5, seed ^ 0x243f_6a88) - 0.5) * 0.55;
            let phase = (u * 0.5 + 0.5) * bristles + drift;
            let bristle_idx = phase.floor() as i32;
            let frac = phase - phase.floor(); // 0..1 within one bristle track
                                              // 每股笔毛有独立的含墨偏置
            let bristle_ink = ink_hash2d(bristle_idx, 17, seed ^ 0x85a3_08d3);
            let ridge = 1.0 - (2.0 * (frac - 0.5)).abs(); // 1 at bristle center, 0 at valley

            // 宣纸纤维门限：在谷底处随 dryness 逐渐断开露白
            let paper = xuan_fiber_noise(doc_x, doc_y, 0.7, seed ^ 0x1319_8a2e);
            let threshold = dryness * (0.48 + 0.36 * (1.0 - bristle_ink));
            let score = ridge * 0.76 + paper * 0.24;
            let mask = if score < threshold {
                ((score / threshold.max(1e-4)).powf(2.6) * 0.18).clamp(0.0, 1.0)
            } else {
                let soft = ((score - threshold) / (1.0 - threshold).max(0.08)).clamp(0.0, 1.0);
                (0.72 + 0.28 * soft).clamp(0.0, 1.0)
            };
            let new_a = (f64::from(a) * mask).round().clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = new_a;
            if new_a == 0 {
                rgba[idx] = 0;
                rgba[idx + 1] = 0;
                rgba[idx + 2] = 0;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 7. P0-3: 生宣湿墨渗化、水痕与趁湿破墨 (Wet-on-Wet Diffusion & Wetness Map)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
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
        // (bleed_mul, edge_darkening_mul, fiber_anisotropy_default)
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
    JiMo,
}

impl PoMoMode {
    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "nong_po_dan" | "浓破淡" => Ok(Self::NongPoDan),
            "dan_po_nong" | "淡破浓" => Ok(Self::DanPoNong),
            "shui_po_mo" | "水破墨" => Ok(Self::ShuiPoMo),
            "ji_mo" | "积墨" => Ok(Self::JiMo),
            other => Err(err_detail!(
                InvalidArgument,
                format!("未知 po_mo「{other}」⇒ 可用：auto / nong_po_dan（浓破淡）/ dan_po_nong（淡破浓）/ shui_po_mo（水破墨）/ ji_mo（积墨）")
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
    pub(super) po_mo: PoMoMode,
}

/// 从参数或图层/文档 metadata 解析纸性（默认 `xuan_semi`）。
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
        // 若显式传了 po_mo 也可触发湿墨
        if let Some(po_mo_str) = optional_str(args, "po_mo") {
            let po_mo = PoMoMode::parse(&po_mo_str)?;
            return Ok(Some(WetInkConfig {
                _paper_type: paper_type,
                water: 0.72,
                bleed_radius_px: (8.0 * bleed_mul).clamp(1.0, 24.0),
                edge_darkening: 0.32 * edge_mul,
                fiber_anisotropy: default_aniso,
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
        po_mo,
    }))
}

/// 1/4 分辨率图层湿度场（4K 画布仅约 960×540 ≈ 2 MB，且全局最多保留 16 张以控内存）。
const WETNESS_SCALE: usize = 4;
const MAX_WETNESS_LAYERS: usize = 16;

struct LayerWetnessMap {
    grid_w: usize,
    grid_h: usize,
    cells: Vec<f32>,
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
            stamp,
        }
    }

    fn decay(&mut self, factor: f32) {
        for v in &mut self.cells {
            *v *= factor;
            if *v < 0.01 {
                *v = 0.0;
            }
        }
    }

    #[inline]
    fn sample(&self, doc_x: i32, doc_y: i32) -> f32 {
        if doc_x < 0 || doc_y < 0 {
            return 0.0;
        }
        let gx = (doc_x as usize / WETNESS_SCALE).min(self.grid_w - 1);
        let gy = (doc_y as usize / WETNESS_SCALE).min(self.grid_h - 1);
        self.cells[gy * self.grid_w + gx]
    }

    #[inline]
    fn deposit(&mut self, doc_x: i32, doc_y: i32, wetness: f32) {
        if doc_x < 0 || doc_y < 0 {
            return;
        }
        let gx = (doc_x as usize / WETNESS_SCALE).min(self.grid_w - 1);
        let gy = (doc_y as usize / WETNESS_SCALE).min(self.grid_h - 1);
        let cell = &mut self.cells[gy * self.grid_w + gx];
        if wetness > *cell {
            *cell = wetness.clamp(0.0, 1.0);
        }
    }
}

struct WetnessRegistry {
    maps: HashMap<(String, String), LayerWetnessMap>,
    clock: u64,
}

static WETNESS_REGISTRY: OnceLock<Mutex<WetnessRegistry>> = OnceLock::new();

fn wetness_registry() -> &'static Mutex<WetnessRegistry> {
    WETNESS_REGISTRY.get_or_init(|| {
        Mutex::new(WetnessRegistry {
            maps: HashMap::new(),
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
/// 返回 `(wet_on_wet_pixels, diffused_pixels)` 供回执取证。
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

    // 1. 读取当前图层已有的局部湿度场（趁湿破墨判定）
    let mut existing_wet = vec![0.0_f32; width * height];
    let mut wet_overlap_pixels = 0usize;
    if cfg.po_mo != PoMoMode::JiMo {
        if let Ok(mut reg) = wetness_registry().lock() {
            let key = (doc_id.to_owned(), layer_id.to_owned());
            if let Some(map) = reg.maps.get_mut(&key) {
                // 每次新笔自然蒸发衰减
                map.decay(0.86);
                for sy in 0..height {
                    let dy = y0 + sy as i32;
                    for sx in 0..width {
                        let dx = x0 + sx as i32;
                        let w = map.sample(dx, dy);
                        existing_wet[sy * width + sx] = w;
                        if w > 0.08 && rgba[(sy * width + sx) * 4 + 3] > 0 {
                            wet_overlap_pixels += 1;
                        }
                    }
                }
            }
        }
    }

    let orig_alpha: Vec<u8> = rgba.chunks_exact(4).map(|c| c[3]).collect();

    // 2. 预乘浮点缓冲用于能量守恒的毛细渗化迭代
    let n = width * height;
    let mut buf = vec![[0.0_f32; 4]; n];
    let mut tmp = vec![[0.0_f32; 4]; n];
    for i in 0..n {
        let a = f32::from(rgba[i * 4 + 3]) / 255.0;
        buf[i] = [
            (f32::from(rgba[i * 4]) / 255.0) * a,
            (f32::from(rgba[i * 4 + 1]) / 255.0) * a,
            (f32::from(rgba[i * 4 + 2]) / 255.0) * a,
            a,
        ];
    }

    // 迭代次数与半径对应，生宣趁湿破墨时在湿区内额外放宽扩散
    let base_iters = ((cfg.bleed_radius_px * cfg.water) / 2.2)
        .round()
        .clamp(1.0, 10.0) as usize;
    let in_wet_merge = wet_overlap_pixels > 0 && cfg.po_mo != PoMoMode::JiMo;
    let iters = if in_wet_merge {
        (base_iters + 3).min(12)
    } else {
        base_iters
    };
    let aniso = cfg.fiber_anisotropy as f32;
    let water_f = cfg.water as f32;

    for iter in 0..iters {
        let step_rate = (0.28 + 0.34 * water_f).clamp(0.18, 0.62);
        for sy in 0..height {
            let doc_y = f64::from(y0 + sy as i32);
            let y_up = sy.saturating_sub(1);
            let y_dn = (sy + 1).min(height - 1);
            for sx in 0..width {
                let idx = sy * width + sx;
                let center = buf[idx];
                let x_lt = sx.saturating_sub(1);
                let x_rt = (sx + 1).min(width - 1);

                let n_lt = buf[sy * width + x_lt];
                let n_rt = buf[sy * width + x_rt];
                let n_up = buf[y_up * width + sx];
                let n_dn = buf[y_dn * width + sx];

                // 跳过完全空白且邻居也空白的像素（加速 5x+）
                if center[3] <= 1e-4
                    && n_lt[3] <= 1e-4
                    && n_rt[3] <= 1e-4
                    && n_up[3] <= 1e-4
                    && n_dn[3] <= 1e-4
                {
                    tmp[idx] = [0.0; 4];
                    continue;
                }

                let doc_x = f64::from(x0 + sx as i32);
                let fiber = xuan_fiber_noise(doc_x, doc_y, cfg.fiber_anisotropy, seed) as f32;

                // 趁湿破墨约束：若存在已有湿区且处于破墨模式，超出原笔迹的渗化被严格限制在湿区掩膜内，绝不越过干纸边界
                let wet_here = existing_wet[idx];
                let mut local_rate = step_rate * (0.45 + 0.95 * fiber);
                if in_wet_merge {
                    if wet_here > 0.08 {
                        // 湿区内加速柔和晕开
                        local_rate = (local_rate * (1.0 + 0.55 * wet_here)).min(0.82);
                    } else if orig_alpha[idx] == 0 && iter >= 2 {
                        // 湿区外的干纸边界停止扩展，防止破墨越界
                        local_rate *= 0.12;
                    }
                } else if orig_alpha[idx] == 0 {
                    // 普通生宣渗化：按纤维纹理产生不规则毛边（避免高斯模糊般均匀光晕）
                    if fiber < 0.28 + 0.18 * (1.0 - water_f) {
                        local_rate *= 0.18;
                    }
                }

                // 各向异性权重（水平青檀纤维略强于垂直）
                let wx = 1.0 + aniso * (fiber - 0.35);
                let wy = (1.0 - aniso * 0.35 * (fiber - 0.35)).max(0.35);
                let w_sum = 2.0 * (wx + wy);
                let mut avg = [0.0_f32; 4];
                for c in 0..4 {
                    avg[c] = (wx * (n_lt[c] + n_rt[c]) + wy * (n_up[c] + n_dn[c])) / w_sum;
                }

                // 水破墨：中心略微推开颜料形成浅亮水渍
                let push = if cfg.po_mo == PoMoMode::ShuiPoMo && wet_here > 0.15 {
                    0.88
                } else {
                    1.0
                };
                for c in 0..4 {
                    tmp[idx][c] = (center[c] * (1.0 - local_rate) + avg[c] * local_rate) * push;
                }
            }
        }
        std::mem::swap(&mut buf, &mut tmp);
    }

    // 3. 写回 RGBA + 毛细边缘颜料沉积（水痕 edge_darkening）
    let mut diffused_pixels = 0usize;
    let edge_strength = cfg.edge_darkening as f32;
    for sy in 0..height {
        let y_up = sy.saturating_sub(1);
        let y_dn = (sy + 1).min(height - 1);
        for sx in 0..width {
            let idx = sy * width + sx;
            let p = buf[idx];
            let mut a = p[3].clamp(0.0, 1.0);
            if a < 0.006 {
                rgba[idx * 4] = 0;
                rgba[idx * 4 + 1] = 0;
                rgba[idx * 4 + 2] = 0;
                rgba[idx * 4 + 3] = 0;
                continue;
            }
            let mut r = (p[0] / a).clamp(0.0, 1.0);
            let mut g = (p[1] / a).clamp(0.0, 1.0);
            let mut b = (p[2] / a).clamp(0.0, 1.0);

            // 边缘水痕：检测外轮廓 alpha 梯度（在湿区干边界处沉积微暗墨线）
            if edge_strength > 0.01 && a > 0.04 && a < 0.85 {
                let x_lt = sx.saturating_sub(1);
                let x_rt = (sx + 1).min(width - 1);
                let min_nb = buf[sy * width + x_lt][3]
                    .min(buf[sy * width + x_rt][3])
                    .min(buf[y_up * width + sx][3])
                    .min(buf[y_dn * width + sx][3]);
                let grad = (a - min_nb).clamp(0.0, 1.0);
                if grad > 0.025 {
                    let pool = (grad * 2.4 * edge_strength).clamp(0.0, 0.45);
                    let darken = 1.0 - pool * 0.55;
                    r *= darken;
                    g *= darken;
                    b *= darken;
                    a = (a + pool * 0.22).min(1.0);
                }
            }

            // 淡破浓：在湿区略微提亮柔化
            if cfg.po_mo == PoMoMode::DanPoNong && existing_wet[idx] > 0.12 {
                let lift = 0.08 * existing_wet[idx];
                r = (r + lift).min(1.0);
                g = (g + lift).min(1.0);
                b = (b + lift).min(1.0);
            }

            if orig_alpha[idx] == 0 && a > 0.01 {
                diffused_pixels += 1;
            }
            rgba[idx * 4] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
            rgba[idx * 4 + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
            rgba[idx * 4 + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
            rgba[idx * 4 + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    // 4. 更新图层湿度场，供后续“趁湿破墨”使用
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
        for sy in (0..height).step_by(2) {
            let dy = y0 + sy as i32;
            for sx in (0..width).step_by(2) {
                let a = f32::from(rgba[(sy * width + sx) * 4 + 3]) / 255.0;
                if a > 0.05 {
                    map.deposit(x0 + sx as i32, dy, (a * water_f).clamp(0.0, 1.0));
                }
            }
        }
    }

    (wet_overlap_pixels, diffused_pixels)
}

// ---------------------------------------------------------------------------
// 8. 扩展功能：书法运笔动态（起笔藏锋/露锋、收笔回锋/出锋）
// ---------------------------------------------------------------------------

/// 对笔画点列施加传统毛笔书法起收笔压感与微回锋几何动态。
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
            // 藏锋：起笔先逆锋微退 3px 顿笔加压，中段行笔沉稳，收笔回锋微顿
            let p0 = points[0];
            let p1 = points[1];
            let dx = p1.0 - p0.0;
            let dy = p1.1 - p0.1;
            let len = (dx * dx + dy * dy).sqrt().max(1e-6);
            let ux = dx / len;
            let uy = dy / len;
            let entry_hook = (p0.0 - ux * 3.0, p0.1 - uy * 3.0, (p0.2 * 0.65).clamp(0.2, 0.8));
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
            // 露锋：轻尖入纸、迅速按实、末段挑锋出尖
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
// 9. 扩展功能：传统中国山水画皴法参数模板（供 hatch_region 使用）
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
        // 斧劈皴：宽侧锋斜砍、强枯笔飞白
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
        // 披麻皴：长弧披拂、柔和交织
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
        // 折带皴：横平折竖方折笔势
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
        // 米点皴：横点叠攒雨点墨法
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
        // 点苔：聚散错落浓墨点苔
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
