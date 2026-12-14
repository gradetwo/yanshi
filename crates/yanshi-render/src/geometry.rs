//! 几何与覆盖率光栅化（设计文档 8.1 / 8.4）。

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

static AB_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
    let inv_rx = 1.0 / rx;
    let inv_ry = 1.0 / ry;
    let ss = supersample.max(1);
    let ss_f = ss as f32;
    let inv_samples = 1.0 / (ss * ss) as f32;
    let offs: Vec<f64> = (0..ss)
        .map(|i| (f64::from(i) + 0.5) / f64::from(ss))
        .collect();
    let (wu, hu) = (width as usize, height as usize);
    let mut data = vec![0.0f32; wu * hu];
    let x0_f = x0 as f64;
    let y0_f = y0 as f64;
    let offs_ref = offs.as_slice();

    let render_band = |py_start: usize, band: &mut [f32]| {
        for (ry_idx, row) in band.chunks_exact_mut(wu).enumerate() {
            let py = py_start + ry_idx;
            let row_y = y0_f + py as f64;
            for &off_y in offs_ref {
                let ny = (row_y + off_y - cy) * inv_ry;
                let ny2 = ny * ny;
                if ny2 > 1.0 {
                    continue;
                }
                let rem = (1.0 - ny2).max(0.0);
                let half_w = rx * rem.sqrt();
                let x_left = cx - half_w;
                let x_right = cx + half_w;

                // Pixels guaranteed strictly inside [x_left, x_right] get all `ss` hits at once.
                let full_start = ((x_left - x0_f).ceil() as i64).clamp(0, wu as i64) as usize;
                let full_end = ((x_right - x0_f).floor() as i64).clamp(0, wu as i64) as usize;
                if full_start < full_end {
                    for v in &mut row[full_start..full_end] {
                        *v += ss_f;
                    }
                }
                // Boundary pixels around x_left and x_right use exact subpixel checks.
                let left_lo = (((x_left - x0_f).floor() as i64) - 1).max(0) as usize;
                let left_hi = full_start.min(wu);
                for (px, slot) in row.iter_mut().enumerate().take(left_hi).skip(left_lo) {
                    let base_x = x0_f + px as f64;
                    let mut h = 0.0f32;
                    for &off_x in offs_ref {
                        let nx = (base_x + off_x - cx) * inv_rx;
                        if nx * nx + ny2 <= 1.0 {
                            h += 1.0;
                        }
                    }
                    *slot += h;
                }
                let right_lo = full_end.max(left_hi).min(wu);
                let right_hi = (((x_right - x0_f).ceil() as i64) + 1).clamp(0, wu as i64) as usize;
                for (px, slot) in row.iter_mut().enumerate().take(right_hi).skip(right_lo) {
                    let base_x = x0_f + px as f64;
                    let mut h = 0.0f32;
                    for &off_x in offs_ref {
                        let nx = (base_x + off_x - cx) * inv_rx;
                        if nx * nx + ny2 <= 1.0 {
                            h += 1.0;
                        }
                    }
                    *slot += h;
                }
            }
            crate::simd::scale_in_place(row, inv_samples);
        }
    };

    #[allow(unused_mut, unused_assignments)]
    let mut did_parallel = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        did_parallel = {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && wu * hu >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(height, workers);
                if bands.len() > 1 {
                    let mut rest = data.as_mut_slice();
                    let mut jobs = Vec::with_capacity(bands.len());
                    for &(y_off, band_rows) in &bands {
                        let (head, tail) = rest.split_at_mut(band_rows as usize * wu);
                        jobs.push((y_off as usize, head));
                        rest = tail;
                    }
                    let work_ref = &render_band;
                    std::thread::scope(|scope| {
                        for (y_off, band) in jobs {
                            scope.spawn(move || work_ref(y_off, band));
                        }
                    });
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
    }
    if !did_parallel {
        render_band(0, &mut data);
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

#[derive(Clone, Copy)]
struct ScanEdge {
    y_min: f64,
    y_max: f64,
    xi: f64,
    yi: f64,
    dx: f64,
    dy: f64,
    dir: i32,
}

fn build_scan_edges_from_rings(
    rings: &[&[(f64, f64)]],
    clip_y0: f64,
    clip_y1: f64,
) -> Vec<ScanEdge> {
    let cap: usize = rings.iter().map(|r| r.len()).sum();
    let mut edges = Vec::with_capacity(cap);
    for &points in rings {
        let count = points.len();
        if count == 0 {
            continue;
        }
        let mut j = count - 1;
        for i in 0..count {
            let (xi, yi) = points[i];
            let (xj, yj) = points[j];
            if yi != yj {
                let (y_min, y_max, dir) = if yj > yi { (yi, yj, 1) } else { (yj, yi, -1) };
                if y_max > clip_y0 && y_min < clip_y1 {
                    edges.push(ScanEdge {
                        y_min,
                        y_max,
                        xi,
                        yi,
                        dx: xj - xi,
                        dy: yj - yi,
                        dir,
                    });
                }
            }
            j = i;
        }
    }
    edges.sort_unstable_by(|a, b| a.y_min.total_cmp(&b.y_min));
    edges
}

/// **★ `polygon_coverage_clipped` 的参数化实现 ✗ ★**（**第 676 轮 ✓）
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
    let offs: Vec<f64> = (0..ss)
        .map(|i| (f64::from(i) + 0.5) / f64::from(ss))
        .collect();
    let (wu, hu) = (width as usize, height as usize);
    let mut data = vec![0.0f32; wu * hu];
    if slow {
        let mut rows: Vec<Vec<Vec<f64>>> = Vec::with_capacity(hu);
        for py in 0..height {
            let mut per_sy = Vec::with_capacity(ss as usize);
            for sy in 0..ss {
                let y = y0 as f64 + py as f64 + offs[sy as usize];
                per_sy.push(edge_thresholds_at(y, points));
            }
            rows.push(per_sy);
        }
        for py in 0..hu {
            let row = &mut data[py * wu..(py + 1) * wu];
            for (px, slot) in row.iter_mut().enumerate() {
                let mut hits = 0.0f32;
                for thresholds in &rows[py] {
                    for &off_x in &offs {
                        let x = x0 as f64 + px as f64 + off_x;
                        if inside_from_thresholds(x, thresholds) {
                            hits += 1.0;
                        }
                    }
                }
                *slot = hits / samples;
            }
        }
    } else {
        let ss_f = ss as f32;
        let x0_f = x0 as f64;
        let y0_f = y0 as f64;
        let y1_f = y1 as f64;
        let offs_ref = offs.as_slice();
        let edges = build_scan_edges_from_rings(&[points], y0_f, y1_f);
        let edges_ref = edges.as_slice();
        let render_band = |py_start: usize, band: &mut [f32]| {
            let mut thresholds: Vec<f64> = Vec::with_capacity(32);
            let mut active: Vec<ScanEdge> = Vec::with_capacity(32);
            let first_y = y0_f + py_start as f64 + offs_ref[0];
            let mut next_edge = edges_ref.partition_point(|e| e.y_min <= first_y);
            for e in &edges_ref[..next_edge] {
                if e.y_max > first_y {
                    active.push(*e);
                }
            }
            for (ry_idx, row) in band.chunks_exact_mut(wu).enumerate() {
                let py = py_start + ry_idx;
                let row_y = y0_f + py as f64;
                for &off_y in offs_ref {
                    let y = row_y + off_y;
                    while next_edge < edges_ref.len() && edges_ref[next_edge].y_min <= y {
                        let e = edges_ref[next_edge];
                        if e.y_max > y {
                            active.push(e);
                        }
                        next_edge += 1;
                    }
                    active.retain(|e| e.y_max > y);
                    thresholds.clear();
                    for e in &active {
                        let t = (y - e.yi) / e.dy;
                        thresholds.push(e.xi + t * e.dx);
                    }
                    thresholds.sort_unstable_by(|a, b| {
                        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
                    });
                    let tlen = thresholds.len();
                    if tlen == 0 {
                        continue;
                    }
                    let mut idx = thresholds.partition_point(|t| *t <= x0_f);
                    let mut px = 0usize;
                    while px < wu {
                        let lo = x0_f + px as f64;
                        while idx < tlen && thresholds[idx] <= lo {
                            idx += 1;
                        }
                        let hi = lo + 1.0;
                        if idx < tlen && thresholds[idx] <= hi {
                            let mut sub_idx = idx;
                            let mut h = 0.0f32;
                            for &off_x in offs_ref {
                                let x = lo + off_x;
                                while sub_idx < tlen && thresholds[sub_idx] <= x {
                                    sub_idx += 1;
                                }
                                if (tlen - sub_idx) & 1 == 1 {
                                    h += 1.0;
                                }
                            }
                            row[px] += h;
                            px += 1;
                        } else {
                            let inside = (tlen - idx) & 1 == 1;
                            let run_end = if idx < tlen {
                                ((thresholds[idx] - x0_f).floor() as i64)
                                    .clamp(px as i64 + 1, wu as i64)
                                    as usize
                            } else {
                                wu
                            };
                            if inside {
                                for v in &mut row[px..run_end] {
                                    *v += ss_f;
                                }
                            }
                            px = run_end;
                        }
                    }
                }
                crate::simd::scale_in_place(row, 1.0 / samples);
            }
        };

        #[allow(unused_mut, unused_assignments)]
        let mut did_parallel = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            did_parallel = {
                let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                if workers > 1 && wu * hu >= crate::rows::PARALLEL_MIN_PIXELS {
                    let bands = crate::rows::split_bands(height, workers);
                    if bands.len() > 1 {
                        let mut rest = data.as_mut_slice();
                        let mut jobs = Vec::with_capacity(bands.len());
                        for &(y_off, band_rows) in &bands {
                            let (head, tail) = rest.split_at_mut(band_rows as usize * wu);
                            jobs.push((y_off as usize, head));
                            rest = tail;
                        }
                        let work_ref = &render_band;
                        std::thread::scope(|scope| {
                            for (y_off, band) in jobs {
                                scope.spawn(move || work_ref(y_off, band));
                            }
                        });
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
        }
        if !did_parallel {
            render_band(0, &mut data);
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

fn edge_thresholds_at_into(y: f64, points: &[(f64, f64)], out: &mut Vec<f64>) {
    out.clear();
    let count = points.len();
    if count == 0 {
        return;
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
    out.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
}

fn edge_thresholds_at(y: f64, points: &[(f64, f64)]) -> Vec<f64> {
    let mut out = Vec::new();
    edge_thresholds_at_into(y, points, &mut out);
    out
}

fn inside_from_thresholds(x: f64, thresholds: &[f64]) -> bool {
    let first_greater = thresholds.partition_point(|t| *t <= x);
    (thresholds.len() - first_greater) % 2 == 1
}

/// 多环覆盖率（path 形状填充专用，曲线/路径一期 §4.4）。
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
    let ss_f = ss as f32;
    let samples = (ss * ss) as f32;
    let offs: Vec<f64> = (0..ss)
        .map(|i| (f64::from(i) + 0.5) / f64::from(ss))
        .collect();
    let (wu, hu) = (width as usize, height as usize);
    let mut data = vec![0.0f32; wu * hu];
    let x0_f = x0 as f64;
    let y0_f = y0 as f64;
    let y1_f = y1 as f64;
    let offs_ref = offs.as_slice();
    let is_even_odd = matches!(rule, crate::path::FillRule::EvenOdd);
    let edges = build_scan_edges_from_rings(rings, y0_f, y1_f);
    let edges_ref = edges.as_slice();

    let render_band = |py_start: usize, band: &mut [f32]| {
        let mut thresholds: Vec<(f64, i32)> = Vec::with_capacity(64);
        let mut active: Vec<ScanEdge> = Vec::with_capacity(64);
        let first_y = y0_f + py_start as f64 + offs_ref[0];
        let mut next_edge = edges_ref.partition_point(|e| e.y_min <= first_y);
        for e in &edges_ref[..next_edge] {
            if e.y_max > first_y {
                active.push(*e);
            }
        }
        for (ry_idx, row) in band.chunks_exact_mut(wu).enumerate() {
            let py = py_start + ry_idx;
            let row_y = y0_f + py as f64;
            for &off_y in offs_ref {
                let y = row_y + off_y;
                while next_edge < edges_ref.len() && edges_ref[next_edge].y_min <= y {
                    let e = edges_ref[next_edge];
                    if e.y_max > y {
                        active.push(e);
                    }
                    next_edge += 1;
                }
                active.retain(|e| e.y_max > y);
                thresholds.clear();
                for e in &active {
                    let t = (y - e.yi) / e.dy;
                    thresholds.push((e.xi + t * e.dx, e.dir));
                }
                thresholds.sort_unstable_by(|a, b| {
                    a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)
                });
                let tlen = thresholds.len();
                if tlen == 0 {
                    continue;
                }
                let mut idx = thresholds.partition_point(|t| t.0 <= x0_f);
                let mut winding: i32 = if is_even_odd {
                    0
                } else {
                    thresholds[idx..].iter().map(|t| t.1).sum()
                };
                let mut px = 0usize;
                while px < wu {
                    let lo = x0_f + px as f64;
                    while idx < tlen && thresholds[idx].0 <= lo {
                        winding -= thresholds[idx].1;
                        idx += 1;
                    }
                    let hi = lo + 1.0;
                    if idx < tlen && thresholds[idx].0 <= hi {
                        let mut sub_idx = idx;
                        let mut sub_w = winding;
                        let mut h = 0.0f32;
                        for &off_x in offs_ref {
                            let x = lo + off_x;
                            while sub_idx < tlen && thresholds[sub_idx].0 <= x {
                                sub_w -= thresholds[sub_idx].1;
                                sub_idx += 1;
                            }
                            let inside = if is_even_odd {
                                (tlen - sub_idx) & 1 == 1
                            } else {
                                sub_w != 0
                            };
                            if inside {
                                h += 1.0;
                            }
                        }
                        row[px] += h;
                        px += 1;
                    } else {
                        let inside = if is_even_odd {
                            (tlen - idx) & 1 == 1
                        } else {
                            winding != 0
                        };
                        let run_end = if idx < tlen {
                            ((thresholds[idx].0 - x0_f).floor() as i64)
                                .clamp(px as i64 + 1, wu as i64)
                                as usize
                        } else {
                            wu
                        };
                        if inside {
                            for v in &mut row[px..run_end] {
                                *v += ss_f;
                            }
                        }
                        px = run_end;
                    }
                }
            }
            crate::simd::scale_in_place(row, 1.0 / samples);
        }
    };

    #[allow(unused_mut, unused_assignments)]
    let mut did_parallel = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        did_parallel = {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && wu * hu >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(height, workers);
                if bands.len() > 1 {
                    let mut rest = data.as_mut_slice();
                    let mut jobs = Vec::with_capacity(bands.len());
                    for &(y_off, band_rows) in &bands {
                        let (head, tail) = rest.split_at_mut(band_rows as usize * wu);
                        jobs.push((y_off as usize, head));
                        rest = tail;
                    }
                    let work_ref = &render_band;
                    std::thread::scope(|scope| {
                        for (y_off, band) in jobs {
                            scope.spawn(move || work_ref(y_off, band));
                        }
                    });
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
    }
    if !did_parallel {
        render_band(0, &mut data);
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

/// 仅对新增尾段 `tail`（须以「上一帧最后一个点」开头）从游标处继续采样：
/// 与把整条点列喂给 [`dashed_line_from`] 执行完全相同的浮点加法序列（逐 bit 一致），复杂度为 `O(tail.len())`。
pub fn dashed_line_from_tail(
    tail: &[(f64, f64, f64)],
    dash: Option<f64>,
    cursor: &mut StrokeCursor,
) -> Vec<(f64, f64, f64)> {
    let mut stamps = Vec::new();
    if tail.is_empty() {
        return stamps;
    }
    let spacing = cursor.spacing;
    if cursor.stamp_index == 0 && cursor.consumed_arc <= 0.0 {
        let first = tail[0];
        if dash.map(|d| (0.0f64 % (d * 2.0)) < d).unwrap_or(true) {
            stamps.push(first);
            cursor.stamp_index += 1;
        }
    }
    let mut arc = cursor.consumed_arc;
    for window in tail.windows(2) {
        let (x0, y0, p0) = window[0];
        let (x1, y1, p1) = window[1];
        let segment = (((x1 - x0) * (x1 - x0)) + ((y1 - y0) * (y1 - y0))).sqrt();
        if segment <= f64::EPSILON {
            continue;
        }
        let segment_end = arc + segment;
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
    }
    cursor.consumed_arc = arc;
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

#[inline]
fn clip_segment_to_aabb(
    (x0, y0): (f64, f64),
    (x1, y1): (f64, f64),
    (min_x, min_y): (f64, f64),
    (max_x, max_y): (f64, f64),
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
    if t0 <= t1 {
        Some((t0, t1))
    } else {
        None
    }
}

/// Same exact sampling & phase as [`dashed_line`], but clips segments against AABB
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
        let inside_aabb = x0 >= min_x
            && x0 <= max_x
            && x1 >= min_x
            && x1 <= max_x
            && y0 >= min_y
            && y0 <= max_y
            && y1 >= min_y
            && y1 <= max_y;
        let (t_enter, t_exit) = if inside_aabb {
            (0.0, 1.0)
        } else if let Some(clipped) =
            clip_segment_to_aabb((x0, y0), (x1, y1), (min_x, min_y), (max_x, max_y))
        {
            clipped
        } else {
            if let Some(d) = dash {
                while next_at <= seg_end {
                    if (next_at % (d * 2.0)) < d {
                        total += 1;
                    }
                    next_at += spacing;
                }
            } else {
                let steps = ((seg_end - next_at) / spacing).floor() as usize + 1;
                total += steps;
                next_at += steps as f64 * spacing;
            }
            arc += segment;
            continue;
        };
        let enter_arc = arc + t_enter * segment - 1e-9;
        let exit_arc = (arc + t_exit * segment + 1e-9).min(seg_end);
        if next_at < enter_arc {
            if let Some(d) = dash {
                while next_at < enter_arc {
                    if (next_at % (d * 2.0)) < d {
                        total += 1;
                    }
                    next_at += spacing;
                }
            } else {
                let skip = ((enter_arc - next_at) / spacing).floor() as usize;
                total += skip;
                next_at += skip as f64 * spacing;
            }
        }
        let inv_seg = 1.0 / segment;
        let dp = p1 - p0;
        if let Some(d) = dash {
            let period = d * 2.0;
            while next_at <= exit_arc {
                if (next_at % period) < d {
                    total += 1;
                    let t = ((next_at - arc) * inv_seg).clamp(0.0, 1.0);
                    let px = x0 + dx * t;
                    let py = y0 + dy * t;
                    if inside_aabb || (px >= min_x && px <= max_x && py >= min_y && py <= max_y) {
                        stamps.push((px, py, p0 + dp * t));
                    }
                }
                next_at += spacing;
            }
        } else if inside_aabb {
            while next_at <= exit_arc {
                total += 1;
                let t = ((next_at - arc) * inv_seg).clamp(0.0, 1.0);
                stamps.push((x0 + dx * t, y0 + dy * t, p0 + dp * t));
                next_at += spacing;
            }
        } else {
            while next_at <= exit_arc {
                total += 1;
                let t = ((next_at - arc) * inv_seg).clamp(0.0, 1.0);
                let px = x0 + dx * t;
                let py = y0 + dy * t;
                if px >= min_x && px <= max_x && py >= min_y && py <= max_y {
                    stamps.push((px, py, p0 + dp * t));
                }
                next_at += spacing;
            }
        }
        if next_at <= seg_end {
            if let Some(d) = dash {
                while next_at <= seg_end {
                    if (next_at % (d * 2.0)) < d {
                        total += 1;
                    }
                    next_at += spacing;
                }
            } else {
                let skip = ((seg_end - next_at) / spacing).floor() as usize + 1;
                total += skip;
                next_at += skip as f64 * spacing;
            }
        }
        arc += segment;
    }
    (stamps, total)
}

/// 直接从 `&[StrokePoint]` 裁剪采样并写入可复用 `stamps` 缓冲（零中间 `Vec` 分配）。
#[allow(clippy::too_many_arguments)]
pub fn dashed_line_clipped_points_into(
    points: &[crate::brush::StrokePoint],
    spacing: f64,
    dash: Option<f64>,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    stamps: &mut Vec<(f64, f64, f64)>,
) -> usize {
    stamps.clear();
    let mut total = 0usize;
    if points.is_empty() {
        return 0;
    }
    let spacing = spacing.max(0.05);
    let first = points[0];
    if dash.map(|d| (0.0f64 % (d * 2.0)) < d).unwrap_or(true) {
        total += 1;
        if first.x >= min_x && first.x <= max_x && first.y >= min_y && first.y <= max_y {
            stamps.push((first.x, first.y, first.pressure));
        }
    }
    let mut next_at = spacing;
    let mut arc = 0.0f64;
    for window in points.windows(2) {
        let a = window[0];
        let b = window[1];
        let (x0, y0, p0) = (a.x, a.y, a.pressure);
        let (x1, y1, p1) = (b.x, b.y, b.pressure);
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
            clip_segment_to_aabb((x0, y0), (x1, y1), (min_x, min_y), (max_x, max_y))
        else {
            if let Some(d) = dash {
                while next_at <= seg_end {
                    if (next_at % (d * 2.0)) < d {
                        total += 1;
                    }
                    next_at += spacing;
                }
            } else {
                let steps = ((seg_end - next_at) / spacing).floor() as usize + 1;
                total += steps;
                next_at += steps as f64 * spacing;
            }
            arc += segment;
            continue;
        };
        let enter_arc = arc + t_enter * segment - 1e-9;
        let exit_arc = (arc + t_exit * segment + 1e-9).min(seg_end);
        if next_at < enter_arc {
            if let Some(d) = dash {
                while next_at < enter_arc {
                    if (next_at % (d * 2.0)) < d {
                        total += 1;
                    }
                    next_at += spacing;
                }
            } else {
                let skip = ((enter_arc - next_at) / spacing).floor() as usize;
                total += skip;
                next_at += skip as f64 * spacing;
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
        if next_at <= seg_end {
            if let Some(d) = dash {
                while next_at <= seg_end {
                    if (next_at % (d * 2.0)) < d {
                        total += 1;
                    }
                    next_at += spacing;
                }
            } else {
                let skip = ((seg_end - next_at) / spacing).floor() as usize + 1;
                total += skip;
                next_at += skip as f64 * spacing;
            }
        }
        arc += segment;
    }
    total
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

        let half = rect_coverage(Bbox::new(0.5, 0.0, 1.0, 1.0));
        assert_eq!(half.at(0, 0), 0.5);
        assert_eq!(half.at(1, 0), 0.5);
    }

    #[test]
    fn rect_coverage_clips_outside_pixels() {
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
        assert!(coverage.at(4, 4) > 0.9);
        assert_eq!(coverage.at(0, 0), 0.0);
        assert_eq!(coverage.at(7, 7), 0.0);
        let total: f32 = coverage.data.iter().sum();
        assert!((total - 50.27).abs() < 1.5, "total={total}");
    }

    #[test]
    fn polygon_coverage_matches_area() {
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
        assert_eq!(outer.at_doc(1.0, 1.0), 1.0, "外框内");
        assert_eq!(outer.at_doc(5.0, 5.0), 1.0, "外框内（中心）");
        assert_eq!(inner.at_doc(5.0, 5.0), 1.0, "内框覆盖中心");
        assert_eq!(inner.at_doc(1.0, 1.0), 0.0, "内框之外");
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

    const COLUMN_STRIP: usize = 32;
    let process_band_with_scratch = |y0: usize,
                                     y1: usize,
                                     out_band: &mut [f32],
                                     cur: &mut Vec<f32>,
                                     tmp: &mut Vec<f32>,
                                     h_prefix: &mut Vec<f64>,
                                     v_prefix: &mut Vec<f64>| {
        let src_y0 = y0.saturating_sub(halo);
        let src_y1 = (y1 + halo).min(height);
        let bh = src_y1 - src_y0;
        let len = bh * width;
        if cur.len() < len {
            cur.resize(len, 0.0);
        }
        if tmp.len() < len {
            tmp.resize(len, 0.0);
        }
        if h_prefix.len() < width + 1 {
            h_prefix.resize(width + 1, 0.0);
        }
        let v_need = (bh + 1) * COLUMN_STRIP;
        if v_prefix.len() < v_need {
            v_prefix.resize(v_need, 0.0);
        }
        cur[..len].copy_from_slice(&data[src_y0 * width..src_y1 * width]);
        for _ in 0..2 {
            box_blur_horizontal(
                &cur[..len],
                &mut tmp[..len],
                width,
                bh,
                radius,
                &mut h_prefix[..width + 1],
            );
            box_blur_vertical(
                &tmp[..len],
                &mut cur[..len],
                width,
                bh,
                radius,
                &mut v_prefix[..v_need],
            );
        }
        let skip = (y0 - src_y0) * width;
        out_band.copy_from_slice(&cur[skip..skip + (y1 - y0) * width]);
    };

    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && width * height >= crate::rows::PARALLEL_MIN_PIXELS {
            let bands = crate::rows::split_bands(height as u32, workers);
            if bands.len() > 1 {
                let mut rest = out.as_mut_slice();
                let mut jobs = Vec::with_capacity(bands.len());
                for &(y_off, rows) in &bands {
                    let y0 = y_off as usize;
                    let y1 = y0 + rows as usize;
                    let (head, tail) = rest.split_at_mut(rows as usize * width);
                    jobs.push((y0, y1, head));
                    rest = tail;
                }
                let work_ref = &process_band_with_scratch;
                std::thread::scope(|scope| {
                    for (y0, y1, band_slice) in jobs {
                        scope.spawn(move || {
                            let mut cur = Vec::new();
                            let mut tmp = Vec::new();
                            let mut h_prefix = Vec::new();
                            let mut v_prefix = Vec::new();
                            work_ref(
                                y0,
                                y1,
                                band_slice,
                                &mut cur,
                                &mut tmp,
                                &mut h_prefix,
                                &mut v_prefix,
                            );
                        });
                    }
                });
                return out;
            }
        }
    }

    let mut cur = Vec::new();
    let mut tmp = Vec::new();
    let mut h_prefix = Vec::new();
    let mut v_prefix = Vec::new();
    let mut y0 = 0usize;
    while y0 < height {
        let y1 = (y0 + band_rows).min(height);
        process_band_with_scratch(
            y0,
            y1,
            &mut out[y0 * width..y1 * width],
            &mut cur,
            &mut tmp,
            &mut h_prefix,
            &mut v_prefix,
        );
        y0 = y1;
    }
    out
}

fn box_blur_horizontal(
    src: &[f32],
    dst: &mut [f32],
    width: usize,
    height: usize,
    radius: usize,
    prefix: &mut [f64],
) {
    let inv = 1.0 / (2 * radius + 1) as f64;
    let inner_lo = radius.min(width);
    let inner_hi = width.saturating_sub(radius).max(inner_lo);
    let span = 2 * radius + 1;
    for y in 0..height {
        let row = &src[y * width..y * width + width];
        prefix[0] = 0.0;
        let mut sum = 0.0f64;
        for (slot, value) in prefix[1..=width].iter_mut().zip(row) {
            sum += f64::from(*value);
            *slot = sum;
        }
        let out = &mut dst[y * width..y * width + width];
        for (x, slot) in out[..inner_lo].iter_mut().enumerate() {
            let hi = (x + radius + 1).min(width);
            *slot = (prefix[hi] * inv) as f32;
        }
        if inner_lo < inner_hi {
            let len = inner_hi - inner_lo;
            crate::simd::box_blur_diff_f64_to_f32(
                &prefix[span..span + len],
                &prefix[..len],
                &mut out[inner_lo..inner_hi],
                inv,
            );
        }
        for (i, slot) in out[inner_hi..].iter_mut().enumerate() {
            let x = inner_hi + i;
            let lo = x.saturating_sub(radius);
            *slot = ((prefix[width] - prefix[lo]) * inv) as f32;
        }
    }
}

fn box_blur_vertical(
    src: &[f32],
    dst: &mut [f32],
    width: usize,
    height: usize,
    radius: usize,
    prefix: &mut [f64],
) {
    /// 每个分条的列数 ✓（32 列 × 8 字节 = 256 字节/行 ✓）。
    const COLUMN_STRIP: usize = 32;
    let inv = 1.0 / (2 * radius + 1) as f64;
    let mut x0 = 0usize;
    while x0 < width {
        let bw = COLUMN_STRIP.min(width - x0);
        prefix[..bw].fill(0.0);
        for y in 0..height {
            let row = &src[y * width + x0..y * width + x0 + bw];
            let (before, after) = prefix.split_at_mut((y + 1) * bw);
            let previous = &before[y * bw..y * bw + bw];
            let current = &mut after[..bw];
            crate::simd::box_blur_vert_accum_f64(previous, row, current);
        }
        for y in 0..height {
            let lo = y.saturating_sub(radius);
            let hi = (y + radius + 1).min(height);
            let high = &prefix[hi * bw..hi * bw + bw];
            let low = &prefix[lo * bw..lo * bw + bw];
            let out = &mut dst[y * width + x0..y * width + x0 + bw];
            crate::simd::box_blur_diff_f64_to_f32(high, low, out, inv);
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
pub fn feather_coverage(cov: &Coverage, radius_px: f64) -> Coverage {
    // 写成 is_nan() || <= 0.0 而不写 !(x > 0.0)：后者触发 clippy::neg_cmp_op_on_partial_ord，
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
