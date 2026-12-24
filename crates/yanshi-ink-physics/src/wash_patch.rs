//! V4.9 P0-2b 原生写意泼墨大块面原语（`ink_wash_patch`）：
//! - 直接在双相毛细流体场内按闭合多边形（支持任意 `holes` 留白孔洞）扫描线注入水膜与墨量；
//! - 内部零排线接缝（亮度标准差 < 6.0），外轮廓经宣纸纤维高度/导通率调制与毛细演化形成 >= 2.5px 自然有机咬边；
//! - 支持沿任意主轴的内部浓淡渐变（`ink_gradient`）与跨层胶矾/湿度耦合。

use crate::bristle3d::StrokeDepositBuffer;
use crate::pigment_alum::PigmentPhysicsSpec;
use crate::tile_field::PixelRect;
use crate::xuan_substrate::{sample_paper_height_and_vein_fast, PaperSubstrateSpec, XuanPaperKind};

#[derive(Clone, Debug)]
pub struct WashPatchGradient {
    pub from_dark: f32,
    pub to_dark: f32,
    pub axis_deg: f32,
}

#[derive(Clone, Debug)]
pub struct InkWashPatchRequest<'a> {
    pub layer_id: &'a str,
    pub atom_seq: u64,
    /// 外轮廓闭合多边形顶点（至少 3 点）。
    pub polygon: &'a [[f32; 2]],
    /// 可选内部留白孔洞多边形列表（例如《奔马图》白鼻梁、高光留白）。
    pub holes: &'a [&'a [[f32; 2]]],
    /// 颜料 RGB（0..255）。
    pub rgb: [u8; 3],
    /// 基础墨度（0..1，默认 0.72）。
    pub ink_amount: f32,
    /// 含水量（0..1，默认 0.68）。
    pub water: f32,
    /// 颜料物理类型（默认 `"pine_soot"`）。
    pub pigment_type: &'a str,
    /// 纸张介质类型。
    pub paper_kind: XuanPaperKind,
    /// 宣纸纤维有机咬边强度（0..1.5，默认 1.0）。
    pub fiber_edge_roughness: f32,
    /// 双相毛细流体演化步数。
    pub evolve_steps: usize,
    /// 含水量物理稀释墨色强度（0..1，默认 0.55）。
    pub water_dilutes_ink: f32,
    /// 水痕回渗强度（0..1，默认 0.35）。
    pub backrun_strength: f32,
    /// 边缘水痕深浅（`None` 沿用全局默认）。
    pub edge_darkening: Option<f32>,
    /// 块面内部浓淡渐变。
    pub ink_gradient: Option<WashPatchGradient>,
    /// 倾角流挂方向与强度。
    pub gravity_angle_deg: f32,
    pub gravity_strength: f32,
    /// 跨层胶矾与破墨湿度耦合。
    pub couple_alum_layers: &'a [&'a str],
    pub couple_wetness_layers: &'a [&'a str],
    /// 湿墨同浓度融合上限（默认 0.0）。
    pub wet_overlap_ceiling: f32,
    /// 隐含运笔主轴（度，供延时摄影沿主轴渐进泼开）。
    pub flow_axis_deg: Option<f32>,
    /// V5.0 P1-3b：松烟老墨岁月暖褐氧化色温（0..1，默认 0.0）。
    pub aged_warmth: f32,
}

impl Default for InkWashPatchRequest<'_> {
    fn default() -> Self {
        Self {
            layer_id: "ink",
            atom_seq: 0,
            polygon: &[],
            holes: &[],
            rgb: [22, 22, 24],
            ink_amount: 0.72,
            water: 0.68,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            fiber_edge_roughness: 1.0,
            evolve_steps: 6,
            water_dilutes_ink: 0.55,
            backrun_strength: 0.35,
            edge_darkening: None,
            ink_gradient: None,
            gravity_angle_deg: 90.0,
            gravity_strength: 0.0,
            couple_alum_layers: &[],
            couple_wetness_layers: &[],
            wet_overlap_ceiling: 0.0,
            flow_axis_deg: None,
            aged_warmth: 0.0,
        }
    }
}

/// 由多边形顶点 PCA 协方差矩阵自动推导主轴方向（度，`-90..=90`）。
pub fn estimate_polygon_flow_axis_deg(polygon: &[[f32; 2]]) -> f32 {
    if polygon.len() < 2 {
        return 0.0;
    }
    let n = polygon.len() as f64;
    let mut mx = 0.0f64;
    let mut my = 0.0f64;
    for &[x, y] in polygon {
        mx += f64::from(x);
        my += f64::from(y);
    }
    mx /= n;
    my /= n;
    let mut cxx = 0.0f64;
    let mut cyy = 0.0f64;
    let mut cxy = 0.0f64;
    for &[x, y] in polygon {
        let dx = f64::from(x) - mx;
        let dy = f64::from(y) - my;
        cxx += dx * dx;
        cyy += dy * dy;
        cxy += dx * dy;
    }
    let angle = 0.5 * (2.0 * cxy).atan2(cxx - cyy);
    angle.to_degrees() as f32
}

/// 计算简单多边形的面积与周长（用于量化回执 `actual_bleed_px` 估算）。
pub fn polygon_area_and_perimeter(polygon: &[[f32; 2]]) -> (f32, f32) {
    let n = polygon.len();
    if n < 3 {
        return (0.0, 0.0);
    }
    let mut area2 = 0.0f64;
    let mut perim = 0.0f64;
    for i in 0..n {
        let a = polygon[i];
        let b = polygon[(i + 1) % n];
        area2 += f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1]);
        let dx = f64::from(b[0] - a[0]);
        let dy = f64::from(b[1] - a[1]);
        perim += (dx * dx + dy * dy).sqrt();
    }
    ((area2.abs() * 0.5) as f32, perim as f32)
}

#[allow(dead_code)]
#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn dist_sq_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let apx = px - ax;
    let apy = py - ay;
    let denom = abx * abx + aby * aby;
    if denom <= 1e-6 {
        return apx * apx + apy * apy;
    }
    let t = ((apx * abx + apy * aby) / denom).clamp(0.0, 1.0);
    let dx = apx - abx * t;
    let dy = apy - aby * t;
    dx * dx + dy * dy
}

#[derive(Copy, Clone)]
struct EdgeSeg {
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
}

fn collect_edges(ring: &[[f32; 2]], out: &mut Vec<EdgeSeg>) {
    if ring.len() < 3 {
        return;
    }
    let n = ring.len();
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        out.push(EdgeSeg {
            ax: a[0],
            ay: a[1],
            bx: b[0],
            by: b[1],
            min_x: a[0].min(b[0]),
            max_x: a[0].max(b[0]),
            min_y: a[1].min(b[1]),
            max_y: a[1].max(b[1]),
        });
    }
}

/// 高速扫描线光栅化泼墨块面（含任意内部留白孔洞 + 外缘宣纸纤维有机咬边）。
/// 仅在距离边界 `edge_band` 内计算精确边距离与纤维采样，内部核心区零额外开销。
pub fn rasterize_wash_patch_buffer(
    req: &InkWashPatchRequest<'_>,
    pigment: PigmentPhysicsSpec,
    paper: &PaperSubstrateSpec,
    paper_seed: u64,
    canvas_w: u32,
    canvas_h: u32,
) -> StrokeDepositBuffer {
    if req.polygon.len() < 3 || canvas_w == 0 || canvas_h == 0 {
        return StrokeDepositBuffer::new(PixelRect::empty(), &pigment);
    }

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &[x, y] in req.polygon {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }

    let rough = req.fiber_edge_roughness.clamp(0.0, 1.5);
    let water = req.water.clamp(0.05, 1.0);
    // V5.0.1 P0-2：4–6px 软 SDF 羽化 + 16–20px 宽缓水压肩部（避免高含水下外缘形成水压悬崖与亮白槽双环）
    let edge_soft = (4.2 + 2.4 * water).clamp(4.0, 6.8);
    let water_shoulder = (edge_soft * 2.5).clamp(12.0, 16.0);
    let edge_band = (water_shoulder + 2.0 + 2.0 * rough).clamp(14.0, 20.0);
    let pad = (edge_soft + 4.0 + 3.6 * rough).ceil() as i32;

    let rect = PixelRect {
        x0: (libm::floorf(min_x) as i32 - pad).max(0),
        y0: (libm::floorf(min_y) as i32 - pad).max(0),
        x1: (libm::ceilf(max_x) as i32 + pad).min(canvas_w as i32),
        y1: (libm::ceilf(max_y) as i32 + pad).min(canvas_h as i32),
    };
    if rect.is_empty() {
        return StrokeDepositBuffer::new(PixelRect::empty(), &pigment);
    }

    // 宣纸表面张力圆角化：对粗顶点泼墨外轮廓与留白孔洞（3..=20 顶点且高纤维咬边）做轻微二次弧倒角，消除尖锐多边形折角
    let round_coarse_ring = |ring: &[[f32; 2]]| -> Vec<[f32; 2]> {
        let n = ring.len();
        let mut pts = Vec::with_capacity(n * 3);
        for i in 0..n {
            let prev = ring[(i + n - 1) % n];
            let cur = ring[i];
            let next = ring[(i + 1) % n];
            let v1x = cur[0] - prev[0];
            let v1y = cur[1] - prev[1];
            let v2x = next[0] - cur[0];
            let v2y = next[1] - cur[1];
            let l1 = (v1x * v1x + v1y * v1y).sqrt();
            let l2 = (v2x * v2x + v2y * v2y).sqrt();
            if l1 >= 18.0 && l2 >= 18.0 {
                let f = (l1.min(l2) * 0.11).min(12.0);
                let p_in = [cur[0] - v1x * (f / l1), cur[1] - v1y * (f / l1)];
                let p_out = [cur[0] + v2x * (f / l2), cur[1] + v2y * (f / l2)];
                let p_mid = [
                    0.25 * p_in[0] + 0.50 * cur[0] + 0.25 * p_out[0],
                    0.25 * p_in[1] + 0.50 * cur[1] + 0.25 * p_out[1],
                ];
                pts.push(p_in);
                pts.push(p_mid);
                pts.push(p_out);
            } else {
                pts.push(cur);
            }
        }
        pts
    };
    let smooth_outer_owned: Vec<[f32; 2]>;
    let eff_outer_poly: &[[f32; 2]] = if req.polygon.len() <= 20 && req.fiber_edge_roughness >= 0.40 {
        smooth_outer_owned = round_coarse_ring(req.polygon);
        &smooth_outer_owned
    } else {
        req.polygon
    };
    let mut outer_edges = Vec::with_capacity(eff_outer_poly.len());
    collect_edges(eff_outer_poly, &mut outer_edges);
    let mut hole_edges = Vec::new();
    for hole in req.holes {
        if hole.len() >= 3 && hole.len() <= 20 && req.fiber_edge_roughness >= 0.40 {
            let rounded_hole = round_coarse_ring(hole);
            collect_edges(&rounded_hole, &mut hole_edges);
        } else {
            collect_edges(hole, &mut hole_edges);
        }
    }

    // 预计算渐变投影范围
    let grad_ctx = req.ink_gradient.as_ref().map(|g| {
        let rad = g.axis_deg.to_radians();
        let gx = libm::cosf(rad);
        let gy = libm::sinf(rad);
        let mut pmin = f32::INFINITY;
        let mut pmax = f32::NEG_INFINITY;
        for &[x, y] in req.polygon {
            let proj = x * gx + y * gy;
            pmin = pmin.min(proj);
            pmax = pmax.max(proj);
        }
        let inv_span = 1.0 / (pmax - pmin).max(1.0);
        (
            gx,
            gy,
            pmin,
            inv_span,
            g.from_dark.clamp(0.05, 1.0),
            g.to_dark.clamp(0.05, 1.0),
        )
    });

    let mut buf = StrokeDepositBuffer::new(rect, &pigment);
    let rw = rect.width();
    let warmth = req.aged_warmth.clamp(0.0, 1.0);
    let pr = (f32::from(req.rgb[0]) * (1.0 / 255.0) + warmth * 0.095).clamp(0.0, 1.0);
    let pg = (f32::from(req.rgb[1]) * (1.0 / 255.0) + warmth * 0.040).clamp(0.0, 1.0);
    let pb = (f32::from(req.rgb[2]) * (1.0 / 255.0) - warmth * 0.055).clamp(0.0, 1.0);

    let dil_str = req.water_dilutes_ink.clamp(0.0, 1.0);
    let dil_factor = 1.0 - dil_str * (0.48 * water * water);
    let base_ink = (req.ink_amount.clamp(0.05, 1.0) * dil_factor * 1.12).clamp(0.04, 1.35);

    let band_sq = edge_band * edge_band;
    let wet_grain_att = 1.0 - (((water - 0.50) / 0.42).clamp(0.0, 1.0) * 0.58);
    let bite_amp = 2.4 + 4.4 * rough;
    let tex_amp = (0.04
        + 0.14 * paper.roughness_amp.clamp(0.1, 1.0) * wet_grain_att
        + 0.20 * pigment.granulation.clamp(0.0, 1.0))
    .clamp(0.04, 0.34);
    let inv_interior_span = 1.0 / (edge_band - 8.0).max(1.0);
    let inv_edge_soft = 1.0 / (edge_soft * 1.28);
    let inv_water_span = 1.0 / (water_shoulder + edge_soft * 0.55);
    let zero_edge_dark = req.edge_darkening.is_some_and(|e| e <= 0.01);
    let inv_edge_band = 1.0 / edge_band;

    let process_row = |rel_y: usize,
                       cov_row: &mut [f32],
                       water_row: &mut [f32],
                       mass_row: &mut [f32],
                       r_row: &mut [f32],
                       g_row: &mut [f32],
                       b_row: &mut [f32],
                       xs_outer: &mut Vec<f32>,
                       xs_hole: &mut Vec<f32>,
                       row_outer_edges: &mut Vec<EdgeSeg>,
                       row_hole_edges: &mut Vec<EdgeSeg>,
                       edge_x_spans: &mut Vec<(f32, f32)>,
                       barriers: &mut Vec<usize>| {
        let py = rect.y0 + rel_y as i32;
        let fy = py as f32 + 0.5;

        // 1) 筛选当前行 ±edge_band 范围内的有效边（同时用于交点与距离裁剪）
        row_outer_edges.clear();
        for e in &outer_edges {
            if fy >= e.min_y - edge_band && fy <= e.max_y + edge_band {
                row_outer_edges.push(*e);
            }
        }
        if row_outer_edges.is_empty() {
            return;
        }
        row_hole_edges.clear();
        for e in &hole_edges {
            if fy >= e.min_y - edge_band && fy <= e.max_y + edge_band {
                row_hole_edges.push(*e);
            }
        }

        // 2) 仅从已筛选的活动边计算扫描线交点（外轮廓 & 孔洞）
        xs_outer.clear();
        for e in row_outer_edges.iter() {
            if (e.ay <= fy && e.by > fy) || (e.by <= fy && e.ay > fy) {
                let t = (fy - e.ay) / (e.by - e.ay);
                xs_outer.push(e.ax + t * (e.bx - e.ax));
            }
        }
        xs_outer.sort_unstable_by(|a, b| a.total_cmp(b));

        xs_hole.clear();
        for e in row_hole_edges.iter() {
            if (e.ay <= fy && e.by > fy) || (e.by <= fy && e.ay > fy) {
                let t = (fy - e.ay) / (e.by - e.ay);
                xs_hole.push(e.ax + t * (e.bx - e.ax));
            }
        }
        xs_hole.sort_unstable_by(|a, b| a.total_cmp(b));

        // 3) 预合并当前行所有活动边的 X 邻域区间，腹心安全段 O(1) 跳过全部边距离计算
        edge_x_spans.clear();
        for e in row_outer_edges.iter() {
            edge_x_spans.push((e.min_x - edge_band, e.max_x + edge_band));
        }
        for e in row_hole_edges.iter() {
            edge_x_spans.push((e.min_x - edge_band, e.max_x + edge_band));
        }
        edge_x_spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged_len = 0usize;
        for i in 0..edge_x_spans.len() {
            let (s0, s1) = edge_x_spans[i];
            if merged_len > 0 && s0 <= edge_x_spans[merged_len - 1].1 {
                edge_x_spans[merged_len - 1].1 = edge_x_spans[merged_len - 1].1.max(s1);
            } else {
                edge_x_spans[merged_len] = (s0, s1);
                merged_len += 1;
            }
        }
        edge_x_spans.truncate(merged_len);

        // 4) 扫描行有效 X 区间
        let mut x_min_row = rect.x1;
        let mut x_max_row = rect.x0;
        for e in row_outer_edges.iter() {
            x_min_row = x_min_row.min((libm::floorf(e.min_x) as i32 - pad).max(rect.x0));
            x_max_row = x_max_row.max((libm::ceilf(e.max_x) as i32 + pad).min(rect.x1));
        }
        if let (Some(&first_x), Some(&last_x)) = (xs_outer.first(), xs_outer.last()) {
            x_min_row = x_min_row.min((libm::floorf(first_x) as i32 - pad).max(rect.x0));
            x_max_row = x_max_row.max((libm::ceilf(last_x) as i32 + pad).min(rect.x1));
        }
        if x_min_row >= x_max_row {
            return;
        }

        let mut outer_idx = 0usize;
        let mut hole_idx = 0usize;
        let mut span_idx = 0usize;
        let row_base = rel_y * rw;

        for px in x_min_row..x_max_row {
            let fx = px as f32 + 0.5;
            while outer_idx < xs_outer.len() && xs_outer[outer_idx] < fx {
                outer_idx += 1;
            }
            while hole_idx < xs_hole.len() && xs_hole[hole_idx] < fx {
                hole_idx += 1;
            }
            while span_idx < edge_x_spans.len() && edge_x_spans[span_idx].1 < fx {
                span_idx += 1;
            }
            let inside_hole = (hole_idx & 1) == 1;
            if inside_hole {
                continue;
            }
            let inside_outer = (outer_idx & 1) == 1;
            let in_edge_x = span_idx < edge_x_spans.len() && fx >= edge_x_spans[span_idx].0;

            if !in_edge_x {
                if !inside_outer {
                    continue;
                }
                // 腹心安全区快路径：零边距离计算、零 sqrt
                let (ph, mv) = sample_paper_height_and_vein_fast(px, py, paper, paper_seed);
                let grad_mul = if let Some((gx, gy, pmin, inv_span, fd, td)) = grad_ctx {
                    let t = ((fx * gx + fy * gy - pmin) * inv_span).clamp(0.0, 1.0);
                    fd + (td - fd) * t
                } else {
                    1.0
                };
                let valley_bias = (0.5 - ph) * 0.72 + (mv - 0.5) * 0.28;
                let cloud_n = xuan_wash_cloud_noise(px, py, paper_seed) - 0.5;
                let cloud_amp = if zero_edge_dark {
                    (tex_amp * 0.14).min(0.032)
                } else {
                    (tex_amp * 0.40).clamp(0.025, 0.095)
                };
                let fiber_mod =
                    (1.0 + valley_bias * tex_amp + cloud_n * cloud_amp * 2.0).clamp(0.80, 1.22);
                let water_mod =
                    (1.0 + cloud_n * (cloud_amp * 1.45)).clamp(0.90, 1.10);
                let lx = (px - rect.x0) as usize;
                cov_row[lx] = 1.0;
                water_row[lx] = (water * water_mod).clamp(0.0, 1.0);
                mass_row[lx] = base_ink * grad_mul * fiber_mod;
                r_row[lx] = pr;
                g_row[lx] = pg;
                b_row[lx] = pb;
                continue;
            }

            let mut min_d2 = band_sq + 1.0;
            let mut near_hole = false;
            for e in row_outer_edges.iter() {
                if fx >= e.min_x - edge_band && fx <= e.max_x + edge_band {
                    let d2 = dist_sq_to_segment(fx, fy, e.ax, e.ay, e.bx, e.by);
                    if d2 < min_d2 {
                        min_d2 = d2;
                    }
                }
            }
            for e in row_hole_edges.iter() {
                if fx >= e.min_x - edge_band && fx <= e.max_x + edge_band {
                    let d2 = dist_sq_to_segment(fx, fy, e.ax, e.ay, e.bx, e.by);
                    if d2 < min_d2 {
                        min_d2 = d2;
                        near_hole = true;
                    }
                }
            }

            let (cov, water_cov, ph, mv, interior_w) = if min_d2 > band_sq {
                if inside_outer {
                    let (ph, mv) = sample_paper_height_and_vein_fast(px, py, paper, paper_seed);
                    (1.0f32, 1.0f32, ph, mv, 1.0f32)
                } else {
                    continue;
                }
            } else {
                let d = min_d2.sqrt();
                let signed_d = if inside_outer { d } else { -d };
                let (ph, mv) = sample_paper_height_and_vein_fast(px, py, paper, paper_seed);
                let jitter = if near_hole {
                    (ph - 0.5) * 1.1
                } else {
                    ((ph - 0.5) * 0.65 + (mv - 0.5) * 0.55) * bite_amp
                };
                let tail_damp = (1.0
                    - ((-signed_d).max(0.0) * inv_edge_band).clamp(0.0, 1.0) * 0.65)
                    .clamp(0.25, 1.0);
                let eff_d = signed_d + jitter * tail_damp * 0.72;
                let t = ((eff_d + edge_soft * 0.60) * inv_edge_soft).clamp(0.0, 1.0);
                let c = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
                if c <= 1e-4 {
                    continue;
                }
                let wc = if near_hole {
                    c
                } else {
                    let wt = ((eff_d + edge_soft * 0.55) * inv_water_span).clamp(0.0, 1.0);
                    let w_smooth = wt * wt * (3.0 - 2.0 * wt);
                    if zero_edge_dark {
                        w_smooth.max(c * 0.44).min(c)
                    } else {
                        w_smooth.min(c)
                    }
                };
                let iw = if inside_outer && !near_hole {
                    let u = ((d - 8.0) * inv_interior_span).clamp(0.0, 1.0);
                    u * u * (3.0 - 2.0 * u)
                } else {
                    0.0f32
                };
                (c, wc, ph, mv, iw)
            };

            let grad_mul = if let Some((gx, gy, pmin, inv_span, fd, td)) = grad_ctx {
                let t = ((fx * gx + fy * gy - pmin) * inv_span).clamp(0.0, 1.0);
                fd + (td - fd) * t
            } else {
                1.0
            };

            let valley_bias = (0.5 - ph) * 0.72 + (mv - 0.5) * 0.28;
            let cloud_n = if interior_w > 0.02 {
                xuan_wash_cloud_noise(px, py, paper_seed) - 0.5
            } else {
                0.0
            };
            let cloud_amp = if zero_edge_dark {
                (tex_amp * 0.14).min(0.032)
            } else {
                (tex_amp * 0.40).clamp(0.025, 0.095)
            };
            let fiber_mod = (1.0 + (valley_bias * tex_amp + cloud_n * cloud_amp * 2.0) * interior_w)
                .clamp(0.80, 1.22);
            let water_mod = (1.0 + cloud_n * (cloud_amp * 1.45) * interior_w).clamp(0.90, 1.10);

            let lx = (px - rect.x0) as usize;
            cov_row[lx] = cov;
            water_row[lx] = (water_cov * water * water_mod).clamp(0.0, 1.0);
            mass_row[lx] = cov * base_ink * grad_mul * fiber_mod;
            r_row[lx] = pr;
            g_row[lx] = pg;
            b_row[lx] = pb;
            if near_hole && min_d2 <= 16.0 {
                barriers.push(row_base + lx);
            }
        }
    };

    let rh = rect.height();
    #[cfg(feature = "parallel")]
    let all_barriers: Vec<usize> = if rh >= 64 && rw > 0 {
        use rayon::prelude::*;
        buf.coverage
            .par_chunks_mut(rw)
            .zip(buf.water.par_chunks_mut(rw))
            .zip(buf.pigment_mass.par_chunks_mut(rw))
            .zip(buf.pigment_r.par_chunks_mut(rw))
            .zip(buf.pigment_g.par_chunks_mut(rw))
            .zip(buf.pigment_b.par_chunks_mut(rw))
            .enumerate()
            .map_init(
                || {
                    (
                        Vec::with_capacity(16),
                        Vec::with_capacity(16),
                        Vec::with_capacity(16),
                        Vec::with_capacity(16),
                        Vec::with_capacity(16),
                    )
                },
                |(xs_o, xs_h, row_o, row_h, spans),
                 (rel_y, (((((cov_r, wat_r), mas_r), r_r), g_r), b_r))| {
                    let mut local_barriers = Vec::new();
                    process_row(
                        rel_y,
                        cov_r,
                        wat_r,
                        mas_r,
                        r_r,
                        g_r,
                        b_r,
                        xs_o,
                        xs_h,
                        row_o,
                        row_h,
                        spans,
                        &mut local_barriers,
                    );
                    local_barriers
                },
            )
            .flatten()
            .collect()
    } else {
        let mut xs_o = Vec::with_capacity(16);
        let mut xs_h = Vec::with_capacity(16);
        let mut row_o = Vec::with_capacity(16);
        let mut row_h = Vec::with_capacity(16);
        let mut spans = Vec::with_capacity(16);
        let mut barriers = Vec::new();
        for rel_y in 0..rh {
            let off = rel_y * rw;
            process_row(
                rel_y,
                &mut buf.coverage[off..off + rw],
                &mut buf.water[off..off + rw],
                &mut buf.pigment_mass[off..off + rw],
                &mut buf.pigment_r[off..off + rw],
                &mut buf.pigment_g[off..off + rw],
                &mut buf.pigment_b[off..off + rw],
                &mut xs_o,
                &mut xs_h,
                &mut row_o,
                &mut row_h,
                &mut spans,
                &mut barriers,
            );
        }
        barriers
    };
    #[cfg(not(feature = "parallel"))]
    let all_barriers: Vec<usize> = {
        let mut xs_o = Vec::with_capacity(16);
        let mut xs_h = Vec::with_capacity(16);
        let mut row_o = Vec::with_capacity(16);
        let mut row_h = Vec::with_capacity(16);
        let mut spans = Vec::with_capacity(16);
        let mut barriers = Vec::new();
        for rel_y in 0..rh {
            let off = rel_y * rw;
            process_row(
                rel_y,
                &mut buf.coverage[off..off + rw],
                &mut buf.water[off..off + rw],
                &mut buf.pigment_mass[off..off + rw],
                &mut buf.pigment_r[off..off + rw],
                &mut buf.pigment_g[off..off + rw],
                &mut buf.pigment_b[off..off + rw],
                &mut xs_o,
                &mut xs_h,
                &mut row_o,
                &mut row_h,
                &mut spans,
                &mut barriers,
            );
        }
        barriers
    };
    for idx in all_barriers {
        buf.set_edge_barrier(idx, 0.92);
    }
    buf
}

/// 生宣多尺度水气云团（花墨）低频平滑噪声：18px 双线性插值，零三角/指数开销。
#[inline]
fn xuan_wash_cloud_noise(px: i32, py: i32, seed: u64) -> f32 {
    let sx = px as f32 * (1.0 / 18.0);
    let sy = py as f32 * (1.0 / 18.0);
    let ix = libm::floorf(sx) as i32;
    let iy = libm::floorf(sy) as i32;
    let fx = sx - ix as f32;
    let fy = sy - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let s32 = (seed as u32) ^ ((seed >> 32) as u32) ^ 0x51A7_C0DE;
    let h = |x: i32, y: i32| -> f32 {
        let mut v = (x as u32).wrapping_mul(0x9E37_79B9)
            ^ (y as u32).wrapping_mul(0x85EB_CA6B)
            ^ s32;
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        v ^= v >> 12;
        (v & 0xFFFF) as f32 * (1.0 / 65535.0)
    };
    let n00 = h(ix, iy);
    let n10 = h(ix + 1, iy);
    let n01 = h(ix, iy + 1);
    let n11 = h(ix + 1, iy + 1);
    let nx0 = n00 + (n10 - n00) * ux;
    let nx1 = n01 + (n11 - n01) * ux;
    nx0 + (nx1 - nx0) * uy
}
