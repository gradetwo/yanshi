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
#[path = "path_tests.rs"]
mod tests;
