//! 路径几何：子路径（Subpath）模型与**规范折线**（曲线/路径一期，详细设计 §3）。

/// 填充规则（SVG 同名语义）：决定多环嵌套时哪些区域算「内」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FillRule {
    /// 奇偶规则：射线穿越次数为奇数才在内（嵌套环互相挖洞，与方向无关）。
    #[default]
    EvenOdd,
    /// 非零绕向规则：带符号绕向数 ≠ 0 在内（同向嵌套叠加，反向嵌套抵消）。
    NonZero,
}

impl FillRule {
    /// 载荷里的字符串名（`fill_rule` 字段 / SVG `fill-rule` 属性）。
    pub fn as_str(&self) -> &'static str {
        match self {
            FillRule::EvenOdd => "evenodd",
            FillRule::NonZero => "nonzero",
        }
    }

    /// 从载荷字符串解析；未知值返回 `None`（调用方报错，不静默降级）。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "evenodd" => Some(FillRule::EvenOdd),
            "nonzero" => Some(FillRule::NonZero),
            _ => None,
        }
    }
}

/// 路径段：`L` 直段或 `C` 三次 Bézier 段。段的起点是上一段的终点（首段为子路径起点）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathSeg {
    /// 直线段到 `to`。
    Line {
        /// 段终点（文档坐标）。
        to: (f64, f64),
    },
    /// 三次 Bézier 段：两个控制点 + 终点。
    Cubic {
        /// 第一控制点。
        c1: (f64, f64),
        /// 第二控制点。
        c2: (f64, f64),
        /// 段终点。
        to: (f64, f64),
    },
}

/// 一条子路径（运行期结构；atom 里存的是同构 JSON，解析在 `object::parse_path_subpaths`）。
#[derive(Clone, Debug, PartialEq)]
pub struct Subpath {
    /// 起点（文档坐标）。
    pub start: (f64, f64),
    /// 段序列（入库校验保证非空；展平对空段做防御处理）。
    pub segments: Vec<PathSeg>,
    /// 是否逻辑闭合（渲染 / 命中 / 导出时以直段连回起点，与 SVG `Z` 一致）。
    pub closed: bool,
}

/// 生产展平容差（画布 px）：规范折线与真曲线的弦差目标上限。
pub const FLATTEN_TOL: f64 = 0.10;

const MAX_STEPS_PER_SEG: usize = 256;

fn cubic_at(p0: (f64, f64), p1: (f64, f64), p2: (f64, f64), p3: (f64, f64), t: f64) -> (f64, f64) {
    let eval = |a: f64, b: f64, c: f64, d: f64| {
        let a3 = -a + 3.0 * b - 3.0 * c + d;
        let a2 = 3.0 * a - 6.0 * b + 3.0 * c;
        let a1 = -3.0 * a + 3.0 * b;
        ((a3 * t + a2) * t + a1) * t + a
    };
    (eval(p0.0, p1.0, p2.0, p3.0), eval(p0.1, p1.1, p2.1, p3.1))
}

fn wang_l(p0: (f64, f64), p1: (f64, f64), p2: (f64, f64), p3: (f64, f64)) -> f64 {
    let d1 = (p0.0 - 2.0 * p1.0 + p2.0).abs() + (p0.1 - 2.0 * p1.1 + p2.1).abs();
    let d2 = (p1.0 - 2.0 * p2.0 + p3.0).abs() + (p1.1 - 2.0 * p2.1 + p3.1).abs();
    d1.max(d2)
}

fn wang_steps_raw(l: f64, tol: f64) -> f64 {
    if l <= 0.0 {
        return 1.0;
    }
    (3.0 * l / (4.0 * tol)).sqrt().ceil()
}

type CubicControls = ((f64, f64), (f64, f64), (f64, f64), (f64, f64));

fn split_cubic_half(
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
) -> (CubicControls, CubicControls) {
    let mid = |a: (f64, f64), b: (f64, f64)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let q0 = mid(p0, p1);
    let q1 = mid(p1, p2);
    let q2 = mid(p2, p3);
    let r0 = mid(q0, q1);
    let r1 = mid(q1, q2);
    let m = mid(r0, r1);
    ((p0, q0, r0, m), (m, r1, q2, p3))
}

fn flatten_cubic_into(
    out: &mut Vec<(f64, f64)>,
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
    tol: f64,
    depth: u32,
) {
    let raw = wang_steps_raw(wang_l(p0, p1, p2, p3), tol);
    if raw > MAX_STEPS_PER_SEG as f64 && depth > 0 {
        let ((a0, a1, a2, a3), (b0, b1, b2, b3)) = split_cubic_half(p0, p1, p2, p3);
        flatten_cubic_into(out, a0, a1, a2, a3, tol, depth - 1);
        flatten_cubic_into(out, b0, b1, b2, b3, tol, depth - 1);
        return;
    }
    let n = if raw <= 1.0 {
        1
    } else if raw >= MAX_STEPS_PER_SEG as f64 {
        MAX_STEPS_PER_SEG
    } else {
        raw as usize
    };
    for i in 1..n {
        let t = i as f64 / n as f64;
        out.push(cubic_at(p0, p1, p2, p3, t));
    }
    out.push(p3);
}

/// 把一条子路径展平成折线点列（首项恒为 `start`）。
pub fn flatten_subpath(sub: &Subpath, tol: f64) -> Vec<(f64, f64)> {
    let tol = if tol.is_finite() && tol > 0.0 {
        tol
    } else {
        FLATTEN_TOL
    };
    let mut out: Vec<(f64, f64)> = vec![sub.start];
    let mut cur = sub.start;
    for seg in &sub.segments {
        match *seg {
            PathSeg::Line { to } => {
                out.push(to);
                cur = to;
            }
            PathSeg::Cubic { c1, c2, to } => {
                flatten_cubic_into(&mut out, cur, c1, c2, to, tol, 8);
                cur = to;
            }
        }
    }
    if sub.closed {
        let (lx, ly) = *out.last().unwrap_or(&sub.start);
        let dx = lx - sub.start.0;
        let dy = ly - sub.start.1;
        if dx * dx + dy * dy > 1e-18 {
            out.push(sub.start);
        }
    }
    out
}

/// 折线总长（逐段欧氏距离累加；空 / 单点折线为 0）。
pub fn polyline_length(pts: &[(f64, f64)]) -> f64 {
    pts.windows(2)
        .map(|w| {
            let dx = w[1].0 - w[0].0;
            let dy = w[1].1 - w[0].1;
            (dx * dx + dy * dy).sqrt()
        })
        .sum()
}

/// 按弧长等距重采样：返回 `(x, y, 累计弧长)` 三元组。
pub fn resample_by_arclength(pts: &[(f64, f64)], step: f64) -> Vec<(f64, f64, f64)> {
    if pts.is_empty() {
        return Vec::new();
    }
    if pts.len() == 1 || !step.is_finite() || step <= 0.0 {
        let mut out = Vec::with_capacity(pts.len());
        let mut s = 0.0;
        out.push((pts[0].0, pts[0].1, 0.0));
        for w in pts.windows(2) {
            let dx = w[1].0 - w[0].0;
            let dy = w[1].1 - w[0].1;
            s += (dx * dx + dy * dy).sqrt();
            out.push((w[1].0, w[1].1, s));
        }
        return out;
    }
    let mut out: Vec<(f64, f64, f64)> = vec![(pts[0].0, pts[0].1, 0.0)];
    let mut next_s = step;
    let mut walked = 0.0;
    for w in pts.windows(2) {
        let (ax, ay) = w[0];
        let (bx, by) = w[1];
        let dx = bx - ax;
        let dy = by - ay;
        let seg_len = (dx * dx + dy * dy).sqrt();
        if seg_len <= 0.0 {
            continue;
        }
        while walked + seg_len >= next_s {
            let t = (next_s - walked) / seg_len;
            out.push((ax + dx * t, ay + dy * t, next_s));
            next_s += step;
        }
        walked += seg_len;
    }
    let (lx, ly) = pts[pts.len() - 1];
    if walked - out.last().map(|p| p.2).unwrap_or(0.0) > 1e-9 {
        out.push((lx, ly, walked));
    }
    out
}

/// 折线上距 `p` 最近的点：返回 `(段号, 段内参数 t, 投影点)`（线性扫描）。
pub fn nearest_on_polyline(pts: &[(f64, f64)], p: (f64, f64)) -> (usize, f64, (f64, f64)) {
    if pts.is_empty() {
        return (0, 0.0, p);
    }
    if pts.len() == 1 {
        return (0, 0.0, pts[0]);
    }
    let mut best_index = 0usize;
    let mut best_t = 0.0f64;
    let mut best_point = pts[0];
    let mut best_d2 = f64::INFINITY;
    for (i, w) in pts.windows(2).enumerate() {
        let (ax, ay) = w[0];
        let (bx, by) = w[1];
        let dx = bx - ax;
        let dy = by - ay;
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((p.0 - ax) * dx + (p.1 - ay) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let proj = (ax + dx * t, ay + dy * t);
        let ex = p.0 - proj.0;
        let ey = p.1 - proj.1;
        let d2 = ex * ex + ey * ey;
        if d2 < best_d2 {
            best_d2 = d2;
            best_index = i;
            best_t = t;
            best_point = proj;
        }
    }
    (best_index, best_t, best_point)
}

/// 多环填充命中：点 `p` 是否在 `rings` 按 `rule` 围成的填充区内。
pub fn rings_fill_contains(rings: &[&[(f64, f64)]], rule: FillRule, p: (f64, f64)) -> bool {
    let mut crossings: i64 = 0;
    let mut winding: i64 = 0;
    for ring in rings {
        let count = ring.len();
        if count < 2 {
            continue;
        }
        let mut j = count - 1;
        for i in 0..count {
            let (xi, yi) = ring[i];
            let (xj, yj) = ring[j];
            if (yi > p.1) != (yj > p.1) {
                let t = (p.1 - yi) / (yj - yi);
                if p.0 < xi + t * (xj - xi) {
                    crossings += 1;
                    winding += if yj > yi { 1 } else { -1 };
                }
            }
            j = i;
        }
    }
    match rule {
        FillRule::EvenOdd => crossings % 2 == 1,
        FillRule::NonZero => winding != 0,
    }
}

/// 填充命中（§4.6）：点是否落在路径的填充区内（规范折线 + `fill_rule` 判定多环）。
pub fn path_fill_contains(subpaths: &[Subpath], fill_rule: FillRule, p: (f64, f64)) -> bool {
    let flattened: Vec<Vec<(f64, f64)>> = subpaths
        .iter()
        .map(|sub| flatten_subpath(sub, FLATTEN_TOL))
        .collect();
    let rings: Vec<&[(f64, f64)]> = flattened.iter().map(Vec::as_slice).collect();
    rings_fill_contains(&rings, fill_rule, p)
}

/// 曲线尺吸附（二期 `path_guide`）：把点列往一组引导折线的最近点拉。
pub fn snap_points_to_polylines(
    points: &[(f64, f64)],
    polylines: &[Vec<(f64, f64)>],
    radius: f64,
) -> Vec<(f64, f64)> {
    if !radius.is_finite() || radius <= 0.0 || polylines.is_empty() {
        return points.to_vec();
    }
    #[derive(Clone, Copy)]
    struct SnapSeg {
        ax: f64,
        ay: f64,
        dx: f64,
        dy: f64,
        len2: f64,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
    }
    struct SnapLine {
        min_x: f64,
        min_y: f64,
        max_x: f64,
        max_y: f64,
        single: Option<(f64, f64)>,
        segs: Vec<SnapSeg>,
    }
    let lines: Vec<SnapLine> = polylines
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| {
            if l.len() == 1 {
                let pt = l[0];
                SnapLine {
                    min_x: pt.0,
                    min_y: pt.1,
                    max_x: pt.0,
                    max_y: pt.1,
                    single: Some(pt),
                    segs: Vec::new(),
                }
            } else {
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                let mut segs = Vec::with_capacity(l.len() - 1);
                for w in l.windows(2) {
                    let (ax, ay) = w[0];
                    let (bx, by) = w[1];
                    let x0 = ax.min(bx);
                    let x1 = ax.max(bx);
                    let y0 = ay.min(by);
                    let y1 = ay.max(by);
                    min_x = min_x.min(x0);
                    min_y = min_y.min(y0);
                    max_x = max_x.max(x1);
                    max_y = max_y.max(y1);
                    let dx = bx - ax;
                    let dy = by - ay;
                    segs.push(SnapSeg {
                        ax,
                        ay,
                        dx,
                        dy,
                        len2: dx * dx + dy * dy,
                        x0,
                        y0,
                        x1,
                        y1,
                    });
                }
                SnapLine {
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                    single: None,
                    segs,
                }
            }
        })
        .collect();
    if lines.is_empty() {
        return points.to_vec();
    }
    let radius_sq = radius * radius;
    points
        .iter()
        .map(|&p| {
            let mut best_proj = p;
            let mut best_d2 = radius_sq;
            let mut found = false;
            for line in &lines {
                let bx = if p.0 < line.min_x {
                    line.min_x - p.0
                } else if p.0 > line.max_x {
                    p.0 - line.max_x
                } else {
                    0.0
                };
                let by = if p.1 < line.min_y {
                    line.min_y - p.1
                } else if p.1 > line.max_y {
                    p.1 - line.max_y
                } else {
                    0.0
                };
                if bx * bx + by * by >= best_d2 {
                    continue;
                }
                if let Some(pt) = line.single {
                    let dx = p.0 - pt.0;
                    let dy = p.1 - pt.1;
                    let d2 = dx * dx + dy * dy;
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_proj = pt;
                        found = true;
                    }
                    continue;
                }
                for seg in &line.segs {
                    let sx = if p.0 < seg.x0 {
                        seg.x0 - p.0
                    } else if p.0 > seg.x1 {
                        p.0 - seg.x1
                    } else {
                        0.0
                    };
                    let sy = if p.1 < seg.y0 {
                        seg.y0 - p.1
                    } else if p.1 > seg.y1 {
                        p.1 - seg.y1
                    } else {
                        0.0
                    };
                    if sx * sx + sy * sy >= best_d2 {
                        continue;
                    }
                    let t = if seg.len2 > 0.0 {
                        (((p.0 - seg.ax) * seg.dx + (p.1 - seg.ay) * seg.dy) / seg.len2)
                            .clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let proj = (seg.ax + seg.dx * t, seg.ay + seg.dy * t);
                    let ex = p.0 - proj.0;
                    let ey = p.1 - proj.1;
                    let d2 = ex * ex + ey * ey;
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_proj = proj;
                        found = true;
                    }
                }
            }
            if !found {
                return p;
            }
            let d = best_d2.sqrt();
            if d >= radius || d == 0.0 {
                return p;
            }
            let w = (1.0 - d / radius) * (1.0 - d / radius);
            (p.0 + w * (best_proj.0 - p.0), p.1 + w * (best_proj.1 - p.1))
        })
        .collect()
}

/// 描边命中（§4.6）：点到任一子路径规范折线的最近距离 ≤ `stroke_width / 2 + 2px 容差`。
pub fn path_stroke_contains(subpaths: &[Subpath], stroke_width: f64, p: (f64, f64)) -> bool {
    let limit = stroke_width / 2.0 + 2.0;
    subpaths.iter().any(|sub| {
        let flat = flatten_subpath(sub, FLATTEN_TOL);
        let (_, _, proj) = nearest_on_polyline(&flat, p);
        let dx = p.0 - proj.0;
        let dy = p.1 - proj.1;
        (dx * dx + dy * dy).sqrt() <= limit
    })
}

/// 控制柄侧（节点编辑用）：`In` 是进入该节点的段的第二控制点，
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleSide {
    /// 进入侧（上一段的 `c2`）。
    In,
    /// 离开侧（下一段的 `c1`）。
    Out,
}

impl HandleSide {
    /// 载荷里的字符串名（`in` / `out`）。
    pub fn as_str(&self) -> &'static str {
        match self {
            HandleSide::In => "in",
            HandleSide::Out => "out",
        }
    }

    /// 从载荷字符串解析；未知值返回 `None`（调用方报错，不静默降级）。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "in" => Some(HandleSide::In),
            "out" => Some(HandleSide::Out),
            _ => None,
        }
    }
}

/// 一条子路径的**节点（锚点）列**：节点 0 是 `start`，节点 k（≥1）是
pub fn node_anchors(sub: &Subpath) -> Vec<(f64, f64)> {
    let mut anchors = Vec::with_capacity(sub.segments.len() + 1);
    anchors.push(sub.start);
    for seg in &sub.segments {
        anchors.push(match *seg {
            PathSeg::Line { to } => to,
            PathSeg::Cubic { to, .. } => to,
        });
    }
    anchors
}

fn lerp_point(a: (f64, f64), b: (f64, f64), t: f64) -> (f64, f64) {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// 把 subpaths 序列化成等价的 SVG `d` 字符串（绝对命令 `M/L/C/Z`）。
pub fn subpaths_to_svg_d(subpaths: &[Subpath]) -> String {
    let mut out = String::new();
    for sub in subpaths {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&format!("M {} {}", sub.start.0, sub.start.1));
        for seg in &sub.segments {
            match *seg {
                PathSeg::Line { to } => {
                    out.push_str(&format!(" L {} {}", to.0, to.1));
                }
                PathSeg::Cubic { c1, c2, to } => {
                    out.push_str(&format!(
                        " C {} {} {} {} {} {}",
                        c1.0, c1.1, c2.0, c2.1, to.0, to.1
                    ));
                }
            }
        }
        if sub.closed {
            out.push_str(" Z");
        }
    }
    out
}

/// 路径总长：各子路径在生产容差 [`FLATTEN_TOL`] 下展平后的折线长之和。
pub fn subpaths_total_length(subpaths: &[Subpath]) -> f64 {
    subpaths
        .iter()
        .map(|sub| polyline_length(&flatten_subpath(sub, FLATTEN_TOL)))
        .sum()
}

/// 移动一个节点到 `to`（绝对坐标）。
pub fn move_path_node(sub: &mut Subpath, node: usize, to: (f64, f64)) -> Result<(), String> {
    if !to.0.is_finite() || !to.1.is_finite() {
        return Err(format!("目标点必须是有限数，得到 ({}, {})", to.0, to.1));
    }
    let anchors = node_anchors(sub);
    let Some(&old) = anchors.get(node) else {
        return Err(format!(
            "节点下标 {node} 越界（本子路径共 {} 个节点，下标 0..={}）",
            anchors.len(),
            anchors.len().saturating_sub(1)
        ));
    };
    let delta = (to.0 - old.0, to.1 - old.1);
    if node == 0 {
        sub.start = to;
    } else if let PathSeg::Cubic { c2, to: end, .. } = &mut sub.segments[node - 1] {
        *c2 = (c2.0 + delta.0, c2.1 + delta.1);
        *end = to;
    } else if let PathSeg::Line { to: end } = &mut sub.segments[node - 1] {
        *end = to;
    }
    if node < sub.segments.len() {
        if let PathSeg::Cubic { c1, .. } = &mut sub.segments[node] {
            *c1 = (c1.0 + delta.0, c1.1 + delta.1);
        }
    }
    Ok(())
}

/// 在第 `segment` 段的参数 `t`（0 < t < 1）处插入一个新节点，返回新节点
pub fn insert_path_node(sub: &mut Subpath, segment: usize, t: f64) -> Result<usize, String> {
    if !t.is_finite() || t <= 0.0 || t >= 1.0 {
        return Err(format!(
            "t 必须在 (0, 1) 开区间内（端点就是已有节点），得到 {t}"
        ));
    }
    let anchors = node_anchors(sub);
    if segment == sub.segments.len() && sub.closed && !sub.segments.is_empty() {
        let mid = lerp_point(*anchors.last().unwrap(), sub.start, t);
        sub.segments.push(PathSeg::Line { to: mid });
        return Ok(anchors.len());
    }
    let Some(seg) = sub.segments.get(segment).copied() else {
        return Err(format!(
            "段下标 {segment} 越界（本子路径共 {} 段，下标 0..={}）",
            sub.segments.len(),
            sub.segments.len().saturating_sub(1)
        ));
    };
    let p0 = anchors[segment];
    match seg {
        PathSeg::Line { to } => {
            let mid = lerp_point(p0, to, t);
            sub.segments[segment] = PathSeg::Line { to: mid };
            sub.segments.insert(segment + 1, PathSeg::Line { to });
        }
        PathSeg::Cubic { c1, c2, to } => {
            let q0 = lerp_point(p0, c1, t);
            let q1 = lerp_point(c1, c2, t);
            let q2 = lerp_point(c2, to, t);
            let r0 = lerp_point(q0, q1, t);
            let r1 = lerp_point(q1, q2, t);
            let m = lerp_point(r0, r1, t);
            sub.segments[segment] = PathSeg::Cubic {
                c1: q0,
                c2: r0,
                to: m,
            };
            sub.segments
                .insert(segment + 1, PathSeg::Cubic { c1: r1, c2: q2, to });
        }
    }
    Ok(segment + 1)
}

/// 删除一个节点。
pub fn delete_path_node(sub: &mut Subpath, node: usize) -> Result<(), String> {
    let anchors = node_anchors(sub);
    if node >= anchors.len() {
        return Err(format!(
            "节点下标 {node} 越界（本子路径共 {} 个节点，下标 0..={}）",
            anchors.len(),
            anchors.len().saturating_sub(1)
        ));
    }
    if sub.segments.len() < 2 {
        return Err("子路径只剩一段，删节点会让它没有段（先 insert_node 或整条重画）".to_owned());
    }
    if node == 0 {
        let new_start = anchors[1];
        sub.segments.remove(0);
        sub.start = new_start;
        return Ok(());
    }
    if node == anchors.len() - 1 {
        sub.segments.pop();
        return Ok(());
    }
    let incoming = sub.segments[node - 1];
    let outgoing = sub.segments[node];
    let deleted = anchors[node];
    let target = match outgoing {
        PathSeg::Line { to } => to,
        PathSeg::Cubic { to, .. } => to,
    };
    let merged = match (incoming, outgoing) {
        (PathSeg::Line { .. }, PathSeg::Line { .. }) => PathSeg::Line { to: target },
        _ => {
            let c1 = match incoming {
                PathSeg::Cubic { c1, .. } => c1,
                PathSeg::Line { .. } => deleted,
            };
            let c2 = match outgoing {
                PathSeg::Cubic { c2, .. } => c2,
                PathSeg::Line { .. } => deleted,
            };
            PathSeg::Cubic { c1, c2, to: target }
        }
    };
    sub.segments[node - 1] = merged;
    sub.segments.remove(node);
    Ok(())
}

/// 设置一个节点一侧的控制柄到 `to`（绝对坐标）。
pub fn set_path_handle(
    sub: &mut Subpath,
    node: usize,
    side: HandleSide,
    to: (f64, f64),
) -> Result<(), String> {
    if !to.0.is_finite() || !to.1.is_finite() {
        return Err(format!("控制点必须是有限数，得到 ({}, {})", to.0, to.1));
    }
    let anchors = node_anchors(sub);
    if node >= anchors.len() {
        return Err(format!(
            "节点下标 {node} 越界（本子路径共 {} 个节点，下标 0..={}）",
            anchors.len(),
            anchors.len().saturating_sub(1)
        ));
    }
    match side {
        HandleSide::Out => {
            if node < sub.segments.len() {
                match &mut sub.segments[node] {
                    PathSeg::Cubic { c1, .. } => *c1 = to,
                    slot @ PathSeg::Line { .. } => {
                        let PathSeg::Line { to: end } = *slot else {
                            unreachable!()
                        };
                        *slot = PathSeg::Cubic {
                            c1: to,
                            c2: lerp_point(anchors[node], end, 2.0 / 3.0),
                            to: end,
                        };
                    }
                }
                Ok(())
            } else if sub.closed && !sub.segments.is_empty() {
                let last = anchors[node];
                sub.segments.push(PathSeg::Cubic {
                    c1: to,
                    c2: lerp_point(last, sub.start, 2.0 / 3.0),
                    to: sub.start,
                });
                Ok(())
            } else {
                Err(format!(
                    "节点 {node} 是开放子路径的末节点，没有 out 控制柄（其后没有段）"
                ))
            }
        }
        HandleSide::In => {
            if node > 0 {
                match &mut sub.segments[node - 1] {
                    PathSeg::Cubic { c2, .. } => *c2 = to,
                    slot @ PathSeg::Line { .. } => {
                        let PathSeg::Line { to: end } = *slot else {
                            unreachable!()
                        };
                        *slot = PathSeg::Cubic {
                            c1: lerp_point(anchors[node - 1], end, 1.0 / 3.0),
                            c2: to,
                            to: end,
                        };
                    }
                }
                Ok(())
            } else if sub.closed && !sub.segments.is_empty() {
                let last = *anchors.last().unwrap();
                sub.segments.push(PathSeg::Cubic {
                    c1: lerp_point(last, sub.start, 1.0 / 3.0),
                    c2: to,
                    to: sub.start,
                });
                Ok(())
            } else {
                Err(format!(
                    "节点 {node} 是开放子路径的首节点，没有 in 控制柄（其前没有段）"
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 固定种子伪随机（xorshift64），只出现在测试里。
    struct Rng(u64);

    impl Rng {
        fn next_unit(&mut self) -> f64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            (x % 1_000_000) as f64 / 1_000_000.0
        }

        fn coord(&mut self) -> f64 {
            self.next_unit() * 8000.0 - 4000.0
        }
    }

    fn point_to_polyline_distance(pts: &[(f64, f64)], p: (f64, f64)) -> f64 {
        let (_, _, proj) = nearest_on_polyline(pts, p);
        let dx = p.0 - proj.0;
        let dy = p.1 - proj.1;
        (dx * dx + dy * dy).sqrt()
    }

    #[test]
    fn flatten_straight_and_degenerate() {
        let line = Subpath {
            start: (0.0, 0.0),
            segments: vec![
                PathSeg::Line { to: (10.0, 0.0) },
                PathSeg::Line { to: (10.0, 10.0) },
            ],
            closed: false,
        };
        assert_eq!(
            flatten_subpath(&line, FLATTEN_TOL),
            vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]
        );
        let dot = Subpath {
            start: (5.0, 5.0),
            segments: vec![PathSeg::Cubic {
                c1: (5.0, 5.0),
                c2: (5.0, 5.0),
                to: (5.0, 5.0),
            }],
            closed: false,
        };
        let flat = flatten_subpath(&dot, FLATTEN_TOL);
        assert!(flat.iter().all(|&pt| pt == (5.0, 5.0)));
        let empty = Subpath {
            start: (1.0, 2.0),
            segments: vec![],
            closed: false,
        };
        assert_eq!(flatten_subpath(&empty, FLATTEN_TOL), vec![(1.0, 2.0)]);
        let curve = Subpath {
            start: (0.0, 0.0),
            segments: vec![PathSeg::Cubic {
                c1: (0.0, 100.0),
                c2: (100.0, 100.0),
                to: (100.0, 0.0),
            }],
            closed: false,
        };
        assert_eq!(
            flatten_subpath(&curve, 0.0),
            flatten_subpath(&curve, FLATTEN_TOL)
        );
        assert_eq!(
            flatten_subpath(&curve, f64::NAN),
            flatten_subpath(&curve, FLATTEN_TOL)
        );
    }

    #[test]
    fn flatten_accuracy_property() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut max_deviation: f64 = 0.0;
        for case in 0..1000 {
            let p0 = (rng.coord(), rng.coord());
            let sub = Subpath {
                start: p0,
                segments: vec![PathSeg::Cubic {
                    c1: (rng.coord(), rng.coord()),
                    c2: (rng.coord(), rng.coord()),
                    to: (rng.coord(), rng.coord()),
                }],
                closed: false,
            };
            let PathSeg::Cubic { c1, c2, to } = sub.segments[0] else {
                unreachable!()
            };
            let flat = flatten_subpath(&sub, 0.10);
            assert!(flat.len() >= 2, "case {case}：展平点列过短");
            assert_eq!(flat[0], p0);
            assert_eq!(*flat.last().unwrap(), to);
            for s in 0..=200 {
                let t = s as f64 / 200.0;
                let point = cubic_at(p0, c1, c2, to, t);
                let d = point_to_polyline_distance(&flat, point);
                if d > max_deviation {
                    max_deviation = d;
                }
            }
        }
        println!("flatten_accuracy_property: max_deviation = {max_deviation}");
        assert!(
            max_deviation <= 0.11,
            "展平弦差 max = {max_deviation} 超过 0.11（先调 Wang 常数再谈其他）"
        );
    }

    #[test]
    fn flatten_deterministic_bitwise() {
        let sub = Subpath {
            start: (12.5, -40.25),
            segments: vec![
                PathSeg::Cubic {
                    c1: (300.0, 400.0),
                    c2: (-500.0, 100.0),
                    to: (700.0, -800.0),
                },
                PathSeg::Line { to: (0.0, 0.0) },
                PathSeg::Cubic {
                    c1: (1.0, 2.0),
                    c2: (3.0, 4.0),
                    to: (12.5, -40.25),
                },
            ],
            closed: true,
        };
        let a = flatten_subpath(&sub, FLATTEN_TOL);
        let b = flatten_subpath(&sub, FLATTEN_TOL);
        assert_eq!(a.len(), b.len());
        for (pa, pb) in a.iter().zip(b.iter()) {
            assert_eq!(pa.0.to_bits(), pb.0.to_bits());
            assert_eq!(pa.1.to_bits(), pb.1.to_bits());
        }
    }

    #[test]
    fn flatten_closed_returns_to_start() {
        let mut sub = Subpath {
            start: (0.0, 0.0),
            segments: vec![
                PathSeg::Line { to: (50.0, 0.0) },
                PathSeg::Cubic {
                    c1: (50.0, 50.0),
                    c2: (0.0, 50.0),
                    to: (10.0, 10.0),
                },
            ],
            closed: true,
        };
        let flat = flatten_subpath(&sub, FLATTEN_TOL);
        assert_eq!(*flat.last().unwrap(), sub.start, "闭合路径必须回首点");
        sub.closed = false;
        let flat = flatten_subpath(&sub, FLATTEN_TOL);
        assert_eq!(*flat.last().unwrap(), (10.0, 10.0), "开放路径不得回首点");
    }

    #[test]
    fn resample_uniform_on_circle() {
        let k = 0.552284749830951f64 * 100.0;
        let arc = |c1: (f64, f64), c2: (f64, f64), to: (f64, f64)| PathSeg::Cubic { c1, c2, to };
        let sub = Subpath {
            start: (200.0, 100.0),
            segments: vec![
                arc((200.0, 100.0 + k), (100.0 + k, 200.0), (100.0, 200.0)),
                arc((100.0 - k, 200.0), (0.0, 100.0 + k), (0.0, 100.0)),
                arc((0.0, 100.0 - k), (100.0 - k, 0.0), (100.0, 0.0)),
                arc((100.0 + k, 0.0), (200.0, 100.0 - k), (200.0, 100.0)),
            ],
            closed: true,
        };
        let flat = flatten_subpath(&sub, FLATTEN_TOL);
        let total = polyline_length(&flat);
        assert!((total - 628.318).abs() < 6.3, "圆近似总长异常：{total}");
        let step = 25.0;
        let samples = resample_by_arclength(&flat, step);
        assert!(samples.len() > 20);
        for pair in samples.windows(2) {
            let ds = pair[1].2 - pair[0].2;
            if pair[1].2 < total - 1e-9 {
                assert!(
                    (ds - step).abs() <= step * 0.01,
                    "重采样弧长不均匀：ds = {ds}（step = {step}）"
                );
            }
        }
        for (x, y, _) in &samples {
            let r = ((x - 100.0) * (x - 100.0) + (y - 100.0) * (y - 100.0)).sqrt();
            assert!((r - 100.0).abs() < 0.5, "采样点偏离圆周：r = {r}");
        }
    }

    #[test]
    fn fill_contains_respects_both_rules() {
        fn square(x: f64, y: f64, size: f64, reversed: bool) -> Subpath {
            let corners = [(x, y), (x + size, y), (x + size, y + size), (x, y + size)];
            let order: Vec<(f64, f64)> = if reversed {
                vec![corners[0], corners[3], corners[2], corners[1]]
            } else {
                corners.to_vec()
            };
            Subpath {
                start: order[0],
                segments: order[1..].iter().map(|&to| PathSeg::Line { to }).collect(),
                closed: true,
            }
        }
        let outer = square(0.0, 0.0, 100.0, false);
        let inner_same = square(25.0, 25.0, 50.0, false);
        let inner_reversed = square(25.0, 25.0, 50.0, true);
        let center = (50.0, 50.0);
        let ring_only = (10.0, 10.0);
        let outside = (200.0, 200.0);
        let subs = vec![outer.clone(), inner_same];
        assert!(!path_fill_contains(&subs, FillRule::EvenOdd, center));
        assert!(path_fill_contains(&subs, FillRule::NonZero, center));
        let subs = vec![outer.clone(), inner_reversed];
        assert!(!path_fill_contains(&subs, FillRule::EvenOdd, center));
        assert!(!path_fill_contains(&subs, FillRule::NonZero, center));
        let subs = vec![outer];
        assert!(path_fill_contains(&subs, FillRule::EvenOdd, ring_only));
        assert!(path_fill_contains(&subs, FillRule::NonZero, ring_only));
        assert!(!path_fill_contains(&subs, FillRule::EvenOdd, outside));
        assert!(!path_fill_contains(&subs, FillRule::NonZero, outside));
    }

    #[test]
    fn stroke_contains_uses_distance_to_polyline() {
        let line = Subpath {
            start: (0.0, 0.0),
            segments: vec![PathSeg::Line { to: (100.0, 0.0) }],
            closed: false,
        };
        assert!(path_stroke_contains(
            std::slice::from_ref(&line),
            10.0,
            (50.0, 6.0)
        ));
        assert!(!path_stroke_contains(
            std::slice::from_ref(&line),
            10.0,
            (50.0, 8.0)
        ));
        assert!(path_stroke_contains(&[line], 10.0, (106.0, 0.0)));
    }

    #[test]
    fn snap_pulls_points_by_quadratic_weight() {
        let guide = vec![vec![(0.0, 0.0), (100.0, 0.0)]];
        let out = snap_points_to_polylines(&[(50.0, 5.0)], &guide, 10.0);
        assert_eq!(out, vec![(50.0, 3.75)]);
        let out = snap_points_to_polylines(&[(50.0, 0.0)], &guide, 10.0);
        assert_eq!(out, vec![(50.0, 0.0)]);
        let out = snap_points_to_polylines(&[(50.0, 10.0), (50.0, 25.0)], &guide, 10.0);
        assert_eq!(out, vec![(50.0, 10.0), (50.0, 25.0)]);
        let guides = vec![
            vec![(0.0, 0.0), (100.0, 0.0)],
            vec![(0.0, 20.0), (100.0, 20.0)],
        ];
        let out = snap_points_to_polylines(&[(50.0, 16.0)], &guides, 10.0);
        assert!((out[0].1 - 17.44).abs() < 1e-9, "实测 {}", out[0].1);
        let out = snap_points_to_polylines(&[(50.0, 5.0)], &guide, 0.0);
        assert_eq!(out, vec![(50.0, 5.0)]);
    }

    fn sample_curve() -> Subpath {
        Subpath {
            start: (0.0, 0.0),
            segments: vec![
                PathSeg::Cubic {
                    c1: (10.0, 40.0),
                    c2: (50.0, 40.0),
                    to: (60.0, 0.0),
                },
                PathSeg::Line { to: (60.0, 60.0) },
            ],
            closed: false,
        }
    }

    #[test]
    fn svg_d_serialization_is_exact_text() {
        let subs = vec![
            Subpath {
                start: (0.1, -20.5),
                segments: vec![
                    PathSeg::Line { to: (30.0, 40.25) },
                    PathSeg::Cubic {
                        c1: (1.0, 2.0),
                        c2: (3.0, 4.0),
                        to: (5.0, 6.0),
                    },
                ],
                closed: true,
            },
            Subpath {
                start: (7.0, 8.0),
                segments: vec![PathSeg::Line { to: (9.0, 10.0) }],
                closed: false,
            },
        ];
        assert_eq!(
            subpaths_to_svg_d(&subs),
            "M 0.1 -20.5 L 30 40.25 C 1 2 3 4 5 6 Z M 7 8 L 9 10"
        );
        assert_eq!(subpaths_to_svg_d(&[]), "");
    }

    #[test]
    fn total_length_matches_pythagoras() {
        let open = Subpath {
            start: (0.0, 0.0),
            segments: vec![
                PathSeg::Line { to: (30.0, 0.0) },
                PathSeg::Line { to: (30.0, 40.0) },
            ],
            closed: false,
        };
        assert_eq!(subpaths_total_length(std::slice::from_ref(&open)), 70.0);
        let mut closed = open;
        closed.closed = true;
        assert_eq!(subpaths_total_length(&[closed]), 120.0);
        let curve = sample_curve();
        let len = subpaths_total_length(std::slice::from_ref(&curve));
        let chord = 60.0 + 60.0;
        assert!(
            len > 60.0 && len < chord + 80.0,
            "曲线长 {len} 应在合理区间"
        );
    }

    #[test]
    fn move_node_translates_handles_rigidly() {
        let mut sub = sample_curve();
        move_path_node(&mut sub, 1, (70.0, 10.0)).unwrap();
        assert_eq!(
            sub.segments[0],
            PathSeg::Cubic {
                c1: (10.0, 40.0),
                c2: (60.0, 50.0),
                to: (70.0, 10.0),
            }
        );
        assert_eq!(sub.segments[1], PathSeg::Line { to: (60.0, 60.0) });
        assert_eq!(sub.start, (0.0, 0.0));
        move_path_node(&mut sub, 0, (-5.0, -5.0)).unwrap();
        assert_eq!(sub.start, (-5.0, -5.0));
        assert_eq!(
            sub.segments[0],
            PathSeg::Cubic {
                c1: (5.0, 35.0),
                c2: (60.0, 50.0),
                to: (70.0, 10.0),
            }
        );
        let before = sub.clone();
        assert!(move_path_node(&mut sub, 3, (0.0, 0.0)).is_err());
        assert!(move_path_node(&mut sub, 0, (f64::NAN, 0.0)).is_err());
        assert_eq!(sub, before);
    }

    #[test]
    fn insert_node_on_line_is_bitwise_geometry_preserving() {
        let mut sub = Subpath {
            start: (0.0, 0.0),
            segments: vec![PathSeg::Line { to: (30.0, 40.0) }],
            closed: false,
        };
        let len_before = subpaths_total_length(std::slice::from_ref(&sub));
        let index = insert_path_node(&mut sub, 0, 0.5).unwrap();
        assert_eq!(index, 1);
        assert_eq!(
            node_anchors(&sub),
            vec![(0.0, 0.0), (15.0, 20.0), (30.0, 40.0)]
        );
        assert_eq!(
            subpaths_total_length(std::slice::from_ref(&sub)),
            len_before
        );
        assert_eq!(len_before, 50.0);
        assert!(insert_path_node(&mut sub, 0, 0.0).is_err());
        assert!(insert_path_node(&mut sub, 0, 1.0).is_err());
        assert!(insert_path_node(&mut sub, 5, 0.5).is_err());
    }

    #[test]
    fn insert_node_on_cubic_keeps_curve_and_lands_on_it() {
        let mut sub = sample_curve();
        let p0 = sub.start;
        let PathSeg::Cubic { c1, c2, to } = sub.segments[0] else {
            unreachable!()
        };
        let len_before = subpaths_total_length(std::slice::from_ref(&sub));
        let index = insert_path_node(&mut sub, 0, 0.5).unwrap();
        assert_eq!(index, 1);
        let anchor = node_anchors(&sub)[1];
        let truth = cubic_at(p0, c1, c2, to, 0.5);
        assert!(
            (anchor.0 - truth.0).abs() < 1e-9 && (anchor.1 - truth.1).abs() < 1e-9,
            "新锚点 {anchor:?} 应落在原曲线上（真值 {truth:?}）"
        );
        let len_after = subpaths_total_length(std::slice::from_ref(&sub));
        assert!(
            (len_after - len_before).abs() < 0.05,
            "切分前后总长应近恒等：{len_before} → {len_after}"
        );
        assert_eq!(node_anchors(&sub)[2], (60.0, 0.0));
        assert_eq!(sub.segments.len(), 3);
    }

    #[test]
    fn insert_node_on_closing_segment_materializes_anchor() {
        let mut sub = Subpath {
            start: (0.0, 0.0),
            segments: vec![
                PathSeg::Line { to: (40.0, 0.0) },
                PathSeg::Line { to: (40.0, 40.0) },
            ],
            closed: true,
        };
        let index = insert_path_node(&mut sub, 2, 0.5).unwrap();
        assert_eq!(index, 3);
        assert_eq!(node_anchors(&sub)[3], (20.0, 20.0));
        assert!(sub.closed);
        let len = subpaths_total_length(std::slice::from_ref(&sub));
        assert!(
            (len - (80.0 + 40.0 * 2.0f64.sqrt())).abs() < 1e-9,
            "总长 {len}"
        );
    }

    #[test]
    fn delete_node_merges_neighbours_by_the_documented_rule() {
        let mut sub = Subpath {
            start: (0.0, 0.0),
            segments: vec![
                PathSeg::Line { to: (30.0, 0.0) },
                PathSeg::Line { to: (30.0, 40.0) },
            ],
            closed: false,
        };
        delete_path_node(&mut sub, 1).unwrap();
        assert_eq!(sub.segments, vec![PathSeg::Line { to: (30.0, 40.0) }]);
        assert_eq!(subpaths_total_length(std::slice::from_ref(&sub)), 50.0);
        let mut sub2 = Subpath {
            start: (0.0, 0.0),
            segments: vec![
                PathSeg::Line { to: (10.0, 0.0) },
                PathSeg::Line { to: (10.0, 10.0) },
            ],
            closed: false,
        };
        delete_path_node(&mut sub2, 0).unwrap();
        assert_eq!(sub2.start, (10.0, 0.0));
        assert_eq!(sub2.segments.len(), 1);
        let mut sub3 = Subpath {
            start: (0.0, 0.0),
            segments: vec![
                PathSeg::Line { to: (20.0, 0.0) },
                PathSeg::Cubic {
                    c1: (30.0, 10.0),
                    c2: (40.0, 10.0),
                    to: (50.0, 0.0),
                },
            ],
            closed: false,
        };
        delete_path_node(&mut sub3, 1).unwrap();
        assert_eq!(
            sub3.segments,
            vec![PathSeg::Cubic {
                c1: (20.0, 0.0),
                c2: (40.0, 10.0),
                to: (50.0, 0.0),
            }]
        );
        assert!(delete_path_node(&mut sub3, 0).is_err());
        let mut sub4 = sample_curve();
        assert!(delete_path_node(&mut sub4, 9).is_err());
    }

    #[test]
    fn set_handle_promotes_lines_and_materializes_closing_segment() {
        let mut sub = Subpath {
            start: (0.0, 0.0),
            segments: vec![PathSeg::Line { to: (30.0, 60.0) }],
            closed: false,
        };
        set_path_handle(&mut sub, 0, HandleSide::Out, (5.0, 30.0)).unwrap();
        assert_eq!(
            sub.segments[0],
            PathSeg::Cubic {
                c1: (5.0, 30.0),
                c2: (20.0, 40.0),
                to: (30.0, 60.0),
            }
        );
        set_path_handle(&mut sub, 1, HandleSide::In, (25.0, 55.0)).unwrap();
        assert_eq!(
            sub.segments[0],
            PathSeg::Cubic {
                c1: (5.0, 30.0),
                c2: (25.0, 55.0),
                to: (30.0, 60.0),
            }
        );
        assert!(set_path_handle(&mut sub, 0, HandleSide::In, (0.0, 0.0)).is_err());
        assert!(set_path_handle(&mut sub, 1, HandleSide::Out, (0.0, 0.0)).is_err());
        let mut tri = Subpath {
            start: (0.0, 0.0),
            segments: vec![
                PathSeg::Line { to: (40.0, 0.0) },
                PathSeg::Line { to: (40.0, 40.0) },
            ],
            closed: true,
        };
        set_path_handle(&mut tri, 0, HandleSide::In, (10.0, 30.0)).unwrap();
        assert_eq!(tri.segments.len(), 3);
        let PathSeg::Cubic { c1, c2, to } = tri.segments[2] else {
            panic!("回首段应落成三次段，实测 {:?}", tri.segments[2]);
        };
        assert_eq!(to, (0.0, 0.0));
        assert_eq!(c2, (10.0, 30.0));
        assert!((c1.0 - 80.0 / 3.0).abs() < 1e-9 && (c1.1 - 80.0 / 3.0).abs() < 1e-9);
        assert_eq!(HandleSide::parse("in"), Some(HandleSide::In));
        assert_eq!(HandleSide::parse("out"), Some(HandleSide::Out));
        assert_eq!(HandleSide::parse("sideways"), None);
    }
}
