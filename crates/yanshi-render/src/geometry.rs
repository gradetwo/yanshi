//! 几何与覆盖率光栅化（设计文档 8.1 / 8.4）。
//!
//! 所有形状都先光栅化成**覆盖率网格**（`0.0 – 1.0`，行主序），再参与合成。
//! 覆盖率使用确定性算法：轴对齐矩形用解析面积，椭圆与多边形用固定超采样网格
//! （默认 4×4），不使用任何平台相关的浮点库。

use yanshi_core::Bbox;

/// 形状覆盖率网格。
#[derive(Debug, Clone, PartialEq)]
pub struct Coverage {
    /// 覆盖的文档坐标范围（像素网格对齐到整数边界）。
    pub bbox: Bbox,
    /// 宽（像素）。
    pub width: u32,
    /// 高（像素）。
    pub height: u32,
    /// 行主序覆盖率，长度 `width * height`。
    pub data: Vec<f32>,
}

/// 默认超采样倍率（每轴）。
pub const DEFAULT_SUPERSAMPLE: u32 = 4;

impl Coverage {
    /// 空覆盖率网格。
    pub fn empty() -> Self {
        Self {
            bbox: Bbox::new(0.0, 0.0, 0.0, 0.0),
            width: 0,
            height: 0,
            data: Vec::new(),
        }
    }

    /// 文档坐标处的覆盖率（越界返回 0）。
    pub fn at_doc(&self, x: f64, y: f64) -> f32 {
        let lx = x - self.bbox.x;
        let ly = y - self.bbox.y;
        if lx < 0.0 || ly < 0.0 {
            return 0.0;
        }
        self.at(lx as u32, ly as u32)
    }

    /// 覆盖率取值（网格局部坐标，越界返回 0）。
    pub fn at(&self, x: u32, y: u32) -> f32 {
        if x >= self.width || y >= self.height {
            return 0.0;
        }
        self.data[(y * self.width + x) as usize]
    }

    /// 任意大小的网格（文档坐标像素对齐）。
    pub fn new_aligned(bbox: Bbox, fill: f32) -> Self {
        let x0 = bbox.x.floor();
        let y0 = bbox.y.floor();
        let x1 = (bbox.x + bbox.w).ceil();
        let y1 = (bbox.y + bbox.h).ceil();
        let width = (x1 - x0).max(0.0) as u32;
        let height = (y1 - y0).max(0.0) as u32;
        Self {
            bbox: Bbox::new(x0, y0, width as f64, height as f64),
            width,
            height,
            data: vec![fill; (width * height) as usize],
        }
    }

    /// 覆盖率网格对应的像素中心是否落在形状内。
    pub fn sample_center(&self, x: u32, y: u32) -> bool {
        self.at(x, y) > 0.5
    }
}

fn grid_size(bbox: &Bbox) -> (i64, i64, i64, i64) {
    let x0 = bbox.x.floor() as i64;
    let y0 = bbox.y.floor() as i64;
    let x1 = (bbox.x + bbox.w).ceil() as i64;
    let y1 = (bbox.y + bbox.h).ceil() as i64;
    (x0, y0, x1, y1)
}

/// 轴对齐矩形的精确覆盖率（像素与矩形的重叠面积）。
/// 覆盖率生成的像素网格与裁剪区域求交；空交集返回 `None`。
///
/// 一块覆盖全画布的形状在渲染单个 tile 时，若按自身 bbox 生成覆盖率会白算十几倍
/// （1024×1024 = 100 万像素 vs 256×256 = 6.5 万），因此生成阶段就要裁剪。
fn clipped_grid(bbox: Bbox, clip: &Bbox) -> Option<(i64, i64, i64, i64)> {
    let (x0, y0, x1, y1) = grid_size(&bbox);
    let (cx0, cy0, cx1, cy1) = grid_size(clip);
    let nx0 = x0.max(cx0);
    let ny0 = y0.max(cy0);
    let nx1 = x1.min(cx1);
    let ny1 = y1.min(cy1);
    if nx1 <= nx0 || ny1 <= ny0 {
        None
    } else {
        Some((nx0, ny0, nx1, ny1))
    }
}

/// 矩形覆盖率（全 bbox）。
pub fn rect_coverage(bbox: Bbox) -> Coverage {
    rect_coverage_clipped(bbox, &bbox)
}

/// 矩形覆盖率，只生成与 `clip` 相交的像素。
pub fn rect_coverage_clipped(bbox: Bbox, clip: &Bbox) -> Coverage {
    if bbox.w <= 0.0 || bbox.h <= 0.0 {
        return Coverage::empty();
    }
    let Some((x0, y0, x1, y1)) = clipped_grid(bbox, clip) else {
        return Coverage::empty();
    };
    let width = (x1 - x0).max(0) as u32;
    let height = (y1 - y0).max(0) as u32;
    let mut data = Vec::with_capacity((width * height) as usize);
    let ab_first = std::env::var_os("YANSHI_RENDER_PROBE").is_some()
        && !AB_DONE.swap(true, std::sync::atomic::Ordering::Relaxed);
    let ab_clock = if ab_first {
        Some(crate::probe::ProbeClock::now())
    } else {
        None
    };
    let overlap_xs: Vec<f64> = (0..width)
        .map(|px| {
            let left = (x0 + px as i64) as f64;
            let right = left + 1.0;
            (right.min(bbox.x + bbox.w) - left.max(bbox.x)).clamp(0.0, 1.0)
        })
        .collect();
    for py in 0..height {
        let top = (y0 + py as i64) as f64;
        let bottom = top + 1.0;
        let overlap_y = (bottom.min(bbox.y + bbox.h) - top.max(bbox.y)).clamp(0.0, 1.0);
        for px in 0..width {
            data.push((overlap_xs[px as usize] * overlap_y) as f32);
        }
    }
    let fast = Coverage {
        bbox: Bbox::new(x0 as f64, y0 as f64, width as f64, height as f64),
        width,
        height,
        data,
    };
    if let Some(t0) = ab_clock {
        let d_fast = t0.elapsed();
        let t_slow = crate::probe::ProbeClock::now();
        let slow = rect_coverage_clipped_slow(bbox, clip);
        let d_slow = t_slow.elapsed();
        let same = fast.data.len() == slow.data.len()
            && fast
                .data
                .iter()
                .zip(slow.data.iter())
                .all(|(a, b)| a.to_bits() == b.to_bits());
        eprintln!(
            "PROBE Rect 覆盖率 A/B：快={:.3}ms 慢={:.3}ms 比={:.2}× 逐位一致={}",
            d_fast.as_secs_f64() * 1000.0,
            d_slow.as_secs_f64() * 1000.0,
            d_slow.as_secs_f64() / d_fast.as_secs_f64().max(f64::MIN_POSITIVE),
            same
        );
        std::hint::black_box(&slow);
    }
    fast
}

/// **∴ A/B 只做一次 ✗**（**∴ 避免探针把 52 次调用都变成双倍 ✓）★
static AB_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// **★ 旧路副本（**仅供探针 A/B ✓）✗ ★**（**第 684 轮 ✓）
///
#[must_use]
fn rect_coverage_clipped_slow(bbox: Bbox, clip: &Bbox) -> Coverage {
    if bbox.w <= 0.0 || bbox.h <= 0.0 {
        return Coverage::empty();
    }
    let Some((x0, y0, x1, y1)) = clipped_grid(bbox, clip) else {
        return Coverage::empty();
    };
    let width = (x1 - x0).max(0) as u32;
    let height = (y1 - y0).max(0) as u32;
    let mut data = Vec::with_capacity((width * height) as usize);
    for py in 0..height {
        let top = (y0 + py as i64) as f64;
        let bottom = top + 1.0;
        let overlap_y = (bottom.min(bbox.y + bbox.h) - top.max(bbox.y)).clamp(0.0, 1.0);
        for px in 0..width {
            let left = (x0 + px as i64) as f64;
            let right = left + 1.0;
            let overlap_x = (right.min(bbox.x + bbox.w) - left.max(bbox.x)).clamp(0.0, 1.0);
            data.push((overlap_x * overlap_y) as f32);
        }
    }
    Coverage {
        bbox: Bbox::new(x0 as f64, y0 as f64, width as f64, height as f64),
        width,
        height,
        data,
    }
}

/// 椭圆覆盖率（超采样，确定性）。
pub fn ellipse_coverage(bbox: Bbox, supersample: u32) -> Coverage {
    ellipse_coverage_clipped(bbox, supersample, &bbox)
}

/// 椭圆覆盖率，只生成与 `clip` 相交的像素。
pub fn ellipse_coverage_clipped(bbox: Bbox, supersample: u32, clip: &Bbox) -> Coverage {
    if bbox.w <= 0.0 || bbox.h <= 0.0 {
        return Coverage::empty();
    }
    let Some((x0, y0, x1, y1)) = clipped_grid(bbox, clip) else {
        return Coverage::empty();
    };
    let width = (x1 - x0).max(0) as u32;
    let height = (y1 - y0).max(0) as u32;
    let cx = bbox.x + bbox.w / 2.0;
    let cy = bbox.y + bbox.h / 2.0;
    let rx = bbox.w / 2.0;
    let ry = bbox.h / 2.0;
    let ss = supersample.max(1);
    let samples = (ss * ss) as f32;
    //
    //   **∴ `primitive:Shape` **2.5 µs／像素**✗
    //
    //
    let offs: Vec<f64> = (0..ss)
        .map(|i| (f64::from(i) + 0.5) / f64::from(ss))
        .collect();
    let mut data = Vec::with_capacity((width * height) as usize);
    for py in 0..height {
        for px in 0..width {
            let mut hits = 0.0f32;
            for sy in 0..ss {
                for sx in 0..ss {
                    let x = x0 as f64 + px as f64 + offs[sx as usize];
                    let y = y0 as f64 + py as f64 + offs[sy as usize];
                    let nx = (x - cx) / rx;
                    let ny = (y - cy) / ry;
                    if nx * nx + ny * ny <= 1.0 {
                        hits += 1.0;
                    }
                }
            }
            data.push(hits / samples);
        }
    }
    Coverage {
        bbox: Bbox::new(x0 as f64, y0 as f64, width as f64, height as f64),
        width,
        height,
        data,
    }
}

/// 多边形覆盖率（偶奇规则 + 超采样）。
pub fn polygon_coverage(points: &[(f64, f64)], supersample: u32) -> Coverage {
    polygon_coverage_clipped(
        points,
        supersample,
        &Bbox::new(0.0, 0.0, f64::INFINITY, f64::INFINITY),
    )
}

/// 多边形覆盖率，只生成与 `clip` 相交的像素。
pub fn polygon_coverage_clipped(points: &[(f64, f64)], supersample: u32, clip: &Bbox) -> Coverage {
    //
    if std::env::var_os("YANSHI_RENDER_PROBE").is_some() {
        let t_fast = crate::probe::ProbeClock::now();
        let fast = polygon_coverage_clipped_impl(points, supersample, clip, false);
        let d_fast = t_fast.elapsed();
        let t_slow = crate::probe::ProbeClock::now();
        let slow = polygon_coverage_clipped_impl(points, supersample, clip, true);
        let d_slow = t_slow.elapsed();
        let same = fast.data.len() == slow.data.len()
            && fast
                .data
                .iter()
                .zip(slow.data.iter())
                .all(|(a, b)| a.to_bits() == b.to_bits());
        eprintln!(
            "PROBE 覆盖率 A/B：快={:.3}ms 慢={:.3}ms 比={:.2}× 逐位一致={}",
            d_fast.as_secs_f64() * 1000.0,
            d_slow.as_secs_f64() * 1000.0,
            d_slow.as_secs_f64() / d_fast.as_secs_f64().max(f64::MIN_POSITIVE),
            same
        );
        std::hint::black_box(&slow);
        return fast;
    }
    polygon_coverage_clipped_impl(points, supersample, clip, false)
}

/// **★ `polygon_coverage_clipped` 的参数化实现 ✗ ★**（**第 676 轮 ✓）
///
/// # Errors
/// **∴ 不返回 `Err`** ✓
#[must_use]
pub fn polygon_coverage_clipped_impl(
    points: &[(f64, f64)],
    supersample: u32,
    clip: &Bbox,
    slow: bool,
) -> Coverage {
    if points.len() < 3 {
        return Coverage::empty();
    }
    let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let bbox = Bbox::new(
        min_x,
        min_y,
        (max_x - min_x).max(0.0),
        (max_y - min_y).max(0.0),
    );
    if bbox.w <= 0.0 || bbox.h <= 0.0 {
        return Coverage::empty();
    }
    let Some((x0, y0, x1, y1)) = clipped_grid(bbox, clip) else {
        return Coverage::empty();
    };
    let width = (x1 - x0).max(0) as u32;
    let height = (y1 - y0).max(0) as u32;
    let ss = supersample.max(1);
    let samples = (ss * ss) as f32;
    //
    //   **∴ 对 ellipse 做同样的提升**⇒ **∴ `primitive:Shape` 合计 **−7.5%**** ✓
    //
    //
    let offs: Vec<f64> = (0..ss)
        .map(|i| (f64::from(i) + 0.5) / f64::from(ss))
        .collect();
    let mut data = Vec::with_capacity((width * height) as usize);
    let mut rows: Vec<Vec<Vec<f64>>> = Vec::with_capacity(height as usize);
    for py in 0..height {
        let mut per_sy = Vec::with_capacity(ss as usize);
        for sy in 0..ss {
            let y = y0 as f64 + py as f64 + offs[sy as usize];
            per_sy.push(edge_thresholds_at(y, points));
        }
        rows.push(per_sy);
    }
    //
    //
    //
    for py in 0..height {
        for px in 0..width {
            let mut hits = 0.0f32;
            let lo = x0 as f64 + px as f64;
            let hi = lo + 1.0;
            for sy in 0..ss {
                let thresholds = &rows[py as usize][sy as usize];
                let has_crossing = slow || {
                    let i = thresholds.partition_point(|t| *t <= lo);
                    i < thresholds.len() && thresholds[i] <= hi
                };
                if has_crossing {
                    for sx in 0..ss {
                        let x = x0 as f64 + px as f64 + offs[sx as usize];
                        if inside_from_thresholds(x, thresholds) {
                            hits += 1.0;
                        }
                    }
                } else {
                    let x = x0 as f64 + px as f64 + offs[0];
                    if inside_from_thresholds(x, thresholds) {
                        hits += ss as f32;
                    }
                }
            }
            data.push(hits / samples);
        }
    }
    Coverage {
        bbox: Bbox::new(x0 as f64, y0 as f64, width as f64, height as f64),
        width,
        height,
        data,
    }
}

/// 偶奇规则的点在多边形内判定。
pub fn point_in_polygon(x: f64, y: f64, points: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let count = points.len();
    let mut j = count - 1;
    for i in 0..count {
        let (xi, yi) = points[i];
        let (xj, yj) = points[j];
        if (yi > y) != (yj > y) {
            let t = (y - yi) / (yj - yi);
            if x < xi + t * (xj - xi) {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// **★ 固定 `y` 时各条跨 y 的边与水平线的**交点 x** ✗ ★**（第 210 轮 ✓；**CPU 成本调查 ✓）。
///
fn edge_thresholds_at(y: f64, points: &[(f64, f64)]) -> Vec<f64> {
    let mut out = Vec::new();
    let count = points.len();
    if count == 0 {
        return out;
    }
    let mut j = count - 1;
    for i in 0..count {
        let (xi, yi) = points[i];
        let (xj, yj) = points[j];
        if (yi > y) != (yj > y) {
            let t = (y - yi) / (yj - yi);
            out.push(xi + t * (xj - xi));
        }
        j = i;
    }
    out.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// **★ 用**已排序的阈值**判定内外 ✗ ★**（**与 `point_in_polygon` **逐位等价** ✓）。
///
fn inside_from_thresholds(x: f64, thresholds: &[f64]) -> bool {
    let first_greater = thresholds.partition_point(|t| *t <= x);
    (thresholds.len() - first_greater) % 2 == 1
}

/// 带符号阈值（多环 / nonzero 用）：穿越表达式与 [`edge_thresholds_at`] 逐字相同，
/// 每项多带一个方向：边向下穿过扫描线记 +1、向上记 −1。
///
/// 多环时把所有环的穿越并进同一张排序表：evenodd 看总数奇偶、nonzero 看
/// `x` 右侧的带符号和——两种规则共用同一份穿越几何，不各算各的。
fn signed_thresholds_at(y: f64, rings: &[&[(f64, f64)]]) -> Vec<(f64, i32)> {
    let mut out: Vec<(f64, i32)> = Vec::new();
    for points in rings {
        let count = points.len();
        if count == 0 {
            continue;
        }
        let mut j = count - 1;
        for i in 0..count {
            let (xi, yi) = points[i];
            let (xj, yj) = points[j];
            if (yi > y) != (yj > y) {
                let t = (y - yi) / (yj - yi);
                out.push((xi + t * (xj - xi), if yj > yi { 1 } else { -1 }));
            }
            j = i;
        }
    }
    out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// 用已排序的带符号阈值判定内外：evenodd 奇偶 / nonzero 绕向和 ≠ 0。
fn inside_from_signed_thresholds(
    x: f64,
    thresholds: &[(f64, i32)],
    rule: crate::path::FillRule,
) -> bool {
    let first_greater = thresholds.partition_point(|t| t.0 <= x);
    match rule {
        crate::path::FillRule::EvenOdd => (thresholds.len() - first_greater) % 2 == 1,
        crate::path::FillRule::NonZero => {
            thresholds[first_greater..].iter().map(|t| t.1).sum::<i32>() != 0
        }
    }
}

/// 多环覆盖率（path 形状填充专用，曲线/路径一期 §4.4）。
///
/// 几何语义与 [`polygon_coverage_clipped`] 相同：同样的超采样、同样的逐行阈值
/// 区别只有两点：输入是多个环（逐环以末点连回首点收尾，开放环即隐式闭合，
/// 与 SVG 填充一致）、内外判定按 `rule` 走。老的单环 evenodd 路径一字未动（回归红线）。
#[must_use]
pub fn rings_coverage_clipped(
    rings: &[&[(f64, f64)]],
    supersample: u32,
    clip: &Bbox,
    rule: crate::path::FillRule,
) -> Coverage {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut total_points = 0usize;
    for ring in rings {
        total_points += ring.len();
        for point in ring.iter() {
            min_x = min_x.min(point.0);
            min_y = min_y.min(point.1);
            max_x = max_x.max(point.0);
            max_y = max_y.max(point.1);
        }
    }
    if total_points < 3 {
        return Coverage::empty();
    }
    let bbox = Bbox::new(
        min_x,
        min_y,
        (max_x - min_x).max(0.0),
        (max_y - min_y).max(0.0),
    );
    if bbox.w <= 0.0 || bbox.h <= 0.0 {
        return Coverage::empty();
    }
    let Some((x0, y0, x1, y1)) = clipped_grid(bbox, clip) else {
        return Coverage::empty();
    };
    let width = (x1 - x0).max(0) as u32;
    let height = (y1 - y0).max(0) as u32;
    let ss = supersample.max(1);
    let samples = (ss * ss) as f32;
    let offs: Vec<f64> = (0..ss)
        .map(|i| (f64::from(i) + 0.5) / f64::from(ss))
        .collect();
    // 逐行（子采样行）预计算带符号阈值，整行复用（与单环版同一成本模型）。
    let mut rows: Vec<Vec<Vec<(f64, i32)>>> = Vec::with_capacity(height as usize);
    for py in 0..height {
        let mut per_sy = Vec::with_capacity(ss as usize);
        for sy in 0..ss {
            let y = y0 as f64 + py as f64 + offs[sy as usize];
            per_sy.push(signed_thresholds_at(y, rings));
        }
        rows.push(per_sy);
    }
    let mut data = Vec::with_capacity((width * height) as usize);
    for py in 0..height {
        for px in 0..width {
            let mut hits = 0.0f32;
            let lo = x0 as f64 + px as f64;
            let hi = lo + 1.0;
            for sy in 0..ss {
                let thresholds = &rows[py as usize][sy as usize];
                let i = thresholds.partition_point(|t| t.0 <= lo);
                let has_crossing = i < thresholds.len() && thresholds[i].0 <= hi;
                if has_crossing {
                    for sx in 0..ss {
                        let x = x0 as f64 + px as f64 + offs[sx as usize];
                        if inside_from_signed_thresholds(x, thresholds, rule) {
                            hits += 1.0;
                        }
                    }
                } else {
                    let x = x0 as f64 + px as f64 + offs[0];
                    if inside_from_signed_thresholds(x, thresholds, rule) {
                        hits += ss as f32;
                    }
                }
            }
            data.push(hits / samples);
        }
    }
    Coverage {
        bbox: Bbox::new(x0 as f64, y0 as f64, width as f64, height as f64),
        width,
        height,
        data,
    }
}

/// path 形状的填充覆盖率：子路径在规范容差下展平为多环后走 [`rings_coverage_clipped`]。
#[must_use]
pub fn path_coverage_clipped(
    subpaths: &[crate::path::Subpath],
    supersample: u32,
    clip: &Bbox,
    rule: crate::path::FillRule,
) -> Coverage {
    let flattened: Vec<Vec<(f64, f64)>> = subpaths
        .iter()
        .map(|sub| crate::path::flatten_subpath(sub, crate::path::FLATTEN_TOL))
        .collect();
    let rings: Vec<&[(f64, f64)]> = flattened.iter().map(Vec::as_slice).collect();
    rings_coverage_clipped(&rings, supersample, clip, rule)
}

/// 从折线展开 stamp 位置（等距采样，确定性）。
///
/// `points` 为 `(x, y, pressure)`；`spacing` 为 stamp 间距（像素）；
/// `dash` 为可选的虚线段长度（`None` 表示实线）。
/// 笔迹采样的跨帧游标（13.3 本地乐观渲染：逐段盖章必须与一次性整段逐点一致）。
///
/// `dashed_line` 每次都从弧长 0 重新起算采样相位，于是「每帧提交增长中的笔迹」会在
/// 接缝处错开最多一个间距。携带游标即可让第 N 帧只产出弧长 `> consumed_arc` 的采样，
/// 位置与一次性整段完全相同（抖动用的全局 stamp 序号也一并保持）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokeCursor {
    /// 已经产出过采样的弧长（上一帧末端的弧长）。
    pub consumed_arc: f64,
    /// 下一个 stamp 的弧长位置。
    pub next_at: f64,
    /// 已产出的 stamp 数（抖动等确定性随机量的全局序号）。
    pub stamp_index: u64,
    /// 间距。
    pub spacing: f64,
}

impl StrokeCursor {
    /// 以间距开游标。
    pub fn start(spacing: f64) -> Self {
        let spacing = spacing.max(0.05);
        Self {
            consumed_arc: 0.0,
            next_at: spacing,
            stamp_index: 0,
            spacing,
        }
    }
}

/// 从游标处继续采样（返回**新增**的 stamp，并推进游标）。
pub fn dashed_line_from(
    points: &[(f64, f64, f64)],
    dash: Option<f64>,
    cursor: &mut StrokeCursor,
) -> Vec<(f64, f64, f64)> {
    let mut stamps = Vec::new();
    if points.is_empty() {
        return stamps;
    }
    let spacing = cursor.spacing;
    // 首帧补上起点（与 `dashed_line` 一致）。
    if cursor.stamp_index == 0 && cursor.consumed_arc <= 0.0 {
        let first = points[0];
        if dash.map(|d| (0.0f64 % (d * 2.0)) < d).unwrap_or(true) {
            stamps.push(first);
            cursor.stamp_index += 1;
        }
    }
    let mut arc = 0.0f64;
    let mut total = 0.0f64;
    for window in points.windows(2) {
        let (x0, y0, p0) = window[0];
        let (x1, y1, p1) = window[1];
        let segment = (((x1 - x0) * (x1 - x0)) + ((y1 - y0) * (y1 - y0))).sqrt();
        if segment <= f64::EPSILON {
            continue;
        }
        let segment_end = arc + segment;
        // 只产出「上一帧尚未覆盖」的弧长区间。
        while cursor.next_at <= segment_end + 1e-9 {
            if cursor.next_at > cursor.consumed_arc + 1e-9 {
                let t = ((cursor.next_at - arc) / segment).clamp(0.0, 1.0);
                let keep = dash
                    .map(|d| (cursor.next_at % (d * 2.0)) < d)
                    .unwrap_or(true);
                if keep {
                    stamps.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, p0 + (p1 - p0) * t));
                    cursor.stamp_index += 1;
                }
            }
            cursor.next_at += spacing;
        }
        arc = segment_end;
        total = segment_end;
    }
    cursor.consumed_arc = total;
    stamps
}

/// 一次性采样整条折线（间距 + 可选虚线）；跨帧场景请用 [`dashed_line_from`]。
pub fn dashed_line(
    points: &[(f64, f64, f64)],
    spacing: f64,
    dash: Option<f64>,
) -> Vec<(f64, f64, f64)> {
    let mut stamps = Vec::new();
    if points.is_empty() {
        return stamps;
    }
    let spacing = spacing.max(0.05);
    let first = points[0];
    if dash.map(|d| (0.0f64 % (d * 2.0)) < d).unwrap_or(true) {
        stamps.push(first);
    }
    let mut next_at = spacing;
    let mut arc = 0.0f64;
    for window in points.windows(2) {
        let (x0, y0, p0) = window[0];
        let (x1, y1, p1) = window[1];
        let segment = (((x1 - x0) * (x1 - x0)) + ((y1 - y0) * (y1 - y0))).sqrt();
        if segment <= f64::EPSILON {
            continue;
        }
        while next_at <= arc + segment + 1e-9 {
            let t = ((next_at - arc) / segment).clamp(0.0, 1.0);
            let keep = dash.map(|d| (next_at % (d * 2.0)) < d).unwrap_or(true);
            if keep {
                stamps.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, p0 + (p1 - p0) * t));
            }
            next_at += spacing;
        }
        arc += segment;
    }
    stamps
}

/// 变间距采样整条折线：步长 = `spacing × scale(弧长进度)`。
///
/// 与 [`dashed_line`] 的唯一区别是步长随进度变（供 `spacing_curve` 用）：
/// `scale` 恒为 1 时产出与 `dashed_line` **逐点相同**（同一起点、同样的
/// `next_at <= arc + segment + 1e-9` 口径、同样的虚线相位计算）。
/// `scale` 的返回值由调用方负责钳制在合理区间（如 `0.05..=1.0`）。

/// Liang-Barsky slab intersection of segment `(x0, y0) -> (x1, y1)` with AABB `[min_x, max_x] x [min_y, max_y]`.
/// Returns `Some((t_enter, t_exit))` within `[0.0, 1.0]` if the segment intersects the box.
#[inline]
fn clip_segment_to_aabb(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
) -> Option<(f64, f64)> {
    if x0.max(x1) < min_x || x0.min(x1) > max_x || y0.max(y1) < min_y || y0.min(y1) > max_y {
        return None;
    }
    let dx = x1 - x0;
    let dy = y1 - y0;
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;
    let clip = |p: f64, q: f64, t0: &mut f64, t1: &mut f64| -> bool {
        if p == 0.0 {
            return q >= 0.0;
        }
        let r = q / p;
        if p < 0.0 {
            if r > *t1 {
                return false;
            }
            if r > *t0 {
                *t0 = r;
            }
        } else {
            if r < *t0 {
                return false;
            }
            if r < *t1 {
                *t1 = r;
            }
        }
        true
    };
    if !clip(-dx, x0 - min_x, &mut t0, &mut t1)
        || !clip(dx, max_x - x0, &mut t0, &mut t1)
        || !clip(-dy, y0 - min_y, &mut t0, &mut t1)
        || !clip(dy, max_y - y0, &mut t0, &mut t1)
    {
        return None;
    }
    if t0 <= t1 { Some((t0, t1)) } else { None }
}

/// Same exact sampling & phase as [`dashed_line`], but clips segments against AABB
/// `[min_x, max_x] x [min_y, max_y]` in O(1) so out-of-bounds stamps are never allocated.
/// Returns `(in_bounds_stamps, total_emitted_count)` where `total_emitted_count` matches `dashed_line().len()`.
pub fn dashed_line_clipped(
    points: &[(f64, f64, f64)],
    spacing: f64,
    dash: Option<f64>,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
) -> (Vec<(f64, f64, f64)>, usize) {
    let mut stamps = Vec::new();
    let mut total = 0usize;
    if points.is_empty() {
        return (stamps, 0);
    }
    let spacing = spacing.max(0.05);
    let first = points[0];
    if dash.map(|d| (0.0f64 % (d * 2.0)) < d).unwrap_or(true) {
        total += 1;
        if first.0 >= min_x && first.0 <= max_x && first.1 >= min_y && first.1 <= max_y {
            stamps.push(first);
        }
    }
    let mut next_at = spacing;
    let mut arc = 0.0f64;
    for window in points.windows(2) {
        let (x0, y0, p0) = window[0];
        let (x1, y1, p1) = window[1];
        let dx = x1 - x0;
        let dy = y1 - y0;
        let segment = (dx * dx + dy * dy).sqrt();
        if segment <= f64::EPSILON {
            continue;
        }
        let seg_end = arc + segment + 1e-9;
        if next_at > seg_end {
            arc += segment;
            continue;
        }
        let Some((t_enter, t_exit)) =
            clip_segment_to_aabb(x0, y0, x1, y1, min_x, min_y, max_x, max_y)
        else {
            if dash.is_none() {
                let steps = ((seg_end - next_at) / spacing).floor() as usize + 1;
                total += steps;
                next_at += steps as f64 * spacing;
            } else {
                let d = dash.unwrap();
                while next_at <= seg_end {
                    if (next_at % (d * 2.0)) < d {
                        total += 1;
                    }
                    next_at += spacing;
                }
            }
            arc += segment;
            continue;
        };
        let enter_arc = arc + t_enter * segment - 1e-9;
        let exit_arc = (arc + t_exit * segment + 1e-9).min(seg_end);
        // Fast-forward stamps before `enter_arc`
        if next_at < enter_arc {
            if dash.is_none() {
                let skip = ((enter_arc - next_at) / spacing).floor() as usize;
                total += skip;
                next_at += skip as f64 * spacing;
            } else {
                let d = dash.unwrap();
                while next_at < enter_arc {
                    if (next_at % (d * 2.0)) < d {
                        total += 1;
                    }
                    next_at += spacing;
                }
            }
        }
        let inv_seg = 1.0 / segment;
        while next_at <= exit_arc {
            let keep = dash.map(|d| (next_at % (d * 2.0)) < d).unwrap_or(true);
            if keep {
                total += 1;
                let t = ((next_at - arc) * inv_seg).clamp(0.0, 1.0);
                let px = x0 + dx * t;
                let py = y0 + dy * t;
                if px >= min_x && px <= max_x && py >= min_y && py <= max_y {
                    stamps.push((px, py, p0 + (p1 - p0) * t));
                }
            }
            next_at += spacing;
        }
        // Fast-forward stamps after `exit_arc` up to `seg_end`
        if next_at <= seg_end {
            if dash.is_none() {
                let skip = ((seg_end - next_at) / spacing).floor() as usize + 1;
                total += skip;
                next_at += skip as f64 * spacing;
            } else {
                let d = dash.unwrap();
                while next_at <= seg_end {
                    if (next_at % (d * 2.0)) < d {
                        total += 1;
                    }
                    next_at += spacing;
                }
            }
        }
        arc += segment;
    }
    (stamps, total)
}

/// 变间距采样整条折线：步长 = `spacing × scale(弧长进度)`。
pub fn dashed_line_variable(
    points: &[(f64, f64, f64)],
    spacing: f64,
    dash: Option<f64>,
    scale: &dyn Fn(f64) -> f64,
) -> Vec<(f64, f64, f64)> {
    let mut stamps = Vec::new();
    if points.is_empty() {
        return stamps;
    }
    let spacing = spacing.max(0.05);
    // 进度口径：弧长 / 总弧长（先算总长，零长笔迹直接退回起点）。
    let mut total = 0.0f64;
    for window in points.windows(2) {
        let (x0, y0, _) = window[0];
        let (x1, y1, _) = window[1];
        total += (((x1 - x0) * (x1 - x0)) + ((y1 - y0) * (y1 - y0))).sqrt();
    }
    let first = points[0];
    if dash.map(|d| (0.0f64 % (d * 2.0)) < d).unwrap_or(true) {
        stamps.push(first);
    }
    if total <= f64::EPSILON {
        return stamps;
    }
    let mut next_at = spacing * scale(0.0);
    let mut arc = 0.0f64;
    for window in points.windows(2) {
        let (x0, y0, p0) = window[0];
        let (x1, y1, p1) = window[1];
        let segment = (((x1 - x0) * (x1 - x0)) + ((y1 - y0) * (y1 - y0))).sqrt();
        if segment <= f64::EPSILON {
            continue;
        }
        while next_at <= arc + segment + 1e-9 {
            let t = ((next_at - arc) / segment).clamp(0.0, 1.0);
            let keep = dash.map(|d| (next_at % (d * 2.0)) < d).unwrap_or(true);
            if keep {
                stamps.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, p0 + (p1 - p0) * t));
            }
            next_at += spacing * scale((next_at / total).clamp(0.0, 1.0));
        }
        arc += segment;
    }
    stamps
}

#[cfg(test)]
mod cursor_tests {
    use super::*;

    /// 变间距采样在 scale 恒 1 时必须与等间距采样逐点相同（回归锁）。
    #[test]
    fn variable_spacing_with_unit_scale_matches_dashed_line() {
        let points: Vec<(f64, f64, f64)> = (0..8)
            .map(|i| (i as f64 * 11.0, (i as f64 * 3.0).min(20.0), 1.0))
            .collect();
        let plain = dashed_line(&points, 3.25, None);
        let variable = dashed_line_variable(&points, 3.25, None, &|_| 1.0);
        assert_eq!(plain, variable);
    }

    /// scale 恒 0.5 ⇒ 步长减半 ⇒ stamp 更多（结构量断言，不数像素）。
    #[test]
    fn variable_spacing_with_half_scale_densifies() {
        let points = vec![(0.0, 0.0, 1.0), (100.0, 0.0, 1.0)];
        let plain = dashed_line(&points, 10.0, None);
        let dense = dashed_line_variable(&points, 10.0, None, &|_| 0.5);
        assert!(
            dense.len() > plain.len(),
            "半步长应更密（{} vs {}）",
            dense.len(),
            plain.len()
        );
    }

    /// 13.3 的关键不变量：携带游标逐段采样，必须与一次性整段采样**逐点相同**。
    #[test]
    fn incremental_sampling_matches_single_shot_exactly() {
        let points: Vec<(f64, f64, f64)> = (0..12)
            .map(|i| {
                (
                    10.0 + i as f64 * 7.3,
                    20.0 + libm::sin(i as f64 * 1.7) * 9.0,
                    1.0,
                )
            })
            .collect();
        let spacing = 1.7;
        let one_shot = dashed_line(&points, spacing, None);

        // 逐段推进（每帧多一个点）。
        let mut cursor = StrokeCursor::start(spacing);
        let mut incremental = Vec::new();
        for count in 1..=points.len() {
            incremental.extend(dashed_line_from(&points[..count], None, &mut cursor));
        }

        assert_eq!(
            incremental.len(),
            one_shot.len(),
            "逐段与一次性产出的 stamp 数必须相同"
        );
        for (index, (a, b)) in incremental.iter().zip(one_shot.iter()).enumerate() {
            assert!(
                (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9,
                "第 {index} 个 stamp 位置不同：{a:?} vs {b:?}"
            );
        }
    }

    #[test]
    fn cursor_keeps_dash_phase_across_frames() {
        let points: Vec<(f64, f64, f64)> = (0..8).map(|i| (i as f64 * 5.0, 0.0, 1.0)).collect();
        let spacing = 1.0;
        let dashed = dashed_line(&points, spacing, Some(3.0));
        let mut cursor = StrokeCursor::start(spacing);
        let mut incremental = Vec::new();
        for count in 2..=points.len() {
            incremental.extend(dashed_line_from(&points[..count], Some(3.0), &mut cursor));
        }
        assert_eq!(incremental.len(), dashed.len(), "虚线相位也必须连续");
        for (a, b) in incremental.iter().zip(dashed.iter()) {
            assert!((a.0 - b.0).abs() < 1e-9, "{a:?} vs {b:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_coverage_is_analytic() {
        let coverage = rect_coverage(Bbox::new(1.0, 1.0, 2.0, 2.0));
        assert_eq!((coverage.width, coverage.height), (2, 2));
        for value in &coverage.data {
            assert!((value - 1.0).abs() < 1e-6);
        }

        // 半像素偏移：每个像素覆盖 0.5。
        let half = rect_coverage(Bbox::new(0.5, 0.0, 1.0, 1.0));
        assert_eq!(half.at(0, 0), 0.5);
        assert_eq!(half.at(1, 0), 0.5);
    }

    #[test]
    fn rect_coverage_clips_outside_pixels() {
        // 网格按整数像素边界对齐：[-0.25, 0.25)² 覆盖 4 个像素的各 1/16。
        let coverage = rect_coverage(Bbox::new(-0.25, -0.25, 0.5, 0.5));
        assert_eq!((coverage.width, coverage.height), (2, 2));
        let total: f32 = coverage.data.iter().sum();
        assert!((total - 0.25).abs() < 1e-6, "total={total}");
        for value in &coverage.data {
            assert!((value - 0.0625).abs() < 1e-6);
        }
        assert_eq!(rect_coverage(Bbox::new(0.0, 0.0, 0.0, 5.0)).width, 0);
    }

    #[test]
    fn ellipse_coverage_is_centered_and_normalized() {
        let coverage = ellipse_coverage(Bbox::new(0.0, 0.0, 8.0, 8.0), DEFAULT_SUPERSAMPLE);
        assert_eq!((coverage.width, coverage.height), (8, 8));
        // 中心像素高覆盖，角像素为 0。
        assert!(coverage.at(4, 4) > 0.9);
        assert_eq!(coverage.at(0, 0), 0.0);
        assert_eq!(coverage.at(7, 7), 0.0);
        // 总覆盖率接近 π·r² = π·16 ≈ 50.27。
        let total: f32 = coverage.data.iter().sum();
        assert!((total - 50.27).abs() < 1.5, "total={total}");
    }

    #[test]
    fn polygon_coverage_matches_area() {
        // 10×10 的直角三角形，面积 50。
        let triangle = [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)];
        let coverage = polygon_coverage(&triangle, DEFAULT_SUPERSAMPLE);
        let total: f32 = coverage.data.iter().sum();
        assert!((total - 50.0).abs() < 1.5, "total={total}");
        assert_eq!(polygon_coverage(&[(0.0, 0.0), (1.0, 1.0)], 4).width, 0);
    }

    #[test]
    fn polygon_hole_is_produced_by_subtracting_inner_shape() {
        let outer = polygon_coverage(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], 4);
        let inner = polygon_coverage(&[(3.0, 3.0), (7.0, 3.0), (7.0, 7.0), (3.0, 7.0)], 4);
        // 覆盖率网格的局部原点是各自 bbox 的整数像素对齐点，用文档坐标取值更直观。
        assert_eq!(outer.at_doc(1.0, 1.0), 1.0, "外框内");
        assert_eq!(outer.at_doc(5.0, 5.0), 1.0, "外框内（中心）");
        assert_eq!(inner.at_doc(5.0, 5.0), 1.0, "内框覆盖中心");
        assert_eq!(inner.at_doc(1.0, 1.0), 0.0, "内框之外");
        // 环形 = 外框 - 内框。
        assert_eq!(outer.at_doc(1.0, 1.0) - inner.at_doc(1.0, 1.0), 1.0);
        assert_eq!(outer.at_doc(5.0, 5.0) - inner.at_doc(5.0, 5.0), 0.0);
    }

    #[test]
    fn stamp_spacing_is_uniform() {
        let stamps = dashed_line(&[(0.0, 0.0, 1.0), (10.0, 0.0, 0.0)], 2.0, None);
        assert_eq!(stamps.len(), 6);
        assert_eq!(stamps[0], (0.0, 0.0, 1.0));
        assert!((stamps[1].0 - 2.0).abs() < 1e-6);
        assert!((stamps.last().unwrap().0 - 10.0).abs() < 1e-6);
        assert!((stamps[1].2 - 0.8).abs() < 1e-6, "压力线性插值");
    }

    #[test]
    fn dash_pattern_skips_segments() {
        let stamps = dashed_line(&[(0.0, 0.0, 1.0), (12.0, 0.0, 1.0)], 1.0, Some(2.0));
        assert!(!stamps.is_empty());
        assert!(stamps.len() < 13, "虚线应少于实线 stamp 数");
    }

    #[test]
    fn rings_coverage_single_ring_matches_polygon_bitwise() {
        // 单环 evenodd 必须与老的 polygon_coverage_clipped 逐位一致
        //（新多环实现的忠实性锁：同阈值表达式、同快路径、同累加方式）。
        let ring: Vec<(f64, f64)> = vec![(2.5, 1.5), (30.25, 4.75), (25.5, 28.5), (6.0, 22.25)];
        let clip = Bbox::new(0.0, 0.0, 40.0, 35.0);
        let old = polygon_coverage_clipped(&ring, 4, &clip);
        let new = rings_coverage_clipped(&[&ring[..]], 4, &clip, crate::path::FillRule::EvenOdd);
        assert_eq!((old.width, old.height), (new.width, new.height));
        assert_eq!(old.data.len(), new.data.len());
        for (a, b) in old.data.iter().zip(new.data.iter()) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
    }

    #[test]
    fn rings_coverage_fill_rules_on_nested_squares() {
        let outer: Vec<(f64, f64)> = vec![(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)];
        let inner: Vec<(f64, f64)> = vec![(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0)];
        let inner_rev: Vec<(f64, f64)> =
            vec![(10.0, 10.0), (10.0, 30.0), (30.0, 30.0), (30.0, 10.0)];
        let clip = Bbox::new(0.0, 0.0, 40.0, 40.0);
        // 同向嵌套：evenodd 中心挖洞、nonzero 中心叠加。
        let eo = rings_coverage_clipped(
            &[&outer[..], &inner[..]],
            4,
            &clip,
            crate::path::FillRule::EvenOdd,
        );
        let nz = rings_coverage_clipped(
            &[&outer[..], &inner[..]],
            4,
            &clip,
            crate::path::FillRule::NonZero,
        );
        assert_eq!(eo.at_doc(20.0, 20.0), 0.0, "evenodd 同向嵌套中心应挖洞");
        assert_eq!(nz.at_doc(20.0, 20.0), 1.0, "nonzero 同向嵌套中心应叠加");
        assert_eq!(eo.at_doc(5.0, 5.0), 1.0);
        assert_eq!(nz.at_doc(5.0, 5.0), 1.0);
        let nz_rev = rings_coverage_clipped(
            &[&outer[..], &inner_rev[..]],
            4,
            &clip,
            crate::path::FillRule::NonZero,
        );
        assert_eq!(nz_rev.at_doc(20.0, 20.0), 0.0, "nonzero 反向嵌套中心应抵消");
        // 覆盖总量：evenodd 环形 = 1600 − 400 = 1200；nonzero 叠加 = 1600（AA 带内容差）。
        let total_eo: f32 = eo.data.iter().sum();
        assert!(
            (total_eo - 1200.0).abs() < 20.0,
            "环形覆盖总量异常：{total_eo}"
        );
        let total_nz: f32 = nz.data.iter().sum();
        assert!(
            (total_nz - 1600.0).abs() < 20.0,
            "nonzero 叠加总量异常：{total_nz}"
        );
    }
}

/// **可分离盒式模糊**（横纵各两遍 ≈ 高斯 ✓）—— 供 `fill_region` 羽化使用 ✓（测试报告 §二.1 ✓）。
///
/// **`radius == 0` ⇒ 原样返回** ✓ ⇒ 调用方据此保证"半径 0 ⇒ 逐字节不变" ✓。
fn box_blur_2d(data: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || width == 0 || height == 0 {
        return data.to_vec();
    }
    const BAND_ROWS: usize = 64;
    const MAX_BAND_ROWS: usize = 1024;
    let band_rows = (4 * radius)
        .max(BAND_ROWS)
        .min(MAX_BAND_ROWS.saturating_sub(2 * radius).max(BAND_ROWS));
    let halo = 2 * radius;
    let mut out = vec![0.0f32; data.len()];
    let mut y0 = 0usize;
    while y0 < height {
        let y1 = (y0 + band_rows).min(height);
        let src_y0 = y0.saturating_sub(halo);
        let src_y1 = (y1 + halo).min(height);
        let bh = src_y1 - src_y0;
        let mut cur = data[src_y0 * width..src_y1 * width].to_vec();
        let mut tmp = vec![0.0f32; cur.len()];
        for _ in 0..2 {
            box_blur_horizontal(&cur, &mut tmp, width, bh, radius);
            box_blur_vertical(&tmp, &mut cur, width, bh, radius);
        }
        let skip = (y0 - src_y0) * width;
        out[y0 * width..y1 * width].copy_from_slice(&cur[skip..skip + (y1 - y0) * width]);
        y0 = y1;
    }
    out
}

/// 横向零填充盒式模糊的一遍 ✓（读 `src`、写 `dst` ✓）：**每像素 O(1)** ✓。
///
fn box_blur_horizontal(src: &[f32], dst: &mut [f32], width: usize, height: usize, radius: usize) {
    let inv = 1.0 / (2 * radius + 1) as f64;
    let mut prefix = vec![0.0f64; width + 1];
    for y in 0..height {
        let row = &src[y * width..y * width + width];
        prefix[0] = 0.0;
        let mut sum = 0.0f64;
        for (slot, value) in prefix[1..].iter_mut().zip(row) {
            sum += f64::from(*value);
            *slot = sum;
        }
        let out = &mut dst[y * width..y * width + width];
        for (x, slot) in out.iter_mut().enumerate() {
            let lo = x.saturating_sub(radius);
            let hi = (x + radius + 1).min(width);
            *slot = ((prefix[hi] - prefix[lo]) * inv) as f32;
        }
    }
}

/// 纵向零填充盒式模糊的一遍 ✓（读 `src`、写 `dst` ✓）：**每像素 O(1)** ✓。
///
fn box_blur_vertical(src: &[f32], dst: &mut [f32], width: usize, height: usize, radius: usize) {
    /// 每个分条的列数 ✓（32 列 × 8 字节 = 256 字节/行 ✓）。
    const COLUMN_STRIP: usize = 32;
    let inv = 1.0 / (2 * radius + 1) as f64;
    let mut prefix = vec![0.0f64; (height + 1) * COLUMN_STRIP];
    let mut x0 = 0usize;
    while x0 < width {
        let bw = COLUMN_STRIP.min(width - x0);
        for slot in prefix[..bw].iter_mut() {
            *slot = 0.0;
        }
        for y in 0..height {
            let row = &src[y * width + x0..y * width + x0 + bw];
            let (before, after) = prefix.split_at_mut((y + 1) * bw);
            let previous = &before[y * bw..y * bw + bw];
            let current = &mut after[..bw];
            for ((slot, accumulated), value) in current.iter_mut().zip(previous).zip(row) {
                *slot = accumulated + f64::from(*value);
            }
        }
        for y in 0..height {
            let lo = y.saturating_sub(radius);
            let hi = (y + radius + 1).min(height);
            let high = &prefix[hi * bw..hi * bw + bw];
            let low = &prefix[lo * bw..lo * bw + bw];
            let out = &mut dst[y * width + x0..y * width + x0 + bw];
            for ((slot, high_value), low_value) in out.iter_mut().zip(high).zip(low) {
                *slot = ((high_value - low_value) * inv) as f32;
            }
        }
        x0 += bw;
    }
}

#[cfg(test)]
mod feather_blur_tests {
    use super::box_blur_2d;

    /// **32×32 画布 + 中心 12×12 方块**（x,y ∈ 10..22）✓ ⇒ **四周留 10 像素** ✓，
    fn block_on_canvas() -> (Vec<f32>, usize, usize) {
        let (w, h) = (32usize, 32usize);
        let mut data = vec![0.0f32; w * h];
        for y in 10..22 {
            for x in 10..22 {
                data[y * w + x] = 1.0;
            }
        }
        (data, w, h)
    }

    /// 半径 0 ⇒ **一模一样** ✓。
    #[test]
    fn zero_radius_changes_nothing() {
        let (data, w, h) = block_on_canvas();
        assert_eq!(box_blur_2d(&data, w, h, 0), data);
    }

    /// **外侧**：紧贴方块之外收到扩散 ✓（>0 且 <1 ✓）—— 羽化**向外发生**的证据 ✓。
    #[test]
    fn a_hard_edge_gains_values_outside_it() {
        let (data, w, h) = block_on_canvas();
        let blurred = box_blur_2d(&data, w, h, 2);
        let outside = blurred[16 * w + 9]; // 方块左边（x=10）之外 1 像素 ✓
        assert!(outside > 0.0, "紧邻外侧应收扩散 ⇒ {outside}");
        assert!(outside < 1.0, "紧邻外侧不该满覆盖 ⇒ {outside}");
    }

    /// **内部**：中心离边 6 像素 > `2·radius` = 4 ⇒ **应接近满覆盖** ✓。
    #[test]
    fn the_interior_stays_nearly_full() {
        let (data, w, h) = block_on_canvas();
        let blurred = box_blur_2d(&data, w, h, 2);
        let center = blurred[16 * w + 16];
        assert!(center > 0.9, "中心应接近满覆盖 ⇒ {center}");
    }

    /// **有界**：离方块 **> `2·radius` = 4** 像素处**严格为 0** ✓
    #[test]
    fn the_falloff_stays_bounded() {
        let (data, w, h) = block_on_canvas();
        let blurred = box_blur_2d(&data, w, h, 2);
        assert_eq!(blurred[2 * w + 2], 0.0, "离方块 8 像素 > 4 ⇒ 必须为 0");
        assert_eq!(blurred[29 * w + 29], 0.0, "离方块 8 像素 > 4 ⇒ 必须为 0");
    }

    /// **守恒**：边距 10 > 4 ⇒ 扩散**够不到画布边界** ✓ ⇒ 总覆盖量不变 ✓。
    #[test]
    fn blur_conserves_total_coverage_away_from_edges() {
        let (data, w, h) = block_on_canvas();
        let before: f32 = data.iter().sum();
        let after: f32 = box_blur_2d(&data, w, h, 2).iter().sum();
        assert!(
            (before - after).abs() < 0.01,
            "覆盖率不该凭空增减 ⇒ {before} vs {after}"
        );
    }

    /// **参照实现（语义金标准）** ✓：本轮性能改动**之前**的朴素内层循环 ✓，
    ///
    fn box_blur_2d_reference(data: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
        if radius == 0 || width == 0 || height == 0 {
            return data.to_vec();
        }
        let win = (2 * radius + 1) as f32;
        let mut cur = data.to_vec();
        for _ in 0..2 {
            let mut tmp = vec![0.0f32; cur.len()];
            for y in 0..height {
                for x in 0..width {
                    let mut sum = 0.0f32;
                    for k in 0..(2 * radius + 1) {
                        let xi = x as isize + k as isize - radius as isize;
                        if xi >= 0 && (xi as usize) < width {
                            sum += cur[y * width + xi as usize];
                        }
                    }
                    tmp[y * width + x] = sum / win;
                }
            }
            for x in 0..width {
                for y in 0..height {
                    let mut sum = 0.0f32;
                    for k in 0..(2 * radius + 1) {
                        let yi = y as isize + k as isize - radius as isize;
                        if yi >= 0 && (yi as usize) < height {
                            sum += tmp[yi as usize * width + x];
                        }
                    }
                    cur[y * width + x] = sum / win;
                }
            }
        }
        cur
    }

    /// **非对称**测试数据（宽高不同、逐像素不同 ✓）—— 转置 / 轴混用 / 窗口错位都会被它抓住 ✓。
    fn asymmetric_pattern(width: usize, height: usize) -> Vec<f32> {
        (0..width * height)
            .map(|index| {
                let value = (index as u64).wrapping_mul(2_654_435_761) % 1_001;
                value as f32 / 1_000.0
            })
            .collect()
    }

    /// **核心正确性判据**：可分离前缀和实现 == 朴素二维参照（同一容差内 ✓）。
    ///
    #[test]
    fn separable_blur_matches_the_naive_reference() {
        for (w, h) in [(37usize, 23usize), (16, 16), (1, 64), (64, 1)] {
            let data = asymmetric_pattern(w, h);
            for radius in [1usize, 2, 3, 5, 8] {
                let fast = box_blur_2d(&data, w, h, radius);
                let reference = box_blur_2d_reference(&data, w, h, radius);
                assert_eq!(fast.len(), reference.len());
                let worst = fast
                    .iter()
                    .zip(&reference)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                assert!(
                    worst < 1e-4,
                    "({w}×{h}, radius {radius}) 与朴素参照的最大偏差 {worst} 超容差"
                );
            }
        }
    }

    /// **★ 多带 ＋ 大半径** ✗ ★（2026-11-05 ✓）：带高随半径涨之后，**长图会被切成多条带** ✓
    #[test]
    fn multi_band_blur_matches_the_reference() {
        for (w, h, radius) in [(23usize, 200usize, 20usize), (17, 257, 33), (64, 300, 50)] {
            let band = (4 * radius)
                .max(64)
                .min(1024usize.saturating_sub(2 * radius).max(64));
            assert!(
                band < h,
                "({w}×{h}, radius {radius}) 带高 {band} ≥ 图高 ⇒ 还是只有一条带，测不到边界"
            );
            let data = asymmetric_pattern(w, h);
            let fast = box_blur_2d(&data, w, h, radius);
            let reference = box_blur_2d_reference(&data, w, h, radius);
            let worst = fast
                .iter()
                .zip(&reference)
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            assert!(
                worst < 1e-4,
                "({w}×{h}, radius {radius}, {band} 行一带) 与朴素参照的最大偏差 {worst} 超容差"
            );
        }
    }

    /// **边界半径 1**：窗口只有 3 个样本 ⇒ 任何 off-by-one 都会立刻显现 ✓。
    #[test]
    fn radius_one_matches_the_reference() {
        let (w, h) = (5usize, 4usize);
        let data = asymmetric_pattern(w, h);
        let fast = box_blur_2d(&data, w, h, 1);
        let reference = box_blur_2d_reference(&data, w, h, 1);
        for (index, (a, b)) in fast.iter().zip(&reference).enumerate() {
            assert!(
                (a - b).abs() < 1e-5,
                "下标 {index}：{a} vs 参照 {b}（半径 1）"
            );
        }
    }

    /// **边界半径 >> 图像**：窗口比图像还大 ⇒ 每个输出的窗口都覆盖**整幅图** ✓
    #[test]
    fn radius_larger_than_the_image_matches_the_reference() {
        let (w, h) = (6usize, 5usize);
        let data = asymmetric_pattern(w, h);
        let radius = 40usize;
        let fast = box_blur_2d(&data, w, h, radius);
        let reference = box_blur_2d_reference(&data, w, h, radius);
        let worst = fast
            .iter()
            .zip(&reference)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-5, "半径 40 超小图的最大偏差 {worst}");
        let first = fast[0];
        for (index, value) in fast.iter().enumerate() {
            assert!(
                value.is_finite() && (*value - first).abs() < 1e-5,
                "下标 {index}：{value} 与首元素 {first} 不等（窗口应覆盖整幅图）"
            );
        }
    }

    /// **语义判据（复杂度）**：同一张图、**同一次运行**里比较 `radius = 8` 与 `radius = 128`
    ///
    #[test]
    fn blur_work_does_not_grow_with_radius() {
        let (w, h) = (192usize, 192usize);
        let data = asymmetric_pattern(w, h);
        std::hint::black_box(box_blur_2d(&data, w, h, 8));
        std::hint::black_box(box_blur_2d(&data, w, h, 128));
        let mut best_small = f64::MAX;
        let mut best_large = f64::MAX;
        for _ in 0..3 {
            let started = crate::probe::ProbeClock::now();
            std::hint::black_box(box_blur_2d(&data, w, h, 8));
            best_small = best_small.min(started.elapsed().as_secs_f64());
            let started = crate::probe::ProbeClock::now();
            std::hint::black_box(box_blur_2d(&data, w, h, 128));
            best_large = best_large.min(started.elapsed().as_secs_f64());
        }
        let ratio = best_large / best_small.max(1e-9);
        assert!(
            ratio < 4.0,
            "radius 128 与 radius 8 的耗时比 {ratio:.2}（可分离前缀和应 ≈1；O(r) 朴素实现 ≈15）\
             ⇒ small={best_small:.6}s large={best_large:.6}s"
        );
    }
}

/// **羽化**：把已有覆盖率做一次模糊 ⇒ **边缘产生渐变** ✓（测试报告 §二.1 ✓）。
///
/// **`radius_px <= 0` ⇒ 原样返回** ✓ ⇒ `feather` 缺省 0 时**逐字节不变** ✓（调用方据此保证 ✓）。
///
pub fn feather_coverage(cov: &Coverage, radius_px: f64) -> Coverage {
    // 写成 is_nan() || <= 0.0 而不写 !(x > 0.0)：后者触发 clippy::neg_cmp_op_on_partial_ord，
    // 而两者对 NaN 的行为一致（NaN 时都按「原样返回」处理）。
    if radius_px.is_nan() || radius_px <= 0.0 || cov.width == 0 || cov.height == 0 {
        return cov.clone();
    }
    let radius = radius_px.round().max(1.0) as usize;
    let grow = 2 * radius; // **等效半径** ✓（两遍盒式叠加 ✓）
    let (w, h) = (cov.width as usize, cov.height as usize);
    let (ow, oh) = (w + 2 * grow, h + 2 * grow);
    let mut padded = vec![0.0f32; ow * oh];
    for y in 0..h {
        let src = y * w;
        let dst = (y + grow) * ow + grow;
        padded[dst..dst + w].copy_from_slice(&cov.data[src..src + w]);
    }
    let blurred = box_blur_2d(&padded, ow, oh, radius);
    Coverage {
        bbox: Bbox {
            x: cov.bbox.x - grow as f64,
            y: cov.bbox.y - grow as f64,
            w: ow as f64,
            h: oh as f64,
        },
        width: ow as u32,
        height: oh as u32,
        data: blurred,
    }
}

#[cfg(test)]
mod feather_coverage_tests {
    use super::*;

    fn square() -> Coverage {
        Coverage {
            bbox: Bbox {
                x: 100.0,
                y: 200.0,
                w: 8.0,
                h: 8.0,
            },
            width: 8,
            height: 8,
            data: vec![1.0f32; 64],
        }
    }

    /// 半径 0 ⇒ **逐字节不变** ✓（`feather` 缺省时的行为 ✓）。
    #[test]
    fn zero_radius_is_inert() {
        let c = square();
        let f = feather_coverage(&c, 0.0);
        assert_eq!(f.bbox.x, c.bbox.x);
        assert_eq!(f.bbox.w, c.bbox.w);
        assert_eq!(f.width, c.width);
        assert_eq!(f.data, c.data);
    }

    /// **最小非零羽化（半径 1）**：外扩 `2 × 1` ✓、紧贴形状外的一格出现中间值 ✓
    #[test]
    fn the_smallest_feather_is_radius_one() {
        let f = feather_coverage(&square(), 1.0);
        assert_eq!(f.width, 8 + 4, "半径 1 ⇒ 外扩 2×1 ✓");
        assert_eq!(f.bbox.x, 100.0 - 2.0);
        let (ow, grow) = (f.width as usize, 2usize);
        let outside = f.data[(grow - 1) * ow + (grow - 1)];
        assert!(outside > 0.0, "形状外一格应收到溢出 ⇒ {outside}");
        assert!(outside < 1.0, "溢出处不该满覆盖 ⇒ {outside}");
        let centre = f.data[(grow + 4) * ow + (grow + 4)];
        assert!(centre > 0.9, "中心应接近满覆盖 ⇒ {centre}");
    }

    /// **半径远大于网格**：不得 panic ✓、尺寸按 `2 × radius` 外扩 ✓、结果有限且非负 ✓。
    #[test]
    fn a_radius_larger_than_the_grid_is_handled() {
        let f = feather_coverage(&square(), 64.0);
        assert_eq!(f.width, 8 + 4 * 64);
        assert_eq!(f.height, 8 + 4 * 64);
        assert_eq!(f.data.len(), f.width as usize * f.height as usize);
        assert!(
            f.data
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0),
            "超大半径下所有输出都必须有限且非负"
        );
    }

    /// **bbox 四周各外扩 `2 × radius`** ✓ —— **这是"外半边不会被切掉"的几何证据** ✓
    #[test]
    fn the_box_grows_by_twice_the_radius() {
        let f = feather_coverage(&square(), 2.0);
        assert_eq!(f.bbox.x, 100.0 - 4.0, "左边要外扩 2×2 ⇒ {}", f.bbox.x);
        assert_eq!(f.bbox.y, 200.0 - 4.0, "上边要外扩 2×2 ⇒ {}", f.bbox.y);
        assert_eq!(f.bbox.w, 8.0 + 8.0, "宽要加两个 2×2 ⇒ {}", f.bbox.w);
        assert_eq!(f.width, 16, "像素宽同理 ⇒ {}", f.width);
    }

    /// **外侧确实出现了非零** ✓ —— 羽化**溢出到形状之外**的直接证据 ✓
    #[test]
    fn paint_spills_outside_the_original_box() {
        let f = feather_coverage(&square(), 2.0);
        let (ow, grow) = (f.width as usize, 4usize);
        let outside = f.data[(grow - 1) * ow + (grow - 1)];
        assert!(outside > 0.0, "形状之外应收到溢出 ⇒ {outside}");
        assert!(outside < 1.0, "溢出处不该是满覆盖 ⇒ {outside}");
    }

    /// **中心仍是满覆盖** ✓（没把内部糊掉 ✓）。
    #[test]
    fn the_centre_stays_full() {
        let f = feather_coverage(&square(), 2.0);
        let (ow, grow) = (f.width as usize, 4usize);
        let centre = f.data[(grow + 4) * ow + (grow + 4)];
        assert!(centre > 0.9, "中心应接近满覆盖 ⇒ {centre}");
    }
}

#[cfg(test)]
mod box_blur_golden_tests {
    use super::*;
    use std::hash::{Hash, Hasher};

    /// **★ `box_blur_2d` 的黄金哈希探针（2026-10-15 ✓）★**
    ///
    #[test]
    fn box_blur_2d_output_is_pinned() {
        let (w, h) = (96usize, 64usize);
        let data: Vec<f32> = (0..w * h)
            .map(|i| ((i * 37 % 251) as f32) / 251.0)
            .collect();
        let nonzero = data.iter().filter(|v| **v != 0.0).count();
        assert!(
            nonzero > data.len() / 2,
            "前提：输入必须非平凡（否则判据空洞 ✗）"
        );
        let out = box_blur_2d(&data, w, h, 5);
        assert_eq!(out.len(), data.len(), "长度应当不变 ✓");
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for v in &out {
            v.to_bits().hash(&mut hasher);
        }

        assert_eq!(
            hasher.finish(),
            17018078154328031022,
            "box_blur_2d 的输出字节变了 ✗ ⇒ 改成「按带处理」时必须**逐字节一致** ✓（§49 之补八十六 ✓）"
        );
    }
    /// **★ 带处理与整幅**逐字节等价**（2026-10-15 ✓）★**
    ///
    #[test]
    fn box_blur_2d_banded_matches_whole_frame() {
        let (w, h) = (37usize, 135usize);
        let data: Vec<f32> = (0..w * h)
            .map(|i| ((i * 53 % 199) as f32) / 199.0)
            .collect();
        let nonzero = data.iter().filter(|v| **v != 0.0).count();
        assert!(
            nonzero > data.len() / 2,
            "前提：输入必须非平凡（否则判据空洞 ✗）"
        );
        assert!(
            h > 64,
            "前提：输入高度必须**跨过 BAND_ROWS（64）** ✗，否则判据对带边界是瞎的 ✗"
        );
        let radius = 3usize;
        let reference = naive_box_blur_2d(&data, w, h, radius);
        let got = box_blur_2d(&data, w, h, radius);
        assert_eq!(got.len(), reference.len(), "长度必须一致 ✓");
        for (i, (a, b)) in got.iter().zip(reference.iter()).enumerate() {
            assert!(
                (a - b).abs() <= 1e-6,
                "第 {i} 个元素不一致 ✗：带处理 {a} vs 朴素 {b}（带边界可能取错 halo ✗）"
            );
        }
    }

    /// **朴素参照实现** ✓（**只用于判据** ✗，不参与产品路径 ✓）：
    fn naive_box_blur_2d(data: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
        let mut cur = data.to_vec();
        let mut tmp = vec![0.0f32; cur.len()];
        let win = (2 * radius + 1) as f32;
        for _ in 0..2 {
            for y in 0..height {
                for x in 0..width {
                    let mut sum = 0.0f32;
                    let x0 = x.saturating_sub(radius);
                    let x1 = (x + radius).min(width - 1);
                    for xx in x0..=x1 {
                        sum += cur[y * width + xx];
                    }
                    tmp[y * width + x] = sum / win;
                }
            }
            for y in 0..height {
                for x in 0..width {
                    let mut sum = 0.0f32;
                    let y0 = y.saturating_sub(radius);
                    let y1 = (y + radius).min(height - 1);
                    for yy in y0..=y1 {
                        sum += tmp[yy * width + x];
                    }
                    cur[y * width + x] = sum / win;
                }
            }
        }
        cur
    }
}
