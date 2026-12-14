//! 通用光栅笔刷 stamping（设计文档 11.1）。

use crate::blend::BlendMode;
use crate::buffer::Buffer;
use crate::color::LinearRgba;
use crate::geometry::{dashed_line, dashed_line_variable};
use crate::prng::Prng;
use serde_json::Value;

/// 笔迹采样点。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokePoint {
    /// 文档坐标 x。
    pub x: f64,
    /// 文档坐标 y。
    pub y: f64,
    /// 压力（`0..1`，缺省为 1）。
    pub pressure: f64,
}

/// 笔迹几何。
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeGeometry {
    /// 采样点序列。
    pub points: Vec<StrokePoint>,
    /// 渲染时是否做 **Catmull-Rom 平滑** ✓（默认 **false** ✓ ⇒ 既有文档逐字节不变 ✓）。
    pub smooth: bool,
}

impl StrokeGeometry {
    /// 由 `data.points` 解析：支持 `[[x, y], ...]` 与 `[{x, y, pressure}, ...]`。
    pub fn from_value(value: &Value) -> Option<Self> {
        let array = value.get("points")?.as_array()?;
        let mut points = Vec::with_capacity(array.len());
        for item in array {
            if let Some(pair) = item.as_array() {
                if pair.len() >= 2 {
                    let x = pair[0].as_f64()?;
                    let y = pair[1].as_f64()?;
                    let pressure = pair.get(2).and_then(Value::as_f64).unwrap_or(1.0);
                    points.push(StrokePoint { x, y, pressure });
                    continue;
                }
            }
            let x = item.get("x")?.as_f64()?;
            let y = item.get("y")?.as_f64()?;
            let pressure = item.get("pressure").and_then(Value::as_f64).unwrap_or(1.0);
            points.push(StrokePoint { x, y, pressure });
        }
        if points.is_empty() {
            None
        } else {
            let smooth = value
                .get("smooth")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Some(Self { points, smooth })
        }
    }
}

fn jitter_color(color: [f32; 3], jitter: f32, seed: u64, index: u64) -> [f32; 3] {
    let mut rng = crate::Prng::new(seed ^ index.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let amount = jitter * 0.5;
    [
        (color[0] + rng.signed() * amount).clamp(0.0, 1.0),
        (color[1] + rng.signed() * amount).clamp(0.0, 1.0),
        (color[2] + rng.signed() * amount).clamp(0.0, 1.0),
    ]
}

/// **平滑的细分数** ✓ —— 渲染层（`data.smooth` ✓）与工具层（`brush_stroke` 的 `smooth` ✓）
pub const SMOOTH_SUBDIVISIONS: usize = 8;

/// **可选的笔迹平滑（Catmull-Rom 重采样）** ✓ —— 默认**关闭** ✓。
pub fn catmull_rom_smooth(points: &[StrokePoint], subdivisions: usize) -> Vec<StrokePoint> {
    if points.len() < 3 || subdivisions < 2 {
        return points.to_vec();
    }
    let mut control: Vec<StrokePoint> = Vec::with_capacity(points.len() + 2);
    control.push(StrokePoint {
        x: 2.0 * points[0].x - points[1].x,
        y: 2.0 * points[0].y - points[1].y,
        pressure: points[0].pressure,
    });
    control.extend_from_slice(points);
    let last = points.len() - 1;
    control.push(StrokePoint {
        x: 2.0 * points[last].x - points[last - 1].x,
        y: 2.0 * points[last].y - points[last - 1].y,
        pressure: points[last].pressure,
    });

    let mut out: Vec<StrokePoint> = Vec::with_capacity(points.len() * subdivisions);
    out.push(points[0]);
    for index in 0..(control.len() - 3) {
        let (p0, p1, p2, p3) = (
            &control[index],
            &control[index + 1],
            &control[index + 2],
            &control[index + 3],
        );
        for step in 1..subdivisions {
            let t = step as f64 / subdivisions as f64;
            let (t2, t3) = (t * t, t * t * t);
            let interp = |a: f64, b: f64, c: f64, d: f64| -> f64 {
                0.5 * ((2.0 * b)
                    + (-a + c) * t
                    + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2
                    + (-a + 3.0 * b - 3.0 * c + d) * t3)
            };
            out.push(StrokePoint {
                x: interp(p0.x, p1.x, p2.x, p3.x),
                y: interp(p0.y, p1.y, p2.y, p3.y),
                pressure: interp(p0.pressure, p1.pressure, p2.pressure, p3.pressure),
            });
        }
        out.push(*p2);
    }
    out
}

/// **★ 对称模式 ✗ ★**（**第 251 轮 ✓）：**画一笔 ⇒ 自动在**镜像位置**再盖一遍** ✓
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symmetry {
    /// 关（缺省 ✓）。
    None,
    /// **垂直镜像 ✗**：**轴 ＝ 画布**竖直中线** ✓（`x' = 宽 − x` ✓）★
    Vertical,
    /// **水平镜像 ✗**：**轴 ＝ 画布**水平中线** ✓（`y' = 高 − y` ✓）★
    Horizontal,
}

impl Symmetry {
    /// 由字符串解析（`none`／`vertical`／`horizontal` ✓；别的 ⇒ `None` ✓）。
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        match name {
            "vertical" => Self::Vertical,
            "horizontal" => Self::Horizontal,
            _ => Self::None,
        }
    }

    /// **镜像一个点 ✗**（`canvas` 是**画布像素尺寸** ✓）★
    #[must_use]
    pub fn mirror(self, x: f64, y: f64, canvas: (u32, u32)) -> (f64, f64) {
        let (cw, ch) = (f64::from(canvas.0), f64::from(canvas.1));
        match self {
            Self::None => (x, y),
            Self::Vertical => (cw - x, y),
            Self::Horizontal => (x, ch - y),
        }
    }
}

/// 笔刷参数。
#[derive(Debug, Clone, PartialEq)]
pub struct BrushSpec {
    /// 笔尖直径（像素）。
    pub size: f64,
    /// 硬度（`0` 全软、`1` 硬边）。
    pub hardness: f64,
    /// 每 stamp 的流量。
    pub flow: f64,
    /// 整笔不透明度。
    pub opacity: f64,
    /// stamp 间距（相对直径的比例，缺省 0.25）。
    pub spacing: f64,
    /// 直通线性颜色。
    pub color: LinearRgba,
    /// 抖动幅度（像素，`0` 表示无抖动）。
    pub jitter: f64,
    /// 压力是否影响笔尖大小。
    pub pressure_size: bool,
    /// 相对压力下的大小下限（`pressure_size = true` 时生效）。
    pub min_size_ratio: f64,
    /// 混合模式。
    pub blend_mode: BlendMode,
    /// 随机种子（抖动可重放）。
    pub seed: u64,
    /// 虚线长度（`None` 为实线）。
    pub dash: Option<f64>,
    /// **对称模式 ✗**（缺省关 ✓）★
    pub symmetry: Symmetry,
}

impl Default for BrushSpec {
    fn default() -> Self {
        Self {
            size: 4.0,
            hardness: 0.8,
            flow: 1.0,
            opacity: 1.0,
            spacing: 0.25,
            color: [0.0, 0.0, 0.0, 1.0],
            jitter: 0.0,
            pressure_size: true,
            min_size_ratio: 0.25,
            blend_mode: BlendMode::Normal,
            seed: 0,
            dash: None,
            symmetry: Symmetry::None,
        }
    }
}

impl BrushSpec {
    /// 由对象 `data` 解析（键：size/color/color_space/opacity/flow/hardness/spacing/jitter/seed/blend_mode）。
    pub fn from_value(value: &Value) -> Self {
        let mut spec = Self::default();
        if let Some(size) = value.get("size").and_then(Value::as_f64) {
            spec.size = size.max(0.05);
        }
        if let Some(opacity) = value.get("opacity").and_then(Value::as_f64) {
            spec.opacity = opacity.clamp(0.0, 1.0);
        }
        if let Some(flow) = value.get("flow").and_then(Value::as_f64) {
            spec.flow = flow.clamp(0.0, 1.0);
        }
        if let Some(hardness) = value.get("hardness").and_then(Value::as_f64) {
            spec.hardness = hardness.clamp(0.0, 1.0);
        }
        if let Some(spacing) = value.get("spacing").and_then(Value::as_f64) {
            spec.spacing = spacing.clamp(0.01, 4.0);
        }
        if let Some(jitter) = value.get("jitter").and_then(Value::as_f64) {
            spec.jitter = jitter.max(0.0);
        }
        if let Some(seed) = value.get("seed").and_then(Value::as_u64) {
            spec.seed = seed;
        }
        if let Some(mode) = value.get("blend_mode").and_then(Value::as_str) {
            spec.blend_mode = BlendMode::from_name(mode);
        }
        if let Some(dash) = value.get("dash").and_then(Value::as_f64) {
            spec.dash = Some(dash.max(0.1));
        }
        if let Some(min_ratio) = value.get("min_size_ratio").and_then(Value::as_f64) {
            spec.min_size_ratio = min_ratio.clamp(0.0, 1.0);
        }
        if let Some(symmetry) = value.get("symmetry").and_then(Value::as_str) {
            spec.symmetry = Symmetry::from_name(symmetry);
        }
        if let Some(color) = value.get("color") {
            let space = value
                .get("color_space")
                .and_then(Value::as_str)
                .and_then(crate::color::ColorSpace::from_name);
            if let Some(parsed) = crate::color::parse_spec_color_with_space(color, space) {
                spec.color = parsed;
            }
        }
        spec
    }

    /// stamp 间距（像素）。
    pub fn spacing_pixels(&self) -> f64 {
        (self.size * self.spacing).max(0.25)
    }
}

/// 把一笔笔迹 stamp 到缓冲区（文档坐标）。
#[derive(Debug, Clone, Default)]
pub struct StrokeAppearance {
    /// 大小 / 不透明度 / 压力曲线 ✓。
    pub curves: crate::curve::StrokeCurves,
    /// 抖动 / 散布 / 尺寸与角度变化 / 程序化纹理 ✓。
    pub dynamics: crate::dynamics::Dynamics,
    /// 载体墨量 / 湿度耗墨 / 混色 ✓（设计 11.1「MVP 要支持纹理、湿度和载墨量」✓）。
    pub paint: crate::paint::PaintSettings,
    /// 是否存在**有效**外观（全默认 ⇒ 视为无外观 ⇒ 走原路径 ✓）。
    pub active: bool,
}

impl StrokeAppearance {
    /// 仅当存在且激活了外观参数时才构建 `StrokeAppearance`，否则零分配返回 `None`。
    pub fn from_data_if_active(data: &Value) -> Option<StrokeAppearance> {
        let appearance = data
            .get("appearance")
            .or_else(|| data.get("advanced").and_then(|v| v.get("appearance")))?;
        let parsed = Self::from_appearance_value(appearance);
        parsed.active.then_some(parsed)
    }

    /// 由 `data.appearance`（或 `data.advanced.appearance`）解析 ✓。
    pub fn from_data(data: &Value) -> StrokeAppearance {
        let appearance = data
            .get("appearance")
            .or_else(|| data.get("advanced").and_then(|v| v.get("appearance")));
        let Some(appearance) = appearance else {
            return StrokeAppearance::default();
        };
        Self::from_appearance_value(appearance)
    }

    fn from_appearance_value(appearance: &Value) -> StrokeAppearance {
        let curves = crate::curve::StrokeCurves::from_appearance(appearance);
        let dynamics = crate::dynamics::Dynamics::from_appearance(appearance);
        let paint = crate::paint::PaintSettings::from_appearance(appearance);
        let identity = crate::curve::Curve::constant(1.0);
        let paint_active = paint.paint_load > 0.0 || paint.wetness > 0.0 || paint.mixing > 0.0;
        let active = paint_active
            || !dynamics.is_noop()
            || dynamics.texture.kind != crate::dynamics::TextureKind::None
            || curves.size != identity
            || curves.opacity != identity
            || curves.pressure != identity
            || curves.flow != identity
            || curves.spacing != identity;
        StrokeAppearance {
            curves,
            dynamics,
            paint,
            active,
        }
    }
}

/// **统一**的笔触盖章路径 ✓：可选外观参数（曲线/动力学/纹理）+ 可选选区覆盖度 ✓。
pub fn stamp_stroke_configured(
    buffer: &mut Buffer,
    brush: &BrushSpec,
    stroke: &StrokeGeometry,
    appearance: Option<&StrokeAppearance>,
    coverage: Option<&dyn Fn(f64, f64) -> f32>,
) -> usize {
    debug_assert_eq!(
        brush.symmetry,
        Symmetry::None,
        "开了对称就必须走 `stamp_stroke_configured_on`（要画布尺寸）"
    );
    stamp_stroke_configured_on(buffer, brush, stroke, appearance, coverage, (0, 0))
}

/// **带画布的盖章入口 ✗**（**对称的镜像轴要 `canvas` ✓；关掉对称时它无关紧要 ✓）★
pub fn stamp_stroke_configured_on(
    buffer: &mut Buffer,
    brush: &BrushSpec,
    stroke: &StrokeGeometry,
    appearance: Option<&StrokeAppearance>,
    coverage: Option<&dyn Fn(f64, f64) -> f32>,
    canvas: (u32, u32),
) -> usize {
    reset_dab_cache_stroke();
    let spacing = brush.spacing_pixels();
    const SMOOTH_SUBDIVISIONS: usize = 8;
    let smoothed;
    let source: &[StrokePoint] = if stroke.smooth {
        smoothed = catmull_rom_smooth(&stroke.points, SMOOTH_SUBDIVISIONS);
        &smoothed
    } else {
        &stroke.points
    };
    let no_appearance = appearance.is_none_or(|a| !a.active);
    if no_appearance && brush.symmetry == Symmetry::None && brush.jitter <= 0.0 {
        let max_radius = brush.size / 2.0;
        if max_radius <= 0.0 || brush.color[3] * brush.flow as f32 * brush.opacity as f32 <= 0.0 {
            return 0;
        }
        let (origin_x, origin_y) = buffer.origin();
        let step = buffer.step() as i64;
        let min_x = origin_x as f64 - max_radius - 1.0;
        let min_y = origin_y as f64 - max_radius - 1.0;
        let max_x =
            (origin_x + (buffer.width() as i64 - 1).max(0) * step) as f64 + 1.0 + max_radius + 1.0;
        let max_y =
            (origin_y + (buffer.height() as i64 - 1).max(0) * step) as f64 + 1.0 + max_radius + 1.0;
        let effective_spacing = if step > 1 {
            spacing.max(step as f64 * 0.5)
        } else {
            spacing
        };
        thread_local! {
            static STAMPS_SCRATCH: std::cell::RefCell<Vec<(f64, f64, f64)>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        return STAMPS_SCRATCH.with(|cell| {
            let mut visible_stamps = cell.borrow_mut();
            let total_stamps = crate::geometry::dashed_line_clipped_points_into(
                source,
                effective_spacing,
                brush.dash,
                min_x,
                min_y,
                max_x,
                max_y,
                &mut visible_stamps,
            );
            if !visible_stamps.is_empty() {
                match coverage {
                    Some(coverage) => {
                        stamp_samples_clipped(buffer, brush, &visible_stamps, coverage);
                    }
                    None => {
                        stamp_samples(buffer, brush, &visible_stamps);
                    }
                }
            }
            total_stamps
        });
    }
    let samples: Vec<(f64, f64, f64)> = source
        .iter()
        .map(|point| (point.x, point.y, point.pressure))
        .collect();
    let stamps = match appearance {
        Some(appearance)
            if appearance.active
                && appearance.curves.spacing != crate::curve::Curve::constant(1.0) =>
        {
            let curves = &appearance.curves;
            dashed_line_variable(&samples, spacing, brush.dash, &|progress| {
                curves.spacing_scale(progress)
            })
        }
        _ => dashed_line(&samples, spacing, brush.dash),
    };
    let stamps = if brush.symmetry == Symmetry::None {
        stamps
    } else {
        let mut out = stamps.clone();
        for (x, y, pressure) in &stamps {
            let (mx, my) = brush.symmetry.mirror(*x, *y, canvas);
            out.push((mx, my, *pressure));
        }
        out
    };
    let Some(appearance) = appearance.filter(|appearance| appearance.active) else {
        return match coverage {
            Some(coverage) => stamp_samples_clipped(buffer, brush, &stamps, coverage),
            None => stamp_samples(buffer, brush, &stamps),
        };
    };
    stamp_samples_with_appearance(buffer, brush, &stamps, appearance, coverage)
}

fn stamp_samples_with_appearance(
    buffer: &mut Buffer,
    brush: &BrushSpec,
    stamps: &[(f64, f64, f64)],
    appearance: &StrokeAppearance,
    coverage: Option<&dyn Fn(f64, f64) -> f32>,
) -> usize {
    let _t_stamp = StampTimer(if stamp_probe_on() {
        Some(crate::probe::ProbeClock::now())
    } else {
        None
    });
    let base_radius = brush.size / 2.0;
    let base_alpha = brush.color[3] * brush.flow as f32 * brush.opacity as f32;
    let mut drawn = 0usize;
    let mut reservoir = crate::paint::PaintReservoir::new(appearance.paint);
    let mut previous: Option<(f64, f64)> = None;
    for (index, (x, y, pressure)) in stamps.iter().enumerate() {
        if let Some((px, py)) = previous {
            reservoir.advance((((x - px) * (x - px)) + ((y - py) * (y - py))).sqrt());
        }
        previous = Some((*x, *y));
        let progress = if stamps.len() > 1 {
            index as f64 / (stamps.len() - 1) as f64
        } else {
            0.0
        };
        let (mut radius, alpha) =
            appearance
                .curves
                .modulate_shape(base_radius, base_alpha, progress);
        let alpha = alpha * appearance.curves.flow_scale(progress);
        let p = if pressure.is_finite() {
            pressure.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mapped = appearance.curves.pressure.eval(p as f32) as f64;
        let size_scale = if brush.pressure_size {
            brush.min_size_ratio + (1.0 - brush.min_size_ratio) * mapped
        } else {
            1.0
        };
        radius *= size_scale;
        if radius <= 0.0 || alpha <= 0.0 {
            continue;
        }
        let load = reservoir.consume();
        let alpha = alpha * load;
        if alpha <= 0.0 {
            continue;
        }
        let params = appearance
            .dynamics
            .stamp_params(index as u64, *x, *y, radius, alpha);
        if params.radius <= 0.0 || params.alpha <= 0.0 {
            continue;
        }
        let alpha = appearance
            .dynamics
            .texture
            .modulate(params.x, params.y, params.alpha);
        if alpha <= 0.0 {
            continue;
        }
        let jittered = if appearance.dynamics.color_jitter > 0.0 {
            jitter_color(
                [brush.color[0], brush.color[1], brush.color[2]],
                appearance.dynamics.color_jitter,
                appearance.dynamics.seed,
                index as u64,
            )
        } else {
            [brush.color[0], brush.color[1], brush.color[2]]
        };
        let brush_color = [jittered[0], jittered[1], jittered[2], alpha];
        let color = if appearance.paint.mixing > 0.0 {
            let origin = buffer.origin();
            let local_x = (params.x - origin.0 as f64).max(0.0) as u32;
            let local_y = (params.y - origin.1 as f64).max(0.0) as u32;
            let dest = if local_x < buffer.width() && local_y < buffer.height() {
                buffer.pixel(local_x, local_y)
            } else {
                [0.0, 0.0, 0.0, 0.0]
            };
            reservoir.mix(brush_color, dest)
        } else {
            brush_color
        };
        match coverage {
            Some(coverage) => crate::brush::draw_stamp_clipped_with_pressure(
                buffer,
                params.x,
                params.y,
                params.radius,
                brush.hardness,
                color,
                brush.blend_mode,
                coverage,
                *pressure as f32,
            ),
            None => draw_stamp_with_pressure(
                buffer,
                params.x,
                params.y,
                params.radius,
                brush.hardness,
                color,
                brush.blend_mode,
                *pressure as f32,
            ),
        };
        drawn += 1;
    }
    drawn
}

/// 把笔迹整段盖章（无外观参数、无选区裁剪）✓ —— 等价于 [`stamp_stroke_configured`] 的两个 `None` ✓。
pub fn stamp_stroke(buffer: &mut Buffer, brush: &BrushSpec, stroke: &StrokeGeometry) -> usize {
    debug_assert_eq!(
        brush.symmetry,
        Symmetry::None,
        "开了对称就必须走 `stamp_stroke_on`（要画布尺寸）"
    );
    stamp_stroke_configured(buffer, brush, stroke, None, None)
}

/// **带画布的整段盖章 ✗**（**对称用 ✓）★
pub fn stamp_stroke_on(
    buffer: &mut Buffer,
    brush: &BrushSpec,
    stroke: &StrokeGeometry,
    canvas: (u32, u32),
) -> usize {
    stamp_stroke_configured_on(buffer, brush, stroke, None, None, canvas)
}

/// 笔迹的**增量**盖章：只画上一帧之后新增的采样，并推进游标。
pub fn stamp_stroke_incremental(
    buffer: &mut Buffer,
    brush: &BrushSpec,
    stroke: &StrokeGeometry,
    cursor: &mut crate::geometry::StrokeCursor,
) -> usize {
    let samples: Vec<(f64, f64, f64)> = stroke
        .points
        .iter()
        .map(|point| (point.x, point.y, point.pressure))
        .collect();
    let stamps = crate::geometry::dashed_line_from(&samples, brush.dash, cursor);
    let base_index = cursor.stamp_index - stamps.len() as u64;
    stamp_samples_from(buffer, brush, &stamps, base_index)
}

/// 把预先生成的采样盖章到缓冲（抖动序号从 0 起，与一次性整段一致）。
pub fn feed_base(
    surface: &mut hokusai::tile_mem::MemSurface,
    x0: i32,
    y0: i32,
    width: i32,
    height: i32,
    rgba: &[u8],
) -> bool {
    if width <= 0 || height <= 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return false;
    }
    use hokusai::TiledSurface;
    let x1 = x0 + width;
    let y1 = y0 + height;
    let width_u = width as usize;
    for tile_y in y0.div_euclid(64)..=y1.div_euclid(64) {
        let tile_y0 = tile_y * 64;
        let row_start = (y0 - tile_y0).clamp(0, 64) as usize;
        let row_end = (y1 - tile_y0).clamp(0, 64) as usize;
        for tile_x in x0.div_euclid(64)..=x1.div_euclid(64) {
            let tile_x0 = tile_x * 64;
            let col_start = (x0 - tile_x0).clamp(0, 64) as usize;
            let col_end = (x1 - tile_x0).clamp(0, 64) as usize;
            let tile = surface.tile_request_start(tile_x, tile_y);
            if row_start < row_end && col_start < col_end {
                let cols = col_end - col_start;
                let src_x = (tile_x0 + col_start as i32 - x0) as usize;
                for (offset, tile_row) in tile[row_start..row_end].iter_mut().enumerate() {
                    let src_y = (tile_y0 + (row_start + offset) as i32 - y0) as usize;
                    let at = (src_y * width_u + src_x) * 4;
                    crate::simd::rgba8_to_u16_shl7_row(
                        &mut tile_row[col_start..col_end],
                        &rgba[at..at + cols * 4],
                    );
                }
            }
            surface.tile_request_end(tile_x, tile_y);
        }
    }
    true
}

/// **这支笔刷是不是纯橡皮**（Y26-001 路线 B）：`eraser` 恒为 1 且无输入曲线，
pub fn brush_is_pure_eraser(brush: &hokusai::Brush) -> bool {
    let eraser = brush.get(hokusai::BrushSetting::Eraser);
    if eraser.base_value < 1.0 || !eraser.inputs.is_empty() {
        return false;
    }
    let reads = |setting: hokusai::BrushSetting| {
        let value = brush.get(setting);
        value.base_value > 0.0 || !value.inputs.is_empty()
    };
    !reads(hokusai::BrushSetting::Smudge)
        && !reads(hokusai::BrushSetting::Colorize)
        && !reads(hokusai::BrushSetting::Posterize)
}

/// 净室揉合：把 dab 足迹后方（沿运动反方向 `length_px`）的颜色按 `amount` 拖进当前位置。
pub fn smudge_dab(
    surface: &mut hokusai::tile_mem::MemSurface,
    center: (f64, f64),
    radius: f64,
    direction: (f64, f64),
    length_px: f64,
    amount: f64,
) -> usize {
    if amount <= 0.0 || radius <= 0.0 {
        return 0;
    }
    let amount = amount.clamp(0.0, 1.0) as f32;
    if direction.0 == 0.0 && direction.1 == 0.0 {
        return 0;
    }
    if length_px <= 0.0 {
        return 0;
    }
    let (dx, dy) = {
        let norm = (direction.0 * direction.0 + direction.1 * direction.1)
            .sqrt()
            .max(1e-9);
        (direction.0 / norm, direction.1 / norm)
    };
    let back = length_px.max(0.0);
    let (shift_x, shift_y) = (-dx * back, -dy * back);
    let (cx, cy) = (center.0, center.1);
    let r = radius;
    let x0 = (cx - r).floor() as i32;
    let y0 = (cy - r).floor() as i32;
    let x1 = (cx + r).ceil() as i32;
    let y1 = (cy + r).ceil() as i32;
    if x1 < x0 || y1 < y0 {
        return 0;
    }
    let (sx0, sy0, sx1, sy1) = (
        x0 + shift_x.floor() as i32,
        y0 + shift_y.floor() as i32,
        x1 + shift_x.floor() as i32,
        y1 + shift_y.floor() as i32,
    );
    let sample_w = (sx1 - sx0 + 1).max(1) as usize;
    let sample_h = (sy1 - sy0 + 1).max(1) as usize;
    let need = sample_w * sample_h;
    thread_local! {
        static SMUDGE_SCRATCH: std::cell::RefCell<Vec<[u16; 4]>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    SMUDGE_SCRATCH.with(|cell| {
        let mut sample = cell.borrow_mut();
        sample.clear();
        sample.resize(need, [0u16; 4]);
        {
            use hokusai::TiledSurface;
            for tile_y in sy0.div_euclid(64)..=sy1.div_euclid(64) {
                let row_start = (sy0 - tile_y * 64).clamp(0, 63);
                let row_end = (sy1 - tile_y * 64).clamp(0, 63);
                for tile_x in sx0.div_euclid(64)..=sx1.div_euclid(64) {
                    let col_start = (sx0 - tile_x * 64).clamp(0, 63);
                    let col_end = (sx1 - tile_x * 64).clamp(0, 63);
                    let tile = surface.tile_request_start(tile_x, tile_y);
                    let span = (col_end - col_start + 1) as usize;
                    let dst_x0 = (tile_x * 64 + col_start - sx0) as usize;
                    for row in row_start..=row_end {
                        let dst_y = (tile_y * 64 + row - sy0) as usize;
                        let dst_off = dst_y * sample_w + dst_x0;
                        sample[dst_off..dst_off + span].copy_from_slice(
                            &tile[row as usize][col_start as usize..=col_end as usize],
                        );
                    }
                    surface.tile_request_end(tile_x, tile_y);
                }
            }
        }
        let mut touched = 0usize;
        let shift_x_i = shift_x.floor() as i32;
        let shift_y_i = shift_y.floor() as i32;
        let r2 = r * r;
        {
            use hokusai::TiledSurface;
            for tile_y in y0.div_euclid(64)..=y1.div_euclid(64) {
                let row_start = (y0 - tile_y * 64).clamp(0, 63);
                let row_end = (y1 - tile_y * 64).clamp(0, 63);
                for tile_x in x0.div_euclid(64)..=x1.div_euclid(64) {
                    let tile_x0 = tile_x * 64;
                    let col_start = (x0 - tile_x0).clamp(0, 63);
                    let col_end = (x1 - tile_x0).clamp(0, 63);
                    let src_col_min = (sx0 - shift_x_i - tile_x0).max(col_start);
                    let src_col_max = (sx1 - shift_x_i - tile_x0).min(col_end);
                    if src_col_min > src_col_max {
                        continue;
                    }
                    let tile = surface.tile_request_start(tile_x, tile_y);
                    for row in row_start..=row_end {
                        let py = tile_y * 64 + row;
                        let ddy = py as f64 + 0.5 - cy;
                        let ddy2 = ddy * ddy;
                        if ddy2 > r2 {
                            continue;
                        }
                        let qy = py + shift_y_i;
                        if qy < sy0 || qy > sy1 {
                            continue;
                        }
                        let half_w = (r2 - ddy2).sqrt();
                        let px_lo = (cx - half_w - 0.5).ceil() as i32;
                        let px_hi = (cx + half_w - 0.5).floor() as i32;
                        let mut c_lo = (px_lo - tile_x0).max(src_col_min);
                        let mut c_hi = (px_hi - tile_x0).min(src_col_max);
                        while c_lo <= c_hi {
                            let ddx = (tile_x0 + c_lo) as f64 + 0.5 - cx;
                            if ddx * ddx + ddy2 <= r2 {
                                break;
                            }
                            c_lo += 1;
                        }
                        while c_hi >= c_lo {
                            let ddx = (tile_x0 + c_hi) as f64 + 0.5 - cx;
                            if ddx * ddx + ddy2 <= r2 {
                                break;
                            }
                            c_hi -= 1;
                        }
                        if c_lo > c_hi {
                            continue;
                        }
                        let span = (c_hi - c_lo + 1) as usize;
                        let src_row_off = (qy - sy0) as usize * sample_w;
                        let src_x = (tile_x0 + c_lo + shift_x_i - sx0) as usize;
                        let dst_slice = &mut tile[row as usize][c_lo as usize..=c_hi as usize];
                        let src_slice = &sample[src_row_off + src_x..src_row_off + src_x + span];
                        touched += crate::simd::smudge_mix_u16_row(dst_slice, src_slice, amount);
                    }
                    surface.tile_request_end(tile_x, tile_y);
                }
            }
        }
        touched
    })
}

static STAMP_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[must_use]
fn stamp_probe_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("YANSHI_RENDER_PROBE").is_some())
}

/// **∴ 印章累计纳秒 ✗**（**供探针 ✓）★
#[must_use]
pub fn stamps_ns() -> u64 {
    STAMP_NS.load(std::sync::atomic::Ordering::Relaxed)
}

/// **∴ 清空印章计时 ✗**（**判据／测量用 ✓）★
pub fn reset_stamps_ns() {
    STAMP_NS.store(0, std::sync::atomic::Ordering::Relaxed);
}

struct StampTimer(Option<crate::probe::ProbeClock>);

impl Drop for StampTimer {
    fn drop(&mut self) {
        if let Some(t) = self.0.take() {
            note_stamp_time(t);
        }
    }
}

#[inline]
fn note_stamp_time(started: crate::probe::ProbeClock) {
    STAMP_NS.fetch_add(
        started.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// **把一行 dab 盖到缓冲区上**（服务端与服务端预览共用 ✓；参数与语义保持原样 ✓）。
pub fn stamp_samples(buffer: &mut Buffer, brush: &BrushSpec, stamps: &[(f64, f64, f64)]) -> usize {
    stamp_samples_from(buffer, brush, stamps, 0)
}

/// 与 [`stamp_samples_from`] 相同，但按**选区覆盖度**衰减每个印章的强度 ✓。
pub fn stamp_samples_clipped(
    buffer: &mut Buffer,
    brush: &BrushSpec,
    stamps: &[(f64, f64, f64)],
    coverage: &dyn Fn(f64, f64) -> f32,
) -> usize {
    stamp_samples_clipped_from(buffer, brush, stamps, 0, coverage)
}

/// 与 [`stamp_samples_clipped`] 相同，抖动序号从 `base_index` 起（供交互预览尾段增量盖章复用）。
pub fn stamp_samples_clipped_from(
    buffer: &mut Buffer,
    brush: &BrushSpec,
    stamps: &[(f64, f64, f64)],
    base_index: u64,
    coverage: &dyn Fn(f64, f64) -> f32,
) -> usize {
    if base_index == 0 {
        reset_dab_cache_stroke();
    }
    let _t_stamp = StampTimer(if stamp_probe_on() {
        Some(crate::probe::ProbeClock::now())
    } else {
        None
    });
    let radius = brush.size / 2.0;
    let mut drawn = 0usize;
    for (offset, (x, y, pressure)) in stamps.iter().enumerate() {
        let (mut cx, mut cy) = (*x, *y);
        if brush.jitter > 0.0 {
            let mut stamp_rng = Prng::derive(brush.seed, base_index + offset as u64);
            cx += stamp_rng.signed() as f64 * brush.jitter;
            cy += stamp_rng.signed() as f64 * brush.jitter;
        }
        let size_scale = if brush.pressure_size {
            let p = pressure.clamp(0.0, 1.0);
            brush.min_size_ratio + (1.0 - brush.min_size_ratio) * p
        } else {
            1.0
        };
        let stamp_radius = radius * size_scale;
        if stamp_radius <= 0.0 {
            continue;
        }
        let alpha = brush.color[3] * brush.flow as f32 * brush.opacity as f32;
        if alpha <= 0.0 {
            continue;
        }
        if coverage(cx, cy) <= 0.0 {
            continue;
        }
        draw_stamp_clipped_with_pressure(
            buffer,
            cx,
            cy,
            stamp_radius,
            brush.hardness,
            [brush.color[0], brush.color[1], brush.color[2], alpha],
            brush.blend_mode,
            coverage,
            *pressure as f32,
        );
        drawn += 1;
    }
    drawn
}

/// 把预先生成的采样盖章到缓冲，抖动序号从 `base_index` 起。
pub fn stamp_samples_from(
    buffer: &mut Buffer,
    brush: &BrushSpec,
    stamps: &[(f64, f64, f64)],
    base_index: u64,
) -> usize {
    if base_index == 0 {
        reset_dab_cache_stroke();
    }
    let _t_stamp = StampTimer(if stamp_probe_on() {
        Some(crate::probe::ProbeClock::now())
    } else {
        None
    });
    let radius = brush.size / 2.0;
    let alpha = brush.color[3] * brush.flow as f32 * brush.opacity as f32;
    if alpha <= 0.0 || radius <= 0.0 {
        return 0;
    }
    let (origin_x, origin_y) = buffer.origin();
    let step = buffer.step() as i64;
    let doc_min_x = origin_x as f64;
    let doc_min_y = origin_y as f64;
    let doc_max_x = (origin_x + (buffer.width() as i64 - 1).max(0) * step) as f64 + 1.0;
    let doc_max_y = (origin_y + (buffer.height() as i64 - 1).max(0) * step) as f64 + 1.0;
    let has_pixels = buffer.width() > 0 && buffer.height() > 0;
    let color = [brush.color[0], brush.color[1], brush.color[2], alpha];
    let mut drawn = 0usize;

    if has_pixels && brush.blend_mode == BlendMode::Normal && dab_cache_enabled() {
        let bw = buffer.width() as i64;
        let bh = buffer.height() as i64;
        let bw_usize = bw as usize;
        let cr = color[0];
        let cg = color[1];
        let cb = color[2];
        let ca = color[3];
        let pixels = buffer.pixels_mut();
        DAB_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            for (offset, (x, y, pressure)) in stamps.iter().enumerate() {
                let index = base_index as usize + offset;
                let (mut cx, mut cy) = (*x, *y);
                if brush.jitter > 0.0 {
                    let mut stamp_rng = Prng::derive(brush.seed, index as u64);
                    cx += stamp_rng.signed() as f64 * brush.jitter;
                    cy += stamp_rng.signed() as f64 * brush.jitter;
                }
                let stamp_radius = if brush.pressure_size {
                    let p = pressure.clamp(0.0, 1.0);
                    radius * (brush.min_size_ratio + (1.0 - brush.min_size_ratio) * p)
                } else {
                    radius
                };
                if stamp_radius <= 0.0 {
                    continue;
                }
                drawn += 1;
                if cx + stamp_radius < doc_min_x
                    || cx - stamp_radius > doc_max_x
                    || cy + stamp_radius < doc_min_y
                    || cy - stamp_radius > doc_max_y
                {
                    continue;
                }
                let x0 = (cx - stamp_radius).floor() as i64;
                let y0 = (cy - stamp_radius).floor() as i64;
                let x1 = (cx + stamp_radius).ceil() as i64;
                let y1 = (cy + stamp_radius).ceil() as i64;
                let (lx0, ly0, lx1, ly1) = if step == 1 {
                    (
                        (x0 - origin_x).max(0),
                        (y0 - origin_y).max(0),
                        (x1 - origin_x).min(bw - 1),
                        (y1 - origin_y).min(bh - 1),
                    )
                } else {
                    (
                        crate::buffer::div_ceil_i64(x0 - origin_x, step).max(0),
                        crate::buffer::div_ceil_i64(y0 - origin_y, step).max(0),
                        (x1 - origin_x).div_euclid(step).min(bw - 1),
                        (y1 - origin_y).div_euclid(step).min(bh - 1),
                    )
                };
                if lx1 < lx0 || ly1 < ly0 {
                    continue;
                }
                let sub_x = (cx - stamp_radius) - x0 as f64;
                let sub_y = (cy - stamp_radius) - y0 as f64;
                if step == 1 {
                    if cache.try_bypass(stamp_radius, *pressure as f32) {
                        let size = (stamp_radius * 2.0).ceil() as u32 + 2;
                        let side = size as i64;
                        let ly_start = ly0.max(y0 - origin_y);
                        let ly_end = ly1.min(y0 + side - 1 - origin_y);
                        let lx_start = lx0.max(x0 - origin_x);
                        let lx_end = lx1.min(x0 + side - 1 - origin_x);
                        if ly_start > ly_end || lx_start > lx_end {
                            continue;
                        }
                        let mx_start = (origin_x + lx_start - x0) as usize;
                        let my_start = (origin_y + ly_start - y0) as usize;
                        let rows = (ly_end - ly_start + 1) as usize;
                        let cols = (lx_end - lx_start + 1) as usize;
                        let hard_edge = stamp_radius * brush.hardness.clamp(0.0, 1.0);
                        let soft_span = (stamp_radius - hard_edge).max(1e-6);
                        crate::simd::stamp_dab_direct(
                            pixels,
                            bw_usize,
                            lx_start as usize,
                            ly_start as usize,
                            rows,
                            cols,
                            mx_start,
                            my_start,
                            (-stamp_radius - sub_x + 0.5) as f32,
                            stamp_radius,
                            sub_y,
                            (stamp_radius * stamp_radius) as f32,
                            hard_edge as f32,
                            (hard_edge * hard_edge) as f32,
                            (1.0 / soft_span) as f32,
                            color,
                        );
                        continue;
                    }
                    let (m, mw, mh) =
                        cache.get_or_compute_cached(stamp_radius, brush.hardness, sub_x, sub_y);
                    let (mask_slice, w, h) = (m.as_slice(), *mw as usize, *mh as usize);
                    let ly_start = ly0.max(y0 - origin_y);
                    let ly_end = ly1.min(y0 + h as i64 - 1 - origin_y);
                    let lx_start = lx0.max(x0 - origin_x);
                    let lx_end = lx1.min(x0 + w as i64 - 1 - origin_x);
                    if ly_start > ly_end || lx_start > lx_end {
                        continue;
                    }
                    let mx_start = (origin_x + lx_start - x0) as usize;
                    let my_start = (origin_y + ly_start - y0) as usize;
                    let rows = (ly_end - ly_start + 1) as usize;
                    let cols = (lx_end - lx_start + 1) as usize;
                    crate::simd::blend_stroke_rect(
                        pixels,
                        bw_usize,
                        lx_start as usize,
                        ly_start as usize,
                        rows,
                        cols,
                        mask_slice,
                        w,
                        mx_start,
                        my_start,
                        color,
                    );
                } else {
                    let (m, mw, mh) = cache.get_or_compute(
                        stamp_radius,
                        brush.hardness,
                        sub_x,
                        sub_y,
                        *pressure as f32,
                    );
                    let (mask_slice, w, h) = (m.as_slice(), *mw as usize, *mh as usize);
                    for ly in ly0..=ly1 {
                        let my = origin_y + ly * step - y0;
                        if my < 0 || my >= h as i64 {
                            continue;
                        }
                        let row_off = (my as usize) * w;
                        let dst_row_base = (ly as usize) * bw_usize;
                        for lx in lx0..=lx1 {
                            let mx = origin_x + lx * step - x0;
                            if mx < 0 || mx >= w as i64 {
                                continue;
                            }
                            let cov = mask_slice[row_off + (mx as usize)];
                            if cov > 0.0 {
                                let a = ca * cov;
                                let inv = 1.0 - a;
                                let idx = (dst_row_base + (lx as usize)) * 4;
                                pixels[idx] = cr * a + pixels[idx] * inv;
                                pixels[idx + 1] = cg * a + pixels[idx + 1] * inv;
                                pixels[idx + 2] = cb * a + pixels[idx + 2] * inv;
                                pixels[idx + 3] = a + pixels[idx + 3] * inv;
                            }
                        }
                    }
                }
            }
        });
        return drawn;
    }

    for (offset, (x, y, pressure)) in stamps.iter().enumerate() {
        let index = base_index as usize + offset;
        let (mut cx, mut cy) = (*x, *y);
        if brush.jitter > 0.0 {
            let mut stamp_rng = Prng::derive(brush.seed, index as u64);
            cx += stamp_rng.signed() as f64 * brush.jitter;
            cy += stamp_rng.signed() as f64 * brush.jitter;
        }
        let size_scale = if brush.pressure_size {
            let p = pressure.clamp(0.0, 1.0);
            brush.min_size_ratio + (1.0 - brush.min_size_ratio) * p
        } else {
            1.0
        };
        let stamp_radius = radius * size_scale;
        if stamp_radius <= 0.0 {
            continue;
        }
        if has_pixels
            && cx + stamp_radius >= doc_min_x
            && cx - stamp_radius <= doc_max_x
            && cy + stamp_radius >= doc_min_y
            && cy - stamp_radius <= doc_max_y
        {
            draw_stamp_with_pressure(
                buffer,
                cx,
                cy,
                stamp_radius,
                brush.hardness,
                color,
                brush.blend_mode,
                *pressure as f32,
            );
        }
        drawn += 1;
    }
    drawn
}

#[allow(dead_code)]
fn for_each_covered_pixel(
    buffer: &Buffer,
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    mut visit: impl FnMut(u32, u32, f64, f64, f64),
) {
    let (origin_x, origin_y) = buffer.origin();
    let document_x0 = (center_x - radius).floor() as i64;
    let document_y0 = (center_y - radius).floor() as i64;
    let document_x1 = (center_x + radius).ceil() as i64;
    let document_y1 = (center_y + radius).ceil() as i64;

    let step = buffer.step() as i64;
    let start_x = crate::buffer::div_ceil_i64(document_x0 - origin_x, step).max(0);
    let start_y = crate::buffer::div_ceil_i64(document_y0 - origin_y, step).max(0);
    let end_x = (document_x1 - origin_x)
        .div_euclid(step)
        .min(buffer.width() as i64 - 1);
    let end_y = (document_y1 - origin_y)
        .div_euclid(step)
        .min(buffer.height() as i64 - 1);
    if end_x < 0 || end_y < 0 || start_x > end_x || start_y > end_y {
        return;
    }
    let start_x = start_x as u32;
    let start_y = start_y as u32;
    let end_x = end_x as u32;
    let end_y = end_y as u32;

    let hard_edge = radius * hardness.clamp(0.0, 1.0);
    let soft_span = (radius - hard_edge).max(1e-6);
    let radius_squared = radius * radius;
    let hard_edge_squared = hard_edge * hard_edge;

    for local_y in start_y..=end_y {
        let document_y = origin_y + local_y as i64 * step;
        let dy = document_y as f64 + 0.5 - center_y;
        for local_x in start_x..=end_x {
            let document_x = origin_x + local_x as i64 * step;
            let dx = document_x as f64 + 0.5 - center_x;
            let distance_squared = dx * dx + dy * dy;
            if distance_squared > radius_squared {
                continue;
            }
            let coverage = if distance_squared <= hard_edge_squared {
                1.0
            } else {
                let distance = distance_squared.sqrt();
                let t = 1.0 - (distance - hard_edge) / soft_span;
                (t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0)
            };
            visit(
                local_x,
                local_y,
                coverage,
                document_x as f64 + 0.5,
                document_y as f64 + 0.5,
            );
        }
    }
}

/// 擦除印章：按覆盖度**扣除 alpha**（预乘语义下的 destination-out）。
pub fn erase_stamp(
    buffer: &mut Buffer,
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    strength: f64,
) {
    let strength = strength.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return;
    }
    let (origin_x, origin_y) = buffer.origin();
    let bw = buffer.width();
    let geom = (origin_x, origin_y, bw, buffer.height(), buffer.step());
    let bw_usize = bw as usize;
    let strength_f32 = strength as f32;
    let pixels = buffer.pixels_mut();
    if stamp_mask_rows_cached(
        geom,
        center_x,
        center_y,
        radius,
        hardness,
        1.0,
        |ly, lx_base, mask_row| {
            let start = (ly * bw_usize + lx_base) * 4;
            let dst_row = &mut pixels[start..start + mask_row.len() * 4];
            crate::simd::erase_stroke_row(dst_row, mask_row, strength_f32);
        },
    ) {
        return;
    }
    stamp_mask_cached(
        geom,
        center_x,
        center_y,
        radius,
        hardness,
        1.0,
        |x, y, stamp_coverage| {
            let keep = 1.0 - stamp_coverage * strength_f32;
            if keep >= 1.0 {
                return;
            }
            let idx = (y as usize * bw_usize + x as usize) * 4;
            let dst = &mut pixels[idx..idx + 4];
            dst[0] *= keep;
            dst[1] *= keep;
            dst[2] *= keep;
            dst[3] *= keep;
        },
    );
}

/// 与 [`erase_stamp`] 相同，但**逐像素**乘以选区覆盖度 ✓ —— 选区外一个像素都不擦 ✓。
#[allow(clippy::too_many_arguments)]
pub fn erase_stamp_clipped(
    buffer: &mut Buffer,
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    strength: f64,
    coverage: &dyn Fn(f64, f64) -> f32,
) {
    erase_stamp_clipped_with_pressure(
        buffer, center_x, center_y, radius, hardness, strength, coverage, 1.0,
    );
}

thread_local! {
    static CLIP_MASK_SCRATCH: std::cell::RefCell<Vec<f32>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn erase_stamp_clipped_with_pressure(
    buffer: &mut Buffer,
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    strength: f64,
    coverage: &dyn Fn(f64, f64) -> f32,
    pressure: f32,
) {
    let strength = strength.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return;
    }
    let (origin_x, origin_y) = buffer.origin();
    let bw = buffer.width();
    let bh = buffer.height();
    let step_u32 = buffer.step();
    let step = step_u32 as f64;
    let geom = (origin_x, origin_y, bw, bh, step_u32);
    let bw_usize = bw as usize;
    let strength_f32 = strength as f32;
    let pixels = buffer.pixels_mut();
    if stamp_mask_rows_cached(
        geom,
        center_x,
        center_y,
        radius,
        hardness,
        pressure,
        |ly, lx_base, mask_row| {
            let document_y = origin_y as f64 + ly as f64 + 0.5;
            let doc_x_base = origin_x as f64 + lx_base as f64 + 0.5;
            CLIP_MASK_SCRATCH.with(|cell| {
                let mut eff = cell.borrow_mut();
                eff.clear();
                eff.reserve(mask_row.len());
                let mut any = false;
                for (i, &cov) in mask_row.iter().enumerate() {
                    if cov > 0.0 {
                        let sel = coverage(doc_x_base + i as f64, document_y).clamp(0.0, 1.0);
                        let m = cov * sel;
                        if m > 0.0 {
                            any = true;
                        }
                        eff.push(m);
                    } else {
                        eff.push(0.0);
                    }
                }
                if any {
                    let start = (ly * bw_usize + lx_base) * 4;
                    let dst_row = &mut pixels[start..start + mask_row.len() * 4];
                    crate::simd::erase_stroke_row(dst_row, &eff, strength_f32);
                }
            });
        },
    ) {
        return;
    }
    stamp_mask_cached(
        geom,
        center_x,
        center_y,
        radius,
        hardness,
        pressure,
        |x, y, stamp_coverage| {
            let document_x = origin_x as f64 + x as f64 * step + 0.5;
            let document_y = origin_y as f64 + y as f64 * step + 0.5;
            let selection = coverage(document_x, document_y).clamp(0.0, 1.0);
            if selection <= 0.0 {
                return;
            }
            let keep = 1.0 - stamp_coverage * strength_f32 * selection;
            if keep >= 1.0 {
                return;
            }
            let idx = (y as usize * bw_usize + x as usize) * 4;
            let dst = &mut pixels[idx..idx + 4];
            dst[0] *= keep;
            dst[1] *= keep;
            dst[2] *= keep;
            dst[3] *= keep;
        },
    );
}

/// 与 [`draw_stamp`] 相同，但**逐像素**乘以选区覆盖度 ✓。
#[allow(clippy::too_many_arguments)]
pub fn draw_stamp_clipped(
    buffer: &mut Buffer,
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    color: LinearRgba,
    mode: BlendMode,
    coverage: &dyn Fn(f64, f64) -> f32,
) {
    draw_stamp_clipped_with_pressure(
        buffer, center_x, center_y, radius, hardness, color, mode, coverage, 1.0,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_stamp_clipped_with_pressure(
    buffer: &mut Buffer,
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    color: LinearRgba,
    mode: BlendMode,
    coverage: &dyn Fn(f64, f64) -> f32,
    pressure: f32,
) {
    if color[3] <= 0.0 {
        return;
    }
    let use_fast_path = mode == BlendMode::Normal;
    let (origin_x, origin_y) = buffer.origin();
    let bw = buffer.width();
    let bh = buffer.height();
    let step_u32 = buffer.step();
    let step = step_u32 as f64;
    let geom = (origin_x, origin_y, bw, bh, step_u32);
    let bw_usize = bw as usize;
    let pixels = buffer.pixels_mut();
    if stamp_mask_rows_cached(
        geom,
        center_x,
        center_y,
        radius,
        hardness,
        pressure,
        |ly, lx_base, mask_row| {
            let document_y = origin_y as f64 + ly as f64 + 0.5;
            let doc_x_base = origin_x as f64 + lx_base as f64 + 0.5;
            CLIP_MASK_SCRATCH.with(|cell| {
                let mut eff = cell.borrow_mut();
                eff.clear();
                eff.reserve(mask_row.len());
                let mut any = false;
                for (i, &cov) in mask_row.iter().enumerate() {
                    if cov > 0.0 {
                        let sel = coverage(doc_x_base + i as f64, document_y).clamp(0.0, 1.0);
                        let m = cov * sel;
                        if m > 0.0 {
                            any = true;
                        }
                        eff.push(m);
                    } else {
                        eff.push(0.0);
                    }
                }
                if any {
                    let start = (ly * bw_usize + lx_base) * 4;
                    let dst_row = &mut pixels[start..start + mask_row.len() * 4];
                    if use_fast_path {
                        crate::simd::blend_stroke_row(
                            dst_row, &eff, color[0], color[1], color[2], color[3],
                        );
                    } else {
                        crate::simd::blend_stroke_mode_row(
                            dst_row, &eff, color[0], color[1], color[2], color[3], mode,
                        );
                    }
                }
            });
        },
    ) {
        return;
    }
    stamp_mask_cached(
        geom,
        center_x,
        center_y,
        radius,
        hardness,
        pressure,
        |x, y, stamp_coverage| {
            let document_x = origin_x as f64 + x as f64 * step + 0.5;
            let document_y = origin_y as f64 + y as f64 * step + 0.5;
            let selection = coverage(document_x, document_y).clamp(0.0, 1.0);
            if selection <= 0.0 {
                return;
            }
            let alpha = color[3] * stamp_coverage * selection;
            if alpha <= 0.0 {
                return;
            }
            let source = [color[0] * alpha, color[1] * alpha, color[2] * alpha, alpha];
            let idx = (y as usize * bw_usize + x as usize) * 4;
            let dst = &mut pixels[idx..idx + 4];
            if use_fast_path {
                let inv = 1.0 - alpha;
                dst[0] = source[0] + dst[0] * inv;
                dst[1] = source[1] + dst[1] * inv;
                dst[2] = source[2] + dst[2] * inv;
                dst[3] = alpha + dst[3] * inv;
            } else {
                let out = crate::blend::blend_pixel(mode, source, [dst[0], dst[1], dst[2], dst[3]]);
                dst.copy_from_slice(&out);
            }
        },
    );
}

/// 画一个圆形笔刷印章（按覆盖度合成颜色）。
pub fn draw_stamp(
    buffer: &mut Buffer,
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    color: LinearRgba,
    mode: BlendMode,
) {
    draw_stamp_with_pressure(
        buffer, center_x, center_y, radius, hardness, color, mode, 1.0,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_stamp_with_pressure(
    buffer: &mut Buffer,
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    color: LinearRgba,
    mode: BlendMode,
    pressure: f32,
) {
    if color[3] <= 0.0 {
        return;
    }
    let use_fast_path = mode == BlendMode::Normal;
    let (origin_x, origin_y) = buffer.origin();
    let bw = buffer.width();
    let geom = (origin_x, origin_y, bw, buffer.height(), buffer.step());
    let bw_usize = bw as usize;
    let pixels = buffer.pixels_mut();
    if stamp_mask_rows_cached(
        geom,
        center_x,
        center_y,
        radius,
        hardness,
        pressure,
        |ly, lx_base, mask_row| {
            let start = (ly * bw_usize + lx_base) * 4;
            let dst_row = &mut pixels[start..start + mask_row.len() * 4];
            if use_fast_path {
                crate::simd::blend_stroke_row(
                    dst_row, mask_row, color[0], color[1], color[2], color[3],
                );
            } else {
                crate::simd::blend_stroke_mode_row(
                    dst_row, mask_row, color[0], color[1], color[2], color[3], mode,
                );
            }
        },
    ) {
        return;
    }
    stamp_mask_cached(
        geom,
        center_x,
        center_y,
        radius,
        hardness,
        pressure,
        |x, y, coverage| {
            let alpha = color[3] * coverage;
            if alpha <= 0.0 {
                return;
            }
            let source = [color[0] * alpha, color[1] * alpha, color[2] * alpha, alpha];
            let idx = (y as usize * bw_usize + x as usize) * 4;
            let dst = &mut pixels[idx..idx + 4];
            if use_fast_path {
                let inv = 1.0 - alpha;
                dst[0] = source[0] + dst[0] * inv;
                dst[1] = source[1] + dst[1] * inv;
                dst[2] = source[2] + dst[2] * inv;
                dst[3] = alpha + dst[3] * inv;
            } else {
                let out = crate::blend::blend_pixel(mode, source, [dst[0], dst[1], dst[2], dst[3]]);
                dst.copy_from_slice(&out);
            }
        },
    );
}

#[cfg(test)]
mod dab_quantisation_impact {
    use super::*;

    #[test]
    fn quantised_mask_differs_from_exact_by_a_bounded_amount() {
        let mut worst_cov = 0.0f64;
        let mut worst_size = 0i64;
        let mut size_diff_count = 0usize;
        let mut cases = 0usize;
        for &radius in &[3.0f64, 4.9, 5.0, 5.1, 5.25, 8.25, 15.5, 32.0] {
            for &hardness in &[0.0f64, 0.5, 0.75, 1.0] {
                for &phase in &[0.0f64, 0.25, 0.5, 0.75] {
                    let (exact, ew, eh) = compute_dab_mask(radius, hardness, phase, phase);
                    let quant_radius = (radius * 2.0).round().max(0.0) / 2.0;
                    let quant_hardness = (hardness.clamp(0.0, 1.0) * 100.0).round() / 100.0;
                    let (quant, qw, qh) =
                        compute_dab_mask(quant_radius, quant_hardness, phase, phase);
                    cases += 1;
                    let size_delta = (i64::from(qw) - i64::from(ew)).abs()
                        + (i64::from(qh) - i64::from(eh)).abs();
                    if size_delta != 0 {
                        size_diff_count += 1;
                    }
                    worst_size = worst_size.max(size_delta);
                    let n = (ew.min(qw) as usize) * (eh.min(qh) as usize);
                    for i in 0..n {
                        let d = f64::from((exact[i] - quant[i]).abs());
                        if d > worst_cov {
                            worst_cov = d;
                        }
                    }
                }
            }
        }
        println!(
            "  ★ 半径量化影响（{cases} 组）：尺寸不同的 {size_diff_count} 组｜最大尺寸差 {worst_size} 格｜最大 coverage 差 {worst_cov:.6}"
        );
        assert!(
            worst_size <= 2,
            "半径量化的尺寸影响应当 ≤ 2 格（实测 {worst_size}）"
        );
        assert!(
            worst_cov <= 1.0,
            "半径量化的 coverage 影响应当 ≤ 1.0（实测 {worst_cov:.6}）"
        );
    }
}

#[cfg(test)]
mod dab_cache_ab {
    use super::*;
    use std::time::Instant;

    #[test]
    #[ignore = "基准：用 --ignored 显式运行"]
    fn dab_cache_ab() {
        let buffer = Buffer::new(0, 0, 512, 512);
        const STAMPS: usize = 4000;
        let on = std::env::var_os("YANSHI_DAB_CACHE").is_none_or(|v| v != "0");
        let t = Instant::now();
        let mut total = 0.0f64;
        for i in 0..STAMPS {
            let cx = 100.0 + (i % 64) as f64;
            let cy = 100.0 + (i % 37) as f64;
            stamp_mask_cached(
                (
                    buffer.origin().0,
                    buffer.origin().1,
                    buffer.width(),
                    buffer.height(),
                    buffer.step(),
                ),
                cx,
                cy,
                12.0,
                0.75,
                0.5,
                |_, _, coverage| {
                    total += f64::from(coverage);
                },
            );
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let ns = ms * 1_000_000.0 / STAMPS as f64;
        println!(
            "  ★ 掩膜缓存 {}：{STAMPS} 次盖章 ⇒ **{ms:.1} ms**（**{ns:.1} ns／次**）｜coverage 累加 {total:.1}",
            if on { "开" } else { "关" }
        );
    }
}

#[cfg(test)]
mod dab_cache_invariants {
    use super::*;

    /// **∴ 用一串**压力连续变化**的采样把缓存推进压感模式 ✓**（**∴ 方差够大 ⇒ 进入 ✓）★
    fn drive_into_pressure_mode(cache: &mut DabCache) {
        for i in 0..(PRESSURE_WINDOW * 2) {
            let p = if i % 2 == 0 { 0.1 } else { 0.9 };
            let _ = cache.get_or_compute(12.0, 0.75, 0.0, 0.0, p);
        }
    }

    #[test]
    fn clear_returns_every_field_to_the_fresh_state() {
        let mut cache = DabCache::new();
        drive_into_pressure_mode(&mut cache);
        assert!(
            cache.in_pressure_mode(),
            "前提不成立：驱动后应当进入压感模式（否则本判据无法验证 clear 的行为）"
        );
        assert!(
            cache.pressure_bypass_count() > 0,
            "压感模式应当已发生 bypass"
        );

        cache.clear();

        assert!(!cache.in_pressure_mode(), "clear 之后必须**退出**压感模式");
        assert_eq!(
            cache.pressure_bypass_count(),
            0,
            "clear 之后压感 bypass 计数必须归零"
        );
        assert_eq!(
            cache.bypass_count(),
            0,
            "clear 之后小笔刷 bypass 计数必须归零"
        );
        let rate = cache.hit_rate();
        assert!(
            rate.is_finite(),
            "clear 之后 hit_rate() 必须是有限数（实测 {rate}）"
        );
        let mut hits_or_misses = 0usize;
        for _ in 0..(PRESSURE_WINDOW * 2 + 4) {
            let _ = cache.get_or_compute(12.0, 0.75, 0.0, 0.0, 0.5);
            hits_or_misses += 1;
        }
        assert!(
            !cache.in_pressure_mode(),
            "clear 后用**恒定压力**不应进入压感模式（残留 = {})",
            cache.in_pressure_mode()
        );
        assert_eq!(
            cache.pressure_bypass_count(),
            0,
            "clear 后用恒定压力不应产生压感 bypass（说明压力状态**残留**了）"
        );
        assert!(hits_or_misses > 0);
    }
}

#[cfg(test)]
mod tests {
    /// 选区覆盖度折进印章：覆盖度 1 与不裁剪一致；0 完全不画；0.5 更弱但仍有墨 ✓。
    #[test]
    fn clipped_stamping_respects_coverage() {
        use crate::buffer::Buffer;
        let brush = BrushSpec {
            size: 6.0,
            hardness: 1.0,
            color: [1.0, 0.1, 0.1, 1.0],
            opacity: 1.0,
            flow: 1.0,
            ..Default::default()
        };
        let stamps = [(6.0, 6.0, 1.0), (14.0, 6.0, 1.0)];
        let ink = |buffer: &Buffer| -> usize {
            let mut count = 0;
            for y in 0..16 {
                for x in 0..20 {
                    if buffer.pixel(x, y)[3] > 0.01 {
                        count += 1;
                    }
                }
            }
            count
        };

        let mut plain = Buffer::new(0, 0, 20, 16);
        let plain_drawn = stamp_samples(&mut plain, &brush, &stamps);
        let plain_ink = ink(&plain);
        assert!(plain_ink > 0, "不裁剪时应画出墨");

        let mut full = Buffer::new(0, 0, 20, 16);
        let full_drawn = stamp_samples_clipped(&mut full, &brush, &stamps, &|_, _| 1.0);
        assert_eq!(
            full_drawn, plain_drawn,
            "覆盖度 1 应与不裁剪画出同样多的印章"
        );
        assert_eq!(ink(&full), plain_ink, "覆盖度 1 的像素应与不裁剪完全一致");

        let mut none = Buffer::new(0, 0, 20, 16);
        let none_drawn = stamp_samples_clipped(&mut none, &brush, &stamps, &|_, _| 0.0);
        assert_eq!(none_drawn, 0, "覆盖度 0 不应画任何印章");
        assert_eq!(ink(&none), 0, "覆盖度 0 不应留下任何墨");

        let mut half = Buffer::new(0, 0, 20, 16);
        let half_drawn = stamp_samples_clipped(&mut half, &brush, &stamps, &|x, _| {
            if x < 10.0 {
                1.0
            } else {
                0.0
            }
        });
        assert_eq!(half_drawn, 1, "只有落在选区内的印章才应被绘制");
        assert!(
            ink(&half) > 0 && ink(&half) < plain_ink,
            "只应画出左侧那一部分墨"
        );
    }

    use super::*;
    use serde_json::json;

    fn line_stroke() -> StrokeGeometry {
        StrokeGeometry {
            points: vec![
                StrokePoint {
                    x: 4.0,
                    y: 8.0,
                    pressure: 1.0,
                },
                StrokePoint {
                    x: 28.0,
                    y: 8.0,
                    pressure: 1.0,
                },
            ],
            smooth: false, // 既有测试走不平滑路径（默认行为）
        }
    }

    #[test]
    fn stroke_geometry_parses_both_forms() {
        let pairs =
            StrokeGeometry::from_value(&json!({"points": [[1.0, 2.0], [3.0, 4.0, 0.5]]})).unwrap();
        assert_eq!(pairs.points.len(), 2);
        assert_eq!(pairs.points[1].pressure, 0.5);
        let objects = StrokeGeometry::from_value(
            &json!({"points": [{"x": 1.0, "y": 2.0, "pressure": 0.25}]}),
        )
        .unwrap();
        assert_eq!(objects.points[0].pressure, 0.25);
        assert!(StrokeGeometry::from_value(&json!({"points": []})).is_none());
    }

    #[test]
    fn brush_spec_parses_linear_and_byte_colors() {
        let linear = BrushSpec::from_value(&json!({"size": 10.0, "color": [0.5, 0.25, 0.0, 1.0]}));
        assert_eq!(linear.size, 10.0);
        assert_eq!(linear.color, [0.5, 0.25, 0.0, 1.0]);
        assert_eq!(linear.spacing_pixels(), 2.5);

        let bytes = BrushSpec::from_value(&json!({"color": {"r": 255, "g": 0, "b": 0, "a": 255}}));
        assert!((bytes.color[0] - 1.0).abs() < 1e-6, "sRGB 255 → 线性 1.0");
        assert!(bytes.color[1].abs() < 1e-6);
        assert_eq!(bytes.color[3], 1.0);

        let defaults = BrushSpec::from_value(&json!({}));
        assert_eq!(defaults.blend_mode, BlendMode::Normal);
        assert_eq!(defaults.opacity, 1.0);
    }

    #[test]
    fn brush_spec_honors_explicit_color_space() {
        let color = json!([0.5, 0.25, 0.0, 1.0]);
        let linear = BrushSpec::from_value(&json!({"color": color}));
        assert_eq!(
            linear.color,
            [0.5, 0.25, 0.0, 1.0],
            "不给空间 ⇒ 既有量级切换（浮点 = 线性）"
        );
        let srgb = BrushSpec::from_value(&json!({"color": color.clone(), "color_space": "srgb"}));
        assert!(
            (srgb.color[0] - linear.color[0]).abs() > 0.2,
            "srgb 臂必须与线性臂分开：实测 {:?} vs {:?}",
            srgb.color,
            linear.color
        );
        let bytes = BrushSpec::from_value(&json!({"color": {"r": 128, "g": 64, "b": 0, "a": 255}}));
        assert!(
            (srgb.color[0] - bytes.color[0]).abs() < 1e-6
                && (srgb.color[1] - bytes.color[1]).abs() < 1e-6,
            "srgb 浮点臂应与字节臂逐通道一致：实测 {:?} vs {:?}",
            srgb.color,
            bytes.color
        );
        let explicit_linear =
            BrushSpec::from_value(&json!({"color": color.clone(), "color_space": "linear"}));
        assert_eq!(
            explicit_linear.color, linear.color,
            "显式 linear 与缺省同一条路"
        );
    }

    #[test]
    fn stamping_draws_a_continuous_line() {
        let mut buffer = Buffer::new(0, 0, 32, 16);
        let brush = BrushSpec {
            size: 4.0,
            color: [1.0, 0.0, 0.0, 1.0],
            ..BrushSpec::default()
        };
        let stamps = stamp_stroke(&mut buffer, &brush, &line_stroke());
        assert!(stamps > 10, "间距 1px，应有足量 stamp：{stamps}");
        for x in 4..=28 {
            assert!(
                buffer.pixel(x, 8)[3] > 0.9,
                "x={x} 处未覆盖：{:?}",
                buffer.pixel(x, 8)
            );
        }
        assert_eq!(buffer.pixel(4, 1)[3], 0.0);
        assert_eq!(buffer.pixel(31, 15)[3], 0.0);
    }

    #[test]
    fn soft_brush_edge_is_partial_coverage() {
        let mut hard = Buffer::new(0, 0, 16, 16);
        let mut soft = Buffer::new(0, 0, 16, 16);
        let stroke = StrokeGeometry {
            points: vec![StrokePoint {
                x: 8.0,
                y: 8.0,
                pressure: 1.0,
            }],
            smooth: false, // 既有测试走不平滑路径（默认行为）
        };
        stamp_stroke(
            &mut hard,
            &BrushSpec {
                size: 8.0,
                hardness: 1.0,
                ..BrushSpec::default()
            },
            &stroke,
        );
        stamp_stroke(
            &mut soft,
            &BrushSpec {
                size: 8.0,
                hardness: 0.0,
                ..BrushSpec::default()
            },
            &stroke,
        );
        assert!(hard.pixel(10, 8)[3] > 0.9, "{:?}", hard.pixel(10, 8));
        let soft_edge = soft.pixel(10, 8)[3];
        assert!((0.05..0.95).contains(&soft_edge), "soft edge={soft_edge}");
        assert!(soft.pixel(11, 8)[3] < soft_edge, "软边应向外递减");
        assert!(hard.pixel(8, 8)[3] > 0.95);
        assert!(
            soft.pixel(8, 8)[3] > 0.8,
            "soft center={:?}",
            soft.pixel(8, 8)
        );
    }

    #[test]
    fn jitter_is_deterministic_and_seed_dependent() {
        let stroke = line_stroke();
        let render = |seed: u64| {
            let mut buffer = Buffer::new(0, 0, 32, 16);
            stamp_stroke(
                &mut buffer,
                &BrushSpec {
                    size: 2.0,
                    jitter: 3.0,
                    seed,
                    ..BrushSpec::default()
                },
                &stroke,
            );
            buffer.as_f32().to_vec()
        };
        let first = render(7);
        let again = render(7);
        let other = render(8);
        assert_eq!(first, again, "同 seed 必须逐位一致");
        assert_ne!(first, other, "不同 seed 应给出不同抖动");
    }

    /// **★★★ 对称模式 ✗ 判据（**第 251 轮 ✓）★★★**
    #[test]
    fn vertical_symmetry_mirrors_pixels_exactly() {
        let (w, h) = (64u32, 48u32);
        let stroke = StrokeGeometry {
            points: vec![StrokePoint {
                x: 12.0,
                y: 20.0,
                pressure: 0.8,
            }],
            smooth: false,
        };
        let render = |symmetry: Symmetry| -> (usize, Vec<f32>) {
            let mut buffer = Buffer::new(0, 0, w, h);
            let brush = BrushSpec {
                size: 6.0,
                symmetry,
                ..BrushSpec::default()
            };
            let drawn = stamp_stroke_on(&mut buffer, &brush, &stroke, (w, h));
            (drawn, buffer.as_f32().to_vec())
        };
        let (drawn, pixels) = render(Symmetry::Vertical);
        assert!(drawn >= 2, "垂直对称应盖**两个**章（实测 {drawn}）");
        assert!(
            pixels.iter().any(|v| *v != 0.0),
            "画布上得真有点像素 ⇒ 否则镜像比对是空话"
        );
        let worst = mirror_difference(&pixels, w, h);
        assert_eq!(
            worst, 0.0,
            "垂直对称下左右必须**逐位**相等（实测最大差 {worst}）"
        );
        let (plain_drawn, plain) = render(Symmetry::None);
        assert_eq!(plain_drawn, 1, "关掉对称只盖一个章");
        assert!(
            mirror_difference(&plain, w, h) > 0.0,
            "对照：不开对称时左右**不该**相等（否则这条判据没有区分力）"
        );
    }

    /// **逐位镜像差 ✗**（**返回左右两半对应像素的最大绝对差 ✓）★
    fn mirror_difference(pixels: &[f32], w: u32, h: u32) -> f32 {
        let mut worst = 0.0f32;
        for y in 0..h as usize {
            for x in 0..(w as usize / 2) {
                let mirror_x = w as usize - 1 - x;
                let a = (y * w as usize + x) * 4;
                let b = (y * w as usize + mirror_x) * 4;
                for channel in 0..4 {
                    worst = worst.max((pixels[a + channel] - pixels[b + channel]).abs());
                }
            }
        }
        worst
    }

    #[test]
    fn opacity_and_pressure_scale_coverage() {
        let stroke = StrokeGeometry {
            points: vec![StrokePoint {
                x: 8.0,
                y: 8.0,
                pressure: 0.5,
            }],
            smooth: false, // 既有测试走不平滑路径（默认行为）
        };
        let mut buffer = Buffer::new(0, 0, 16, 16);
        stamp_stroke(
            &mut buffer,
            &BrushSpec {
                size: 8.0,
                opacity: 0.5,
                flow: 1.0,
                min_size_ratio: 0.25,
                ..BrushSpec::default()
            },
            &stroke,
        );
        let center = buffer.pixel(8, 8)[3];
        assert!((center - 0.5).abs() < 0.05, "center alpha={center}");
    }
}

#[test]
fn size_curve_shapes_the_stroke_along_its_progress() {
    use crate::buffer::Buffer;
    use serde_json::json;

    let brush = BrushSpec {
        size: 40.0,
        hardness: 1.0,
        color: [0.9, 0.1, 0.1, 1.0],
        opacity: 1.0,
        flow: 1.0,
        ..Default::default()
    };
    let geometry = StrokeGeometry::from_value(&json!({
        "points": (0..=40).map(|i| json!([10.0 + i as f64 * 4.0, 60.0])).collect::<Vec<_>>()
    }))
    .expect("点列应可解析");
    let appearance = StrokeAppearance::from_data(&json!({
        "appearance": { "size_curve": [[0.0, 1.0], [0.5, 0.5], [1.0, 0.1]] }
    }));

    let mut buffer = Buffer::new(0, 0, 200, 120);
    let drawn = stamp_stroke_configured(&mut buffer, &brush, &geometry, Some(&appearance), None);
    assert!(drawn > 0, "应画出印章");

    let column_height =
        |x: u32| -> usize { (0..120).filter(|y| buffer.pixel(x, *y)[3] > 0.01).count() };
    let start = (12..14).map(column_height).max().unwrap_or(0);
    let end = (185..190).map(column_height).max().unwrap_or(0);
    assert!(start > 0, "起点应有墨（实际 {start}）");
    assert!(
        start >= end * 3,
        "锥形曲线应让起点明显宽于终点（起点 {start}px，终点 {end}px）"
    );
}

#[test]
fn spacing_curve_densifies_stamps_along_progress() {
    use crate::buffer::Buffer;
    use serde_json::json;

    let brush = BrushSpec {
        size: 40.0,
        hardness: 1.0,
        color: [0.9, 0.1, 0.1, 1.0],
        opacity: 1.0,
        flow: 1.0,
        ..Default::default()
    };
    let geometry = StrokeGeometry::from_value(&json!({
        "points": (0..=40).map(|i| json!([10.0 + i as f64 * 4.0, 60.0])).collect::<Vec<_>>()
    }))
    .expect("点列应可解析");

    let mut plain_buffer = Buffer::new(0, 0, 200, 120);
    let plain = stamp_stroke_configured(&mut plain_buffer, &brush, &geometry, None, None);

    let appearance = StrokeAppearance::from_data(&json!({
        "appearance": { "spacing_curve": [[0.0, 1.0], [1.0, 0.25]] }
    }));
    assert!(appearance.active, "只有 spacing_curve 也应算有效外观");
    let mut curved_buffer = Buffer::new(0, 0, 200, 120);
    let curved = stamp_stroke_configured(
        &mut curved_buffer,
        &brush,
        &geometry,
        Some(&appearance),
        None,
    );
    assert!(
        curved > plain * 3 / 2,
        "间距收至 1/4 应让 stamp 明显变密（无曲线 {plain}，有曲线 {curved}）"
    );
}

#[test]
fn flow_curve_fades_alpha_along_progress() {
    use crate::buffer::Buffer;
    use serde_json::json;

    let brush = BrushSpec {
        size: 40.0,
        hardness: 1.0,
        color: [0.9, 0.1, 0.1, 1.0],
        opacity: 1.0,
        flow: 1.0,
        ..Default::default()
    };
    let geometry = StrokeGeometry::from_value(&json!({
        "points": (0..=40).map(|i| json!([10.0 + i as f64 * 4.0, 60.0])).collect::<Vec<_>>()
    }))
    .expect("点列应可解析");
    let appearance = StrokeAppearance::from_data(&json!({
        "appearance": { "flow_curve": [[0.0, 1.0], [1.0, 0.0]] }
    }));
    let mut buffer = Buffer::new(0, 0, 200, 120);
    let drawn = stamp_stroke_configured(&mut buffer, &brush, &geometry, Some(&appearance), None);
    assert!(drawn > 0, "起笔段应画出印章");
    let buffer_ref = &buffer;
    let max_alpha = |x0: u32, x1: u32| -> f32 {
        (x0..x1)
            .flat_map(|x| (0..120).map(move |y| buffer_ref.pixel(x, y)[3]))
            .fold(0.0f32, f32::max)
    };
    let start = max_alpha(12, 20);
    let end = max_alpha(163, 170);
    assert!(start > 0.9, "起笔处流量应接近满（实际 {start}）");
    assert!(end < 0.2, "收笔处流量应被曲线压到近零（实际 {end}）");
}

#[test]
fn an_appearance_does_not_disable_the_pressure_response() {
    use crate::buffer::Buffer;
    use serde_json::json;

    let brush = BrushSpec {
        size: 40.0,
        hardness: 1.0,
        color: [0.1, 0.1, 0.9, 1.0],
        opacity: 1.0,
        flow: 1.0,
        ..Default::default()
    };
    let geometry = StrokeGeometry::from_value(&json!({
        "points": (0..=40)
            .map(|i| {
                let t = i as f64 / 40.0;
                json!([10.0 + i as f64 * 4.0, 60.0, 1.0 - 0.8 * t])
            })
            .collect::<Vec<_>>()
    }))
    .expect("点列应可解析");

    let measure = |appearance: Option<&StrokeAppearance>| -> (usize, usize) {
        let mut buffer = Buffer::new(0, 0, 200, 120);
        stamp_stroke_configured(&mut buffer, &brush, &geometry, appearance, None);
        let column =
            |x: u32| -> usize { (0..120).filter(|y| buffer.pixel(x, *y)[3] > 0.01).count() };
        let start = (12..14).map(column).max().unwrap_or(0);
        let end = (185..190).map(column).max().unwrap_or(0);
        (start, end)
    };

    let plain = measure(None);
    assert!(
        (plain.1 as f64) <= plain.0 as f64 * 0.8,
        "不带 appearance 时应随压力收细（{plain:?}）"
    );

    let textured_appearance = StrokeAppearance::from_data(&json!({
        "appearance": { "texture": { "kind": "grain", "scale": 3.0, "strength": 0.5, "seed": 1 } }
    }));
    let textured = measure(Some(&textured_appearance));
    assert!(textured.0 > 0, "带纹理时仍应画出墨");
    assert!(
        (textured.1 as f64) <= textured.0 as f64 * 0.8,
        "只加纹理不应关掉压力响应（{textured:?}，不带 appearance 时是 {plain:?}）"
    );
}
#[cfg(test)]
mod smoothing_tests {
    use super::*;

    fn point(x: f64, y: f64) -> StrokePoint {
        StrokePoint {
            x,
            y,
            pressure: 1.0,
        }
    }

    /// **端点必须原样保留** ✓ —— 平滑只该影响中间 ✓，
    #[test]
    fn smoothing_keeps_the_endpoints_exactly() {
        let points = vec![
            point(0.0, 0.0),
            point(10.0, 10.0),
            point(20.0, 0.0),
            point(30.0, 6.0),
        ];
        let smoothed = catmull_rom_smooth(&points, 8);
        assert!(smoothed.len() > points.len(), "应生成更多采样点");
        assert_eq!(smoothed[0], points[0], "起点必须原样保留");
        assert_eq!(
            smoothed[smoothed.len() - 1],
            points[points.len() - 1],
            "终点必须原样保留"
        );
        for control in &points {
            let nearest = smoothed
                .iter()
                .map(|candidate| {
                    (((candidate.x - control.x) * (candidate.x - control.x))
                        + ((candidate.y - control.y) * (candidate.y - control.y)))
                        .sqrt()
                })
                .fold(f64::INFINITY, f64::min);
            assert!(nearest < 1e-9, "控制点应被精确穿过（最近距离 {nearest}）");
        }
    }

    /// **平滑要真的把折角"削圆"** ✓ —— 否则这个开关等于没做事 ✓。
    #[test]
    fn smoothing_rounds_a_sharp_corner_without_flattening_it() {
        let points = vec![point(0.0, 0.0), point(10.0, 10.0), point(20.0, 0.0)];
        let smoothed = catmull_rom_smooth(&points, 16);
        let first_leg: Vec<&StrokePoint> = smoothed
            .iter()
            .filter(|sample| sample.x > 0.5 && sample.x < 9.5)
            .collect();
        assert!(!first_leg.is_empty(), "第一段应有内部采样");
        let peak = first_leg
            .iter()
            .map(|sample| sample.y)
            .fold(f64::NEG_INFINITY, f64::max);
        let chord = 10.0 * 0.95; // x=9.5 处直线的高度 ✓
        assert!(
            peak < 10.0 - 1e-6,
            "拐角应被削圆（峰值 {peak} 应低于控制点 10）"
        );
        assert!(
            peak > chord * 0.5,
            "不能塌成直线（峰值 {peak} 应明显高于弦）"
        );
    }

    /// **既有文档不受影响** ✓：`data` 里没有 `smooth` ⇒ `smooth = false` ✓ ⇒ 渲染路径与从前一致 ✓。
    #[test]
    fn geometry_without_the_flag_is_not_smoothed() {
        use serde_json::json;
        let legacy = StrokeGeometry::from_value(&json!({"points": [[0, 0], [10, 10], [20, 0]]}))
            .expect("应能解析");
        assert!(!legacy.smooth, "缺省必须是关闭（老文档逐字节不变）");
        let opted = StrokeGeometry::from_value(
            &json!({"points": [[0, 0], [10, 10], [20, 0]], "smooth": true}),
        )
        .expect("应能解析");
        assert!(opted.smooth, "显式打开应生效");
        assert_eq!(
            legacy.points, opted.points,
            "平滑只发生在渲染时，不改写点序列"
        );
    }

    /// **"平滑"的定义要落到可量的东西上** ✓：把每段的**方向变化**加起来 ✓，
    #[test]
    fn smoothing_reduces_the_total_turning() {
        let zigzag: Vec<StrokePoint> = (0..=12)
            .map(|index| {
                let x = index as f64 * 6.0;
                let y = if index % 2 == 0 { 10.0 } else { 22.0 };
                point(x, y)
            })
            .collect();
        let smoothed = catmull_rom_smooth(&zigzag, 8);
        let turning = |points: &[StrokePoint]| -> f64 {
            let mut worst = 0.0f64;
            for window in points.windows(3) {
                let (a, b, c) = (&window[0], &window[1], &window[2]);
                let (v1x, v1y) = (b.x - a.x, b.y - a.y);
                let (v2x, v2y) = (c.x - b.x, c.y - b.y);
                let len1 = (v1x * v1x + v1y * v1y).sqrt();
                let len2 = (v2x * v2x + v2y * v2y).sqrt();
                if len1 <= 1e-9 || len2 <= 1e-9 {
                    continue;
                }
                let cosine = ((v1x * v2x + v1y * v2y) / (len1 * len2)).clamp(-1.0, 1.0);
                worst = worst.max(libm::acos(cosine));
            }
            worst
        };
        let raw_turn = turning(&zigzag);
        let smooth_turn = turning(&smoothed);
        assert!(
            raw_turn > 1.0,
            "原始折线应有明显的急拐（实测最大转角 {raw_turn:.2} 弧度）"
        );
        assert!(
            smooth_turn < raw_turn * 0.8,
            "平滑后不该再有急拐（原始最大 {raw_turn:.2} 弧度，平滑 {smooth_turn:.2} 弧度）"
        );
    }

    /// 平滑开关必须**真的改变渲染结果** ✓（否则"接上去了没有"无从验证 ✓）。
    #[test]
    fn the_flag_changes_what_gets_stamped() {
        use crate::buffer::Buffer;
        use serde_json::json;
        let brush = BrushSpec {
            size: 6.0,
            hardness: 1.0,
            color: [0.1, 0.2, 0.9, 1.0],
            opacity: 1.0,
            flow: 1.0,
            ..Default::default()
        };
        let ink = |smooth: bool| -> (usize, usize) {
            let geometry = StrokeGeometry::from_value(&json!({
                "points": [[4, 40], [30, 6], [56, 40]],
                "smooth": smooth,
            }))
            .expect("应能解析");
            let mut buffer = Buffer::new(0, 0, 64, 48);
            stamp_stroke_configured(&mut buffer, &brush, &geometry, None, None);
            let mut count = 0;
            let mut top = 48usize;
            for y in 0..48 {
                for x in 0..64 {
                    if buffer.pixel(x, y)[3] > 0.01 {
                        count += 1;
                        top = top.min(y as usize);
                    }
                }
            }
            (count, top)
        };
        let (plain_count, plain_top) = ink(false);
        let (smooth_count, smooth_top) = ink(true);
        assert!(plain_count > 0 && smooth_count > 0, "两种都应有墨");
        assert!(
            plain_count != smooth_count || plain_top != smooth_top,
            "平滑开关必须改变渲染结果（两者完全相同：{plain_count}/{plain_top}）"
        );
        let ratio = smooth_count as f64 / plain_count as f64;
        assert!(
            (0.6..1.6).contains(&ratio),
            "平滑不应显著改变墨量（不平滑 {plain_count}，平滑 {smooth_count}）"
        );
    }
}

/// 笔刷印章覆盖度掩膜缓存（D1 精度，±1 LSB）。
pub struct DabCache {
    map: std::collections::HashMap<DabKey, DabEntry>,
    /// 单调递增的访问序号，用于 LRU。
    tick: u64,
    hits: usize,
    misses: usize,
    /// 小笔刷 bypass 计数（监控用）。
    bypasses: usize,
    /// 压感 bypass 计数（监控用）：检测到压感设备后直接计算的次数。
    pressure_bypasses: usize,
    /// 小笔刷直接计算的暂存槽（避免每次分配）。
    scratch: Option<(Vec<f32>, u32, u32)>,
    /// 压感检测环形缓冲：最近 PRESSURE_WINDOW 个印章的 pressure。
    pressure_window: [f32; PRESSURE_WINDOW],
    /// 环形缓冲已填入数量（< PRESSURE_WINDOW 时窗口未满，不做判定）。
    pressure_len: usize,
    /// 下一个写入位置。
    pressure_pos: usize,
    /// 压感模式：检测到压力连续变化时为 true，此时 bypass 缓存。
    pressure_mode: bool,
}

type DabKey = (u32, u8, u8, u8);

struct DabEntry {
    mask: (Vec<f32>, u32, u32),
    last_used: u64,
}

const SMALL_BRUSH_RADIUS: f64 = 5.0;

const MAX_CACHE_ENTRIES: usize = 64;

const PRESSURE_WINDOW: usize = 16;

const PRESSURE_ENTER_VARIANCE: f32 = 0.0025;

const PRESSURE_EXIT_VARIANCE: f32 = 0.0001;

impl DabCache {
    /// 创建空缓存。
    pub fn new() -> Self {
        Self {
            map: std::collections::HashMap::new(),
            tick: 0,
            hits: 0,
            misses: 0,
            bypasses: 0,
            pressure_bypasses: 0,
            scratch: None,
            pressure_window: [1.0; PRESSURE_WINDOW],
            pressure_len: 0,
            pressure_pos: 0,
            pressure_mode: false,
        }
    }

    /// 缓存命中率（0.0..1.0），用于监控。
    pub fn hit_rate(&self) -> f64 {
        let total = self.hits + self.misses;
        if total == 0 {
            0.0
        } else {
            self.hits as f64 / total as f64
        }
    }

    /// bypass 次数（小笔刷直接计算的次数）。
    pub fn bypass_count(&self) -> usize {
        self.bypasses
    }

    /// 压感 bypass 次数（检测到压感设备后直接计算的次数）。
    pub fn pressure_bypass_count(&self) -> usize {
        self.pressure_bypasses
    }

    /// 是否处于压感模式（检测到 Wacom 等设备的压力连续变化）。
    pub fn in_pressure_mode(&self) -> bool {
        self.pressure_mode
    }

    /// 笔触结束：重置压感检测状态。
    pub fn end_stroke(&mut self) {
        self.pressure_len = 0;
        self.pressure_pos = 0;
        self.pressure_mode = false;
    }

    /// 记录一次 pressure 采样，更新压感检测状态。
    #[inline]
    fn note_pressure(&mut self, pressure: f32) {
        let p = pressure.clamp(0.0, 1.0);
        if self.pressure_len == PRESSURE_WINDOW && self.pressure_window[self.pressure_pos] == p {
            self.pressure_pos = (self.pressure_pos + 1) % PRESSURE_WINDOW;
            return;
        }
        self.pressure_window[self.pressure_pos] = p;
        self.pressure_pos = (self.pressure_pos + 1) % PRESSURE_WINDOW;
        self.pressure_len = (self.pressure_len + 1).min(PRESSURE_WINDOW);
        if self.pressure_len < PRESSURE_WINDOW {
            return;
        }
        let mean = self.pressure_window.iter().sum::<f32>() / PRESSURE_WINDOW as f32;
        let var = self
            .pressure_window
            .iter()
            .map(|x| (x - mean) * (x - mean))
            .sum::<f32>()
            / PRESSURE_WINDOW as f32;
        if !self.pressure_mode && var > PRESSURE_ENTER_VARIANCE {
            self.pressure_mode = true;
        } else if self.pressure_mode && var < PRESSURE_EXIT_VARIANCE {
            self.pressure_mode = false;
        }
    }

    /// 记录压感并判断本次盖章是否绕过缓存直接融合渲染（与 `get_or_compute` 保持相同计数与压感窗口语义）。
    #[inline]
    fn try_bypass(&mut self, radius: f64, pressure: f32) -> bool {
        self.note_pressure(pressure);
        if self.pressure_mode {
            self.pressure_bypasses += 1;
            return true;
        }
        if radius < SMALL_BRUSH_RADIUS {
            self.bypasses += 1;
            return true;
        }
        false
    }

    /// 获取或计算掩膜。返回 (掩膜数据, 宽, 高)。
    fn get_or_compute(
        &mut self,
        radius: f64,
        hardness: f64,
        sub_x: f64,
        sub_y: f64,
        pressure: f32,
    ) -> &(Vec<f32>, u32, u32) {
        if self.try_bypass(radius, pressure) {
            let entry = self.scratch.get_or_insert_with(|| (Vec::new(), 0, 0));
            let (w, h) = compute_dab_mask_into(&mut entry.0, radius, hardness, sub_x, sub_y);
            entry.1 = w;
            entry.2 = h;
            return self.scratch.as_ref().unwrap();
        }
        self.get_or_compute_cached(radius, hardness, sub_x, sub_y)
    }

    /// 已知命中缓存路径（非压感旁路、非小笔刷旁路）时查询或填充 LRU 掩膜。
    fn get_or_compute_cached(
        &mut self,
        radius: f64,
        hardness: f64,
        sub_x: f64,
        sub_y: f64,
    ) -> &(Vec<f32>, u32, u32) {
        let key: DabKey = (
            (radius * 2.0).round().max(0.0) as u32,
            (hardness.clamp(0.0, 1.0) * 100.0).round() as u8,
            ((sub_x * 4.0).floor() as u8).min(3),
            ((sub_y * 4.0).floor() as u8).min(3),
        );
        self.tick += 1;
        let tick = self.tick;
        if self.map.len() >= MAX_CACHE_ENTRIES && !self.map.contains_key(&key) {
            if let Some(victim) = self
                .map
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| *k)
            {
                self.map.remove(&victim);
            }
        }
        match self.map.entry(key) {
            std::collections::hash_map::Entry::Occupied(occ) => {
                self.hits += 1;
                let entry = occ.into_mut();
                entry.last_used = tick;
                &entry.mask
            }
            std::collections::hash_map::Entry::Vacant(vac) => {
                self.misses += 1;
                let (rq, hq, sxq, syq) = key;
                let mask = compute_dab_mask(
                    rq as f64 / 2.0,
                    hq as f64 / 100.0,
                    sxq as f64 / 4.0,
                    syq as f64 / 4.0,
                );
                &vac.insert(DabEntry {
                    mask,
                    last_used: tick,
                })
                .mask
            }
        }
    }

    /// 清空缓存（笔刷参数大变时调用）。
    pub fn clear(&mut self) {
        self.map.clear();
        self.tick = 0;
        self.hits = 0;
        self.misses = 0;
        self.bypasses = 0;
        self.pressure_bypasses = 0;
        self.scratch = None;
        self.end_stroke();
    }
}

impl Default for DabCache {
    fn default() -> Self {
        Self::new()
    }
}

thread_local! {
    static DAB_CACHE: std::cell::RefCell<DabCache> =
        std::cell::RefCell::new(DabCache::new());
}

/// 重置当前线程 `DAB_CACHE` 的压感窗口状态，确保主线程复用与新建工作线程逐位一致。
#[inline]
pub(crate) fn reset_dab_cache_stroke() {
    DAB_CACHE.with(|cell| cell.borrow_mut().end_stroke());
}

#[inline(always)]
fn dab_cache_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("YANSHI_DAB_CACHE").is_none_or(|v| v != "0"))
}

/// When `step == 1` and the dab cache is enabled, invoke `visit_row(ly, lx_start, mask_row)`
/// for each overlapping row of the cached dab mask; returns `true` if handled, `false` otherwise.
fn stamp_mask_rows_cached(
    geom: (i64, i64, u32, u32, u32),
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    pressure: f32,
    mut visit_row: impl FnMut(usize, usize, &[f32]),
) -> bool {
    let (origin_x, origin_y, bw_u32, bh_u32, step_u32) = geom;
    if step_u32 != 1 || !dab_cache_enabled() {
        return false;
    }
    let bw = bw_u32 as i64;
    let bh = bh_u32 as i64;
    if bw <= 0 || bh <= 0 {
        return true;
    }
    let x0 = (center_x - radius).floor() as i64;
    let y0 = (center_y - radius).floor() as i64;
    let x1 = (center_x + radius).ceil() as i64;
    let y1 = (center_y + radius).ceil() as i64;
    let lx0 = (x0 - origin_x).max(0);
    let ly0 = (y0 - origin_y).max(0);
    let lx1 = (x1 - origin_x).min(bw - 1);
    let ly1 = (y1 - origin_y).min(bh - 1);
    if lx1 < lx0 || ly1 < ly0 {
        return true;
    }
    let sub_x = (center_x - radius) - x0 as f64;
    let sub_y = (center_y - radius) - y0 as f64;
    DAB_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let (mask, w, h) = cache.get_or_compute(radius, hardness, sub_x, sub_y, pressure);
        let w = *w as usize;
        let h = *h as usize;
        let ly_start = ly0.max(y0 - origin_y);
        let ly_end = ly1.min(y0 + h as i64 - 1 - origin_y);
        let lx_start = lx0.max(x0 - origin_x);
        let lx_end = lx1.min(x0 + w as i64 - 1 - origin_x);
        if ly_start > ly_end || lx_start > lx_end {
            return;
        }
        let mx_start = (origin_x + lx_start - x0) as usize;
        let count = (lx_end - lx_start + 1) as usize;
        let lx_base = lx_start as usize;
        for ly in ly_start..=ly_end {
            let my = (origin_y + ly - y0) as usize;
            let row = &mask[my * w + mx_start..my * w + mx_start + count];
            visit_row(ly as usize, lx_base, row);
        }
    });
    true
}

fn stamp_mask_cached(
    geom: (i64, i64, u32, u32, u32),
    center_x: f64,
    center_y: f64,
    radius: f64,
    hardness: f64,
    pressure: f32,
    mut visit: impl FnMut(u32, u32, f32),
) {
    let (origin_x, origin_y, bw_u32, bh_u32, step_u32) = geom;
    let bw = bw_u32 as i64;
    let bh = bh_u32 as i64;
    if bw <= 0 || bh <= 0 {
        return;
    }
    let step = step_u32 as i64;
    let x0 = (center_x - radius).floor() as i64;
    let y0 = (center_y - radius).floor() as i64;
    let x1 = (center_x + radius).ceil() as i64;
    let y1 = (center_y + radius).ceil() as i64;
    let (lx0, ly0, lx1, ly1) = if step == 1 {
        (
            (x0 - origin_x).max(0),
            (y0 - origin_y).max(0),
            (x1 - origin_x).min(bw - 1),
            (y1 - origin_y).min(bh - 1),
        )
    } else {
        (
            crate::buffer::div_ceil_i64(x0 - origin_x, step).max(0),
            crate::buffer::div_ceil_i64(y0 - origin_y, step).max(0),
            (x1 - origin_x).div_euclid(step).min(bw - 1),
            (y1 - origin_y).div_euclid(step).min(bh - 1),
        )
    };
    if lx1 < lx0 || ly1 < ly0 {
        return;
    }
    if !dab_cache_enabled() {
        let hard_edge = radius * hardness.clamp(0.0, 1.0);
        let soft_span = (radius - hard_edge).max(1e-6);
        let radius_squared = radius * radius;
        let hard_edge_squared = hard_edge * hard_edge;
        for ly in ly0..=ly1 {
            let dy = (origin_y + ly * step) as f64 + 0.5 - center_y;
            for lx in lx0..=lx1 {
                let dx = (origin_x + lx * step) as f64 + 0.5 - center_x;
                let d2 = dx * dx + dy * dy;
                if d2 > radius_squared {
                    continue;
                }
                let coverage = if d2 <= hard_edge_squared {
                    1.0
                } else {
                    let t = 1.0 - (d2.sqrt() - hard_edge) / soft_span;
                    (t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0)
                };
                visit(lx as u32, ly as u32, coverage as f32);
            }
        }
        return;
    }
    let sub_x = (center_x - radius) - x0 as f64;
    let sub_y = (center_y - radius) - y0 as f64;
    DAB_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let (mask, w, h) = cache.get_or_compute(radius, hardness, sub_x, sub_y, pressure);
        let w = *w as usize;
        let h = *h as usize;
        if step == 1 {
            let ly_start = ly0.max(y0 - origin_y);
            let ly_end = ly1.min(y0 + h as i64 - 1 - origin_y);
            let lx_start = lx0.max(x0 - origin_x);
            let lx_end = lx1.min(x0 + w as i64 - 1 - origin_x);
            if ly_start > ly_end || lx_start > lx_end {
                return;
            }
            let mx_start = (origin_x + lx_start - x0) as usize;
            let count = (lx_end - lx_start + 1) as usize;
            for ly in ly_start..=ly_end {
                let my = (origin_y + ly - y0) as usize;
                let row = &mask[my * w + mx_start..my * w + mx_start + count];
                let ly_u32 = ly as u32;
                let lx_base = lx_start as u32;
                for (dx, &coverage) in row.iter().enumerate() {
                    if coverage > 0.0 {
                        visit(lx_base + dx as u32, ly_u32, coverage);
                    }
                }
            }
        } else {
            for ly in ly0..=ly1 {
                let my = origin_y + ly * step - y0;
                if my < 0 || my >= h as i64 {
                    continue;
                }
                let row_off = (my as usize) * w;
                for lx in lx0..=lx1 {
                    let mx = origin_x + lx * step - x0;
                    if mx < 0 || mx >= w as i64 {
                        continue;
                    }
                    let coverage = mask[row_off + (mx as usize)];
                    if coverage > 0.0 {
                        visit(lx as u32, ly as u32, coverage);
                    }
                }
            }
        }
    });
}

fn compute_dab_mask_into(
    mask: &mut Vec<f32>,
    radius: f64,
    hardness: f64,
    sub_x: f64,
    sub_y: f64,
) -> (u32, u32) {
    let hard_edge = radius * hardness.clamp(0.0, 1.0);
    let soft_span = (radius - hard_edge).max(1e-6);
    let radius_sq_f32 = (radius * radius) as f32;
    let hard_edge_f32 = hard_edge as f32;
    let hard_edge_sq_f32 = (hard_edge * hard_edge) as f32;
    let inv_soft_span_f32 = (1.0 / soft_span) as f32;
    let dx0_f32 = (-radius - sub_x + 0.5) as f32;

    let size = (radius * 2.0).ceil() as u32 + 2;
    let stride = size as usize;
    mask.resize(stride * stride, 0.0);

    crate::simd::fill_dab_mask_grid(
        mask,
        stride,
        dx0_f32,
        radius,
        sub_y,
        radius_sq_f32,
        hard_edge_f32,
        hard_edge_sq_f32,
        inv_soft_span_f32,
    );
    (size, size)
}

fn compute_dab_mask(radius: f64, hardness: f64, sub_x: f64, sub_y: f64) -> (Vec<f32>, u32, u32) {
    let mut mask = Vec::new();
    let (w, h) = compute_dab_mask_into(&mut mask, radius, hardness, sub_x, sub_y);
    (mask, w, h)
}

#[cfg(test)]
mod dab_cache_tests {
    use super::*;

    #[test]
    fn dab_cache_mask_matches_direct_computation() {
        let mut cache = DabCache::new();
        let (cached, _, _) = cache.get_or_compute(15.5, 0.75, 0.25, 0.5, 1.0).clone();
        let (direct, _, _) = compute_dab_mask(15.5, 0.75, 0.25, 0.5);
        assert_eq!(cached.len(), direct.len());
        for (c, d) in cached.iter().zip(direct.iter()) {
            assert!((c - d).abs() < 1e-6, "mask mismatch: {} vs {}", c, d);
        }
    }

    #[test]
    fn dab_cache_hit_rate_improves_with_repetition() {
        let mut cache = DabCache::new();
        for i in 0..200 {
            let radius = 15.0 + libm::sin(i as f64 * 0.05) * 2.0;
            cache.get_or_compute(radius, 0.75, 0.1, 0.2, 1.0);
        }
        assert!(
            cache.hit_rate() > 0.5,
            "hit rate too low: {}",
            cache.hit_rate()
        );
    }

    #[test]
    fn dab_cache_quantization_is_bounded() {
        let mut cache = DabCache::new();
        let (m1, _, _) = cache.get_or_compute(15.0, 0.75, 0.0, 0.0, 1.0).clone();
        let (m2, _, _) = cache.get_or_compute(15.24, 0.75, 0.0, 0.0, 1.0).clone();
        assert_eq!(m1.len(), m2.len());
        for (a, b) in m1.iter().zip(m2.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn dab_cache_small_brush_bypass() {
        let mut cache = DabCache::new();
        let (m1, _, _) = cache.get_or_compute(3.0, 0.75, 0.0, 0.0, 1.0).clone();
        let (m2, _, _) = cache.get_or_compute(3.0, 0.75, 0.0, 0.0, 1.0).clone();
        assert_eq!(cache.bypass_count(), 2);
        assert_eq!(cache.hits + cache.misses, 0);
        let (direct, _, _) = compute_dab_mask(3.0, 0.75, 0.0, 0.0);
        assert_eq!(m1.len(), direct.len());
        for (a, b) in m1.iter().zip(direct.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
        assert_eq!(m1.len(), m2.len());
    }

    #[test]
    fn dab_cache_lru_eviction() {
        let mut cache = DabCache::new();
        let key_of = |r: f64| ((r * 2.0).round() as u32, 75u8, 0u8, 0u8);
        for i in 0..64 {
            cache.get_or_compute(5.0 + i as f64, 0.75, 0.0, 0.0, 1.0);
        }
        assert_eq!(cache.map.len(), 64);
        cache.get_or_compute(5.0, 0.75, 0.0, 0.0, 1.0);
        cache.get_or_compute(5.0 + 64.0, 0.75, 0.0, 0.0, 1.0);
        assert_eq!(cache.map.len(), 64, "cache must stay capped at 64");
        assert!(
            cache.map.contains_key(&key_of(5.0)),
            "recently used entry must survive eviction"
        );
        assert!(
            !cache.map.contains_key(&key_of(6.0)),
            "least recently used entry must be evicted"
        );
        let (m, _, _) = cache.get_or_compute(10.0, 0.75, 0.0, 0.0, 1.0).clone();
        assert!(!m.is_empty());
    }

    #[test]
    fn dab_cache_pressure_constant_uses_cache() {
        let mut cache = DabCache::new();
        for i in 0..100 {
            let radius = 15.0 + libm::sin(i as f64 * 0.05) * 2.0;
            cache.get_or_compute(radius, 0.75, 0.1, 0.2, 1.0);
        }
        assert!(
            !cache.in_pressure_mode(),
            "constant pressure must not trigger pressure mode"
        );
        assert_eq!(cache.pressure_bypass_count(), 0);
        assert!(
            cache.hit_rate() > 0.5,
            "constant pressure should hit cache: {}",
            cache.hit_rate()
        );
    }

    #[test]
    fn dab_cache_pressure_varying_bypasses() {
        let mut cache = DabCache::new();
        for i in 0..100 {
            let pressure = 0.6 + 0.4 * libm::sin(i as f64 * 0.3);
            let radius = 15.0 * (0.5 + 0.5 * pressure);
            cache.get_or_compute(radius, 0.75, 0.1, 0.2, pressure as f32);
        }
        assert!(
            cache.in_pressure_mode(),
            "varying pressure must trigger pressure mode"
        );
        assert!(
            cache.pressure_bypass_count() > 0,
            "pressure mode should bypass cache"
        );
    }

    #[test]
    fn dab_cache_pressure_recovers_when_stable() {
        let mut cache = DabCache::new();
        for i in 0..32 {
            let pressure = 0.6 + 0.4 * libm::sin(i as f64 * 0.3);
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, pressure as f32);
        }
        assert!(cache.in_pressure_mode());
        for _ in 0..32 {
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, 1.0);
        }
        assert!(
            !cache.in_pressure_mode(),
            "stable pressure should exit pressure mode"
        );
    }

    #[test]
    fn dab_cache_end_stroke_resets_pressure() {
        let mut cache = DabCache::new();
        for i in 0..32 {
            let pressure = 0.6 + 0.4 * libm::sin(i as f64 * 0.3);
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, pressure as f32);
        }
        assert!(cache.in_pressure_mode());
        cache.end_stroke();
        assert!(!cache.in_pressure_mode());
        for _ in 0..32 {
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, 1.0);
        }
        assert!(!cache.in_pressure_mode());
        assert!(cache.hit_rate() > 0.5);
    }

    #[test]
    fn dab_cache_pressure_bypass_result_is_correct() {
        let mut cache = DabCache::new();
        for i in 0..32 {
            let pressure = 0.6 + 0.4 * libm::sin(i as f64 * 0.3);
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, pressure as f32);
        }
        assert!(cache.in_pressure_mode());
        let (bypassed, _, _) = cache.get_or_compute(15.5, 0.75, 0.25, 0.5, 0.7).clone();
        let (direct, _, _) = compute_dab_mask(15.5, 0.75, 0.25, 0.5);
        assert_eq!(bypassed.len(), direct.len());
        for (b, d) in bypassed.iter().zip(direct.iter()) {
            assert!(
                (b - d).abs() < 1e-6,
                "bypass result mismatch: {} vs {}",
                b,
                d
            );
        }
    }
}

#[cfg(test)]
mod smudge_tests {
    use super::smudge_dab;
    use hokusai::TiledSurface;

    const RED: [u8; 4] = [220, 30, 30, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    /// 造一块 128×64 的表面：`split_x` 左侧红、右侧白。
    fn surface_with_edge(split_x: usize) -> hokusai::tile_mem::MemSurface {
        let (w, h) = (128usize, 64usize);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let at = (y * w + x) * 4;
                let color = if x < split_x { RED } else { WHITE };
                rgba[at..at + 4].copy_from_slice(&color);
            }
        }
        let mut surface = hokusai::tile_mem::MemSurface::new();
        assert!(super::feed_base(
            &mut surface,
            0,
            0,
            w as i32,
            h as i32,
            &rgba
        ));
        surface
    }

    /// 读一个像素（按 `feed_base` 的口径换算回 0..255）。
    fn read(surface: &mut hokusai::tile_mem::MemSurface, x: i32, y: i32) -> [u16; 4] {
        let tile = surface.tile_request_start(x.div_euclid(64), y.div_euclid(64));
        let out = tile[(y.rem_euclid(64)) as usize][(x.rem_euclid(64)) as usize];
        surface.tile_request_end(x.div_euclid(64), y.div_euclid(64));
        out
    }

    fn is_reddish(px: [u16; 4]) -> bool {
        px[0] > 26_000 && px[1] < 20_000 && px[2] < 20_000
    }

    #[test]
    fn smudge_drags_the_rear_colour_across_the_edge() {
        let split = 64;
        let mut surface = surface_with_edge(split);
        let before = read(&mut surface, split as i32 + 6, 32);
        assert!(!is_reddish(before), "边界右侧本该是白的：{before:?}");
        let touched = smudge_dab(
            &mut surface,
            (split as f64, 32.0),
            12.0,
            (1.0, 0.0),
            20.0,
            1.0,
        );
        assert!(touched > 0, "揉合一个像素都没动");
        let after = read(&mut surface, split as i32 + 6, 32);
        assert!(
            is_reddish(after),
            "笔尖**后方**是红色、dab 又覆盖到了这一列 => 必须把红拖进来；实测 {after:?}"
        );
    }

    #[test]
    fn smudge_is_off_when_amount_is_zero() {
        let split = 64;
        let mut surface = surface_with_edge(split);
        let touched = smudge_dab(
            &mut surface,
            (split as f64, 32.0),
            12.0,
            (1.0, 0.0),
            20.0,
            0.0,
        );
        assert_eq!(touched, 0, "amount=0（非揉合笔刷）时一个像素都不许动");
        let untouched = read(&mut surface, split as i32 + 6, 32);
        assert!(!is_reddish(untouched), "没动过就还是白的：{untouched:?}");
    }

    #[test]
    fn smudge_without_direction_does_nothing() {
        let split = 64;
        let mut surface = surface_with_edge(split);
        let touched = smudge_dab(
            &mut surface,
            (split as f64, 32.0),
            12.0,
            (0.0, 0.0),
            20.0,
            1.0,
        );
        assert_eq!(touched, 0, "方向未知时不该动任何像素");
        let edge = read(&mut surface, split as i32 + 6, 32);
        assert!(!is_reddish(edge), "不该被拖动：{edge:?}");
    }

    #[test]
    fn smudge_with_zero_length_is_a_noop() {
        let split = 64;
        let mut surface = surface_with_edge(split);
        for length in [0.0, -5.0] {
            let touched = smudge_dab(
                &mut surface,
                (split as f64, 32.0),
                12.0,
                (1.0, 0.0),
                length,
                1.0,
            );
            assert_eq!(touched, 0, "拖曳长度 {length} 时一个像素都不许动");
            let edge = read(&mut surface, split as i32 + 6, 32);
            assert!(!is_reddish(edge), "不该被拖动：{edge:?}");
        }
    }

    /// 直接写一块 tile 像素（`feed_base` 写的是直通字节，半透明预乘像素须直写）。
    fn write_tile(surface: &mut hokusai::tile_mem::MemSurface, x: i32, y: i32, px: [u16; 4]) {
        let tile = surface.tile_request_start(x.div_euclid(64), y.div_euclid(64));
        tile[(y.rem_euclid(64)) as usize][(x.rem_euclid(64)) as usize] = px;
        surface.tile_request_end(x.div_euclid(64), y.div_euclid(64));
    }

    /// 按服务端读回口径（`tools.rs` 的反预乘 `>> 7`）把 tile 像素换算回直通字节。
    fn read_straight(surface: &mut hokusai::tile_mem::MemSurface, x: i32, y: i32) -> [f32; 4] {
        let px = read(surface, x, y);
        let alpha = f32::from(px[3]);
        if alpha == 0.0 {
            return [0.0, 0.0, 0.0, 0.0];
        }
        let mut out = [0.0f32; 4];
        for i in 0..3 {
            out[i] = f32::from(px[i]) * 32767.0 / alpha / 128.0;
        }
        out[3] = alpha / 128.0;
        out
    }

    /// 项 15 回归：与透明源混合不得提亮直通色（旧实现：墨 60 → 读回约 84，复利到白）。
    #[test]
    fn smudge_mixing_with_transparent_preserves_straight_colour() {
        let (w, h) = (128usize, 64usize);
        let mut surface = hokusai::tile_mem::MemSurface::new();
        for y in 0..h {
            for x in 0..w {
                let px = if x < 64 {
                    [0u16, 0, 0, 0]
                } else {
                    [60u16 << 7, 50 << 7, 40 << 7, 255 << 7]
                };
                write_tile(&mut surface, x as i32, y as i32, px);
            }
        }
        let touched = smudge_dab(&mut surface, (64.0, 32.0), 12.0, (1.0, 0.0), 20.0, 0.51);
        assert!(touched > 0, "揉合一个像素都没动");
        let straight = read_straight(&mut surface, 66, 32);
        for (channel, expected) in [(0, 60.0f32), (1, 50.0), (2, 40.0)] {
            assert!(
                (straight[channel] - expected).abs() <= 2.0,
                "与透明源混合后直通色必须保持墨色：通道 {channel} 实测 {straight:?}"
            );
        }
        assert!(
            (straight[3] - 125.0).abs() <= 3.0,
            "alpha 应被稀释为 255×(1-0.51)≈125：实测 {straight:?}"
        );
        let untouched = read_straight(&mut surface, 80, 32);
        assert!(
            (untouched[0] - 60.0).abs() <= 2.0,
            "dab 盘外像素不得动：实测 {untouched:?}"
        );
    }

    /// 项 14 回归：同一直通色、不同 alpha 的两块预乘像素混合，直通色不得漂移。
    #[test]
    fn smudge_same_straight_colour_different_alpha_stays_put() {
        let (w, h) = (128usize, 64usize);
        let mut surface = hokusai::tile_mem::MemSurface::new();
        for y in 0..h {
            for x in 0..w {
                let px = if x < 64 {
                    [64u16 << 7, 56 << 7, 48 << 7, 255 << 7]
                } else {
                    [8u16 << 7, 7 << 7, 6 << 7, 32 << 7]
                };
                write_tile(&mut surface, x as i32, y as i32, px);
            }
        }
        let touched = smudge_dab(&mut surface, (64.0, 32.0), 12.0, (1.0, 0.0), 20.0, 0.3);
        assert!(touched > 0, "揉合一个像素都没动");
        let straight = read_straight(&mut surface, 66, 32);
        assert!(
            (straight[0] - 64.0).abs() <= 3.0,
            "同色异 alpha 混合后 R 直通必须仍约 64：实测 {straight:?}"
        );
    }
}
