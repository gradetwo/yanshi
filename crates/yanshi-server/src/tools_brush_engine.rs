//! 笔刷引擎、色彩空间判定、笔触调制、参数目录与重放辅助。

use super::*;
use serde_json::{json, Value};
use yanshi_core::{AtomKind, Result};

pub(crate) fn parse_color_space_arg(
    args: &Value,
) -> Result<Option<yanshi_render::color::ColorSpace>> {
    color_space_from_value(args.get("color_space"))
}

pub(crate) fn color_space_from_value(
    value: Option<&Value>,
) -> Result<Option<yanshi_render::color::ColorSpace>> {
    use yanshi_render::color::ColorSpace;
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => match text.as_str() {
            "srgb" => Ok(Some(ColorSpace::Srgb)),
            "linear" => Ok(Some(ColorSpace::Linear)),
            other => Err(err_detail!(InvalidArgument, format!("color_space 只认「srgb」/「linear」（收到「{other}」）⇒ 「srgb」= 0..1 浮点数组按 sRGB 字节解释，「linear」= 浮点数组按线性直通"))),
        },
        Some(other) => Err(err_detail!(InvalidArgument, format!("color_space 必须是字符串「srgb」/「linear」（收到 {other}）"))),
    }
}

pub(crate) fn object_color_is_byte_domain(map: &serde_json::Map<String, Value>) -> bool {
    map.iter().any(|(key, value)| {
        matches!(key.as_str(), "r" | "g" | "b" | "a")
            && value.as_f64().is_some_and(|number| number > 1.0)
    })
}

pub(crate) fn color_space_of(value: &Value) -> &'static str {
    match value {
        Value::String(text) if text.starts_with('#') => "hex",
        Value::Array(items)
            if items
                .iter()
                .any(|item| item.as_f64().is_some_and(|number| number > 1.0)) =>
        {
            "srgb_bytes"
        }
        Value::Array(_) => "linear",
        Value::Object(map) if object_color_is_byte_domain(map) => "srgb_bytes",
        Value::Object(_) => "linear",
        _ => "srgb_bytes",
    }
}

pub(crate) fn effective_color_space(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> &'static str {
    use yanshi_render::color::ColorSpace;
    match value {
        Value::String(text) if text.starts_with('#') => "hex",
        Value::Object(map) if object_color_is_byte_domain(map) => "srgb_bytes",
        Value::Object(_) => "linear",
        Value::Array(_) => match space {
            Some(ColorSpace::Srgb) => "srgb_bytes",
            Some(ColorSpace::Linear) => "linear",
            None => color_space_of(value),
        },
        _ => "srgb_bytes",
    }
}

pub(crate) fn mixed_color_space_warning(
    color: Option<&Value>,
    color_to: Option<&Value>,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Option<String> {
    use yanshi_render::color::ColorSpace;
    if !matches!(space, Some(ColorSpace::Linear)) {
        return None;
    }
    let family = |value: &Value| -> Option<&'static str> {
        match value {
            Value::Array(_) => Some("linear"),
            Value::Object(map) if object_color_is_byte_domain(map) => Some("srgb_bytes"),
            Value::Object(_) => Some("linear"),
            Value::String(text) if text.starts_with('#') => Some("srgb_bytes"),
            _ => None,
        }
    };
    let label = |family: &str| -> &'static str {
        if family == "linear" {
            "线性直通"
        } else {
            "sRGB 字节"
        }
    };
    let from = color.filter(|value| !value.is_null()).and_then(family)?;
    let to = color_to.filter(|value| !value.is_null()).and_then(family)?;
    if from == to {
        return None;
    }
    Some(format!(
        "显式 color_space=\"linear\" 下渐变两端混写：color 按{from_label}解释、color_to 按{to_label}解释——显式空间只改数组的解释，字节写法对象式／hex 恒为 sRGB 字节；两端实际按不同空间解码，缺省与像素未改，如需两端同空间请两端用同一写法（都用浮点数组／浮点对象式表线性，或都用字节数组／字节对象式／hex 表 sRGB）",
        from_label = label(from),
        to_label = label(to),
    ))
}

pub(crate) fn default_linear_color_warning(
    color: Option<&Value>,
    color_to: Option<&Value>,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Option<String> {
    if space.is_some() {
        return None;
    }
    let walked_linear = [color, color_to]
        .into_iter()
        .flatten()
        .any(|value| value.is_array() && effective_color_space(value, None) == "linear");
    walked_linear.then(|| {
        "未传 color_space：本次颜色按线性直通解释（浮点数组 0..1 直接当线性值），未按 sRGB 解码——同值会比显式传 color_space=\"srgb\" 时更亮；缺省未改，如需 sRGB 解释请显式传 color_space=\"srgb\"".to_owned()
    })
}

pub(crate) fn applied_echo_values(
    wait_for_render: bool,
    wait_budget_ms: u64,
    preview: bool,
    silent: bool,
    doc_id: &str,
    color: Option<&Value>,
    color_space: Option<yanshi_render::color::ColorSpace>,
) -> Value {
    let mut applied = json!({
        "wait_for_render": wait_for_render,
        "wait_budget_ms": wait_budget_ms,
        "preview": preview,
        "silent": silent,
        "doc_id": doc_id,
    });
    if let Some(color) = color.filter(|value| !value.is_null()) {
        applied["color_space"] = json!(effective_color_space(color, color_space));
    }
    applied
}

pub(crate) fn applied_echo(ctx: &ToolContext<'_>, args: &Value) -> Value {
    let space = parse_color_space_arg(args).ok().flatten();
    applied_echo_values(
        ctx.wait_for_render,
        ctx.wait_budget_ms,
        ctx.preview,
        ctx.silent,
        &ctx.doc_id,
        args.get("color"),
        space,
    )
}

pub(super) fn brush_color_to_hsv_with_space(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Result<(f32, f32, f32)> {
    let bytes = brush_color_to_srgb_bytes_with_space(value, space)?;
    Ok(yanshi_render::color::rgb_to_hsv(
        bytes[0], bytes[1], bytes[2],
    ))
}

pub(super) fn hex_alpha_dropped(value: &Value) -> Option<u8> {
    let text = value.as_str()?;
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 8 {
        return None;
    }
    let rgba = yanshi_render::color::parse_hex_color(text)?;
    let alpha = (rgba[3].clamp(0.0, 1.0) * 255.0).round() as u8;
    (alpha < 255).then_some(alpha)
}

pub(super) fn brush_color_to_srgb_bytes_with_space(
    value: &Value,
    space: Option<yanshi_render::color::ColorSpace>,
) -> Result<[u8; 3]> {
    let rgba =
        yanshi_render::color::parse_spec_color_with_space(value, space).ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                yanshi_render::color::color_error(value)
                    .unwrap_or_else(|| "颜色格式非法".to_owned())
            )
        })?;
    Ok([
        yanshi_render::color::linear_to_byte_exact(rgba[0]),
        yanshi_render::color::linear_to_byte_exact(rgba[1]),
        yanshi_render::color::linear_to_byte_exact(rgba[2]),
    ])
}

pub(super) fn densify_for_ramp(
    points: &[(f64, f64, f64)],
    step: f64,
    max_points: usize,
) -> Vec<(f64, f64, f64)> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let distance =
        |a: (f64, f64, f64), b: (f64, f64, f64)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let total: f64 = points
        .windows(2)
        .map(|pair| distance(pair[0], pair[1]))
        .sum();
    let count = ((total / step).ceil() as usize).clamp(2, max_points.max(2));
    let mut out = Vec::with_capacity(count);
    out.push(points[0]);
    let mut travelled = 0.0f64;
    let mut target = total / (count - 1) as f64;
    let mut cursor = 1usize;
    let mut segment_start = points[0];
    let mut segment_length = distance(points[0], points[1]);
    while out.len() < count {
        while cursor < points.len() && travelled + segment_length < target {
            travelled += segment_length;
            segment_start = points[cursor];
            cursor += 1;
            if cursor >= points.len() {
                break;
            }
            segment_length = distance(points[cursor - 1], points[cursor]);
        }
        if cursor >= points.len() {
            break;
        }
        let remaining = (target - travelled).max(0.0);
        let t = if segment_length <= f64::EPSILON {
            0.0
        } else {
            (remaining / segment_length).clamp(0.0, 1.0)
        };
        let next = points[cursor];
        out.push((
            segment_start.0 + (next.0 - segment_start.0) * t,
            segment_start.1 + (next.1 - segment_start.1) * t,
            segment_start.2 + (next.2 - segment_start.2) * t,
        ));
        target += total / (count - 1) as f64;
    }
    if out.len() < 2 {
        out.push(points[points.len() - 1]);
    }
    out
}

pub(super) fn apply_tremor(
    points: &[(f64, f64, f64)],
    amount: f64,
    seed: u64,
) -> Vec<(f64, f64, f64)> {
    if amount <= 0.0 || points.len() < 2 {
        return points.to_vec();
    }
    let amount = amount.clamp(0.0, 1.0);
    let lattice = |index: i64| -> f64 {
        let mut x = (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ seed.wrapping_mul(0xD1B5_4A32_D192_ED03);
        x ^= x >> 30;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^= x >> 31;
        (x as f64 / u64::MAX as f64) * 2.0 - 1.0
    };
    let noise = |s: f64, lambda: f64| -> f64 {
        let t = s / lambda.max(1e-6);
        let i = t.floor();
        let f = t - i;
        let smooth = 0.5 - 0.5 * (std::f64::consts::PI * f).cos();
        let a = lattice(i as i64);
        let b = lattice(i as i64 + 1);
        a + (b - a) * smooth
    };
    let mut arc = vec![0.0_f64; points.len()];
    for i in 1..points.len() {
        let dx = points[i].0 - points[i - 1].0;
        let dy = points[i].1 - points[i - 1].1;
        arc[i] = arc[i - 1] + (dx * dx + dy * dy).sqrt();
    }
    let mut out = Vec::with_capacity(points.len());
    for (index, point) in points.iter().enumerate() {
        let prev = if index > 0 { points[index - 1] } else { *point };
        let next = if index + 1 < points.len() {
            points[index + 1]
        } else {
            *point
        };
        let (tx, ty) = (next.0 - prev.0, next.1 - prev.1);
        let norm = (tx * tx + ty * ty).sqrt().max(1e-9);
        let (nx, ny) = (-ty / norm, tx / norm);
        let s = arc[index];
        let wrist = noise(s, 90.0);
        let tremor = noise(s, 28.0);
        let offset = amount * (wrist * 1.8 + tremor * 0.7);
        let pressure = (point.2 * (1.0 + 0.03 * wrist * amount)).clamp(0.0, 1.0);
        out.push((point.0 + nx * offset, point.1 + ny * offset, pressure));
    }
    out
}

pub(super) fn apply_glaze_passes(
    points: &[(f64, f64, f64)],
    passes: usize,
    spacing: f64,
) -> Vec<(f64, f64, f64)> {
    if passes <= 1 || points.len() < 2 || spacing <= 0.0 {
        return points.to_vec();
    }
    let passes = passes.min(8);
    let mut out = Vec::with_capacity(points.len() * passes);
    for (index, point) in points.iter().enumerate() {
        let prev = if index > 0 { points[index - 1] } else { *point };
        let next = if index + 1 < points.len() {
            points[index + 1]
        } else {
            *point
        };
        let (tx, ty) = (next.0 - prev.0, next.1 - prev.1);
        let norm = (tx * tx + ty * ty).sqrt().max(1e-9);
        let (nx, ny) = (-ty / norm, tx / norm);
        for pass in 0..passes {
            let offset = (pass as f64 - (passes as f64 - 1.0) / 2.0) * spacing;
            out.push((point.0 + nx * offset, point.1 + ny * offset, point.2));
        }
    }
    out
}

pub(super) fn apply_curvature_dwell(
    points: &[(f64, f64, f64)],
    strength: f64,
) -> Vec<(f64, f64, f64)> {
    if strength <= 0.0 || points.len() < 3 {
        return points.to_vec();
    }
    let strength = strength.clamp(0.0, 1.0);
    let mut out: Vec<(f64, f64, f64)> = Vec::with_capacity(points.len() * 2);
    out.push(points[0]);
    for window in points.windows(3) {
        let (a, b, c) = (window[0], window[1], window[2]);
        let (v1x, v1y) = (b.0 - a.0, b.1 - a.1);
        let (v2x, v2y) = (c.0 - b.0, c.1 - b.1);
        let n1 = (v1x * v1x + v1y * v1y).sqrt().max(1e-9);
        let n2 = (v2x * v2x + v2y * v2y).sqrt().max(1e-9);
        let cos = ((v1x * v2x + v1y * v2y) / (n1 * n2)).clamp(-1.0, 1.0);
        let turn = cos.acos();
        let normalized = (turn / std::f64::consts::PI).clamp(0.0, 1.0);
        let extra = (strength * 8.0 * normalized.powf(2.0 / 3.0)).round() as usize;
        out.push(b);
        for step in 1..=extra {
            let t = step as f64 / (extra + 1) as f64;
            out.push((
                b.0 + (c.0 - b.0) * t,
                b.1 + (c.1 - b.1) * t,
                b.2 + (c.2 - b.2) * t,
            ));
        }
    }
    out.push(points[points.len() - 1]);
    out
}

/// **Catmull-Rom 平滑**（把控制点当样条重采样 ⇒ 手写折线不再有硬角）。
pub fn smooth_stroke_points(points: &[(f64, f64, f64)]) -> Vec<(f64, f64, f64)> {
    let points: Vec<yanshi_render::brush::StrokePoint> = points
        .iter()
        .map(|(x, y, pressure)| yanshi_render::brush::StrokePoint {
            x: *x,
            y: *y,
            pressure: *pressure,
        })
        .collect();
    yanshi_render::brush::catmull_rom_smooth(&points, yanshi_render::brush::SMOOTH_SUBDIVISIONS)
        .into_iter()
        .map(|point| (point.x, point.y, point.pressure))
        .collect()
}

pub(super) fn area_preview_points(size: f64) -> Vec<(f64, f64, f64)> {
    let length = (size * 5.0).clamp(64.0, 160.0);
    let margin = size + 8.0;
    let amplitude = (size * 0.6).clamp(4.0, 24.0);
    let lanes: i32 = 5;
    let mut points = Vec::with_capacity(lanes as usize * 2);
    for lane in 0..lanes {
        let offset = (lane as f64 / (lanes - 1) as f64 - 0.5) * amplitude * 2.0;
        let y = margin + amplitude + offset;
        let (x0, x1) = if lane % 2 == 0 {
            (margin, margin + length)
        } else {
            (margin + length, margin)
        };
        points.push((x0, y, 0.85));
        points.push((x1, y, 0.85));
    }
    points
}

pub(super) fn default_preview_points(size: f64) -> Vec<(f64, f64, f64)> {
    let length = (size * 5.0).clamp(64.0, 160.0);
    let margin = size + 8.0;
    let amplitude = (size * 0.6).clamp(4.0, 24.0);
    let y = margin + amplitude;
    vec![
        (margin, y, 0.35),
        (margin + length * 0.34, y - amplitude * 2.0, 0.9),
        (margin + length * 0.67, y + amplitude * 2.0, 0.5),
        (margin + length, y, 0.35),
    ]
}

#[derive(Clone, Copy)]
pub(super) struct PaintRegion {
    /// 左 ✓。
    pub(super) x0: i32,
    /// 上 ✓。
    pub(super) y0: i32,
    /// 右（不含 ✓）。
    pub(super) x1: i32,
    /// 下（不含 ✓）。
    pub(super) y1: i32,
    /// 宽 ✓。
    pub(super) width: usize,
    /// 高 ✓。
    pub(super) height: usize,
}

impl PaintRegion {
    /// 由 `brush_stroke_region` 的元组构造 ✓（那份公式只写一份 ✓）。
    pub(super) fn from_bounds(bounds: (i32, i32, i32, i32, usize, usize)) -> Self {
        Self {
            x0: bounds.0,
            y0: bounds.1,
            x1: bounds.2,
            y1: bounds.3,
            width: bounds.4,
            height: bounds.5,
        }
    }

    /// **裁到画布内** ✓ —— 区域与画布取**交集** ✓（画布之外没有像素 ✓）。
    pub(super) fn clamped(self, canvas_width: u32, canvas_height: u32) -> Self {
        let x0 = self.x0.clamp(0, canvas_width as i32);
        let y0 = self.y0.clamp(0, canvas_height as i32);
        let x1 = self.x1.clamp(0, canvas_width as i32);
        let y1 = self.y1.clamp(0, canvas_height as i32);
        Self {
            x0,
            y0,
            x1,
            y1,
            width: (x1 - x0).max(1) as usize,
            height: (y1 - y0).max(1) as usize,
        }
    }
}

pub(super) fn read_surface_region(
    surface: &hokusai::tile_mem::MemSurface,
    region: PaintRegion,
) -> (Vec<u8>, usize) {
    let PaintRegion {
        x0,
        y0,
        x1,
        y1,
        width,
        height,
    } = region;
    let mut rgba = vec![0u8; width * height * 4];
    let mut painted = 0usize;
    for tile_y in (y0.div_euclid(64))..=(y1.div_euclid(64)) {
        for tile_x in (x0.div_euclid(64))..=(x1.div_euclid(64)) {
            let Some(tile) = surface.tile(tile_x, tile_y) else {
                continue;
            };
            for row in 0..64i32 {
                for column in 0..64i32 {
                    let pixel = tile[row as usize][column as usize];
                    let alpha15 = u32::from(pixel[3]);
                    if row == 1 && column == 27 && std::env::var_os("YANSHI_OPEN_TIMING").is_some()
                    {
                        eprintln!("fix15_dump side=server pixel={:?}", pixel);
                    }
                    let straight_byte = |channel: u16| -> u8 {
                        if alpha15 == 0 {
                            return 0;
                        }
                        ((u32::from(channel) * 32767 / alpha15).min(32767) >> 7) as u8
                    };
                    let r = straight_byte(pixel[0]);
                    let g = straight_byte(pixel[1]);
                    let b = straight_byte(pixel[2]);
                    let a = (pixel[3].min(32767) >> 7) as u8;
                    if a == 0 && r == 0 && g == 0 && b == 0 {
                        continue;
                    }
                    let doc_x = tile_x * 64 + column;
                    let doc_y = tile_y * 64 + row;
                    if doc_x < x0 || doc_y < y0 || doc_x >= x1 || doc_y >= y1 {
                        continue;
                    }
                    let at = ((doc_y - y0) as usize * width + (doc_x - x0) as usize) * 4;
                    rgba[at] = r;
                    rgba[at + 1] = g;
                    rgba[at + 2] = b;
                    rgba[at + 3] = a;
                    painted += 1;
                }
            }
        }
    }
    (rgba, painted)
}

pub(super) static STAMP_DAB_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(super) fn radius_evaluated_value(
    brush: &hokusai::Brush,
    setting: hokusai::BrushSetting,
) -> f64 {
    let sv = brush.get(setting);
    let mut value = f64::from(sv.base_value);
    let radius_log = brush.get(hokusai::BrushSetting::Radius).base_value;
    for mapping in &sv.inputs {
        if mapping.input == hokusai::BrushInput::BrushRadius {
            value += f64::from(mapping.eval(radius_log));
        }
    }
    value
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stamp_stroke_from(
    brush: &hokusai::Brush,
    state: &mut hokusai::BrushState,
    surface: &mut hokusai::tile_mem::MemSurface,
    points: &[(f64, f64, f64)],
    previous: &mut Option<(f64, f64, f64)>,
    dtimes: &[f64],
    sensors: BrushSensors,
    skip_smudge: bool,
) -> usize {
    stamp_stroke_from_with_tilts(
        brush,
        state,
        surface,
        points,
        None,
        previous,
        dtimes,
        sensors,
        skip_smudge,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stamp_stroke_from_with_tilts(
    brush: &hokusai::Brush,
    state: &mut hokusai::BrushState,
    surface: &mut hokusai::tile_mem::MemSurface,
    points: &[(f64, f64, f64)],
    tilts: Option<&[(f32, f32)]>,
    previous: &mut Option<(f64, f64, f64)>,
    dtimes: &[f64],
    sensors: BrushSensors,
    skip_smudge: bool,
) -> usize {
    let __t_stamp = std::time::Instant::now();
    let __stamp_probe = std::env::var_os("YANSHI_RENDER_PROBE").is_some();
    const STEP_SECONDS: f64 = 0.01;
    let smudge_amount =
        radius_evaluated_value(brush, hokusai::BrushSetting::Smudge).clamp(0.0, 1.0);
    let smudge_length = radius_evaluated_value(brush, hokusai::BrushSetting::SmudgeLength).max(0.0);
    let stroke_radius = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value).exp();
    let stroke_radius = if stroke_radius.is_finite() && stroke_radius > 0.0 {
        stroke_radius
    } else {
        0.0
    };
    let drag_length = smudge_length * stroke_radius;
    let smudge_step = smudge_step_amount(smudge_amount, stroke_radius, brush);
    let total_len: f32 = points
        .windows(2)
        .map(|w| {
            let dx = w[1].0 - w[0].0;
            let dy = w[1].1 - w[0].1;
            (dx * dx + dy * dy).sqrt() as f32
        })
        .sum();
    state.stroke_total_length = total_len;
    state.stroke_current_length = 0.0;

    let mut steps = 0usize;
    let mut prev_tilt: (f32, f32) = (sensors.xtilt, sensors.ytilt);
    for (index, (x, y, pressure)) in points.iter().enumerate() {
        let cur_tilt = tilts
            .and_then(|arr| arr.get(index).copied())
            .unwrap_or((sensors.xtilt, sensors.ytilt));
        let provided = dtimes.get(index).copied().unwrap_or(-1.0);
        let (segment_seconds, distribute) = if provided >= 0.0 {
            (provided, true)
        } else {
            (STEP_SECONDS, false)
        };
        match *previous {
            None => {
                // 提笔低压力出锋时同步衰减侧锋倾角展宽，确保笔尖自然收拢为中锋针尖
                let p0 = *pressure as f32;
                let tilt_taper0 = if p0 < 0.18 {
                    let u = (p0 / 0.18).clamp(0.0, 1.0);
                    u * u
                } else {
                    1.0
                };
                brush.stroke_to(
                    state,
                    surface,
                    *x as f32,
                    *y as f32,
                    p0,
                    cur_tilt.0 * tilt_taper0,
                    cur_tilt.1 * tilt_taper0,
                    STEP_SECONDS,
                );
                steps += 1;
            }
            Some((px, py, pp)) => {
                let distance = ((x - px).powi(2) + (y - py).powi(2)).sqrt();
                let divisions = ((distance / 2.0).ceil() as usize).clamp(1, 4096);
                let sub_dist = distance / divisions.max(1) as f64;
                for step in 1..=divisions {
                    let t = step as f64 / divisions as f64;
                    let tf = t as f32;
                    let ix = px + (x - px) * t;
                    let iy = py + (y - py) * t;
                    let ip = pp + (pressure - pp) * t;
                    let ip_f = ip as f32;
                    let tilt_taper = if ip_f < 0.18 {
                        let u = (ip_f / 0.18).clamp(0.0, 1.0);
                        u * u
                    } else {
                        1.0
                    };
                    let itx = (prev_tilt.0 + (cur_tilt.0 - prev_tilt.0) * tf) * tilt_taper;
                    let ity = (prev_tilt.1 + (cur_tilt.1 - prev_tilt.1) * tf) * tilt_taper;
                    brush.stroke_to(
                        state,
                        surface,
                        ix as f32,
                        iy as f32,
                        ip_f,
                        itx,
                        ity,
                        if distribute {
                            segment_seconds / divisions.max(1) as f64
                        } else {
                            // 按物理弧长等比例推进步时，避免高密折线采样放大 dtime 导致湿墨提前枯竭
                            (STEP_SECONDS * (sub_dist / 2.0)).max(1e-4)
                        },
                    );
                    if smudge_amount > 0.0 && !skip_smudge && drag_length > 0.0 {
                        yanshi_render::brush::smudge_dab(
                            surface,
                            (ix, iy),
                            stroke_radius,
                            (x - px, y - py),
                            drag_length,
                            smudge_step,
                        );
                    }
                    steps += 1;
                }
            }
        }
        *previous = Some((*x, *y, *pressure));
        prev_tilt = cur_tilt;
    }
    if __stamp_probe {
        let ms = __t_stamp.elapsed().as_secs_f64() * 1000.0;
        STAMP_DAB_NS.fetch_add(
            __t_stamp.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        eprintln!(
            "PROBE 印章：{ms:.1} ms（{} 枚 dab ✓）｜累计 {:.1} ms",
            steps,
            STAMP_DAB_NS.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6
        );
    }
    steps
}

/// 这支笔刷**会不会读画布** ✓ —— 只有会读的才需要把底图喂进引擎 ✓（其余不喂 ✓，读回里自然只有这笔画下的墨 ✓）。
pub fn myb_text_reads_the_canvas(text: &str) -> bool {
    hokusai::myb::from_str(text)
        .map(|brush| brush_reads_the_canvas(&brush))
        .unwrap_or(false)
}

pub(super) fn brush_pressure_response(brush: &hokusai::Brush) -> (bool, Vec<&'static str>) {
    let settings: Vec<&'static str> = hokusai::BrushSetting::ALL
        .iter()
        .filter(|setting| {
            brush
                .get(**setting)
                .inputs
                .iter()
                .any(|mapping| mapping.input == hokusai::BrushInput::Pressure)
        })
        .map(|setting| setting.cname())
        .collect();
    (!settings.is_empty(), settings)
}

/// **这支笔刷是不是纯橡皮**（Y26-001 路线 B）：**判定只有这一处** ✗ —— 实现已收拢进
pub use yanshi_render::brush::brush_is_pure_eraser;

/// **这支笔刷会不会读画布** ✓（涂抹 / colorize / posterize / lock_alpha ✓）—— 公开出来，
pub fn brush_reads_the_canvas(brush: &hokusai::Brush) -> bool {
    let smudge_reads = {
        let value = brush.get(hokusai::BrushSetting::Smudge);
        let max_sum: f32 = value
            .inputs
            .iter()
            .map(|mapping| {
                mapping
                    .points
                    .iter()
                    .map(|(_, y)| *y)
                    .reduce(f32::max)
                    .unwrap_or(0.0)
            })
            .sum();
        value.base_value > 0.0 || value.base_value + max_sum > 0.0
    };
    let reads = |setting: hokusai::BrushSetting| {
        let value = brush.get(setting);
        value.base_value > 0.0 || !value.inputs.is_empty()
    };
    smudge_reads
        || reads(hokusai::BrushSetting::Colorize)
        || reads(hokusai::BrushSetting::Posterize)
        || reads(hokusai::BrushSetting::LockAlpha)
        || brush_is_pure_eraser(brush)
}

pub(super) fn prime_stroke_total_length(
    state: &mut hokusai::BrushState,
    points: &[(f64, f64, f64)],
) {
    state.stroke_total_length = yanshi_core::stroke_length::total_length(points);
}

pub(crate) fn landed_reason(
    clipped: u64,
    ink_footprint: u64,
    max_delta: u64,
) -> (&'static str, bool) {
    if clipped == 0 {
        ("clipped_empty", false)
    } else if ink_footprint == 0 {
        ("zero_ink", false)
    } else if max_delta == 0 {
        ("invisible_on_background", false)
    } else {
        ("painted", true)
    }
}

pub(crate) fn origin_of(kind: AtomKind, payload: &Value) -> &'static str {
    if payload
        .get("source")
        .and_then(|source| source.get("brush"))
        .and_then(Value::as_str)
        .is_some()
        || kind == AtomKind::DrawStroke
        || (kind == AtomKind::ImportImage && payload.get("bitmap").is_none())
    {
        "drawn"
    } else if kind == AtomKind::ImportImage {
        "imported"
    } else if matches!(kind, AtomKind::CreateDocument | AtomKind::CreateLayer) {
        "system"
    } else {
        "generated"
    }
}

pub(crate) fn deposit_nudge(size: f64) -> f64 {
    (size * 0.5).max(4.0)
}

pub(crate) fn extend_short_path(
    points: &[(f64, f64, f64)],
    trigger: f64,
    target: f64,
) -> Option<Vec<(f64, f64, f64)>> {
    if points.is_empty() || !trigger.is_finite() || !target.is_finite() || target < trigger {
        return None;
    }
    let total_len: f64 = points
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum();
    if !total_len.is_finite() || total_len >= trigger {
        return None;
    }
    let need = target - total_len;
    let (lx, ly, lp) = points[points.len() - 1];
    for w in points.windows(2).rev() {
        let dx = w[1].0 - w[0].0;
        let dy = w[1].1 - w[0].1;
        let d = (dx * dx + dy * dy).sqrt();
        if d > 1e-9 {
            let mut out = points.to_vec();
            out.push((lx + dx / d * need, ly + dy / d * need, lp));
            return Some(out);
        }
    }
    let mut out = points.to_vec();
    out.push((lx + need, ly, lp));
    Some(out)
}

pub(super) fn brush_deposit_mask(
    brush: &hokusai::Brush,
    size: f64,
    points: &[(f64, f64, f64)],
    region: PaintRegion,
    dtimes: &[f64],
) -> Vec<u8> {
    let mut state = hokusai::BrushState::default();
    prime_stroke_total_length(&mut state, points);
    let mut surface = hokusai::tile_mem::MemSurface::new();
    let owned_points: Vec<(f64, f64, f64)>;
    let points: &[(f64, f64, f64)] =
        match extend_short_path(points, deposit_nudge(size), deposit_nudge(size)) {
            Some(extended) => {
                owned_points = extended;
                &owned_points
            }
            None => points,
        };
    let mut previous: Option<(f64, f64, f64)> = None;
    let _ = stamp_stroke_from(
        brush,
        &mut state,
        &mut surface,
        points,
        &mut previous,
        dtimes,
        BrushSensors::default(),
        true,
    );
    read_surface_region(&surface, region).0
}

pub(super) fn load_brush(
    workspace: &Workspace,
    brush_name: &str,
) -> Result<(String, hokusai::Brush)> {
    let name = if brush_name.ends_with(".myb") {
        brush_name.to_owned()
    } else {
        format!("{brush_name}.myb")
    };
    let path = match workspace.resolve_asset("brush", &name) {
        Ok(path) => path,
        Err(original) => {
            let all = workspace.list_assets("brush").unwrap_or_default();
            let names: Vec<String> = all.iter().map(|entry| entry.name.clone()).collect();
            let lowered = name.to_lowercase();
            if let Some(exact_case) = names
                .iter()
                .find(|candidate| candidate.to_lowercase() == lowered)
            {
                let (found, brush) = load_brush(workspace, exact_case)?;
                return Ok((found, brush));
            }
            let stem = name.trim_end_matches(".myb").to_lowercase();
            let best = names
                .iter()
                .filter_map(|candidate| {
                    let lower = candidate.to_lowercase();
                    let shared = stem
                        .chars()
                        .zip(lower.chars())
                        .take_while(|(a, b)| a == b)
                        .count();
                    let hit = shared >= 3 || (stem.len() >= 3 && lower.contains(&stem));
                    hit.then_some((shared, candidate))
                })
                .max_by_key(|(shared, _)| *shared);
            let hint = match best {
                Some((_, candidate)) => format!("你是不是要找 {candidate}？"),
                None => "可用笔刷名见 list_assets{kind:\"brush\"}".to_owned(),
            };
            let _ = original;
            return Err(err_detail!(
                ReferenceNotFound,
                format!(
                    "找不到 brush「{name}」⇒ {hint}（名字可省 .myb、大小写不敏感 ✓；共 {} 支）",
                    names.len()
                )
            ));
        }
    };
    let json_text = std::fs::read_to_string(&path).map_err(|error| {
        err_detail!(
            ReferenceNotFound,
            format!("读不到笔刷 {}：{error}", path.display())
        )
    })?;
    let brush: hokusai::Brush = hokusai::myb::from_str(&json_text).map_err(|error| {
        err_detail!(
            InvalidArgument,
            format!("{} 不是能解析的 .myb：{error}", path.display())
        )
    })?;
    Ok((name, brush))
}

pub(crate) fn brush_source_is_replayable(workspace: &Workspace, source: &Value) -> bool {
    brush_source_replay_rejection(workspace, source).is_none()
}

pub(super) fn brush_source_replay_rejection(
    workspace: &Workspace,
    source: &Value,
) -> Option<&'static str> {
    if source.get("kind").and_then(Value::as_str) != Some("brush") {
        return Some("kind_not_brush");
    }
    let Some(brush) = source.get("brush").and_then(Value::as_str) else {
        return Some("brush_absent");
    };
    match load_brush(workspace, brush) {
        Ok((_, parsed)) => {
            if brush_reads_the_canvas(&parsed) {
                Some("reads_canvas")
            } else {
                None
            }
        }
        Err(_) => Some("brush_unreadable"),
    }
}

pub(crate) fn payload_brush_source(payload: &Value) -> Option<&Value> {
    payload
        .get("source")
        .filter(|value| !value.is_null())
        .or_else(|| {
            payload
                .get("data")
                .and_then(|data| data.get("source"))
                .filter(|value| !value.is_null())
        })
}

pub(crate) fn payloads_replay_rejection(
    workspace: &Workspace,
    payloads: Option<&Vec<Value>>,
) -> &'static str {
    let Some(payloads) = payloads.filter(|ps| !ps.is_empty()) else {
        return "unreferenced";
    };
    for payload in payloads {
        let Some(source) = payload_brush_source(payload) else {
            return "no_source";
        };
        if let Some(reason) = brush_source_replay_rejection(workspace, source) {
            return reason;
        }
    }
    "all_replayable_but_kept"
}

pub(crate) fn replay_brush_paint(ctx: &mut ToolContext<'_>, source: &Value) -> Result<BrushPaint> {
    let brush = source
        .get("brush")
        .and_then(Value::as_str)
        .ok_or_else(|| err_detail!(InvalidArgument, "source 里没有 brush ⇒ 不能重放".to_owned()))?
        .to_owned();
    let mut points = brush_points_from_json(source.get("points"))?;
    if source
        .get("smooth")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        points = smooth_stroke_points(&points);
    }
    let color = source.get("color").filter(|value| !value.is_null());
    let color_to = source.get("color_to").filter(|value| !value.is_null());
    let sensors = match source.get("sensors").filter(|value| !value.is_null()) {
        Some(value) => brush_sensors_from_value(value)?,
        None => BrushSensors::default(),
    };
    let color_space = color_space_from_value(source.get("color_space"))?;
    let brush_params = source.get("brush_params").filter(|value| !value.is_null());
    let dtimes: Vec<f64> = match source.get("times") {
        Some(Value::Array(items)) => {
            let times: Vec<Option<f64>> = items.iter().map(|item| item.as_f64()).collect();
            dtimes_from_times(&times)
        }
        _ => Vec::new(),
    };
    let dtimes_ref: &[f64] = &dtimes;
    let color_mixing = match source.get("color_mixing") {
        None | Some(Value::Null) => yanshi_render::color::ColorMixing::Rgb,
        Some(Value::String(name)) => {
            yanshi_render::color::ColorMixing::parse(name).ok_or_else(|| {
                err_detail!(
                    InvalidArgument,
                    format!("source 里的 color_mixing 非法：{name}")
                )
            })?
        }
        Some(_) => {
            return Err(err_detail!(
                InvalidArgument,
                "source 里的 color_mixing 必须是字符串".to_owned()
            ));
        }
    };
    paint_brush(
        ctx,
        &brush,
        &points,
        source.get("size").and_then(Value::as_f64),
        color,
        color_to,
        source.get("opacity").and_then(Value::as_f64),
        source.get("hardness").and_then(Value::as_f64),
        false,
        None,
        brush_params,
        color_mixing,
        dtimes_ref,
        None,
        sensors,
        color_space,
    )
}

pub(crate) fn replay_brush_bitmap(
    workspace: &mut Workspace,
    doc_id: &str,
    source: &Value,
) -> Result<Vec<u8>> {
    let mut ctx = ToolContext::new(workspace, doc_id, "system:replay", "session:replay");
    let paint = replay_brush_paint(&mut ctx, source)?;
    Ok(paint.rgba)
}

pub(super) const BRUSH_PARAM_GLOSSES: &[(&str, &str)] = &[
    ("opaque", "不透明度（0=透明，1=不透明）"),
    ("opaque_multiply", "不透明度乘数（缺省随压感 0→1）"),
    ("opaque_linearize", "不透明度线性化开关（0/1）"),
    ("radius_logarithmic", "笔尖半径（对数标度）"),
    ("hardness", "硬度（边缘锐度，0=最软，1=最硬）"),
    ("anti_aliasing", "抗锯齿量（0/1 开关）"),
    ("dabs_per_basic_radius", "每单位基础半径的落点数"),
    ("dabs_per_actual_radius", "每单位实际半径的落点数"),
    ("dabs_per_second", "每秒落点数"),
    ("radius_by_random", "半径随机量"),
    ("speed1_slowness", "速度 1 平滑时间"),
    ("speed2_slowness", "速度 2 平滑时间"),
    ("speed1_gamma", "速度 1 响应曲率"),
    ("speed2_gamma", "速度 2 响应曲率"),
    ("speed_ink", "速度出墨量"),
    ("pressure_shape", "压感曲线形态"),
    ("stroke_taper", "笔触收尾渐细量"),
    ("offset_by_random", "随机偏移量"),
    ("offset_by_speed", "速度偏移量"),
    ("offset_by_speed_slowness", "速度偏移平滑时间"),
    ("slow_tracking", "慢速跟随量（落点滞后平滑）"),
    ("slow_tracking_per_dab", "每落点跟随量"),
    ("tracking_noise", "跟随噪声量"),
    ("color_h", "笔尖颜色色相基值"),
    ("color_s", "笔尖颜色饱和度基值"),
    ("color_v", "笔尖颜色明度基值"),
    ("restore_color", "向原色恢复量"),
    ("change_color_h", "颜色色相变化量"),
    ("change_color_l", "颜色亮度变化量"),
    ("change_color_hsl_s", "颜色 HSL 饱和度变化量"),
    ("change_color_v", "颜色明度变化量"),
    ("change_color_hsv_s", "颜色 HSV 饱和度变化量"),
    ("smudge", "涂抹量（抹开已有颜色）"),
    ("smudge_length", "涂抹长度"),
    ("smudge_length_log", "涂抹长度对数"),
    ("smudge_radius_log", "涂抹半径对数"),
    ("eraser", "橡皮擦开关（1=擦除）"),
    ("stroke_threshold", "起笔阈值（低于此压力不出墨）"),
    ("stroke_duration_logarithmic", "笔触持续时间（对数）"),
    ("stroke_holdtime", "按住停留时间"),
    ("custom_input", "自定义输入值"),
    ("custom_input_slowness", "自定义输入平滑时间"),
    ("elliptical_dab_ratio", "椭圆笔尖长短比"),
    ("elliptical_dab_angle", "椭圆笔尖角度（度）"),
    ("direction_filter", "笔尖方向平滑量"),
    ("lock_alpha", "锁定透明通道开关（只改颜色不改 alpha）"),
    ("colorize", "着色量"),
    ("snap_to_pixel", "对齐像素开关"),
    ("pressure_gain_log", "压感增益对数"),
    ("posterize", "海报化开关（色阶量化）"),
    ("posterize_num", "海报化程度"),
    ("paint_mode", "混色模式（0=直接，1=光谱颜料）"),
    ("smudge_transparency", "涂抹透明度量"),
    ("offset_y", "落点 Y 偏移"),
    ("offset_x", "落点 X 偏移"),
    ("offset_angle", "落点偏移方向角"),
    ("offset_angle_asc", "偏移角上升量"),
    ("offset_angle_view", "偏移角视角量"),
    ("offset_angle_2", "第二偏移方向角"),
    ("offset_angle_2_asc", "第二偏移角上升量"),
    ("offset_angle_2_view", "第二偏移角视角量"),
    ("offset_angle_adj", "偏移角调整量"),
    ("offset_multiplier", "偏移倍率"),
    ("gridmap_scale", "网格笔尖缩放"),
    ("gridmap_scale_x", "网格笔尖 X 缩放"),
    ("gridmap_scale_y", "网格笔尖 Y 缩放"),
];

pub(super) const BRUSH_PARAM_GLOSS_PENDING: &str = "（语义待补）";

pub(crate) struct BrushParamCatalogEntry {
    /// 规范名（`BrushSetting::cname()`）。
    pub cname: &'static str,
    /// 空笔刷实测缺省 `base_value`。
    pub default_base: f32,
    /// 空笔刷里该设置是否另带输入曲线（如 `opaque_multiply` 的 pressure 曲线）。
    pub has_inputs: bool,
    /// 一句话语义；缺失时为占位标记。
    pub gloss: &'static str,
}

pub(crate) fn brush_params_catalog_entries() -> Vec<BrushParamCatalogEntry> {
    let empty = hokusai::myb::from_str("{}").ok();
    hokusai::BrushSetting::ALL
        .iter()
        .map(|setting| {
            let cname = setting.cname();
            let (default_base, has_inputs) = match &empty {
                Some(brush) => {
                    let value = brush.get(*setting);
                    (value.base_value, !value.inputs.is_empty())
                }
                None => (0.0, false),
            };
            let gloss = BRUSH_PARAM_GLOSSES
                .iter()
                .find(|(name, _)| *name == cname)
                .map(|(_, gloss)| *gloss)
                .unwrap_or(BRUSH_PARAM_GLOSS_PENDING);
            BrushParamCatalogEntry {
                cname,
                default_base,
                has_inputs,
                gloss,
            }
        })
        .collect()
}

pub(crate) fn brush_params_catalog_text() -> String {
    let entries = brush_params_catalog_entries();
    let mut out = String::new();
    out.push_str(&format!(
        "`brush_params` 子键描述表（{} 项，与 `BrushSetting::ALL` 同步生成）：\n",
        entries.len()
    ));
    out.push_str("- 每个值必须是数值，覆盖该设置的 `base_value`（inputs 动力学曲线不动）。\n");
    out.push_str("- schema 不拦未知键（`additionalProperties: true`），但引擎应用时校验规范名：未知键报 invalid_argument 并给相近名提示。\n");
    out.push_str("- 语义别名组（`hand_jitter` 等，见 `docs/design/brush-params.md`）也接受，展开成真名后按本表计。\n");
    out.push_str("- 缺省列 = 该笔刷 `.myb` 未写该项时生效的 libmypaint 缺省；其余项缺省 0.0。\n");
    for entry in &entries {
        out.push_str(&format!("- `{}`（缺省 {}", entry.cname, entry.default_base));
        if entry.has_inputs {
            out.push_str("，另带输入曲线");
        }
        out.push_str(&format!("）— {}\n", entry.gloss));
    }
    out
}

/// **`.myb` 落笔的唯一实现** ✓ —— 解析笔刷 ✓、按 `size` / `color` 覆盖 ✓、补间 ✓、盖章 ✓、读回 RGBA ✓。
#[allow(clippy::too_many_arguments)]
/// **★ `brush_params`：覆盖 `.myb` 的**任意字段** ✗ ★**（**需求文档 P0 #4 ✓）★
pub const BRUSH_ALIASES: [&str; 4] = [
    "hand_jitter",
    "speed_gain",
    "color_variance",
    "smudge_amount",
];

pub(super) fn semantic_brush_alias(key: &str) -> Option<&'static [&'static str]> {
    match key {
        "hand_jitter" => Some(&["slow_tracking", "tracking_noise", "offset_by_random"]),
        "speed_gain" => Some(&[
            "speed1_gamma",
            "speed2_gamma",
            "speed1_slowness",
            "speed2_slowness",
        ]),
        "color_variance" => Some(&["change_color_h", "change_color_v", "change_color_hsl_s"]),
        "smudge_amount" => Some(&["smudge", "smudge_length", "smudge_transparency"]),
        _ => None,
    }
}

pub(super) fn alias_scale(group_key: &str, name: &str) -> f32 {
    match (group_key, name) {
        ("color_variance", _) => 0.2,
        _ => 1.0,
    }
}

#[derive(Debug, Clone)]
pub(super) struct BrushParamsReport {
    pub(super) applied: usize,
    pub(super) override_mode: &'static str,
    pub(super) curve_modulated_keys: Vec<String>,
}

impl BrushParamsReport {
    pub(super) fn to_json(&self) -> Value {
        let mut obj = json!({
            "applied": self.applied,
            "override_mode": self.override_mode,
            "curve_modulated_keys": self.curve_modulated_keys,
        });
        if !self.curve_modulated_keys.is_empty() && self.override_mode == "base" {
            obj["hint"] = json!(
                "这些字段在 .myb 预设中带有内部输入曲线（如 brush_radius/pressure/stroke），可能叠加或覆盖 base_value；如需强制固定为给定值，请传 override_mode='force'（或 brush_params._override_mode='force'）"
            );
        }
        obj
    }
}

pub(super) fn apply_brush_params_with_mode(
    brush: &mut hokusai::Brush,
    params: &Value,
    force_override: bool,
) -> Result<BrushParamsReport> {
    let object = params
        .as_object()
        .ok_or_else(|| err_detail!(InvalidArgument, "brush_params 必须是对象：{规范名: 数值}"))?;
    let effective_force = force_override
        || object
            .get("_override_mode")
            .and_then(Value::as_str)
            .is_some_and(|m| matches!(m, "force" | "replace"));
    // BUG-01: When `_explicit_keys` is present, `override_mode: "force"` only clears curves on
    // keys explicitly passed by the caller in `brush_params`, preserving preset shape/pressure curves
    // (such as elliptical_dab_ratio, hardness) on intent-derived or unpassed settings.
    let explicit_keys: Option<std::collections::HashSet<&str>> = object
        .get("_explicit_keys")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect());
    let mut applied = 0usize;
    let mut curve_modulated_keys = Vec::new();
    for (key, value) in object {
        if key == "_override_mode" || key == "_explicit_keys" || key == "_min_dab_guarantee" {
            continue;
        }
        let force_this_key = effective_force
            && explicit_keys
                .as_ref()
                .is_none_or(|set| set.contains(key.as_str()));
        let number = value
            .as_f64()
            .ok_or_else(|| err_detail!(InvalidArgument, format!("brush_params.{key} 必须是数值")))?
            as f32;
        if let Some(group) = semantic_brush_alias(key) {
            for name in group {
                if let Some(setting) = hokusai::BrushSetting::from_cname(name) {
                    let scaled = number * alias_scale(key, name);
                    if force_this_key {
                        brush.set(setting, hokusai::SettingValue::constant(scaled));
                    } else {
                        if !brush.get(setting).inputs.is_empty() {
                            curve_modulated_keys.push((*name).to_owned());
                        }
                        brush.get_mut(setting).base_value = scaled;
                    }
                    applied += 1;
                }
            }
            continue;
        }
        match hokusai::BrushSetting::ALL.iter().find(|s| s.cname() == key) {
            Some(setting) => {
                if force_this_key {
                    brush.set(*setting, hokusai::SettingValue::constant(number));
                } else {
                    if !brush.get(*setting).inputs.is_empty() {
                        curve_modulated_keys.push(key.clone());
                    }
                    brush.get_mut(*setting).base_value = number;
                }
                applied += 1;
            }
            None => {
                let prefix: String = key.chars().take(3).collect();
                let mut hints: Vec<&str> = hokusai::BrushSetting::ALL
                    .iter()
                    .map(|s| s.cname())
                    .filter(|name| !prefix.is_empty() && name.starts_with(&prefix))
                    .take(6)
                    .collect();
                if hints.is_empty() {
                    hints = vec![
                        "smudge",
                        "opaque",
                        "dabs_per_actual_radius",
                        "elliptical_dab_ratio",
                    ];
                }
                bail_invalid!("brush_params 里没有「{key}」这个规范名（`.myb` 字段名）⇒ 相近的有：{}；完整清单见 list_brushes 的 params", hints.join("、"));
            }
        }
    }
    curve_modulated_keys.sort();
    curve_modulated_keys.dedup();
    Ok(BrushParamsReport {
        applied,
        override_mode: if effective_force { "force" } else { "base" },
        curve_modulated_keys,
    })
}

pub(super) fn apply_brush_params(brush: &mut hokusai::Brush, params: &Value) -> Result<usize> {
    apply_brush_params_with_mode(brush, params, false).map(|report| report.applied)
}

// **★ `#[allow(clippy::too_many_arguments)]` ✗ ★**（**第 254 轮 CI 抓到 ✓）
#[allow(clippy::too_many_arguments)]
pub(super) fn preview_background(args: &Value) -> Option<[u8; 4]> {
    let value = args.get("background")?;
    let channel = |name: &str, index: usize| -> Option<u8> {
        let raw = value
            .get(name)
            .and_then(Value::as_f64)
            .or_else(|| value.get(index).and_then(Value::as_f64))?;
        let byte = if raw > 1.0 { raw } else { raw * 255.0 };
        Some(byte.round().clamp(0.0, 255.0) as u8)
    };
    Some([
        channel("r", 0)?,
        channel("g", 1)?,
        channel("b", 2)?,
        channel("a", 3).unwrap_or(255),
    ])
}

#[allow(clippy::too_many_arguments)] // 13 个实参：笔刷渲染的完整上下文，拆结构体反而更难读
pub(super) fn merge_intent_brush_params(args: &Value) -> Result<Option<Value>> {
    const INTENT_ALIASES: [(&str, &str); 2] = [
        ("hand_tremor", "hand_jitter"),
        ("color_breath", "color_variance"),
    ];
    let mut map = Map::new();
    for (intent, alias) in INTENT_ALIASES {
        if let Some(v) = args.get(intent).and_then(Value::as_f64) {
            let v = v.clamp(0.0, 1.0);
            if v > 0.0 {
                map.insert(alias.to_string(), json!(v));
            }
        }
    }
    if let Some(v) = args.get("speed_ink").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            map.insert("speed_ink".to_string(), json!(v));
        }
    }
    if let Some(v) = args.get("pressure_shape").and_then(Value::as_f64) {
        let v = v.clamp(-1.0, 1.0);
        if v != 0.0 {
            map.insert("pressure_shape".to_string(), json!(v));
        }
    }
    if let Some(v) = args.get("stroke_taper").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            map.insert("stroke_taper".to_string(), json!(v));
        }
    }
    if let Some(v) = args.get("dry_brush").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            let dabs = 2.0 - 1.3 * v.powf(1.2);
            map.insert("dabs_per_basic_radius".to_string(), json!(dabs));
            map.insert("dabs_per_actual_radius".to_string(), json!(dabs));
            let size = args
                .get("size")
                .and_then(Value::as_f64)
                .unwrap_or(24.0)
                .max(1.0);
            let radius = size / 2.0;
            let offset = (0.45 * v).max(1.5 / radius);
            let rad_random = (0.55 * v).max(1.0 / radius);
            map.insert("offset_by_random".to_string(), json!(offset));
            map.insert("radius_by_random".to_string(), json!(rad_random));
            map.insert("elliptical_dab_ratio".to_string(), json!(1.0 + 2.5 * v));
            map.insert("opaque_multiply".to_string(), json!(1.0 - 0.55 * v));
        }
    }
    if let Some(v) = args.get("edge_soft").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            let hardness = 0.8 * (1.0 - v);
            map.insert("hardness".to_string(), json!(hardness));
        }
    }
    if let Some(v) = args.get("tilt_shade").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            let ratio = 1.0 + 2.0 * v; // 1.0 → 3.0
            let angle = 45.0 * v; // 0° → 45°
            map.insert("elliptical_dab_ratio".to_string(), json!(ratio));
            map.insert("elliptical_dab_angle".to_string(), json!(angle));
        }
    }
    if let Some(v) = args.get("scatter_texture").and_then(Value::as_f64) {
        let v = v.clamp(0.0, 1.0);
        if v > 0.0 {
            map.insert("offset_by_random".to_string(), json!(0.8 * v));
            map.insert("radius_by_random".to_string(), json!(0.5 * v));
        }
    }
    if let Some(edge) = args.get("edge") {
        match edge.as_str() {
            Some("hard") => {}
            Some("soft") => {
                let hardness = 0.8 * (1.0 - 0.4);
                map.insert("hardness".to_string(), json!(hardness));
            }
            Some("lost") => {
                map.insert("hardness".to_string(), json!(0.1));
            }
            Some(other) => {
                bail_invalid!("edge 只接受 hard/soft/lost，得到 \"{other}\"（可用值：hard=硬边、soft=羽化边、lost=消失边）");
            }
            None => {
                bail_invalid!(
                    "edge 必须是字符串（hard/soft/lost），得到 {}",
                    match edge {
                        Value::Null => "null",
                        Value::Bool(_) => "布尔",
                        Value::Number(_) => "数字",
                        Value::Array(_) => "数组",
                        Value::Object(_) => "对象",
                        _ => "文本",
                    }
                );
            }
        }
    }
    if let Some(v) = args.get("paint_push").and_then(Value::as_f64) {
        let p = v.clamp(0.0, 1.0);
        if p > 0.0 {
            map.insert("smudge".to_string(), json!(p.powf(0.85) * 0.85));
            map.insert("smudge_length".to_string(), json!(0.35 + 0.55 * p));
            map.insert("smudge_transparency".to_string(), json!(0.0));
        }
    }
    let has_intent_keys = !map.is_empty();
    if let Some(obj) = args.get("brush_params").and_then(Value::as_object) {
        let mut explicit = Vec::new();
        for (k, v) in obj {
            if k != "_override_mode" && k != "_explicit_keys" {
                explicit.push(Value::String(k.clone()));
            }
            map.insert(k.clone(), v.clone());
        }
        if has_intent_keys {
            map.insert("_explicit_keys".to_string(), Value::Array(explicit));
        }
    } else if has_intent_keys {
        map.insert("_explicit_keys".to_string(), Value::Array(Vec::new()));
    }
    if map.is_empty() {
        Ok(None)
    } else {
        Ok(Some(Value::Object(map)))
    }
}
