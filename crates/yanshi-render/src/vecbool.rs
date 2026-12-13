//! **矢量布尔（多环 + 填充规则）** —— `combine_shapes` 的 vector 引擎后端。

use std::collections::HashMap;

use crate::path::{rings_fill_contains, FillRule};
use crate::polygon::BooleanMode;

/// 一个顶点（文档坐标）。
pub type Point = (f64, f64);

/// 总边数硬上限（两操作数合计，切边前）。
pub const MAX_SEGMENTS: usize = 20_000;

const SNAP: f64 = 1e-7;
const T_EPS: f64 = 1e-9;

/// 矢量布尔的失败：输入不合法或超出复杂度上限。一律显式报错。
#[derive(Debug, Clone, PartialEq)]
pub enum VecBoolError {
    /// 输入不合法（空环组、退化环、非有限坐标）。
    InvalidInput {
        /// 描述文字。
        detail: String,
    },
    /// 输入合法但超出本实现的复杂度上限。
    TooComplex {
        /// 描述文字。
        detail: String,
    },
    /// 内部结构不一致（缝合走不通）：宁可报错，不给错环。
    Internal {
        /// 描述文字。
        detail: String,
    },
}

impl VecBoolError {
    /// 人类可读的原因（工具层直接回给调用方）。
    pub fn detail(&self) -> &str {
        match self {
            Self::InvalidInput { detail }
            | Self::TooComplex { detail }
            | Self::Internal { detail } => detail,
        }
    }
}

fn invalid(detail: String) -> VecBoolError {
    VecBoolError::InvalidInput { detail }
}

fn combine(mode: BooleanMode, in_a: bool, in_b: bool) -> bool {
    match mode {
        BooleanMode::Union => in_a || in_b,
        BooleanMode::Intersect => in_a && in_b,
        BooleanMode::Subtract => in_a && !in_b,
        BooleanMode::Xor => in_a != in_b,
    }
}

fn clean_ring(ring: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(ring.len());
    for &p in ring {
        if out
            .last()
            .is_some_and(|&q| (q.0 - p.0).abs() <= SNAP && (q.1 - p.1).abs() <= SNAP)
        {
            continue;
        }
        out.push(p);
    }
    if out.len() > 1 {
        let first = out[0];
        let last = *out.last().expect("len > 1");
        if (first.0 - last.0).abs() <= SNAP && (first.1 - last.1).abs() <= SNAP {
            out.pop();
        }
    }
    out
}

fn validate_operand(rings: &[Vec<Point>], which: &str) -> Result<Vec<Vec<Point>>, VecBoolError> {
    if rings.is_empty() {
        return Err(invalid(format!("{which} 没有任何环（空路径没有布尔意义）")));
    }
    let mut out = Vec::with_capacity(rings.len());
    for (index, ring) in rings.iter().enumerate() {
        for &(x, y) in ring {
            if !x.is_finite() || !y.is_finite() {
                return Err(invalid(format!(
                    "{which} 第 {index} 环含非有限坐标 ({x}, {y})"
                )));
            }
        }
        let cleaned = clean_ring(ring);
        if cleaned.len() < 3 {
            return Err(invalid(format!(
                "{which} 第 {index} 环清洗后只有 {} 个互异点（至少 3 个）",
                cleaned.len()
            )));
        }
        let p0 = cleaned[0];
        let p1 = *cleaned
            .iter()
            .max_by(|a, b| {
                let da = (a.0 - p0.0) * (a.0 - p0.0) + (a.1 - p0.1) * (a.1 - p0.1);
                let db = (b.0 - p0.0) * (b.0 - p0.0) + (b.1 - p0.1) * (b.1 - p0.1);
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
            .expect("len >= 3");
        let collinear = cleaned.iter().all(|&p| {
            let cross = (p1.0 - p0.0) * (p.1 - p0.1) - (p1.1 - p0.1) * (p.0 - p0.0);
            cross.abs() <= 1e-9
        });
        if collinear {
            return Err(invalid(format!(
                "{which} 第 {index} 环的点全在一条直线上（退化环，没有内部）"
            )));
        }
        out.push(cleaned);
    }
    Ok(out)
}

struct NodePool {
    points: Vec<Point>,
    grid: HashMap<(i64, i64), Vec<usize>>,
}

impl NodePool {
    fn new() -> Self {
        Self {
            points: Vec::new(),
            grid: HashMap::new(),
        }
    }

    fn cell(value: f64) -> i64 {
        (value / SNAP).floor() as i64
    }

    fn intern(&mut self, p: Point) -> usize {
        let (cx, cy) = (Self::cell(p.0), Self::cell(p.1));
        for gx in cx - 1..=cx + 1 {
            for gy in cy - 1..=cy + 1 {
                if let Some(ids) = self.grid.get(&(gx, gy)) {
                    for &id in ids {
                        let q = self.points[id];
                        let dx = q.0 - p.0;
                        let dy = q.1 - p.1;
                        if dx * dx + dy * dy <= SNAP * SNAP {
                            return id;
                        }
                    }
                }
            }
        }
        let id = self.points.len();
        self.points.push(p);
        self.grid.entry((cx, cy)).or_default().push(id);
        id
    }
}

#[derive(Clone, Copy)]
struct Seg {
    a: Point,
    b: Point,
    dx: f64,
    dy: f64,
    len2: f64,
    scale: f64,
    bx0: f64,
    bx1: f64,
    by0: f64,
    by1: f64,
    operand: u8,
}

#[derive(Clone, Copy)]
struct EdgeBox {
    ex0: f64,
    ex1: f64,
    ey0: f64,
    ey1: f64,
    u: usize,
    v: usize,
    ax: f64,
    ay: f64,
    dx: f64,
    dy: f64,
    len2: f64,
}

#[derive(Clone, Copy)]
struct FillEdge {
    xi: f64,
    yi: f64,
    xj: f64,
    yj: f64,
    y_min: f64,
    y_max: f64,
    x_max: f64,
}

struct IndexedRings {
    edges: Vec<FillEdge>,
    prefix_max_y_max: Vec<f64>,
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

impl IndexedRings {
    fn build(rings: &[Vec<Point>]) -> Self {
        let total: usize = rings.iter().map(Vec::len).sum();
        let mut edges = Vec::with_capacity(total);
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for ring in rings {
            let count = ring.len();
            if count < 2 {
                continue;
            }
            let mut j = count - 1;
            for i in 0..count {
                let (xi, yi) = ring[i];
                let (xj, yj) = ring[j];
                if xi < min_x {
                    min_x = xi;
                }
                if xi > max_x {
                    max_x = xi;
                }
                if yi < min_y {
                    min_y = yi;
                }
                if yi > max_y {
                    max_y = yi;
                }
                if yi != yj {
                    edges.push(FillEdge {
                        xi,
                        yi,
                        xj,
                        yj,
                        y_min: yi.min(yj),
                        y_max: yi.max(yj),
                        x_max: xi.max(xj),
                    });
                }
                j = i;
            }
        }
        edges.sort_unstable_by(|a, b| {
            a.y_min
                .partial_cmp(&b.y_min)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut prefix_max_y_max = Vec::with_capacity(edges.len());
        let mut run = f64::NEG_INFINITY;
        for e in &edges {
            if e.y_max > run {
                run = e.y_max;
            }
            prefix_max_y_max.push(run);
        }
        Self {
            edges,
            prefix_max_y_max,
            min_x,
            max_x,
            min_y,
            max_y,
        }
    }

    #[inline]
    fn contains(&self, rule: FillRule, p: Point) -> bool {
        if self.edges.is_empty()
            || p.0 < self.min_x
            || p.0 > self.max_x
            || p.1 < self.min_y
            || p.1 > self.max_y
        {
            return false;
        }
        let hi = self.edges.partition_point(|e| e.y_min <= p.1);
        let mut crossings: i64 = 0;
        let mut winding: i64 = 0;
        let mut k = hi;
        while k > 0 {
            k -= 1;
            if self.prefix_max_y_max[k] <= p.1 {
                break;
            }
            let e = &self.edges[k];
            if e.y_max > p.1 && e.x_max > p.0 && (e.yi > p.1) != (e.yj > p.1) {
                let t = (p.1 - e.yi) / (e.yj - e.yi);
                if p.0 < e.xi + t * (e.xj - e.xi) {
                    crossings += 1;
                    winding += if e.yj > e.yi { 1 } else { -1 };
                }
            }
        }
        match rule {
            FillRule::EvenOdd => crossings % 2 == 1,
            FillRule::NonZero => winding != 0,
        }
    }
}

fn point_on_segment(p: Point, a: Point, b: Point) -> bool {
    let cross = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let len = ((b.0 - a.0) * (b.0 - a.0) + (b.1 - a.1) * (b.1 - a.1)).sqrt();
    if len <= 0.0 || cross.abs() > T_EPS * len.max(1.0) {
        return false;
    }
    p.0 >= a.0.min(b.0) - T_EPS
        && p.0 <= a.0.max(b.0) + T_EPS
        && p.1 >= a.1.min(b.1) - T_EPS
        && p.1 <= a.1.max(b.1) + T_EPS
}

#[inline(always)]
fn point_edge_distance_sq(p: Point, eb: &EdgeBox) -> f64 {
    if eb.len2 <= 0.0 {
        let ex = p.0 - eb.ax;
        let ey = p.1 - eb.ay;
        return ex * ex + ey * ey;
    }
    let t = (((p.0 - eb.ax) * eb.dx + (p.1 - eb.ay) * eb.dy) / eb.len2).clamp(0.0, 1.0);
    let qx = eb.ax + t * eb.dx;
    let qy = eb.ay + t * eb.dy;
    let ex = p.0 - qx;
    let ey = p.1 - qy;
    ex * ex + ey * ey
}

fn clockwise_before(reference: Point, x: Point, y: Point) -> bool {
    let rl = (reference.0 * reference.0 + reference.1 * reference.1).sqrt();
    let (ux, uy) = (reference.0 / rl, reference.1 / rl);
    let project = |v: Point| (v.0 * ux + v.1 * uy, v.0 * uy - v.1 * ux);
    let (ax, ay) = project(x);
    let (bx, by) = project(y);
    let half = |vy: f64| {
        if vy > 0.0 {
            0 // 顺时针半圈 (0, π)
        } else if vy < 0.0 {
            1 // 逆时针半圈 (π, 2π)
        } else {
            0
        }
    };
    let (ha, hb) = (half(ay), half(by));
    if ha != hb {
        return ha < hb;
    }
    let cross = ax * by - ay * bx;
    if cross != 0.0 {
        return cross > 0.0;
    }
    false
}

/// 多环矢量布尔：`a` / `b` 是环组（展平后的折线环，环不必回首），
pub fn boolean_rings(
    a: &[Vec<Point>],
    rule_a: FillRule,
    b: &[Vec<Point>],
    rule_b: FillRule,
    mode: BooleanMode,
) -> Result<Vec<Vec<Point>>, VecBoolError> {
    let a_rings = validate_operand(a, "操作数 A")?;
    let b_rings = validate_operand(b, "操作数 B")?;

    let mut segs: Vec<Seg> = Vec::new();
    for (operand, rings) in [(0u8, &a_rings), (1u8, &b_rings)] {
        for ring in rings {
            for i in 0..ring.len() {
                let (p, q) = (ring[i], ring[(i + 1) % ring.len()]);
                if (p.0 - q.0).abs() <= SNAP && (p.1 - q.1).abs() <= SNAP {
                    continue;
                }
                let dx = q.0 - p.0;
                let dy = q.1 - p.1;
                let len2 = dx * dx + dy * dy;
                let scale = len2.sqrt().max(1.0);
                let pad_x = dx.abs() * (2.0 * T_EPS) + 2.0 * SNAP + 1e-6;
                let pad_y = dy.abs() * (2.0 * T_EPS) + 2.0 * SNAP + 1e-6;
                segs.push(Seg {
                    a: p,
                    b: q,
                    dx,
                    dy,
                    len2,
                    scale,
                    bx0: p.0.min(q.0) - pad_x,
                    bx1: p.0.max(q.0) + pad_x,
                    by0: p.1.min(q.1) - pad_y,
                    by1: p.1.max(q.1) + pad_y,
                    operand,
                });
            }
        }
    }
    if segs.len() > MAX_SEGMENTS {
        return Err(VecBoolError::TooComplex {
            detail: format!(
                "展平后总边数 {} 超过矢量布尔上限 {MAX_SEGMENTS}——请增大展平容差或改用位图引擎",
                segs.len()
            ),
        });
    }

    // Build X-sorted sweep index so intersection discovery is O(N log N + K)
    // while preserving exact original `j` order for deterministic NodePool IDs.
    let mut seg_by_x: Vec<usize> = (0..segs.len()).collect();
    seg_by_x.sort_unstable_by(|&a, &b| {
        segs[a]
            .bx0
            .partial_cmp(&segs[b].bx0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut seg_prefix_max_bx1: Vec<f64> = Vec::with_capacity(segs.len());
    let mut run_bx1 = f64::NEG_INFINITY;
    for &idx in &seg_by_x {
        if segs[idx].bx1 > run_bx1 {
            run_bx1 = segs[idx].bx1;
        }
        seg_prefix_max_bx1.push(run_bx1);
    }

    let mut pool = NodePool::new();
    let mut atomic: HashMap<(usize, usize), (i32, i32)> = HashMap::with_capacity(segs.len() * 2);
    let mut cand_j: Vec<usize> = Vec::with_capacity(32);
    let mut cuts: Vec<(f64, usize)> = Vec::with_capacity(32);
    let mut merged: Vec<(f64, usize)> = Vec::with_capacity(32);
    for i in 0..segs.len() {
        let s = segs[i];
        let (dx, dy) = (s.dx, s.dy);
        cuts.clear();
        cuts.push((0.0, pool.intern(s.a)));
        cuts.push((1.0, pool.intern(s.b)));
        cand_j.clear();
        let hi = seg_by_x.partition_point(|&j| segs[j].bx0 <= s.bx1);
        let mut k = hi;
        while k > 0 {
            k -= 1;
            if seg_prefix_max_bx1[k] < s.bx0 {
                break;
            }
            let j = seg_by_x[k];
            if j == i {
                continue;
            }
            let o = &segs[j];
            if o.bx1 >= s.bx0 && o.by1 >= s.by0 && o.by0 <= s.by1 {
                cand_j.push(j);
            }
        }
        cand_j.sort_unstable();
        for &j in &cand_j {
            let o = segs[j];
            let (ex, ey) = (o.dx, o.dy);
            let denom = dx * ey - dy * ex;
            if denom.abs() > 1e-12 {
                let (fx, fy) = (o.a.0 - s.a.0, o.a.1 - s.a.1);
                let t = (fx * ey - fy * ex) / denom;
                let u = (fx * dy - fy * dx) / denom;
                if (-T_EPS..=1.0 + T_EPS).contains(&t) && (-T_EPS..=1.0 + T_EPS).contains(&u) {
                    let tc = t.clamp(0.0, 1.0);
                    let p = (s.a.0 + tc * dx, s.a.1 + tc * dy);
                    let id = pool.intern(p);
                    cuts.push((tc, id));
                }
            } else {
                let cross = dx * (o.a.1 - s.a.1) - dy * (o.a.0 - s.a.0);
                if cross.abs() <= T_EPS * s.scale {
                    for endpoint in [o.a, o.b] {
                        if point_on_segment(endpoint, s.a, s.b) {
                            let t =
                                ((endpoint.0 - s.a.0) * dx + (endpoint.1 - s.a.1) * dy) / s.len2;
                            let id = pool.intern(endpoint);
                            cuts.push((t.clamp(0.0, 1.0), id));
                        }
                    }
                }
            }
        }
        cuts.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
        merged.clear();
        for &cut in &cuts {
            if let Some(last) = merged.last() {
                if (last.0 - cut.0).abs() <= T_EPS {
                    continue;
                }
            }
            merged.push(cut);
        }
        for pair in merged.windows(2) {
            let (u, v) = (pair[0].1, pair[1].1);
            if u == v {
                continue;
            }
            let (key, sign) = if u < v {
                ((u, v), 1i32)
            } else {
                ((v, u), -1i32)
            };
            let entry = atomic.entry(key).or_insert((0, 0));
            if s.operand == 0 {
                entry.0 += sign;
            } else {
                entry.1 += sign;
            }
        }
    }
    let mut edges: Vec<(usize, usize)> = atomic
        .into_iter()
        .filter(|(_, nets)| *nets != (0, 0))
        .map(|(key, _)| key)
        .collect();
    edges.sort_unstable();
    if edges.is_empty() {
        return fallback_coincident(&a_rings, rule_a, &b_rings, rule_b, mode);
    }

    let half_count = edges.len() * 2;
    let he_from = |he: usize| -> usize {
        if he % 2 == 0 {
            edges[he / 2].0
        } else {
            edges[he / 2].1
        }
    };
    let he_to = |he: usize| -> usize {
        if he % 2 == 0 {
            edges[he / 2].1
        } else {
            edges[he / 2].0
        }
    };

    // Build spatial indices for O(log N) exact dmin and fill-containment queries.
    let mut nodes_by_x: Vec<(f64, f64, usize)> = pool
        .points
        .iter()
        .enumerate()
        .map(|(id, &(x, y))| (x, y, id))
        .collect();
    nodes_by_x.sort_unstable_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut edges_by_x: Vec<EdgeBox> = edges
        .iter()
        .map(|&(u, v)| {
            let a = pool.points[u];
            let b = pool.points[v];
            let dx = b.0 - a.0;
            let dy = b.1 - a.1;
            EdgeBox {
                ex0: a.0.min(b.0),
                ex1: a.0.max(b.0),
                ey0: a.1.min(b.1),
                ey1: a.1.max(b.1),
                u,
                v,
                ax: a.0,
                ay: a.1,
                dx,
                dy,
                len2: dx * dx + dy * dy,
            }
        })
        .collect();
    edges_by_x.sort_unstable_by(|a, b| {
        a.ex0
            .partial_cmp(&b.ex0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut edge_prefix_max_ex1: Vec<f64> = Vec::with_capacity(edges_by_x.len());
    let mut run_ex1 = f64::NEG_INFINITY;
    for eb in &edges_by_x {
        if eb.ex1 > run_ex1 {
            run_ex1 = eb.ex1;
        }
        edge_prefix_max_ex1.push(run_ex1);
    }

    let idx_a = IndexedRings::build(&a_rings);
    let idx_b = IndexedRings::build(&b_rings);

    let mut selected_left: Vec<bool> = vec![false; half_count];
    for (e_idx, &(eu, ev)) in edges.iter().enumerate() {
        let (from, to) = (pool.points[eu], pool.points[ev]);
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let len = (dx * dx + dy * dy).sqrt();
        let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        let mut dmin = len / 2.0;
        let mut dmin_sq = dmin * dmin;

        // Exact nearest node search via X-sorted binary search.
        let pos = nodes_by_x.partition_point(|n| n.0 < mid.0);
        for &(nx, ny, id) in &nodes_by_x[pos..] {
            let ddx = nx - mid.0;
            if ddx >= dmin {
                break;
            }
            if id == eu || id == ev {
                continue;
            }
            let ddy = ny - mid.1;
            if ddy.abs() < dmin {
                let d2 = ddx * ddx + ddy * ddy;
                if d2 < dmin_sq {
                    dmin_sq = d2;
                    dmin = d2.sqrt();
                }
            }
        }
        for &(nx, ny, id) in nodes_by_x[..pos].iter().rev() {
            let ddx = mid.0 - nx;
            if ddx >= dmin {
                break;
            }
            if id == eu || id == ev {
                continue;
            }
            let ddy = ny - mid.1;
            if ddy.abs() < dmin {
                let d2 = ddx * ddx + ddy * ddy;
                if d2 < dmin_sq {
                    dmin_sq = d2;
                    dmin = d2.sqrt();
                }
            }
        }

        // Exact nearest edge search via X-sorted sweep.
        let hi = edges_by_x.partition_point(|eb| eb.ex0 <= mid.0 + dmin);
        let mut k = hi;
        while k > 0 {
            k -= 1;
            if edge_prefix_max_ex1[k] < mid.0 - dmin {
                break;
            }
            let eb = &edges_by_x[k];
            if eb.u == eu && eb.v == ev {
                continue;
            }
            if eb.ex1 < mid.0 - dmin || eb.ey1 < mid.1 - dmin || eb.ey0 > mid.1 + dmin {
                continue;
            }
            let d2 = point_edge_distance_sq(mid, eb);
            if d2 < dmin_sq {
                dmin_sq = d2;
                dmin = d2.sqrt();
            }
        }

        let eps = if dmin > 1e-9 { dmin / 4.0 } else { 1e-9 };
        let off_x = dy / len * eps;
        let off_y = dx / len * eps;
        let sample_fwd = (mid.0 - off_x, mid.1 + off_y);
        selected_left[e_idx * 2] = combine(
            mode,
            idx_a.contains(rule_a, sample_fwd),
            idx_b.contains(rule_b, sample_fwd),
        );
        let sample_rev = (mid.0 + off_x, mid.1 - off_y);
        selected_left[e_idx * 2 + 1] = combine(
            mode,
            idx_a.contains(rule_a, sample_rev),
            idx_b.contains(rule_b, sample_rev),
        );
    }

    let is_boundary = |he: usize| -> bool { selected_left[he] && !selected_left[he ^ 1] };
    let mut outgoing: HashMap<usize, Vec<usize>> = HashMap::new();
    for he in 0..half_count {
        if is_boundary(he) {
            outgoing.entry(he_from(he)).or_default().push(he);
        }
    }
    let mut visited: Vec<bool> = vec![false; half_count];
    let mut rings: Vec<Vec<Point>> = Vec::new();
    for start in 0..half_count {
        if visited[start] || !is_boundary(start) {
            continue;
        }
        let mut ring: Vec<Point> = Vec::new();
        let mut cur = start;
        let mut guard = 0usize;
        loop {
            visited[cur] = true;
            ring.push(pool.points[he_from(cur)]);
            let node = he_to(cur);
            if node == he_from(start) && ring.len() >= 2 {
                break;
            }
            let rev = (
                pool.points[he_from(cur)].0 - pool.points[node].0,
                pool.points[he_from(cur)].1 - pool.points[node].1,
            );
            let candidates = outgoing.get(&node).map(Vec::as_slice).unwrap_or(&[]);
            let mut next: Option<usize> = None;
            for &cand in candidates {
                if cand == start && ring.len() >= 2 {
                    next = Some(cand);
                    break;
                }
                if visited[cand] {
                    continue;
                }
                let dir = (
                    pool.points[he_to(cand)].0 - pool.points[node].0,
                    pool.points[he_to(cand)].1 - pool.points[node].1,
                );
                match next {
                    None => next = Some(cand),
                    Some(prev) => {
                        let prev_dir = (
                            pool.points[he_to(prev)].0 - pool.points[node].0,
                            pool.points[he_to(prev)].1 - pool.points[node].1,
                        );
                        if clockwise_before(rev, dir, prev_dir) {
                            next = Some(cand);
                        }
                    }
                }
            }
            let Some(next) = next else {
                return Err(VecBoolError::Internal {
                    detail: format!(
                        "边界缝合在节点 ({:.3}, {:.3}) 断链——输入几何超出本实现可处理的退化程度",
                        pool.points[node].0, pool.points[node].1
                    ),
                });
            };
            if next == start {
                break;
            }
            cur = next;
            guard += 1;
            if guard > half_count + 1 {
                return Err(VecBoolError::Internal {
                    detail: "边界缝合步数超过半边总数——结构不一致".to_owned(),
                });
            }
        }
        let cleaned = clean_ring(&ring);
        if cleaned.len() >= 3 && crate::polygon::area(&cleaned) > 1e-9 {
            rings.push(cleaned);
        }
    }
    rings.sort_by(|x, y| {
        x[0].0
            .partial_cmp(&y[0].0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                x[0].1
                    .partial_cmp(&y[0].1)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(x.len().cmp(&y.len()))
    });
    Ok(rings)
}

fn fallback_coincident(
    a: &[Vec<Point>],
    rule_a: FillRule,
    b: &[Vec<Point>],
    rule_b: FillRule,
    mode: BooleanMode,
) -> Result<Vec<Vec<Point>>, VecBoolError> {
    let a_refs: Vec<&[Point]> = a.iter().map(Vec::as_slice).collect();
    let b_refs: Vec<&[Point]> = b.iter().map(Vec::as_slice).collect();
    let probe = a[0][0];
    let next = a[0][1];
    let (dx, dy) = (next.0 - probe.0, next.1 - probe.1);
    let len = (dx * dx + dy * dy).sqrt();
    let mid = ((probe.0 + next.0) / 2.0, (probe.1 + next.1) / 2.0);
    let mut any_selected = false;
    for side in [1.0f64, -1.0] {
        let sample = (
            mid.0 - dy / len * side * 0.01,
            mid.1 + dx / len * side * 0.01,
        );
        let in_a = rings_fill_contains(&a_refs, rule_a, sample);
        let in_b = rings_fill_contains(&b_refs, rule_b, sample);
        if combine(mode, in_a, in_b) {
            any_selected = true;
        }
        let _ = (in_a, in_b);
    }
    if !any_selected {
        return Ok(Vec::new());
    }
    match mode {
        BooleanMode::Union | BooleanMode::Intersect => {
            let a_area = rings_evenodd_area(a);
            if a_area > 0.0 {
                Ok(a.to_vec())
            } else {
                Ok(b.to_vec())
            }
        }
        BooleanMode::Subtract | BooleanMode::Xor => Ok(a.to_vec()),
    }
}

/// 环组在 evenodd 语义下的净面积（嵌套深度定符号）。
pub fn rings_evenodd_area(rings: &[Vec<Point>]) -> f64 {
    let mut total = 0.0;
    for (i, ring) in rings.iter().enumerate() {
        let mut depth = 0usize;
        'outer: for (j, other) in rings.iter().enumerate() {
            if i == j || other.len() < 3 {
                continue;
            }
            for &p in ring {
                let on_edge = other
                    .iter()
                    .enumerate()
                    .any(|(k, &q)| point_on_segment(p, q, other[(k + 1) % other.len()]));
                if on_edge {
                    continue;
                }
                let refs: Vec<&[Point]> = vec![other.as_slice()];
                if rings_fill_contains(&refs, FillRule::EvenOdd, p) {
                    depth += 1;
                    continue 'outer;
                }
            }
        }
        let area = crate::polygon::area(ring);
        if depth % 2 == 0 {
            total += area;
        } else {
            total -= area;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_ring(x: f64, y: f64, w: f64, h: f64) -> Vec<Point> {
        vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
    }

    fn circle_ring(cx: f64, cy: f64, r: f64, tol: f64) -> Vec<Point> {
        let kappa = 0.552_284_749_830_79;
        let d = r * kappa;
        let sub = crate::path::Subpath {
            start: (cx + r, cy),
            closed: true,
            segments: vec![
                crate::path::PathSeg::Cubic {
                    c1: (cx + r, cy + d),
                    c2: (cx + d, cy + r),
                    to: (cx, cy + r),
                },
                crate::path::PathSeg::Cubic {
                    c1: (cx - d, cy + r),
                    c2: (cx - r, cy + d),
                    to: (cx - r, cy),
                },
                crate::path::PathSeg::Cubic {
                    c1: (cx - r, cy - d),
                    c2: (cx - d, cy - r),
                    to: (cx, cy - r),
                },
                crate::path::PathSeg::Cubic {
                    c1: (cx + d, cy - r),
                    c2: (cx + r, cy - d),
                    to: (cx + r, cy),
                },
            ],
        };
        crate::path::flatten_subpath(&sub, tol)
    }

    fn run(
        a: Vec<Vec<Point>>,
        b: Vec<Vec<Point>>,
        mode: BooleanMode,
    ) -> Result<Vec<Vec<Point>>, VecBoolError> {
        boolean_rings(&a, FillRule::EvenOdd, &b, FillRule::EvenOdd, mode)
    }

    #[test]
    fn rect_pairs_match_analytic_areas_exactly() {
        let a = vec![rect_ring(0.0, 0.0, 10.0, 10.0)];
        let b = vec![rect_ring(4.0, 4.0, 10.0, 10.0)];
        let cases = [
            (BooleanMode::Union, 164.0),
            (BooleanMode::Intersect, 36.0),
            (BooleanMode::Subtract, 64.0),
            (BooleanMode::Xor, 128.0),
        ];
        for (mode, expect) in cases {
            let out = run(a.clone(), b.clone(), mode).expect("矩形布尔应成功");
            let got = rings_evenodd_area(&out);
            assert!(
                (got - expect).abs() < 1e-6,
                "{mode:?} 面积应 {expect}，实得 {got}（环：{out:?}）"
            );
        }
    }

    #[test]
    fn circle_circle_intersection_within_one_percent() {
        let (r, d) = (50.0f64, 60.0f64);
        let a = vec![circle_ring(0.0, 0.0, r, 0.15)];
        let b = vec![circle_ring(d, 0.0, r, 0.15)];
        let analytic =
            2.0 * r * r * libm::acos(d / (2.0 * r)) - (d / 2.0) * (4.0 * r * r - d * d).sqrt();
        let out = run(a.clone(), b.clone(), BooleanMode::Intersect).expect("圆∩圆应成功");
        let got = rings_evenodd_area(&out);
        let rel = (got - analytic).abs() / analytic;
        println!("MEASURE circle_intersect got={got:.3} analytic={analytic:.3} rel={rel:.5}");
        assert!(
            rel <= 0.01,
            "圆∩圆面积 {got} vs 解析 {analytic}，相对偏差 {rel:.4} 超 1%"
        );
        let union = run(a.clone(), b.clone(), BooleanMode::Union).expect("并集应成功");
        let union_area = rings_evenodd_area(&union);
        let single = rings_evenodd_area(&a);
        assert!(
            (union_area - (2.0 * single - got)).abs() / union_area < 1e-6,
            "并集恒等式不成立：{union_area} vs {}",
            2.0 * single - got
        );
        let circle_rel =
            (single - std::f64::consts::PI * r * r).abs() / (std::f64::consts::PI * r * r);
        assert!(circle_rel <= 0.01, "展平圆面积偏差 {circle_rel:.4}");
    }

    #[test]
    fn circle_rect_quarter_intersection_within_one_percent() {
        let a = vec![circle_ring(0.0, 0.0, 50.0, 0.15)];
        let b = vec![rect_ring(0.0, 0.0, 100.0, 100.0)];
        let analytic = std::f64::consts::PI * 2500.0 / 4.0;
        let out = run(a, b, BooleanMode::Intersect).expect("圆∩矩形应成功");
        let got = rings_evenodd_area(&out);
        let rel = (got - analytic).abs() / analytic;
        println!("MEASURE circle_rect got={got:.3} analytic={analytic:.3} rel={rel:.5}");
        assert!(
            rel <= 0.01,
            "圆∩矩形面积 {got} vs 解析 {analytic}，偏差 {rel:.4}"
        );
    }

    #[test]
    fn holed_shape_boolean_keeps_the_hole() {
        let a = vec![
            rect_ring(0.0, 0.0, 100.0, 100.0),
            rect_ring(30.0, 30.0, 40.0, 40.0),
        ];
        let b = vec![rect_ring(50.0, -10.0, 100.0, 120.0)];
        let out = run(a.clone(), b.clone(), BooleanMode::Intersect).expect("交集应成功");
        let got = rings_evenodd_area(&out);
        assert!(
            (got - 4200.0).abs() < 1e-6,
            "带孔交集应 4200，实得 {got}（{out:?}）"
        );
        let out = run(a.clone(), b, BooleanMode::Subtract).expect("差集应成功");
        let got = rings_evenodd_area(&out);
        assert!((got - 4200.0).abs() < 1e-6, "带孔差集应 4200，实得 {got}");
        assert_eq!(out.len(), 1, "洞被切开后应为 1 环，实得 {out:?}");
        let corner = vec![rect_ring(0.0, 0.0, 20.0, 20.0)];
        let out = run(a, corner, BooleanMode::Subtract).expect("保孔差集应成功");
        let got = rings_evenodd_area(&out);
        assert!((got - 8000.0).abs() < 1e-6, "保孔差集应 8000，实得 {got}");
        assert_eq!(out.len(), 2, "孔应保留为第二环，实得 {out:?}");
        let outer = vec![rect_ring(0.0, 0.0, 10.0, 10.0)];
        let inner = vec![rect_ring(3.0, 3.0, 4.0, 4.0)];
        let out = run(outer, inner, BooleanMode::Subtract).expect("包含差集应成功");
        assert_eq!(out.len(), 2, "挖洞应输出 2 环，实得 {out:?}");
        assert!((rings_evenodd_area(&out) - 84.0).abs() < 1e-6);
    }

    #[test]
    fn degenerate_inputs_error_or_answer_never_panic_never_silent() {
        let sq = vec![rect_ring(0.0, 0.0, 10.0, 10.0)];
        let touching = vec![rect_ring(10.0, 0.0, 10.0, 10.0)];
        let out = run(sq.clone(), touching, BooleanMode::Union).expect("共边并集应成功");
        assert!(
            (rings_evenodd_area(&out) - 200.0).abs() < 1e-6,
            "共边并集 {out:?}"
        );
        let corner = vec![rect_ring(10.0, 10.0, 10.0, 10.0)];
        let out = run(sq.clone(), corner.clone(), BooleanMode::Union).expect("点切并集应成功");
        assert!((rings_evenodd_area(&out) - 200.0).abs() < 1e-6);
        let out = run(sq.clone(), corner, BooleanMode::Intersect).expect("点切交集应成功（空集）");
        assert!(out.is_empty(), "点切交集应为空集，实得 {out:?}");
        let out = run(sq.clone(), sq.clone(), BooleanMode::Union).expect("重合并集应成功");
        assert!(
            (rings_evenodd_area(&out) - 100.0).abs() < 1e-6,
            "重合并集 {out:?}"
        );
        let out =
            run(sq.clone(), sq.clone(), BooleanMode::Subtract).expect("重合差集应成功（空集）");
        assert!(out.is_empty(), "重合差集应为空集，实得 {out:?}");
        assert!(run(vec![], sq.clone(), BooleanMode::Union).is_err());
        let flat = vec![vec![(0.0, 0.0), (5.0, 0.0), (10.0, 0.0)]];
        assert!(run(flat, sq.clone(), BooleanMode::Union).is_err());
        let bowtie = vec![vec![(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)]];
        let out = run(bowtie.clone(), bowtie, BooleanMode::Union).expect("自交并集应成功");
        let got = rings_evenodd_area(&out);
        assert!(
            (got - 50.0).abs() < 1e-6,
            "蝴蝶结并集应 50，实得 {got}（{out:?}）"
        );
    }

    #[test]
    fn disjoint_and_containment_identities() {
        let a = vec![rect_ring(0.0, 0.0, 10.0, 10.0)];
        let far = vec![rect_ring(50.0, 50.0, 10.0, 10.0)];
        let out = run(a.clone(), far, BooleanMode::Union).expect("不相交并集应成功");
        assert!((rings_evenodd_area(&out) - 200.0).abs() < 1e-6);
        assert_eq!(out.len(), 2, "不相交并集应 2 环");
        let inner = vec![rect_ring(2.0, 2.0, 4.0, 4.0)];
        let out = run(a.clone(), inner.clone(), BooleanMode::Intersect).expect("包含交集应成功");
        assert!((rings_evenodd_area(&out) - 16.0).abs() < 1e-6);
        let out = run(a, inner, BooleanMode::Union).expect("包含并集应成功");
        assert!((rings_evenodd_area(&out) - 100.0).abs() < 1e-6);
        assert_eq!(out.len(), 1, "包含并集应只剩外环");
    }
}
