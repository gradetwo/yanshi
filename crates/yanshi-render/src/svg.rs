//! **SVG 矢量导出（路线乙：光栅笔触算法转矢量）** ✓

use crate::brush::{BrushSpec, StrokeAppearance, StrokeGeometry};
use crate::buffer::Buffer;
use crate::geometry::dashed_line;
use crate::prng::Prng;
use crate::BlendMode;

/// 二维点（文档坐标）。
pub type Pt = (f64, f64);

/// 把一个数按 **0.01 定点** 写进字符串（SVG 坐标专用 ✓）。
pub fn fmt_num(value: f64) -> String {
    let scaled = (value * 100.0).round() as i64;
    if scaled == 0 {
        return "0".to_owned();
    }
    let mut out = String::with_capacity(12);
    if scaled < 0 {
        out.push('-');
    }
    let abs = scaled.unsigned_abs();
    let int_part = abs / 100;
    let frac_part = abs % 100;
    if int_part > 0 {
        out.push_str(&int_part.to_string());
    }
    if frac_part > 0 {
        out.push('.');
        out.push((b'0' + (frac_part / 10) as u8) as char);
        if frac_part % 10 != 0 {
            out.push((b'0' + (frac_part % 10) as u8) as char);
        }
    }
    out
}

/// 线性 RGB → SVG 的 sRGB 十六进制色（`#rrggbb`，可缩写时缩成 `#rgb` ✓）。
pub fn srgb_hex(linear_rgb: [f32; 3]) -> String {
    let mut bytes = [0u8; 3];
    for (slot, value) in bytes.iter_mut().zip(linear_rgb.iter()) {
        let srgb = crate::color::linear_to_srgb(*value).clamp(0.0, 1.0);
        *slot = (srgb * 255.0).round() as u8;
    }
    if bytes[0] >> 4 == bytes[0] & 0x0f
        && bytes[1] >> 4 == bytes[1] & 0x0f
        && bytes[2] >> 4 == bytes[2] & 0x0f
    {
        format!("#{:x}{:x}{:x}", bytes[0] >> 4, bytes[1] >> 4, bytes[2] >> 4)
    } else {
        format!("#{:02x}{:02x}{:02x}", bytes[0], bytes[1], bytes[2])
    }
}

/// 混合模式 → CSS `mix-blend-mode` 名（**映射不上的返回 `None`** ⇒ 调用方回退位图 ✓）。
pub fn blend_css(mode: BlendMode) -> Option<&'static str> {
    match mode {
        BlendMode::Normal => Some("normal"),
        BlendMode::Multiply => Some("multiply"),
        BlendMode::Screen => Some("screen"),
        BlendMode::Overlay => Some("overlay"),
        BlendMode::Darken => Some("darken"),
        BlendMode::Lighten => Some("lighten"),
        BlendMode::Difference => Some("difference"),
        BlendMode::ColorDodge => Some("color-dodge"),
        BlendMode::SoftLight => Some("soft-light"),
        BlendMode::ColorBurn => Some("color-burn"),
        BlendMode::HardLight => Some("hard-light"),
        BlendMode::Exclusion => Some("exclusion"),
        BlendMode::Hue => Some("hue"),
        BlendMode::Saturation => Some("saturation"),
        BlendMode::Color => Some("color"),
        BlendMode::Luminosity => Some("luminosity"),
        BlendMode::Add | BlendMode::Subtract | BlendMode::LinearLight | BlendMode::PinLight => None,
    }
}

/// 图层混合模式名（字符串）→ CSS 名（同 [`blend_css`] 的表 ✓）。
pub fn blend_css_name(name: &str) -> Option<&'static str> {
    blend_css(BlendMode::from_name(name))
}

/// 单枚 dab 的导出几何（**只有中心与半径** ✓：本引擎通用光栅笔的 dab 是圆 ✓；
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SvgDab {
    /// 中心 x（文档坐标）。
    pub x: f64,
    /// 中心 y（文档坐标）。
    pub y: f64,
    /// 半径（像素）。
    pub radius: f64,
}

/// 单枚 dab 的 alpha（**整笔恒定** ✓：`color.a × flow × opacity`，
pub fn dab_alpha(brush: &BrushSpec) -> f64 {
    f64::from(brush.color[3]) * brush.flow * brush.opacity
}

/// 笔触中心线的**稳态累积 alpha**（把这一笔填成一条路径时该用的 `fill-opacity`）。
pub fn effective_alpha(brush: &BrushSpec) -> f64 {
    let a = dab_alpha(brush).clamp(0.0, 1.0);
    if a <= 0.0 {
        return 0.0;
    }
    if a >= 1.0 {
        return 1.0;
    }
    let spacing_px = brush.spacing_pixels();
    let k = if spacing_px > 0.0 {
        (brush.size / spacing_px).max(1.0)
    } else {
        1.0
    };
    1.0 - libm::pow(1.0 - a, k)
}

/// 复刻引擎盖章路径，算出这一笔的 dab 序列（**按簇分组** ✓）。
pub fn stroke_dab_clusters(
    brush: &BrushSpec,
    geometry: &StrokeGeometry,
    canvas: (u32, u32),
) -> Vec<Vec<SvgDab>> {
    let spacing = brush.spacing_pixels();
    let smoothed;
    let source: &[crate::brush::StrokePoint] = if geometry.smooth {
        smoothed = crate::brush::catmull_rom_smooth(&geometry.points, 8);
        &smoothed
    } else {
        &geometry.points
    };
    let samples: Vec<(f64, f64, f64)> = source
        .iter()
        .map(|point| (point.x, point.y, point.pressure))
        .collect();
    let stamps = dashed_line(&samples, spacing, brush.dash);
    let base_radius = brush.size / 2.0;
    let mut dabs: Vec<SvgDab> = Vec::with_capacity(stamps.len());
    for (index, (x, y, pressure)) in stamps.iter().enumerate() {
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
        let radius = base_radius * size_scale;
        if radius <= 0.0 {
            continue;
        }
        dabs.push(SvgDab {
            x: cx,
            y: cy,
            radius,
        });
    }
    let mut groups: Vec<Vec<SvgDab>> = vec![dabs];
    if brush.symmetry != crate::brush::Symmetry::None {
        let mirrored: Vec<SvgDab> = groups[0]
            .iter()
            .map(|dab| {
                let (mx, my) = brush.symmetry.mirror(dab.x, dab.y, canvas);
                SvgDab {
                    x: mx,
                    y: my,
                    radius: dab.radius,
                }
            })
            .collect();
        groups.push(mirrored);
    }
    let gap = spacing * 1.5;
    let mut clusters: Vec<Vec<SvgDab>> = Vec::new();
    for group in groups {
        let mut current: Vec<SvgDab> = Vec::new();
        for dab in group {
            if let Some(last) = current.last() {
                let dx = dab.x - last.x;
                let dy = dab.y - last.y;
                if (dx * dx + dy * dy).sqrt() > gap {
                    clusters.push(std::mem::take(&mut current));
                }
            }
            current.push(dab);
        }
        if !current.is_empty() {
            clusters.push(current);
        }
    }
    clusters
}

/// 脊线（平滑后采样点列）的**自交次数**（非相邻线段对的交点数 ✓）。
pub fn spine_self_intersections(points: &[Pt]) -> usize {
    let mut count = 0usize;
    let n = points.len();
    if n < 4 {
        return 0;
    }
    for i in 0..n - 1 {
        for j in i + 2..n - 1 {
            if segments_cross(points[i], points[i + 1], points[j], points[j + 1]) {
                count += 1;
            }
        }
    }
    count
}

fn segments_cross(a: Pt, b: Pt, c: Pt, d: Pt) -> bool {
    let d1 = cross(sub(d, c), sub(a, c));
    let d2 = cross(sub(d, c), sub(b, c));
    let d3 = cross(sub(b, a), sub(c, a));
    let d4 = cross(sub(b, a), sub(d, a));
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

fn sub(a: Pt, b: Pt) -> Pt {
    (a.0 - b.0, a.1 - b.1)
}

fn cross(a: Pt, b: Pt) -> f64 {
    a.0 * b.1 - a.1 * b.0
}

fn dist(a: Pt, b: Pt) -> f64 {
    let d = sub(a, b);
    (d.0 * d.0 + d.1 * d.1).sqrt()
}

/// 多边形有向面积（鞋带公式 ✓；符号随点序与 y 向下而定，本模块内自洽即可 ✓）。
pub fn signed_area(loop_pts: &[Pt]) -> f64 {
    let mut sum = 0.0;
    let n = loop_pts.len();
    for i in 0..n {
        let (x0, y0) = loop_pts[i];
        let (x1, y1) = loop_pts[(i + 1) % n];
        sum += x0 * y1 - x1 * y0;
    }
    sum / 2.0
}

/// **路线 A：解析广义包络线** —— 由一簇 dab 生成闭合轮廓点列（不重复首点 ✓）。
pub fn envelope_contour(dabs: &[SvgDab]) -> Vec<Pt> {
    if dabs.is_empty() {
        return Vec::new();
    }
    if dabs.len() == 1 {
        let dab = dabs[0];
        return (0..24)
            .map(|i| {
                let angle = (i as f64) * std::f64::consts::TAU / 24.0;
                (
                    dab.x + dab.radius * libm::cos(angle),
                    dab.y + dab.radius * libm::sin(angle),
                )
            })
            .collect();
    }
    let n = dabs.len();
    let tangents: Vec<Pt> = (0..n)
        .map(|i| {
            let (a, b) = if i == 0 {
                (dabs[0], dabs[1])
            } else if i == n - 1 {
                (dabs[n - 2], dabs[n - 1])
            } else {
                (dabs[i - 1], dabs[i + 1])
            };
            let d = (b.x - a.x, b.y - a.y);
            let len = (d.0 * d.0 + d.1 * d.1).sqrt();
            if len < 1e-12 {
                (1.0, 0.0)
            } else {
                (d.0 / len, d.1 / len)
            }
        })
        .collect();
    let mut left: Vec<Pt> = Vec::with_capacity(n);
    let mut right: Vec<Pt> = Vec::with_capacity(n);
    for i in 0..n {
        let dab = dabs[i];
        let (r_prev, r_next, span) = if i == 0 {
            (
                dab.radius,
                dabs[1].radius,
                dist((dab.x, dab.y), (dabs[1].x, dabs[1].y)),
            )
        } else if i == n - 1 {
            (
                dabs[n - 2].radius,
                dab.radius,
                dist((dabs[n - 2].x, dabs[n - 2].y), (dab.x, dab.y)),
            )
        } else {
            (
                dabs[i - 1].radius,
                dabs[i + 1].radius,
                dist(
                    (dabs[i - 1].x, dabs[i - 1].y),
                    (dabs[i + 1].x, dabs[i + 1].y),
                ),
            )
        };
        let r_slope = if span > 1e-12 {
            (r_next - r_prev) / span
        } else {
            0.0
        };
        if r_slope.abs() >= 1.0 && i != 0 && i != n - 1 {
            continue; // 被邻圆吞没 ⇒ 无包络点 ✓。
        }
        let r_slope = r_slope.clamp(-0.999, 0.999);
        let theta = libm::atan2(tangents[i].1, tangents[i].0);
        let tilt = libm::acos(-r_slope);
        let phi_plus = theta + tilt;
        let phi_minus = theta - tilt;
        let lp = (
            dab.x + dab.radius * libm::cos(phi_plus),
            dab.y + dab.radius * libm::sin(phi_plus),
        );
        let rp = (
            dab.x + dab.radius * libm::cos(phi_minus),
            dab.y + dab.radius * libm::sin(phi_minus),
        );
        push_with_cusp_filter(&mut left, lp);
        push_with_cusp_filter(&mut right, rp);
    }
    if left.is_empty() || right.is_empty() {
        return envelope_contour(&dabs[..1]);
    }
    let start_cap = cap_arc(dabs[0], left[0], right[0], tangents[0], true);
    let end_cap = cap_arc(
        dabs[n - 1],
        right[right.len() - 1],
        left[left.len() - 1],
        tangents[n - 1],
        false,
    );
    let mut contour: Vec<Pt> = Vec::with_capacity(left.len() + right.len() + 22);
    contour.extend_from_slice(&left);
    contour.extend(end_cap.iter().rev());
    contour.extend(right.iter().rev());
    contour.extend(start_cap.iter().rev());
    contour
}

fn push_with_cusp_filter(points: &mut Vec<Pt>, candidate: Pt) {
    if points.len() >= 2 {
        let last = points[points.len() - 1];
        let prev = points[points.len() - 2];
        let seg_new = sub(candidate, last);
        let seg_old = sub(last, prev);
        let len_new = (seg_new.0 * seg_new.0 + seg_new.1 * seg_new.1).sqrt();
        let len_old = (seg_old.0 * seg_old.0 + seg_old.1 * seg_old.1).sqrt();
        if len_new > 1e-12 && len_old > 1e-12 {
            let dot = (seg_new.0 * seg_old.0 + seg_new.1 * seg_old.1) / (len_new * len_old);
            if dot < -0.2 {
                return;
            }
        }
    }
    if let Some(last) = points.last() {
        if dist(*last, candidate) < 1e-9 {
            return;
        }
    }
    points.push(candidate);
}

fn cap_arc(dab: SvgDab, from: Pt, to: Pt, tangent: Pt, start: bool) -> Vec<Pt> {
    let center = (dab.x, dab.y);
    let a_from = libm::atan2(from.1 - center.1, from.0 - center.0);
    let a_to = libm::atan2(to.1 - center.1, to.0 - center.0);
    let through = if start {
        (-tangent.0, -tangent.1)
    } else {
        tangent
    };
    let a_through = libm::atan2(through.1, through.0);
    let tau = std::f64::consts::TAU;
    let norm = |a: f64| {
        let mut a = a % tau;
        if a < 0.0 {
            a += tau;
        }
        a
    };
    let ccw_total = norm(a_to - a_from);
    let ccw_through = norm(a_through - a_from);
    let sweep = if ccw_through <= ccw_total {
        ccw_total
    } else {
        ccw_total - tau
    };
    let steps = 10;
    (1..steps)
        .map(|k| {
            let angle = a_from + sweep * (k as f64) / (steps as f64);
            (
                center.0 + dab.radius * libm::cos(angle),
                center.1 + dab.radius * libm::sin(angle),
            )
        })
        .collect()
}

/// 把一笔**单独**渲染进紧凑包围盒缓冲，取它的 alpha 场（路线 C 的原料 ✓）。
pub fn render_stroke_buffer(
    brush: &BrushSpec,
    geometry: &StrokeGeometry,
    appearance: Option<&StrokeAppearance>,
    canvas: (u32, u32),
) -> Option<(Buffer, (i64, i64, u32, u32))> {
    if geometry.points.is_empty() {
        return None;
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for point in &geometry.points {
        min_x = min_x.min(point.x);
        min_y = min_y.min(point.y);
        max_x = max_x.max(point.x);
        max_y = max_y.max(point.y);
    }
    let pad = brush.size / 2.0 + 3.0;
    let x0 = ((min_x - pad).floor() as i64).max(0);
    let y0 = ((min_y - pad).floor() as i64).max(0);
    let x1 = ((max_x + pad).ceil() as i64).min(i64::from(canvas.0));
    let y1 = ((max_y + pad).ceil() as i64).min(i64::from(canvas.1));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let mut buffer = Buffer::new(x0, y0, w, h);
    crate::brush::stamp_stroke_configured_on(
        &mut buffer,
        brush,
        geometry,
        appearance,
        None,
        canvas,
    );
    Some((buffer, (x0, y0, w, h)))
}

/// 由 alpha 场提等值轮廓（**路线 C：亚像素 Marching Squares** ✓）。
pub fn marching_squares(
    field: &[f32],
    width: usize,
    height: usize,
    origin: (i64, i64),
    threshold: f32,
) -> Vec<Vec<Pt>> {
    if width < 2 || height < 2 || field.len() < width * height {
        return Vec::new();
    }
    let value = |i: usize, j: usize| -> f32 {
        if i == 0 || j == 0 || i > width || j > height {
            0.0
        } else {
            field[(j - 1) * width + (i - 1)]
        }
    };
    #[inline(always)]
    fn cross_key(dir: u8, i: usize, j: usize) -> u64 {
        ((i as u64) << 33) | ((j as u64) << 1) | u64::from(dir)
    }
    let mut segments: Vec<(u64, u64)> = Vec::new();
    let mut points: std::collections::HashMap<u64, Pt> = std::collections::HashMap::new();
    let mut emit_cell = |i: usize, j: usize, tl: f32, tr: f32, br: f32, bl: f32, case: u8| {
        let top = cross_key(0, i, j);
        let right = cross_key(1, i + 1, j);
        let bottom = cross_key(0, i, j + 1);
        let left = cross_key(1, i, j);
        if (tl < threshold) != (tr < threshold) {
            let t = (f64::from(threshold - tl) / f64::from(tr - tl)).clamp(0.0, 1.0);
            points.insert(top, (i as f64 + t, j as f64));
        }
        if (tr < threshold) != (br < threshold) {
            let t = (f64::from(threshold - tr) / f64::from(br - tr)).clamp(0.0, 1.0);
            points.insert(right, ((i + 1) as f64, j as f64 + t));
        }
        if (bl < threshold) != (br < threshold) {
            let t = (f64::from(threshold - bl) / f64::from(br - bl)).clamp(0.0, 1.0);
            points.insert(bottom, (i as f64 + t, (j + 1) as f64));
        }
        if (tl < threshold) != (bl < threshold) {
            let t = (f64::from(threshold - tl) / f64::from(bl - tl)).clamp(0.0, 1.0);
            points.insert(left, (i as f64, j as f64 + t));
        }
        let mut add = |a: u64, b: u64| segments.push((a, b));
        match case {
            1 | 14 => add(left, top),
            2 | 13 => add(top, right),
            3 | 12 => add(left, right),
            4 | 11 => add(right, bottom),
            6 | 9 => add(top, bottom),
            7 | 8 => add(left, bottom),
            5 => {
                let center = (tl + tr + br + bl) * 0.25;
                if center >= threshold {
                    add(left, bottom);
                    add(top, right);
                } else {
                    add(left, top);
                    add(right, bottom);
                }
            }
            10 => {
                let center = (tl + tr + br + bl) * 0.25;
                if center >= threshold {
                    add(left, top);
                    add(right, bottom);
                } else {
                    add(left, bottom);
                    add(top, right);
                }
            }
            _ => {}
        }
    };
    let handle_border =
        |i: usize, j: usize, emit: &mut dyn FnMut(usize, usize, f32, f32, f32, f32, u8)| {
            let tl = value(i, j);
            let tr = value(i + 1, j);
            let br = value(i + 1, j + 1);
            let bl = value(i, j + 1);
            let case = u8::from(tl >= threshold)
                | (u8::from(tr >= threshold) << 1)
                | (u8::from(br >= threshold) << 2)
                | (u8::from(bl >= threshold) << 3);
            if case != 0 && case != 15 {
                emit(i, j, tl, tr, br, bl, case);
            }
        };
    // Top border row j = 0
    for i in 0..width + 1 {
        handle_border(i, 0, &mut emit_cell);
    }
    // Interior rows j = 1..height with SIMD uniform-run skipping
    for j in 1..height {
        handle_border(0, j, &mut emit_cell);
        let row0 = &field[(j - 1) * width..j * width];
        let row1 = &field[j * width..(j + 1) * width];
        let mut i = 1usize;
        let mut tl = row0[0];
        let mut bl = row1[0];
        let mut tl_bit = u8::from(tl >= threshold);
        let mut bl_bit = u8::from(bl >= threshold) << 3;
        while i < width {
            // Fast-skip uniform all-empty or all-solid runs via AVX2/SSE2.
            if (tl_bit == 0 && bl_bit == 0) || (tl_bit == 1 && bl_bit == 8) {
                let want_ge = tl_bit == 1;
                let next_i =
                    crate::simd::find_next_ms_active_col(row0, row1, threshold, i, want_ge);
                if next_i >= width {
                    break;
                }
                if next_i > i {
                    i = next_i;
                    tl = row0[i - 1];
                    bl = row1[i - 1];
                }
            }
            let tr = row0[i];
            let br = row1[i];
            let tr_ge = u8::from(tr >= threshold);
            let br_ge = u8::from(br >= threshold);
            let case = tl_bit | (tr_ge << 1) | (br_ge << 2) | bl_bit;
            if case != 0 && case != 15 {
                emit_cell(i, j, tl, tr, br, bl, case);
            }
            tl = tr;
            bl = br;
            tl_bit = tr_ge;
            bl_bit = br_ge << 3;
            i += 1;
        }
        handle_border(width, j, &mut emit_cell);
    }
    // Bottom border row j = height
    for i in 0..width + 1 {
        handle_border(i, height, &mut emit_cell);
    }
    // Inline degree-2 adjacency (zero per-vertex Vec heap allocations) + O(1) Vec<bool> visited.
    #[derive(Clone, Copy, Default)]
    struct Adj {
        slots: [(u64, usize); 2],
        len: u8,
    }
    let mut adjacency: std::collections::HashMap<u64, Adj> =
        std::collections::HashMap::with_capacity(points.len());
    let mut adj_overflow: std::collections::HashMap<u64, Vec<(u64, usize)>> =
        std::collections::HashMap::new();
    let mut push_adj = |u: u64, v: u64, seg_idx: usize| {
        let entry = adjacency.entry(u).or_default();
        if (entry.len as usize) < 2 {
            entry.slots[entry.len as usize] = (v, seg_idx);
            entry.len += 1;
        } else {
            adj_overflow.entry(u).or_default().push((v, seg_idx));
        }
    };
    for (seg_idx, &(a, b)) in segments.iter().enumerate() {
        push_adj(a, b, seg_idx);
        push_adj(b, a, seg_idx);
    }
    let mut visited = vec![false; segments.len()];
    let mut loops: Vec<Vec<Pt>> = Vec::new();
    for (start_idx, &(a, b)) in segments.iter().enumerate() {
        if visited[start_idx] {
            continue;
        }
        let mut loop_pts: Vec<Pt> = Vec::new();
        let (mut prev, mut cur, mut cur_seg) = (a, b, start_idx);
        loop_pts.push(points[&prev]);
        loop {
            visited[cur_seg] = true;
            loop_pts.push(points[&cur]);
            let mut next_opt: Option<(u64, usize)> = None;
            if let Some(adj) = adjacency.get(&cur) {
                for &(nb, sidx) in &adj.slots[..adj.len as usize] {
                    if nb != prev {
                        next_opt = Some((nb, sidx));
                        break;
                    }
                }
            }
            if next_opt.is_none() {
                if let Some(ov) = adj_overflow.get(&cur) {
                    next_opt = ov.iter().find(|&&(nb, _)| nb != prev).copied();
                }
            }
            match next_opt {
                Some((next, next_seg)) if next != a => {
                    prev = cur;
                    cur = next;
                    cur_seg = next_seg;
                }
                Some((_, next_seg)) => {
                    visited[next_seg] = true;
                    break;
                }
                None => break,
            }
        }
        if loop_pts.len() > 1 && dist(loop_pts[0], loop_pts[loop_pts.len() - 1]) < 1e-9 {
            loop_pts.pop();
        }
        if loop_pts.len() >= 3 {
            let offset = (origin.0 as f64 - 0.5, origin.1 as f64 - 0.5);
            for pt in &mut loop_pts {
                pt.0 += offset.0;
                pt.1 += offset.1;
            }
            loops.push(loop_pts);
        }
    }
    normalize_loop_orientations(&mut loops);
    loops
}

/// 按包含深度归一化轮廓方向：偶深度（外轮廓）正面积、奇深度（孔）负面积 ✓。
pub fn normalize_loop_orientations(loops: &mut [Vec<Pt>]) {
    let areas: Vec<f64> = loops.iter().map(|l| signed_area(l)).collect();
    let bboxes: Vec<(f64, f64, f64, f64)> = loops
        .iter()
        .map(|l| {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for &(x, y) in l {
                if x < min_x {
                    min_x = x;
                }
                if x > max_x {
                    max_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                if y > max_y {
                    max_y = y;
                }
            }
            (min_x, min_y, max_x, max_y)
        })
        .collect();
    let mut order: Vec<usize> = (0..loops.len()).collect();
    order.sort_by(|a, b| {
        areas[*b]
            .abs()
            .partial_cmp(&areas[*a].abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut depth = vec![0usize; loops.len()];
    for (pos, &idx) in order.iter().enumerate() {
        let probe = loops[idx][0];
        let mut d = 0usize;
        for &other in order.iter().take(pos) {
            let (bx0, by0, bx1, by1) = bboxes[other];
            if probe.0 >= bx0
                && probe.0 <= bx1
                && probe.1 >= by0
                && probe.1 <= by1
                && point_in_loop(probe, &loops[other])
            {
                d += 1;
            }
        }
        depth[idx] = d;
    }
    for (idx, loop_pts) in loops.iter_mut().enumerate() {
        let want_positive = depth[idx] % 2 == 0;
        let area = areas[idx];
        if (area > 0.0) != want_positive && area.abs() > 0.0 {
            loop_pts.reverse();
        }
    }
}

/// 点是否在闭合点列内（射线法 ✓；只用于包含深度判定，边界情形无害 ✓）。
pub fn point_in_loop(point: Pt, loop_pts: &[Pt]) -> bool {
    let mut inside = false;
    let n = loop_pts.len();
    for i in 0..n {
        let (x0, y0) = loop_pts[i];
        let (x1, y1) = loop_pts[(i + 1) % n];
        if (y0 > point.1) != (y1 > point.1) {
            let x_hit = x0 + (point.1 - y0) / (y1 - y0) * (x1 - x0);
            if point.0 < x_hit {
                inside = !inside;
            }
        }
    }
    inside
}

/// 一条三次 Bézier 段（起点隐含 = 上一段终点或轮廓起点 ✓）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cubic {
    /// 控制点 1。
    pub p1: Pt,
    /// 控制点 2。
    pub p2: Pt,
    /// 终点。
    pub p3: Pt,
}

/// 一条**闭合**拟合轮廓：`cubics` 依次相连，最后一段的终点回到 `start` ✓。
#[derive(Debug, Clone, PartialEq)]
pub struct FittedContour {
    /// 起点（= 末段终点 ✓）。
    pub start: Pt,
    /// 三次段列。
    pub cubics: Vec<Cubic>,
}

/// Ramer–Douglas–Peucker 简化（开链 ✓；容差 `eps` 单位像素）。
pub fn rdp(points: &[Pt], eps: f64) -> Vec<Pt> {
    rdp_indices(points, eps)
        .iter()
        .map(|&i| points[i])
        .collect()
}

fn rdp_indices(points: &[Pt], eps: f64) -> Vec<usize> {
    if points.len() <= 2 {
        return (0..points.len()).collect();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0usize, points.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (points[a], points[b]);
        let ab = sub(pb, pa);
        let ab_len = (ab.0 * ab.0 + ab.1 * ab.1).sqrt();
        let mut max_i = a;
        let max_d = if ab_len < 1e-12 {
            let mut max_d2 = 0.0;
            for (i, point) in points.iter().enumerate().take(b).skip(a + 1) {
                let dx = point.0 - pa.0;
                let dy = point.1 - pa.1;
                let d2 = dx * dx + dy * dy;
                if d2 > max_d2 {
                    max_d2 = d2;
                    max_i = i;
                }
            }
            max_d2.sqrt()
        } else {
            let mut max_c = 0.0;
            for (i, point) in points.iter().enumerate().take(b).skip(a + 1) {
                let c = (ab.0 * (point.1 - pa.1) - ab.1 * (point.0 - pa.0)).abs();
                if c > max_c {
                    max_c = c;
                    max_i = i;
                }
            }
            max_c / ab_len
        };
        if max_d > eps {
            keep[max_i] = true;
            stack.push((a, max_i));
            stack.push((max_i, b));
        }
    }
    (0..points.len()).filter(|&i| keep[i]).collect()
}

/// 拟合容差按笔触有效半径 `radius` 的**相对调度**（2026-10-21 复测 Q2 ✓）。
pub fn fit_tolerances(radius: f64) -> (f64, f64) {
    let r = radius.max(0.0);
    ((0.04 * r).clamp(0.05, 0.20), (0.07 * r).clamp(0.10, 0.60))
}

/// 把一条闭合轮廓点列拟合成三次 Bézier 轮廓（**导出管线的主拟合入口** ✓）。
pub fn fit_closed_contour(loop_pts: &[Pt], forced: &[Pt]) -> Option<FittedContour> {
    fit_closed_contour_eps(loop_pts, forced, 0.20, 0.6)
}

/// 同 [`fit_closed_contour`]，但容差按笔触有效半径 `radius` 相对调度
pub fn fit_closed_contour_r(loop_pts: &[Pt], forced: &[Pt], radius: f64) -> Option<FittedContour> {
    let (eps_rdp, eps_fit) = fit_tolerances(radius);
    fit_closed_contour_eps(loop_pts, forced, eps_rdp, eps_fit)
}

fn fit_closed_contour_eps(
    loop_pts: &[Pt],
    forced: &[Pt],
    eps_rdp: f64,
    eps_fit: f64,
) -> Option<FittedContour> {
    if loop_pts.len() < 3 {
        return None;
    }
    let centroid = (
        loop_pts.iter().map(|p| p.0).sum::<f64>() / loop_pts.len() as f64,
        loop_pts.iter().map(|p| p.1).sum::<f64>() / loop_pts.len() as f64,
    );
    let mut start_idx = 0usize;
    let mut best_d2 = -1.0;
    for (i, p) in loop_pts.iter().enumerate() {
        let dx = p.0 - centroid.0;
        let dy = p.1 - centroid.1;
        let d2 = dx * dx + dy * dy;
        if d2 > best_d2 {
            best_d2 = d2;
            start_idx = i;
        }
    }
    let mut chain: Vec<Pt> = Vec::with_capacity(loop_pts.len() + 1);
    chain.extend_from_slice(&loop_pts[start_idx..]);
    chain.extend_from_slice(&loop_pts[..start_idx]);
    chain.push(chain[0]);
    let keep_idx = rdp_indices(&chain, eps_rdp);
    let simplified: Vec<Pt> = keep_idx.iter().map(|&i| chain[i]).collect();
    if simplified.len() < 2 {
        return None;
    }
    let mut split = vec![false; simplified.len()];
    split[0] = true;
    split[simplified.len() - 1] = true;
    let corner_cos = libm::cos(55.0f64.to_radians());
    for i in 1..simplified.len() - 1 {
        let v1 = sub(simplified[i], simplified[i - 1]);
        let v2 = sub(simplified[i + 1], simplified[i]);
        let l1 = (v1.0 * v1.0 + v1.1 * v1.1).sqrt();
        let l2 = (v2.0 * v2.0 + v2.1 * v2.1).sqrt();
        if l1 > 1e-12 && l2 > 1e-12 {
            let cos = ((v1.0 * v2.0 + v1.1 * v2.1) / (l1 * l2)).clamp(-1.0, 1.0);
            if cos < corner_cos {
                split[i] = true;
            }
        }
    }
    for target in forced {
        let mut nearest = 0usize;
        let mut best_d2 = f64::INFINITY;
        for (i, p) in simplified.iter().enumerate() {
            let dx = p.0 - target.0;
            let dy = p.1 - target.1;
            let d2 = dx * dx + dy * dy;
            if d2 < best_d2 {
                best_d2 = d2;
                nearest = i;
            }
        }
        if nearest > 0 && nearest < simplified.len() - 1 {
            split[nearest] = true;
        }
    }
    let bounds: Vec<usize> = (0..simplified.len()).filter(|i| split[*i]).collect();
    let mut cubics: Vec<Cubic> = Vec::with_capacity(bounds.len());
    let mut params_buf: Vec<f64> = Vec::new();
    for pair in bounds.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let segment = &chain[keep_idx[a]..=keep_idx[b]];
        fit_chain_into(segment, eps_fit, &mut params_buf, &mut cubics);
    }
    if cubics.is_empty() {
        return None;
    }
    Some(FittedContour {
        start: simplified[0],
        cubics,
    })
}

fn fit_chain_into(points: &[Pt], max_error: f64, params: &mut Vec<f64>, out: &mut Vec<Cubic>) {
    if points.len() < 2 {
        return;
    }
    if points.len() == 2 {
        out.push(line_cubic(points[0], points[1]));
        return;
    }
    chord_params_into(points, params);
    let p0 = points[0];
    let p3 = points[points.len() - 1];
    let t_hat1 = {
        let d = sub(points[1], p0);
        let l = (d.0 * d.0 + d.1 * d.1).sqrt();
        if l < 1e-12 {
            (1.0, 0.0)
        } else {
            (d.0 / l, d.1 / l)
        }
    };
    let t_hat2 = {
        let d = sub(p3, points[points.len() - 2]);
        let l = (d.0 * d.0 + d.1 * d.1).sqrt();
        if l < 1e-12 {
            (1.0, 0.0)
        } else {
            (d.0 / l, d.1 / l)
        }
    };
    let chord = dist(p0, p3);
    let mut bezier = fit_once_prepared(points, params, t_hat1, t_hat2, chord);
    let (mut err, mut split_at) = max_error_of(points, params, &bezier);
    for _ in 0..4 {
        if err <= max_error {
            break;
        }
        reparameterize_in_place(points, params, &bezier);
        bezier = fit_once_prepared(points, params, t_hat1, t_hat2, chord);
        let next = max_error_of(points, params, &bezier);
        err = next.0;
        split_at = next.1;
    }
    if err <= max_error || split_at == 0 || split_at >= points.len() - 1 {
        out.push(bezier);
        return;
    }
    fit_chain_into(&points[..=split_at], max_error, params, out);
    fit_chain_into(&points[split_at..], max_error, params, out);
}

fn line_cubic(p0: Pt, p3: Pt) -> Cubic {
    Cubic {
        p1: (p0.0 + (p3.0 - p0.0) / 3.0, p0.1 + (p3.1 - p0.1) / 3.0),
        p2: (
            p0.0 + 2.0 * (p3.0 - p0.0) / 3.0,
            p0.1 + 2.0 * (p3.1 - p0.1) / 3.0,
        ),
        p3,
    }
}

fn chord_params_into(points: &[Pt], params: &mut Vec<f64>) {
    params.clear();
    params.reserve(points.len());
    params.push(0.0);
    let mut acc = 0.0;
    for i in 1..points.len() {
        acc += dist(points[i], points[i - 1]);
        params.push(acc);
    }
    if acc > 0.0 {
        for p in params.iter_mut() {
            *p /= acc;
        }
    }
}

#[inline(always)]
fn cubic_at(p0: Pt, c: &Cubic, t: f64) -> Pt {
    let mt = 1.0 - t;
    let a = mt * mt * mt;
    let b = 3.0 * mt * mt * t;
    let cc = 3.0 * mt * t * t;
    let d = t * t * t;
    (
        a * p0.0 + b * c.p1.0 + cc * c.p2.0 + d * c.p3.0,
        a * p0.1 + b * c.p1.1 + cc * c.p2.1 + d * c.p3.1,
    )
}

#[inline(always)]
fn cubic_deriv1(p0: Pt, c: &Cubic, t: f64) -> Pt {
    let mt = 1.0 - t;
    (
        3.0 * mt * mt * (c.p1.0 - p0.0)
            + 6.0 * mt * t * (c.p2.0 - c.p1.0)
            + 3.0 * t * t * (c.p3.0 - c.p2.0),
        3.0 * mt * mt * (c.p1.1 - p0.1)
            + 6.0 * mt * t * (c.p2.1 - c.p1.1)
            + 3.0 * t * t * (c.p3.1 - c.p2.1),
    )
}

#[inline(always)]
fn cubic_deriv2(p0: Pt, c: &Cubic, t: f64) -> Pt {
    let mt = 1.0 - t;
    (
        6.0 * mt * (c.p2.0 - 2.0 * c.p1.0 + p0.0) + 6.0 * t * (c.p3.0 - 2.0 * c.p2.0 + c.p1.0),
        6.0 * mt * (c.p2.1 - 2.0 * c.p1.1 + p0.1) + 6.0 * t * (c.p3.1 - 2.0 * c.p2.1 + c.p1.1),
    )
}

fn fit_once_prepared(points: &[Pt], params: &[f64], t_hat1: Pt, t_hat2: Pt, chord: f64) -> Cubic {
    let p0 = points[0];
    let p3 = points[points.len() - 1];
    let mut c00 = 0.0;
    let mut c01 = 0.0;
    let mut c11 = 0.0;
    let mut x0 = 0.0;
    let mut x1 = 0.0;
    for (&pt, &t) in points.iter().zip(params.iter()) {
        let mt = 1.0 - t;
        let b1 = 3.0 * mt * mt * t;
        let b2 = 3.0 * mt * t * t;
        let a1 = (t_hat1.0 * b1, t_hat1.1 * b1);
        let a2 = (-t_hat2.0 * b2, -t_hat2.1 * b2);
        c00 += a1.0 * a1.0 + a1.1 * a1.1;
        c01 += a1.0 * a2.0 + a1.1 * a2.1;
        c11 += a2.0 * a2.0 + a2.1 * a2.1;
        let w0 = mt * mt * mt + b1;
        let w3 = b2 + t * t * t;
        let tmp_x = pt.0 - (w0 * p0.0 + w3 * p3.0);
        let tmp_y = pt.1 - (w0 * p0.1 + w3 * p3.1);
        x0 += a1.0 * tmp_x + a1.1 * tmp_y;
        x1 += a2.0 * tmp_x + a2.1 * tmp_y;
    }
    let det = c00 * c11 - c01 * c01;
    let (alpha1, alpha2) = if det.abs() < 1e-12 {
        (chord / 3.0, chord / 3.0)
    } else {
        let a1 = (x0 * c11 - x1 * c01) / det;
        let a2 = (c00 * x1 - c01 * x0) / det;
        let fallback = chord / 3.0;
        (
            if a1 <= 0.0 || a1 > chord * 3.0 {
                fallback
            } else {
                a1
            },
            if a2 <= 0.0 || a2 > chord * 3.0 {
                fallback
            } else {
                a2
            },
        )
    };
    Cubic {
        p1: (p0.0 + t_hat1.0 * alpha1, p0.1 + t_hat1.1 * alpha1),
        p2: (p3.0 - t_hat2.0 * alpha2, p3.1 - t_hat2.1 * alpha2),
        p3,
    }
}

fn max_error_of(points: &[Pt], params: &[f64], bezier: &Cubic) -> (f64, usize) {
    let p0 = points[0];
    let mut max_d2 = 0.0;
    let mut split_at = 0usize;
    for (i, (&pt, &t)) in points.iter().zip(params.iter()).enumerate() {
        let q = cubic_at(p0, bezier, t);
        let dx = pt.0 - q.0;
        let dy = pt.1 - q.1;
        let d2 = dx * dx + dy * dy;
        if d2 > max_d2 {
            max_d2 = d2;
            split_at = i;
        }
    }
    (max_d2.sqrt(), split_at)
}

fn reparameterize_in_place(points: &[Pt], params: &mut [f64], bezier: &Cubic) {
    let p0 = points[0];
    for (t_slot, &target) in params.iter_mut().zip(points.iter()) {
        let t = *t_slot;
        let q = cubic_at(p0, bezier, t);
        let d1 = cubic_deriv1(p0, bezier, t);
        let d2 = cubic_deriv2(p0, bezier, t);
        let diff = sub(q, target);
        let numerator = diff.0 * d1.0 + diff.1 * d1.1;
        let denominator = d1.0 * d1.0 + d1.1 * d1.1 + diff.0 * d2.0 + diff.1 * d2.1;
        if denominator.abs() >= 1e-12 {
            *t_slot = (t - numerator / denominator).clamp(0.0, 1.0);
        }
    }
}

/// 把拟合轮廓展平成点列（每段均匀 16 分 ⇒ 度量/光栅化用 ✓，确定性 ✓）。
pub fn flatten_contour(contour: &FittedContour) -> Vec<Pt> {
    let mut out = Vec::with_capacity(contour.cubics.len() * 16 + 1);
    let mut p0 = contour.start;
    out.push(p0);
    for cubic in &contour.cubics {
        for k in 1..=16 {
            out.push(cubic_at(p0, cubic, f64::from(k) / 16.0));
        }
        p0 = cubic.p3;
    }
    if out.len() > 1 && dist(out[0], out[out.len() - 1]) < 1e-9 {
        out.pop();
    }
    out
}

/// 一组闭合轮廓 → SVG `d` 属性（相对命令 + 同命令字母省略 ✓；
pub fn contours_path_data(contours: &[FittedContour]) -> String {
    let mut out = String::new();
    for contour in contours {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str("M ");
        out.push_str(&fmt_num(contour.start.0));
        out.push(' ');
        out.push_str(&fmt_num(contour.start.1));
        let mut current = contour.start;
        let mut first_cubic = true;
        for cubic in &contour.cubics {
            out.push(' ');
            if first_cubic {
                out.push_str("c ");
                first_cubic = false;
            }
            let deltas = [
                (cubic.p1.0 - current.0, cubic.p1.1 - current.1),
                (cubic.p2.0 - current.0, cubic.p2.1 - current.1),
                (cubic.p3.0 - current.0, cubic.p3.1 - current.1),
            ];
            let mut first_token = true;
            for (dx, dy) in deltas {
                if !first_token {
                    out.push(' ');
                }
                first_token = false;
                out.push_str(&fmt_num(dx));
                out.push(' ');
                out.push_str(&fmt_num(dy));
            }
            current = cubic.p3;
        }
        out.push_str(" z");
    }
    out
}

/// 一层待光栅化的填充：（展平轮廓组、直通线性 RGB、该层不透明度 ✓）。
pub type FillLayer<'a> = (&'a [Vec<Pt>], [f32; 3], f64);

/// 预乘 RGBA 浮点图（度量与光栅化用 ✓；坐标 = 文档坐标 − `origin` ✓）。
#[derive(Debug, Clone)]
pub struct PremultImage {
    /// 包围盒左上角（文档坐标）。
    pub origin: (i64, i64),
    /// 宽（像素）。
    pub width: usize,
    /// 高（像素）。
    pub height: usize,
    /// 行主序预乘像素。
    pub rgba: Vec<[f32; 4]>,
}

/// 引擎缓冲 → [`PremultImage`]（原样搬运浮点像素 ✓）。
pub fn buffer_to_premult(buffer: &Buffer) -> PremultImage {
    let (ox, oy) = buffer.origin();
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    let mut rgba = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            rgba.push(buffer.pixel(x as u32, y as u32));
        }
    }
    PremultImage {
        origin: (ox, oy),
        width: w,
        height: h,
        rgba,
    }
}

/// **解析覆盖率光栅化**（验收度量专用 ✓）：把若干填充层
pub fn rasterize_filled(
    layers: &[FillLayer<'_>],
    origin: (i64, i64),
    width: usize,
    height: usize,
) -> PremultImage {
    let mut out = PremultImage {
        origin,
        width,
        height,
        rgba: vec![[0.0; 4]; width * height],
    };
    if width == 0 || height == 0 {
        return out;
    }
    let (ox, oy) = (origin.0 as f64, origin.1 as f64);
    let mut boundary = vec![0u8; width * height];
    for (loops, rgb, alpha) in layers {
        if *alpha <= 0.0 || loops.is_empty() {
            continue;
        }
        let local: Vec<Vec<Pt>> = loops
            .iter()
            .filter(|l| l.len() >= 2)
            .map(|l| l.iter().map(|p| (p.0 - ox, p.1 - oy)).collect())
            .collect();
        if local.is_empty() {
            continue;
        }
        let mut loop_bboxes: Vec<(f64, f64, f64, f64)> = Vec::with_capacity(local.len());
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for loop_pts in &local {
            let mut lx0 = f64::INFINITY;
            let mut lx1 = f64::NEG_INFINITY;
            let mut ly0 = f64::INFINITY;
            let mut ly1 = f64::NEG_INFINITY;
            for &(px, py) in loop_pts {
                lx0 = lx0.min(px);
                lx1 = lx1.max(px);
                ly0 = ly0.min(py);
                ly1 = ly1.max(py);
            }
            loop_bboxes.push((lx0, lx1, ly0, ly1));
            min_x = min_x.min(lx0);
            max_x = max_x.max(lx1);
            min_y = min_y.min(ly0);
            max_y = max_y.max(ly1);
        }
        let y_start = (min_y.floor() as i32).clamp(0, height as i32) as usize;
        let y_end = ((max_y.ceil() as i32) + 1).clamp(y_start as i32, height as i32) as usize;
        let x_start = (min_x.floor() as i32).clamp(0, width as i32) as usize;
        let x_end = ((max_x.ceil() as i32) + 1).clamp(x_start as i32, width as i32) as usize;
        if y_start >= y_end || x_start >= x_end {
            continue;
        }
        boundary[y_start * width..y_end * width].fill(0);
        let w_max = width as i32 - 1;
        let h_max = height as i32 - 1;
        for loop_pts in &local {
            let n = loop_pts.len();
            for i in 0..n {
                let a = loop_pts[i];
                let b = loop_pts[(i + 1) % n];
                let y0 = (a.1.min(b.1).floor() as i32).max(0);
                let y1 = (a.1.max(b.1).ceil() as i32).min(h_max);
                if y0 > y1 {
                    continue;
                }
                let dy = b.1 - a.1;
                if dy == 0.0 {
                    let x0 = (a.0.min(b.0).floor() as i32).max(0);
                    let x1 = (a.0.max(b.0).ceil() as i32).min(w_max);
                    if x0 <= x1 {
                        let (ux0, ux1) = (x0 as usize, x1 as usize);
                        for y in y0 as usize..=y1 as usize {
                            boundary[y * width + ux0..=y * width + ux1].fill(1);
                        }
                    }
                    continue;
                }
                let dx = b.0 - a.0;
                let inv_dy = 1.0 / dy;
                for y in y0 as usize..=y1 as usize {
                    let yf = y as f64;
                    let t0 = (yf - a.1) * inv_dy;
                    let t1 = (yf + 1.0 - a.1) * inv_dy;
                    let t_lo = t0.min(t1).max(0.0);
                    let t_hi = t0.max(t1).min(1.0);
                    if t_lo > t_hi {
                        continue;
                    }
                    let xa = a.0 + t_lo * dx;
                    let xb = a.0 + t_hi * dx;
                    let rx0 = ((xa.min(xb).floor() as i32) - 1).max(0);
                    let rx1 = ((xa.max(xb).ceil() as i32) + 1).min(w_max);
                    if rx0 <= rx1 {
                        boundary[y * width + rx0 as usize..=y * width + rx1 as usize].fill(1);
                    }
                }
            }
        }
        // Precompute non-horizontal edges sorted by y_lo for AET scanline winding sweep.
        let mut edges: Vec<(f64, f64, f64, f64, i32)> = Vec::new();
        for loop_pts in &local {
            let n = loop_pts.len();
            for i in 0..n {
                let a = loop_pts[i];
                let b = loop_pts[(i + 1) % n];
                if a.1 < b.1 {
                    edges.push((a.1, b.1, a.0, (b.0 - a.0) / (b.1 - a.1), 1));
                } else if b.1 < a.1 {
                    edges.push((b.1, a.1, b.0, (a.0 - b.0) / (a.1 - b.1), -1));
                }
            }
        }
        edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

        let local_ref = local.as_slice();
        let bboxes_ref = loop_bboxes.as_slice();
        let edges_ref = edges.as_slice();
        let boundary_ref = boundary.as_slice();
        let rgb_val = *rgb;
        let alpha_val = *alpha;

        let raster_band = |rel_y: usize, band_rows: usize, dst_band: &mut [[f32; 4]]| {
            let mut crossings: Vec<(f64, i32)> = Vec::with_capacity(32);
            let mut active: Vec<usize> = Vec::with_capacity(32);
            let mut poly_scratch: Vec<Pt> = Vec::with_capacity(64);
            let mut next_scratch: Vec<Pt> = Vec::with_capacity(64);
            let first_py = (y_start + rel_y) as f64 + 0.5;
            let mut next_edge = edges_ref.partition_point(|e| e.0 <= first_py);
            for (idx, e) in edges_ref[..next_edge].iter().enumerate() {
                if first_py < e.1 {
                    active.push(idx);
                }
            }
            for ry in 0..band_rows {
                let y = y_start + rel_y + ry;
                let yf = y as f64;
                let py = yf + 0.5;
                while next_edge < edges_ref.len() && edges_ref[next_edge].0 <= py {
                    if py < edges_ref[next_edge].1 {
                        active.push(next_edge);
                    }
                    next_edge += 1;
                }
                active.retain(|&idx| py < edges_ref[idx].1);
                crossings.clear();
                let mut wn = 0i32;
                for &idx in &active {
                    let (y_lo, _, x_at_lo, inv_slope, dir) = edges_ref[idx];
                    let x_cross = x_at_lo + (py - y_lo) * inv_slope;
                    crossings.push((x_cross, dir));
                    wn += dir;
                }
                crossings
                    .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                let mut ci = 0usize;
                let b_row = &boundary_ref[y * width..(y + 1) * width];
                let dst_row = &mut dst_band[ry * width..(ry + 1) * width];
                for x in x_start..x_end {
                    let xf = x as f64;
                    let px = xf + 0.5;
                    while ci < crossings.len() && px >= crossings[ci].0 {
                        wn -= crossings[ci].1;
                        ci += 1;
                    }
                    let coverage = if b_row[x] != 0 {
                        let mut sum = 0.0;
                        for (loop_pts, &(lx0, lx1, ly0, ly1)) in
                            local_ref.iter().zip(bboxes_ref.iter())
                        {
                            if xf + 1.0 < lx0 || xf > lx1 || yf + 1.0 < ly0 || yf > ly1 {
                                continue;
                            }
                            sum += clipped_signed_area_scratch(
                                loop_pts,
                                xf,
                                yf,
                                &mut poly_scratch,
                                &mut next_scratch,
                            );
                        }
                        sum.abs().clamp(0.0, 1.0)
                    } else if wn != 0 {
                        1.0
                    } else {
                        0.0
                    };
                    if coverage <= 0.0 {
                        continue;
                    }
                    let a = (coverage * alpha_val) as f32;
                    let dst = dst_row[x];
                    let inv = 1.0 - a;
                    dst_row[x] = [
                        rgb_val[0] * a + dst[0] * inv,
                        rgb_val[1] * a + dst[1] * inv,
                        rgb_val[2] * a + dst[2] * inv,
                        a + dst[3] * inv,
                    ];
                }
            }
        };

        let span_h = y_end - y_start;
        let span_w = x_end - x_start;
        let dst_slice = &mut out.rgba[y_start * width..y_end * width];
        let mut par_done = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && span_w * span_h >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(span_h as u32, workers);
                if bands.len() > 1 {
                    let mut rest = &mut *dst_slice;
                    let mut jobs: Vec<(usize, usize, &mut [[f32; 4]])> =
                        Vec::with_capacity(bands.len());
                    for &(rel_y, rows) in &bands {
                        let (head, tail) = rest.split_at_mut(rows as usize * width);
                        jobs.push((rel_y as usize, rows as usize, head));
                        rest = tail;
                    }
                    let rb_ref = &raster_band;
                    std::thread::scope(|scope| {
                        for (rel_y, rows, band) in jobs {
                            scope.spawn(move || rb_ref(rel_y, rows, band));
                        }
                    });
                    par_done = true;
                }
            }
        }
        if !par_done {
            raster_band(0, span_h, dst_slice);
        }
    }
    out
}

fn clipped_signed_area_scratch(
    loop_pts: &[Pt],
    px: f64,
    py: f64,
    poly: &mut Vec<Pt>,
    next: &mut Vec<Pt>,
) -> f64 {
    poly.clear();
    poly.extend_from_slice(loop_pts);
    for (axis, bound, keep_greater) in [
        (0usize, px, true),
        (0, px + 1.0, false),
        (1, py, true),
        (1, py + 1.0, false),
    ] {
        if poly.is_empty() {
            break;
        }
        next.clear();
        let n = poly.len();
        let mut prev = poly[n - 1];
        let mut prev_c = if axis == 0 { prev.0 } else { prev.1 };
        let mut prev_in = if keep_greater {
            prev_c >= bound
        } else {
            prev_c <= bound
        };
        for &cur in poly.iter() {
            let cur_c = if axis == 0 { cur.0 } else { cur.1 };
            let cur_in = if keep_greater {
                cur_c >= bound
            } else {
                cur_c <= bound
            };
            if cur_in != prev_in {
                let t = (bound - prev_c) / (cur_c - prev_c);
                next.push((prev.0 + (cur.0 - prev.0) * t, prev.1 + (cur.1 - prev.1) * t));
            }
            if cur_in {
                next.push(cur);
            }
            prev = cur;
            prev_c = cur_c;
            prev_in = cur_in;
        }
        std::mem::swap(poly, next);
    }
    if poly.len() < 3 {
        return 0.0;
    }
    signed_area(poly)
}

/// 一笔的验收度量（专家 P0-实2 ✓）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokeMetrics {
    /// 内部区域误差（非边缘像素上预乘 RGBA 最大通道差的 P95 ✓）。
    pub e_interior: f64,
    /// 几何误差（alpha 对称差面积比 ✓）。
    pub e_geom: f64,
    /// 支撑集误差：`alpha > 0.05` 的像素集合的对称差 / 并集（2026-10-21 Q2 新增 ✓）。
    pub e_support: f64,
    /// 轮廓法向偏差 P95（px，2026-10-21 Q2 新增 ✓）：拟合轮廓采样点到脊线
    pub normal_p95: f64,
    /// 验收对象的有效半径（dab 半径中位数 ✓）；0 = 未知（见上 ✓）。
    pub radius: f64,
    /// 参与 `e_interior` 统计的内域像素数（**防真空** ✓：边缘带把全图吃光时
    pub interior_px: usize,
}

impl StrokeMetrics {
    /// 合格线（专家给定 ✓）：`E_interior ≤ 0.12` 且 `E_geom ≤ 0.15`；
    pub fn passes(&self) -> bool {
        if self.radius > 0.0 && self.radius < 3.0 {
            let p95_limit = (0.08 * self.radius).max(0.35);
            return self.normal_p95 <= p95_limit;
        }
        if !(self.e_interior <= 0.12 && self.e_geom <= 0.15) {
            return false;
        }
        if self.radius > 0.0 {
            let p95_limit = (0.08 * self.radius).max(0.35);
            return self.normal_p95 <= p95_limit;
        }
        true
    }
}

/// 比较参考图（引擎渲染）与候选图（SVG 重光栅化），算验收度量 ✓。
pub fn stroke_metrics(reference: &PremultImage, candidate: &PremultImage) -> StrokeMetrics {
    debug_assert_eq!(reference.width, candidate.width);
    debug_assert_eq!(reference.height, candidate.height);
    let (w, h) = (reference.width, reference.height);
    let n = w * h;
    if n == 0 {
        return StrokeMetrics {
            e_interior: 0.0,
            e_geom: 0.0,
            e_support: 0.0,
            normal_p95: 0.0,
            radius: 0.0,
            interior_px: 0,
        };
    }
    let mut edge_h = vec![0u8; n];
    let ref_pxs = reference.rgba.as_slice();
    let cand_pxs = candidate.rgba.as_slice();
    // Pass 1: 3-row alpha ring buffer + SIMD 3x3 edge detection + 1-row horizontal dilation.
    let mut r_ring = [vec![0.0f32; w], vec![0.0f32; w], vec![0.0f32; w]];
    let mut c_ring = [vec![0.0f32; w], vec![0.0f32; w], vec![0.0f32; w]];
    let mut r_minmax = [(f32::INFINITY, f32::NEG_INFINITY); 3];
    let mut c_minmax = [(f32::INFINITY, f32::NEG_INFINITY); 3];
    let mut row_nonzero = vec![false; h];
    let load_alpha_row =
        |y: usize, r_dst: &mut [f32], c_dst: &mut [f32]| -> ((f32, f32), (f32, f32), bool) {
            let base = y * w;
            let r_row = &ref_pxs[base..base + w];
            let c_row = &cand_pxs[base..base + w];
            let mut rmin = f32::INFINITY;
            let mut rmax = f32::NEG_INFINITY;
            let mut cmin = f32::INFINITY;
            let mut cmax = f32::NEG_INFINITY;
            let mut nz = false;
            for x in 0..w {
                let ra = r_row[x][3];
                let ca = c_row[x][3];
                r_dst[x] = ra;
                c_dst[x] = ca;
                if ra < rmin {
                    rmin = ra;
                }
                if ra > rmax {
                    rmax = ra;
                }
                if ca < cmin {
                    cmin = ca;
                }
                if ca > cmax {
                    cmax = ca;
                }
                if ra != 0.0 || ca != 0.0 {
                    nz = true;
                }
            }
            ((rmin, rmax), (cmin, cmax), nz)
        };
    let (rm0, cm0, nz0) = load_alpha_row(0, &mut r_ring[0], &mut c_ring[0]);
    r_minmax[0] = rm0;
    c_minmax[0] = cm0;
    row_nonzero[0] = nz0;
    if h > 1 {
        let (rm1, cm1, nz1) = load_alpha_row(1, &mut r_ring[1], &mut c_ring[1]);
        r_minmax[1] = rm1;
        c_minmax[1] = cm1;
        row_nonzero[1] = nz1;
    }
    let mut edge_raw_row = vec![0u8; w];
    for y in 0..h {
        if y + 1 < h && y >= 1 {
            let slot = (y + 1) % 3;
            let (rm, cm, nz) = load_alpha_row(y + 1, &mut r_ring[slot], &mut c_ring[slot]);
            r_minmax[slot] = rm;
            c_minmax[slot] = cm;
            row_nonzero[y + 1] = nz;
        }
        let y0 = y.saturating_sub(1);
        let y1 = (y + 1).min(h - 1);
        let s_up = y0 % 3;
        let s_md = y % 3;
        let s_dn = y1 % 3;
        let r_lo = r_minmax[s_up].0.min(r_minmax[s_md].0).min(r_minmax[s_dn].0);
        let r_hi = r_minmax[s_up].1.max(r_minmax[s_md].1).max(r_minmax[s_dn].1);
        let c_lo = c_minmax[s_up].0.min(c_minmax[s_md].0).min(c_minmax[s_dn].0);
        let c_hi = c_minmax[s_up].1.max(c_minmax[s_md].1).max(c_minmax[s_dn].1);
        if (r_hi - r_lo) <= 0.0499f32 && (c_hi - c_lo) <= 0.0499f32 {
            continue;
        }
        edge_raw_row.fill(0);
        let r_up = &r_ring[s_up];
        let r_md = &r_ring[s_md];
        let r_dn = &r_ring[s_dn];
        let c_up = &c_ring[s_up];
        let c_md = &c_ring[s_md];
        let c_dn = &c_ring[s_dn];
        if w >= 3 {
            crate::simd::mark_stroke_edge_row(
                r_up,
                r_md,
                r_dn,
                c_up,
                c_md,
                c_dn,
                &mut edge_raw_row,
            );
            for x in [0, w - 1] {
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(w - 1);
                let rc = f64::from(r_md[x]);
                let cc = f64::from(c_md[x]);
                let mut edgy = false;
                for nx in x0..=x1 {
                    if (f64::from(r_up[nx]) - rc).abs() > 0.05
                        || (f64::from(r_md[nx]) - rc).abs() > 0.05
                        || (f64::from(r_dn[nx]) - rc).abs() > 0.05
                        || (f64::from(c_up[nx]) - cc).abs() > 0.05
                        || (f64::from(c_md[nx]) - cc).abs() > 0.05
                        || (f64::from(c_dn[nx]) - cc).abs() > 0.05
                    {
                        edgy = true;
                        break;
                    }
                }
                if edgy {
                    edge_raw_row[x] = 1;
                }
            }
        } else {
            for x in 0..w {
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(w - 1);
                let rc = f64::from(r_md[x]);
                let cc = f64::from(c_md[x]);
                let mut edgy = false;
                for nx in x0..=x1 {
                    if (f64::from(r_up[nx]) - rc).abs() > 0.05
                        || (f64::from(r_md[nx]) - rc).abs() > 0.05
                        || (f64::from(r_dn[nx]) - rc).abs() > 0.05
                        || (f64::from(c_up[nx]) - cc).abs() > 0.05
                        || (f64::from(c_md[nx]) - cc).abs() > 0.05
                        || (f64::from(c_dn[nx]) - cc).abs() > 0.05
                    {
                        edgy = true;
                        break;
                    }
                }
                if edgy {
                    edge_raw_row[x] = 1;
                }
            }
        }
        // Horizontal 1D dilation for this row
        let row_off = y * w;
        let h_row = &mut edge_h[row_off..row_off + w];
        if w == 1 {
            h_row[0] = edge_raw_row[0];
        } else {
            h_row[0] = edge_raw_row[0] | edge_raw_row[1];
            for x in 1..w - 1 {
                h_row[x] = edge_raw_row[x - 1] | edge_raw_row[x] | edge_raw_row[x + 1];
            }
            h_row[w - 1] = edge_raw_row[w - 2] | edge_raw_row[w - 1];
        }
    }
    // Pass 2: vertical 1D dilation + metric accumulation in one pass.
    let mut errors: Vec<f64> = Vec::with_capacity((n / 8).min(65536));
    let mut geom_num = 0.0f64;
    let mut geom_den = 0.0f64;
    let mut support_diff = 0usize;
    let mut support_union = 0usize;
    for (y, &has_nz) in row_nonzero.iter().enumerate().take(h) {
        if !has_nz {
            continue;
        }
        let up_off = y.saturating_sub(1) * w;
        let md_off = y * w;
        let dn_off = (y + 1).min(h - 1) * w;
        let ref_row = &ref_pxs[md_off..md_off + w];
        let cand_row = &cand_pxs[md_off..md_off + w];
        let eh_up = &edge_h[up_off..up_off + w];
        let eh_md = &edge_h[md_off..md_off + w];
        let eh_dn = &edge_h[dn_off..dn_off + w];
        for x in 0..w {
            let ref_px = ref_row[x];
            let cand_px = cand_row[x];
            if ref_px[3] == 0.0 && cand_px[3] == 0.0 {
                continue;
            }
            let ra = f64::from(ref_px[3]);
            let ca = f64::from(cand_px[3]);
            geom_num += (ra - ca).abs();
            geom_den += ra.max(ca);
            let in_ref = ra > 0.05;
            let in_cand = ca > 0.05;
            if in_ref || in_cand {
                support_union += 1;
                if in_ref != in_cand {
                    support_diff += 1;
                }
                let is_edge = (eh_up[x] | eh_md[x] | eh_dn[x]) != 0;
                if !is_edge {
                    let err = (ra - ca)
                        .abs()
                        .max(f64::from((ref_px[0] - cand_px[0]).abs()))
                        .max(f64::from((ref_px[1] - cand_px[1]).abs()))
                        .max(f64::from((ref_px[2] - cand_px[2]).abs()));
                    errors.push(err);
                }
            }
        }
    }
    let e_interior = if errors.is_empty() {
        0.0
    } else {
        let idx = ((errors.len() as f64 * 0.95).ceil() as usize).clamp(1, errors.len()) - 1;
        errors.select_nth_unstable_by(idx, |a, b| {
            a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
        });
        errors[idx]
    };
    let e_geom = if geom_den <= 0.0 {
        0.0
    } else {
        geom_num / geom_den
    };
    let e_support = if support_union == 0 {
        0.0
    } else {
        support_diff as f64 / support_union as f64
    };
    StrokeMetrics {
        e_interior,
        e_geom,
        e_support,
        normal_p95: 0.0,
        radius: 0.0,
        interior_px: errors.len(),
    }
}

/// 对一笔已生成的矢量层做**事后验收**：引擎单笔渲染 vs SVG 重光栅化 ✓。
pub fn validate_stroke(
    brush: &BrushSpec,
    geometry: &StrokeGeometry,
    appearance: Option<&StrokeAppearance>,
    canvas: (u32, u32),
    layers: &[(&[FittedContour], f64)],
) -> Option<StrokeMetrics> {
    let (buffer, (x0, y0, w, h)) = render_stroke_buffer(brush, geometry, appearance, canvas)?;
    let reference = buffer_to_premult(&buffer);
    let (w, h) = (w as usize, h as usize);
    let flat: Vec<(Vec<Vec<Pt>>, f64)> = layers
        .iter()
        .map(|(contours, alpha)| {
            (
                contours.iter().map(flatten_contour).collect::<Vec<_>>(),
                *alpha,
            )
        })
        .collect();
    let rgb = [brush.color[0], brush.color[1], brush.color[2]];
    let layer_refs: Vec<FillLayer<'_>> = flat
        .iter()
        .map(|(loops, alpha)| (loops.as_slice(), rgb, *alpha))
        .collect();
    let candidate = rasterize_filled(&layer_refs, (x0, y0), w, h);
    let mut metrics = stroke_metrics(&reference, &candidate);
    metrics.radius = stroke_radius_median(brush, geometry, canvas);
    metrics.normal_p95 = contour_normal_p95(brush, geometry, canvas, layers);
    Some(metrics)
}

fn contour_normal_p95(
    brush: &BrushSpec,
    geometry: &StrokeGeometry,
    canvas: (u32, u32),
    layers: &[(&[FittedContour], f64)],
) -> f64 {
    let dabs: Vec<(Pt, f64)> = stroke_dab_clusters(brush, geometry, canvas)
        .iter()
        .flatten()
        .map(|d| ((d.x, d.y), d.radius))
        .collect();
    if dabs.is_empty() {
        return 0.0;
    }
    struct DabSeg {
        ax: f64,
        ay: f64,
        abx: f64,
        aby: f64,
        len2: f64,
        ra: f64,
        dr: f64,
        min_x: f64,
        max_x: f64,
        min_y: f64,
        max_y: f64,
        r_max: f64,
    }
    let segs: Vec<DabSeg> = dabs
        .windows(2)
        .map(|seg| {
            let (a, ra) = seg[0];
            let (b, rb) = seg[1];
            let abx = b.0 - a.0;
            let aby = b.1 - a.1;
            DabSeg {
                ax: a.0,
                ay: a.1,
                abx,
                aby,
                len2: abx * abx + aby * aby,
                ra,
                dr: rb - ra,
                min_x: a.0.min(b.0),
                max_x: a.0.max(b.0),
                min_y: a.1.min(b.1),
                max_y: a.1.max(b.1),
                r_max: ra.max(rb),
            }
        })
        .collect();
    #[inline(always)]
    fn eval_seg(p: Pt, s: &DabSeg) -> f64 {
        let t = if s.len2 <= 1e-12 {
            0.0
        } else {
            (((p.0 - s.ax) * s.abx + (p.1 - s.ay) * s.aby) / s.len2).clamp(0.0, 1.0)
        };
        let q = (s.ax + s.abx * t, s.ay + s.aby * t);
        let r_at = s.ra + s.dr * t;
        (dist(p, q) - r_at).abs()
    }
    let mut deviations: Vec<f64> = Vec::new();
    let mut last_best_idx = 0usize;
    for (contours, _alpha) in layers {
        for contour in *contours {
            for p in flatten_contour(contour) {
                let mut best = if dabs.len() == 1 {
                    (dist(p, dabs[0].0) - dabs[0].1).abs()
                } else {
                    eval_seg(p, &segs[last_best_idx])
                };
                for (i, s) in segs.iter().enumerate() {
                    let limit = best + s.r_max;
                    if p.0 + limit < s.min_x
                        || p.0 - limit > s.max_x
                        || p.1 + limit < s.min_y
                        || p.1 - limit > s.max_y
                    {
                        continue;
                    }
                    let d = eval_seg(p, s);
                    if d < best {
                        best = d;
                        last_best_idx = i;
                    }
                }
                if best.is_finite() {
                    deviations.push(best);
                }
            }
        }
    }
    if deviations.is_empty() {
        return 0.0;
    }
    let idx = ((deviations.len() as f64 * 0.95).ceil() as usize).clamp(1, deviations.len()) - 1;
    deviations.select_nth_unstable_by(idx, |a, b| {
        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
    });
    deviations[idx]
}

/// 一层矢量填充（轮廓组 + 该层的不透明度 ✓；双层近似时两层同色叠加 ✓）。
#[derive(Debug, Clone, PartialEq)]
pub struct ExportLayer {
    /// 拟合轮廓组（同层多轮廓 = 一条 `<path>` 的多个子路径 ✓）。
    pub contours: Vec<FittedContour>,
    /// `fill-opacity`（已含 α_eff 累积 ✓）。
    pub fill_opacity: f64,
}

/// 一笔的导出判定结果。
#[derive(Debug, Clone, PartialEq)]
pub enum StrokeExport {
    /// 转矢量（`layers` 为空 = 这一笔在画布上没有可见墨迹 ✓）。
    Vector {
        /// 填充层（通常一层；半透明自交时两层 ✓）。
        layers: Vec<ExportLayer>,
        /// CSS 混合模式名（`normal` 时调用方可以省略 ✓）。
        css_blend: Option<&'static str>,
    },
    /// 回退位图（`reason` 是机器可读的短码 ⇒ 工具结果里如实计数、不静默 ✓）。
    Raster {
        /// 回退原因短码。
        reason: &'static str,
    },
}

/// 笔触的脊线点列（与盖章同源：`smooth` 时是平滑后的采样 ✓）。
pub fn stroke_spine(geometry: &StrokeGeometry) -> Vec<Pt> {
    if geometry.smooth {
        crate::brush::catmull_rom_smooth(&geometry.points, 8)
            .iter()
            .map(|p| (p.x, p.y))
            .collect()
    } else {
        geometry.points.iter().map(|p| (p.x, p.y)).collect()
    }
}

fn taper_tips(clusters: &[Vec<SvgDab>]) -> Vec<Pt> {
    let mut tips = Vec::new();
    for cluster in clusters {
        if cluster.len() >= 2 {
            let (a, b) = (cluster[0], cluster[1]);
            if a.radius < 1.5 {
                let d = (b.x - a.x, b.y - a.y);
                let len = (d.0 * d.0 + d.1 * d.1).sqrt();
                if len > 1e-12 {
                    tips.push((a.x - d.0 / len * a.radius, a.y - d.1 / len * a.radius));
                }
            }
            let n = cluster.len();
            let (a, b) = (cluster[n - 1], cluster[n - 2]);
            if a.radius < 1.5 {
                let d = (a.x - b.x, a.y - b.y);
                let len = (d.0 * d.0 + d.1 * d.1).sqrt();
                if len > 1e-12 {
                    tips.push((a.x + d.0 / len * a.radius, a.y + d.1 / len * a.radius));
                }
            }
        } else if cluster.len() == 1 && cluster[0].radius < 1.5 {
            tips.push((cluster[0].x, cluster[0].y));
        }
    }
    tips
}

fn stroke_radius_median(brush: &BrushSpec, geometry: &StrokeGeometry, canvas: (u32, u32)) -> f64 {
    let mut radii: Vec<f64> = stroke_dab_clusters(brush, geometry, canvas)
        .iter()
        .flatten()
        .map(|d| d.radius)
        .collect();
    if radii.is_empty() {
        return brush.size / 2.0;
    }
    radii.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    radii[radii.len() / 2]
}

fn fit_loops(loops: &[Vec<Pt>], forced: &[Pt], radius: f64) -> Vec<FittedContour> {
    loops
        .iter()
        .filter_map(|l| fit_closed_contour_r(l, forced, radius))
        .collect()
}

fn field_contours(
    brush: &BrushSpec,
    geometry: &StrokeGeometry,
    appearance: Option<&StrokeAppearance>,
    canvas: (u32, u32),
    threshold_ratio: f64,
    alpha_eff: f64,
    forced: &[Pt],
) -> Option<Vec<FittedContour>> {
    field_contours_abs(
        brush,
        geometry,
        appearance,
        canvas,
        threshold_ratio * alpha_eff,
        forced,
    )
}

fn field_contours_abs(
    brush: &BrushSpec,
    geometry: &StrokeGeometry,
    appearance: Option<&StrokeAppearance>,
    canvas: (u32, u32),
    threshold_abs: f64,
    forced: &[Pt],
) -> Option<Vec<FittedContour>> {
    let (buffer, (x0, y0, w, h)) = render_stroke_buffer(brush, geometry, appearance, canvas)?;
    let field: Vec<f32> = buffer_to_premult(&buffer)
        .rgba
        .iter()
        .map(|px| px[3])
        .collect();
    let loops = marching_squares(
        &field,
        w as usize,
        h as usize,
        (x0, y0),
        threshold_abs as f32,
    );
    let radius = stroke_radius_median(brush, geometry, canvas);
    Some(fit_loops(&loops, forced, radius))
}

/// **一笔的导出主入口**：分类（专家 P1-3 ✓）→ 轮廓提取（A 主 C 兜底 ✓）
pub fn export_stroke(
    brush: &BrushSpec,
    geometry: &StrokeGeometry,
    appearance: &StrokeAppearance,
    canvas: (u32, u32),
) -> StrokeExport {
    if appearance.active {
        return StrokeExport::Raster {
            reason: "appearance",
        };
    }
    let Some(css_blend) = blend_css(brush.blend_mode) else {
        return StrokeExport::Raster {
            reason: "blend_mode",
        };
    };
    let css_blend = Some(css_blend);
    let clusters = stroke_dab_clusters(brush, geometry, canvas);
    let dab_count: usize = clusters.iter().map(Vec::len).sum();
    if dab_count == 0 {
        return StrokeExport::Vector {
            layers: Vec::new(),
            css_blend,
        };
    }
    let r_max = clusters
        .iter()
        .flatten()
        .map(|d| d.radius)
        .fold(0.0f64, f64::max);
    let fringe = r_max * (1.0 - brush.hardness);
    if brush.hardness < 0.75 && fringe > 2.0 {
        return StrokeExport::Raster {
            reason: "soft_edge",
        };
    }
    let spine = stroke_spine(geometry);
    let crossings = spine_self_intersections(&spine);
    let segments = spine.len().saturating_sub(1).max(1);
    let crossing_ratio = crossings as f64 / segments as f64;
    let alpha_eff = effective_alpha(brush);
    if alpha_eff < 0.25 && crossing_ratio > 0.35 {
        return StrokeExport::Raster {
            reason: "faint_scribble",
        };
    }
    let forced = taper_tips(&clusters);
    let dab_a = dab_alpha(brush);
    if alpha_eff < 0.999 && alpha_eff - dab_a > 0.05 {
        let deep_alpha = 1.0 - (1.0 - alpha_eff) * (1.0 - alpha_eff);
        let ring = field_contours_abs(
            brush,
            geometry,
            Some(appearance),
            canvas,
            dab_a / 2.0,
            &forced,
        );
        match ring {
            Some(ring) if !ring.is_empty() => {
                let mut layers = vec![ExportLayer {
                    contours: ring,
                    fill_opacity: dab_a,
                }];
                let plateau_opacity = (alpha_eff - dab_a) / (1.0 - dab_a).max(1e-9);
                if let Some(plateau) = field_contours_abs(
                    brush,
                    geometry,
                    Some(appearance),
                    canvas,
                    (dab_a + alpha_eff) / 2.0,
                    &forced,
                ) {
                    if !plateau.is_empty() {
                        layers.push(ExportLayer {
                            contours: plateau,
                            fill_opacity: plateau_opacity,
                        });
                    }
                }
                if crossings >= 1 {
                    if let Some(deep) = field_contours_abs(
                        brush,
                        geometry,
                        Some(appearance),
                        canvas,
                        (alpha_eff + deep_alpha) / 2.0,
                        &forced,
                    ) {
                        if !deep.is_empty() {
                            layers.push(ExportLayer {
                                contours: deep,
                                fill_opacity: alpha_eff,
                            });
                        }
                    }
                }
                return StrokeExport::Vector { layers, css_blend };
            }
            _ => {
                return StrokeExport::Raster {
                    reason: "field_empty",
                };
            }
        }
    }
    if (0.25..0.85).contains(&alpha_eff) && crossings >= 1 {
        let t2_ratio = (3.0 - alpha_eff) / 2.0;
        let base = field_contours(
            brush,
            geometry,
            Some(appearance),
            canvas,
            0.5,
            alpha_eff,
            &forced,
        );
        let deep = field_contours(
            brush,
            geometry,
            Some(appearance),
            canvas,
            t2_ratio,
            alpha_eff,
            &forced,
        );
        if let Some(base) = base {
            if base.is_empty() {
                return StrokeExport::Raster {
                    reason: "field_empty",
                };
            }
            let mut layers = vec![ExportLayer {
                contours: base,
                fill_opacity: alpha_eff,
            }];
            if let Some(deep) = deep {
                if !deep.is_empty() {
                    layers.push(ExportLayer {
                        contours: deep,
                        fill_opacity: alpha_eff,
                    });
                }
            }
            return StrokeExport::Vector { layers, css_blend };
        }
        return StrokeExport::Raster {
            reason: "field_empty",
        };
    }
    let use_field = brush.jitter > 0.0 || crossings > 2 || has_sharp_fold(&clusters);
    if use_field {
        match field_contours(
            brush,
            geometry,
            Some(appearance),
            canvas,
            0.5,
            alpha_eff,
            &forced,
        ) {
            Some(contours) if !contours.is_empty() => {
                return StrokeExport::Vector {
                    layers: vec![ExportLayer {
                        contours,
                        fill_opacity: alpha_eff,
                    }],
                    css_blend,
                };
            }
            _ => {
                return StrokeExport::Raster {
                    reason: "field_empty",
                }
            }
        }
    }
    let mut contours: Vec<FittedContour> = Vec::new();
    for cluster in &clusters {
        let loop_pts = envelope_contour(cluster);
        let mut radii: Vec<f64> = cluster.iter().map(|d| d.radius).collect();
        radii.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let cluster_radius = radii
            .get(radii.len() / 2)
            .copied()
            .unwrap_or(brush.size / 2.0);
        if let Some(fitted) = fit_closed_contour_r(&loop_pts, &forced, cluster_radius) {
            contours.push(fitted);
        }
    }
    if contours.is_empty() {
        return StrokeExport::Raster {
            reason: "fit_failed",
        };
    }
    StrokeExport::Vector {
        layers: vec![ExportLayer {
            contours,
            fill_opacity: alpha_eff,
        }],
        css_blend,
    }
}

fn has_sharp_fold(clusters: &[Vec<SvgDab>]) -> bool {
    for cluster in clusters {
        for i in 1..cluster.len().saturating_sub(1) {
            let v1 = (
                cluster[i].x - cluster[i - 1].x,
                cluster[i].y - cluster[i - 1].y,
            );
            let v2 = (
                cluster[i + 1].x - cluster[i].x,
                cluster[i + 1].y - cluster[i].y,
            );
            let l1 = (v1.0 * v1.0 + v1.1 * v1.1).sqrt();
            let l2 = (v2.0 * v2.0 + v2.1 * v2.1).sqrt();
            if l1 < 1e-12 || l2 < 1e-12 {
                continue;
            }
            let cos = ((v1.0 * v2.0 + v1.1 * v2.1) / (l1 * l2)).clamp(-1.0, 1.0);
            if libm::acos(cos) > 45.0f64.to_radians() && l1 < cluster[i].radius {
                return true;
            }
        }
    }
    false
}

/// 橡皮（`Retouch` 的 `erase`）的掩码轮廓：把擦除 dab 序列当作一笔普通
pub fn erase_mask_contours(
    points: &[Pt],
    size: f64,
    hardness: f64,
    strength: f64,
    canvas: (u32, u32),
) -> Option<(Vec<FittedContour>, f64)> {
    if points.len() < 2 || size <= 0.0 {
        return None;
    }
    let brush = BrushSpec {
        size,
        hardness,
        flow: 1.0,
        opacity: strength.clamp(0.0, 1.0),
        spacing: 0.15,
        color: [0.0, 0.0, 0.0, 1.0],
        pressure_size: false,
        ..BrushSpec::default()
    };
    let geometry = StrokeGeometry {
        points: points
            .iter()
            .map(|&(x, y)| crate::brush::StrokePoint {
                x,
                y,
                pressure: 1.0,
            })
            .collect(),
        smooth: false,
    };
    let alpha_eff = effective_alpha(&brush);
    let contours = field_contours(&brush, &geometry, None, canvas, 0.5, alpha_eff, &[])?;
    if contours.is_empty() {
        return None;
    }
    Some((contours, alpha_eff))
}

#[cfg(test)]
#[path = "svg_tests.rs"]
mod tests;
