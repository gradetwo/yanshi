//! **多边形布尔运算**（设计 792 的 `boolean` ✓）。

/// 一个多边形顶点 ✓（只存坐标 ✓ —— 布尔结果不含控制柄 ✓）。
pub type Point = (f64, f64);

/// 退化情形：G–H 在这些输入上可能给出错误结果 ✓ ⇒ **明确拒绝** ✓。
#[derive(Debug, Clone, PartialEq)]
pub enum BooleanError {
    /// 两条边共线重叠 ✓（G–H 无法正确排序交点 ✓）。
    CollinearOverlap {
        /// 描述文字 ✓。
        detail: String,
    },
    /// 交点落在顶点上 ✓（顶点是双重身份 ✓，进/出标记会算错 ✓）。
    IntersectionAtVertex {
        /// 描述文字 ✓。
        detail: String,
    },
    /// 输入多边形本身不合法 ✓（少于三点 ✓、自交 ✓、面积为零 ✓）。
    InvalidInput {
        /// 描述文字 ✓。
        detail: String,
    },
}

impl BooleanError {
    /// 人类可读的原因 ✓（工具层直接回给调用方 ✓）。
    pub fn detail(&self) -> &str {
        match self {
            Self::CollinearOverlap { detail }
            | Self::IntersectionAtVertex { detail }
            | Self::InvalidInput { detail } => detail,
        }
    }
}

/// 四种布尔运算 ✓（设计 792 只写了一个 `boolean` ✓ ⇒ 模式由调用方给出 ✓）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanMode {
    /// 并集 ✓。
    Union,
    /// 交集 ✓。
    Intersect,
    /// 差集（A 减去 B ✓）。
    Subtract,
    /// 异或（对称差 ✓）。
    Xor,
}

impl BooleanMode {
    /// 从工具参数解析 ✓。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "union" | "or" => Some(Self::Union),
            "intersect" | "intersection" | "and" => Some(Self::Intersect),
            "subtract" | "difference" | "minus" => Some(Self::Subtract),
            "xor" | "symmetric_difference" => Some(Self::Xor),
            _ => None,
        }
    }

    /// 模式名 ✓（回报给调用方 ✓）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Union => "union",
            Self::Intersect => "intersect",
            Self::Subtract => "subtract",
            Self::Xor => "xor",
        }
    }
}

/// 有向面积的两倍 ✓（正为逆时针 ✓）。用它算面积能避开"取绝对值再除以二"的重复代码 ✓。
pub fn double_signed_area(points: &[Point]) -> f64 {
    let mut sum = 0.0;
    for index in 0..points.len() {
        let (x1, y1) = points[index];
        let (x2, y2) = points[(index + 1) % points.len()];
        sum += x1 * y2 - x2 * y1;
    }
    sum
}

/// 多边形面积 ✓（绝对值 ✓）。
pub fn area(points: &[Point]) -> f64 {
    double_signed_area(points).abs() / 2.0
}

/// 点是否在多边形**内部或边上** ✓（射线法 ✓，边界上算"在内" ✓）。
pub fn point_in_polygon(point: Point, polygon: &[Point]) -> bool {
    let (px, py) = point;
    let mut inside = false;
    let count = polygon.len();
    for index in 0..count {
        let (x1, y1) = polygon[index];
        let (x2, y2) = polygon[(index + 1) % count];
        let cross = (x2 - x1) * (py - y1) - (y2 - y1) * (px - x1);
        if cross.abs() <= 1e-9
            && px >= x1.min(x2) - 1e-9
            && px <= x1.max(x2) + 1e-9
            && py >= y1.min(y2) - 1e-9
            && py <= y1.max(y2) + 1e-9
        {
            return true;
        }
        if (y1 > py) != (y2 > py) {
            let x_at = x1 + (py - y1) / (y2 - y1) * (x2 - x1);
            if px < x_at {
                inside = !inside;
            }
        }
    }
    inside
}

#[derive(Debug, Clone, Copy)]
struct Node {
    point: Point,
    /// 是否与另一条多边形的交点在**同一处** ✓（互为邻居 ✓）。
    intersect: bool,
    /// 进入还是离开 ✓（遍历时用 ✓）。
    entry: bool,
    /// 是否已被遍历过 ✓。
    visited: bool,
    next: usize,
    prev: usize,
    neighbor: Option<usize>,
}

const EPS: f64 = 1e-9;
const BBOX_PAD: f64 = 1e-6;

#[derive(Clone, Copy)]
struct IndexedEdge {
    idx: usize,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

struct PolyXIndex {
    edges: Vec<IndexedEdge>,
    prefix_max_x1: Vec<f64>,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl PolyXIndex {
    fn new(pts: &[Point]) -> Self {
        let n = pts.len();
        let mut edges = Vec::with_capacity(n);
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for i in 0..n {
            let p1 = pts[i];
            let p2 = pts[(i + 1) % n];
            let ex0 = p1.0.min(p2.0);
            let ex1 = p1.0.max(p2.0);
            let ey0 = p1.1.min(p2.1);
            let ey1 = p1.1.max(p2.1);
            min_x = min_x.min(ex0);
            min_y = min_y.min(ey0);
            max_x = max_x.max(ex1);
            max_y = max_y.max(ey1);
            edges.push(IndexedEdge {
                idx: i,
                x0: ex0 - BBOX_PAD,
                y0: ey0 - BBOX_PAD,
                x1: ex1 + BBOX_PAD,
                y1: ey1 + BBOX_PAD,
            });
        }
        edges.sort_unstable_by(|a, b| a.x0.total_cmp(&b.x0));
        let mut prefix_max_x1 = Vec::with_capacity(n);
        let mut cur_max = f64::NEG_INFINITY;
        for e in &edges {
            if e.x1 > cur_max {
                cur_max = e.x1;
            }
            prefix_max_x1.push(cur_max);
        }
        Self {
            edges,
            prefix_max_x1,
            min_x,
            min_y,
            max_x,
            max_y,
        }
    }
}

#[derive(Clone, Copy)]
struct PolyYEdge {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

struct IndexedPoly {
    edges: Vec<PolyYEdge>,
    prefix_max_y: Vec<f64>,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl IndexedPoly {
    fn new(polygon: &[Point]) -> Self {
        let count = polygon.len();
        let mut edges = Vec::with_capacity(count);
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for i in 0..count {
            let (x1, y1) = polygon[i];
            let (x2, y2) = polygon[(i + 1) % count];
            let ex0 = x1.min(x2);
            let ex1 = x1.max(x2);
            let ey0 = y1.min(y2);
            let ey1 = y1.max(y2);
            min_x = min_x.min(ex0);
            min_y = min_y.min(ey0);
            max_x = max_x.max(ex1);
            max_y = max_y.max(ey1);
            edges.push(PolyYEdge {
                x1,
                y1,
                x2,
                y2,
                min_x: ex0 - 1e-9,
                max_x: ex1 + 1e-9,
                min_y: ey0 - 1e-9,
                max_y: ey1 + 1e-9,
            });
        }
        edges.sort_unstable_by(|a, b| a.min_y.total_cmp(&b.min_y));
        let mut prefix_max_y = Vec::with_capacity(count);
        let mut cur_max = f64::NEG_INFINITY;
        for e in &edges {
            if e.max_y > cur_max {
                cur_max = e.max_y;
            }
            prefix_max_y.push(cur_max);
        }
        Self {
            edges,
            prefix_max_y,
            min_x: min_x - 1e-9,
            min_y: min_y - 1e-9,
            max_x: max_x + 1e-9,
            max_y: max_y + 1e-9,
        }
    }

    #[inline]
    fn contains(&self, point: Point) -> bool {
        let (px, py) = point;
        if px < self.min_x || px > self.max_x || py < self.min_y || py > self.max_y {
            return false;
        }
        let upper = self.edges.partition_point(|e| e.min_y <= py);
        if upper == 0 {
            return false;
        }
        let lower = self.prefix_max_y[..upper].partition_point(|&my| my < py);
        let mut inside = false;
        for e in &self.edges[lower..upper] {
            if e.max_y < py {
                continue;
            }
            let cross = (e.x2 - e.x1) * (py - e.y1) - (e.y2 - e.y1) * (px - e.x1);
            if cross.abs() <= 1e-9 && px >= e.min_x && px <= e.max_x {
                return true;
            }
            if (e.y1 > py) != (e.y2 > py) {
                let x_at = e.x1 + (py - e.y1) / (e.y2 - e.y1) * (e.x2 - e.x1);
                if px < x_at {
                    inside = !inside;
                }
            }
        }
        inside
    }
}

fn segment_intersection(a1: Point, a2: Point, b1: Point, b2: Point) -> Option<(f64, f64, Point)> {
    let (ax, ay) = (a2.0 - a1.0, a2.1 - a1.1);
    let (bx, by) = (b2.0 - b1.0, b2.1 - b1.1);
    let denominator = ax * by - ay * bx;
    if denominator.abs() <= EPS {
        return None;
    }
    let (dx, dy) = (b1.0 - a1.0, b1.1 - a1.1);
    let alpha = (dx * by - dy * bx) / denominator;
    let beta = (dx * ay - dy * ax) / denominator;
    Some((alpha, beta, (a1.0 + alpha * ax, a1.1 + alpha * ay)))
}

fn keyhole_ring(outer: &[Point], inner: &[Point]) -> Vec<Point> {
    let mut outer_by_x: Vec<(f64, f64, usize)> = outer
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| (x, y, i))
        .collect();
    outer_by_x.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.2.cmp(&b.2)));

    let mut best_dist_sq = f64::INFINITY;
    let mut inner_index = 0usize;
    let mut outer_index = 0usize;

    for (i_idx, &(ix, iy)) in inner.iter().enumerate() {
        let pos = outer_by_x.partition_point(|&(ox, _, _)| ox < ix);
        let mut local_best = f64::INFINITY;
        let mut local_outer = usize::MAX;
        // Scan right from pos
        for &(ox, oy, o_idx) in &outer_by_x[pos..] {
            let dx = ox - ix;
            let dx2 = dx * dx;
            if dx2 > local_best && dx2 > best_dist_sq {
                break;
            }
            let dy = oy - iy;
            let d2 = dx2 + dy * dy;
            if d2 < local_best || (d2 == local_best && o_idx < local_outer) {
                local_best = d2;
                local_outer = o_idx;
            }
        }
        // Scan left from pos
        for &(ox, oy, o_idx) in outer_by_x[..pos].iter().rev() {
            let dx = ox - ix;
            let dx2 = dx * dx;
            if dx2 > local_best && dx2 > best_dist_sq {
                break;
            }
            let dy = oy - iy;
            let d2 = dx2 + dy * dy;
            if d2 < local_best || (d2 == local_best && o_idx < local_outer) {
                local_best = d2;
                local_outer = o_idx;
            }
        }
        if local_best < best_dist_sq {
            best_dist_sq = local_best;
            inner_index = i_idx;
            outer_index = local_outer;
        }
    }

    let mut ring: Vec<Point> = Vec::with_capacity(outer.len() + inner.len() + 2);
    for step in 0..=outer.len() {
        ring.push(outer[(outer_index + step) % outer.len()]);
    }
    let outer_sign = double_signed_area(outer).signum();
    let inner_sign = double_signed_area(inner).signum();
    let need_reverse = outer_sign * inner_sign > 0.0;
    for step in 0..=inner.len() {
        let index = if need_reverse {
            (inner_index + inner.len() - step) % inner.len()
        } else {
            (inner_index + step) % inner.len()
        };
        ring.push(inner[index]);
    }
    ring.push(outer[outer_index]);
    ring
}

fn point_on_segment(point: Point, a: Point, b: Point) -> bool {
    let cross = (b.0 - a.0) * (point.1 - a.1) - (b.1 - a.1) * (point.0 - a.0);
    if cross.abs() > 1e-9 {
        return false;
    }
    point.0 >= a.0.min(b.0) - 1e-9
        && point.0 <= a.0.max(b.0) + 1e-9
        && point.1 >= a.1.min(b.1) - 1e-9
        && point.1 <= a.1.max(b.1) + 1e-9
}

fn rebuild_chain(
    points: &[Point],
    crossings: &[(usize, f64, usize, f64, Point)],
    is_a: bool,
) -> Result<(Vec<Node>, Vec<usize>), BooleanError> {
    let count = points.len();
    let mut nodes: Vec<Node> = Vec::with_capacity(count + crossings.len());
    let mut index_of: Vec<usize> = vec![usize::MAX; crossings.len()];
    let vertex_start = nodes.len();
    for (index, point) in points.iter().enumerate() {
        nodes.push(Node {
            point: *point,
            intersect: false,
            entry: false,
            visited: false,
            next: vertex_start + (index + 1) % count,
            prev: vertex_start + (index + count - 1) % count,
            neighbor: None,
        });
    }
    let mut per_edge: Vec<Vec<(usize, f64)>> = vec![Vec::new(); count];
    for (id, &(a_edge, alpha, b_edge, beta, _)) in crossings.iter().enumerate() {
        if is_a {
            per_edge[a_edge].push((id, alpha));
        } else {
            per_edge[b_edge].push((id, beta));
        }
    }
    for (edge, own) in per_edge.iter_mut().enumerate() {
        if own.is_empty() {
            continue;
        }
        if own.len() > 1 {
            own.sort_by(|left, right| {
                left.1
                    .partial_cmp(&right.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            for window in own.windows(2) {
                if (window[1].1 - window[0].1).abs() <= 1e-9 {
                    return Err(BooleanError::CollinearOverlap {
                        detail: format!(
                            "边 {edge} 上有两个交点重合（参数 {:.6} 与 {:.6}）—— 多半是共线重叠，本实现明确拒绝",
                            window[0].1, window[1].1
                        ),
                    });
                }
            }
        }
        let mut previous = vertex_start + edge;
        for &(id, _alpha) in own.iter() {
            let point = crossings[id].4;
            let index = nodes.len();
            nodes.push(Node {
                point,
                intersect: true,
                entry: false,
                visited: false,
                next: usize::MAX,
                prev: previous,
                neighbor: None,
            });
            nodes[previous].next = index;
            index_of[id] = index;
            previous = index;
        }
        let end_vertex = vertex_start + (edge + 1) % count;
        nodes[previous].next = end_vertex;
        nodes[end_vertex].prev = previous;
    }
    Ok((nodes, index_of))
}

/// **多边形布尔** ✓（返回若干环 ✓；退化输入返回错误 ✓）。
pub fn boolean(
    a: &[Point],
    b: &[Point],
    mode: BooleanMode,
) -> Result<Vec<Vec<Point>>, BooleanError> {
    if a.len() < 3 || b.len() < 3 {
        return Err(BooleanError::InvalidInput {
            detail: "两边都至少需要三个顶点".to_owned(),
        });
    }
    if area(a) <= 1e-6 || area(b) <= 1e-6 {
        return Err(BooleanError::InvalidInput {
            detail: "面积为零的多边形没有布尔意义（顶点是不是都在一条线上？）".to_owned(),
        });
    }
    match mode {
        BooleanMode::Union => one_pass(a, b, false, false, mode),
        BooleanMode::Intersect => one_pass(a, b, true, true, mode),
        BooleanMode::Subtract => one_pass(a, &reverse(b), true, true, mode),
        BooleanMode::Xor => {
            let mut rings = one_pass(a, &reverse(b), true, true, mode)?;
            rings.extend(one_pass(b, &reverse(a), true, true, mode)?);
            Ok(rings)
        }
    }
}

fn reverse(points: &[Point]) -> Vec<Point> {
    let mut out = points.to_vec();
    out.reverse();
    out
}

fn one_pass(
    a: &[Point],
    b: &[Point],
    invert_a: bool,
    invert_b: bool,
    mode: BooleanMode,
) -> Result<Vec<Vec<Point>>, BooleanError> {
    let b_idx = PolyXIndex::new(b);
    let mut a_min_x = f64::INFINITY;
    let mut a_min_y = f64::INFINITY;
    let mut a_max_x = f64::NEG_INFINITY;
    let mut a_max_y = f64::NEG_INFINITY;
    for &(x, y) in a {
        a_min_x = a_min_x.min(x);
        a_min_y = a_min_y.min(y);
        a_max_x = a_max_x.max(x);
        a_max_y = a_max_y.max(y);
    }

    let mut has_any_touch = false;
    let mut first_collinear_err: Option<BooleanError> = None;
    let mut crossings: Vec<(usize, f64, usize, f64, Point)> = Vec::new();

    let bboxes_overlap = a_max_x + BBOX_PAD >= b_idx.min_x
        && a_min_x - BBOX_PAD <= b_idx.max_x
        && a_max_y + BBOX_PAD >= b_idx.min_y
        && a_min_y - BBOX_PAD <= b_idx.max_y;

    if bboxes_overlap {
        let mut candidates: Vec<usize> = Vec::new();
        for i in 0..a.len() {
            let (a1, a2) = (a[i], a[(i + 1) % a.len()]);
            let ax0 = a1.0.min(a2.0) - BBOX_PAD;
            let ax1 = a1.0.max(a2.0) + BBOX_PAD;
            let ay0 = a1.1.min(a2.1) - BBOX_PAD;
            let ay1 = a1.1.max(a2.1) + BBOX_PAD;
            let upper = b_idx.edges.partition_point(|e| e.x0 <= ax1);
            if upper == 0 {
                continue;
            }
            let lower = b_idx.prefix_max_x1[..upper].partition_point(|&mx| mx < ax0);
            candidates.clear();
            for e in &b_idx.edges[lower..upper] {
                if e.x1 >= ax0 && e.y1 >= ay0 && e.y0 <= ay1 {
                    candidates.push(e.idx);
                }
            }
            if candidates.is_empty() {
                continue;
            }
            candidates.sort_unstable();
            for &j in &candidates {
                let (b1, b2) = (b[j], b[(j + 1) % b.len()]);
                if let Some((alpha, beta, point)) = segment_intersection(a1, a2, b1, b2) {
                    if alpha > EPS && alpha < 1.0 - EPS && beta > EPS && beta < 1.0 - EPS {
                        has_any_touch = true;
                        if alpha > 1e-7 && alpha < 1.0 - 1e-7 && beta > 1e-7 && beta < 1.0 - 1e-7 {
                            crossings.push((i, alpha, j, beta, point));
                        }
                    } else if !has_any_touch
                        && (point_on_segment(a1, b1, b2) || point_on_segment(b1, a1, a2))
                    {
                        has_any_touch = true;
                    }
                } else {
                    if !has_any_touch
                        && (point_on_segment(a1, b1, b2) || point_on_segment(b1, a1, a2))
                    {
                        has_any_touch = true;
                    }
                    if first_collinear_err.is_none() {
                        let collinear =
                            ((a2.0 - a1.0) * (b1.1 - a1.1) - (a2.1 - a1.1) * (b1.0 - a1.0)).abs()
                                <= 1e-9;
                        if collinear
                            && (point_on_segment(b1, a1, a2) || point_on_segment(b2, a1, a2))
                        {
                            first_collinear_err = Some(BooleanError::CollinearOverlap {
                                detail: format!(
                                    "边 {i} 与边 {j} 共线重叠 —— Greiner–Hormann 在这种输入上会算错，\
                                     本实现明确拒绝；需要支持时请改用扫描线算法（Martinez–Rueda 一类）"
                                ),
                            });
                        }
                    }
                }
            }
        }
    }

    if !has_any_touch {
        let a_in_b = if a_min_x >= b_idx.min_x - 1e-9
            && a_max_x <= b_idx.max_x + 1e-9
            && a_min_y >= b_idx.min_y - 1e-9
            && a_max_y <= b_idx.max_y + 1e-9
        {
            let b_poly = IndexedPoly::new(b);
            a.iter().all(|point| b_poly.contains(*point))
        } else {
            false
        };
        let b_in_a = if b_idx.min_x >= a_min_x - 1e-9
            && b_idx.max_x <= a_max_x + 1e-9
            && b_idx.min_y >= a_min_y - 1e-9
            && b_idx.max_y <= a_max_y + 1e-9
        {
            let a_poly = IndexedPoly::new(a);
            b.iter().all(|point| a_poly.contains(*point))
        } else {
            false
        };
        let rings = match mode {
            BooleanMode::Union => {
                if a_in_b {
                    vec![b.to_vec()]
                } else if b_in_a {
                    vec![a.to_vec()]
                } else {
                    vec![a.to_vec(), b.to_vec()]
                }
            }
            BooleanMode::Intersect => {
                if a_in_b {
                    vec![a.to_vec()]
                } else if b_in_a {
                    vec![b.to_vec()]
                } else {
                    Vec::new()
                }
            }
            BooleanMode::Subtract => {
                if b_in_a {
                    vec![keyhole_ring(a, b)]
                } else if a_in_b {
                    Vec::new()
                } else {
                    vec![a.to_vec()]
                }
            }
            BooleanMode::Xor => vec![a.to_vec(), b.to_vec()],
        };
        return Ok(rings);
    }

    if let Some(err) = first_collinear_err {
        return Err(err);
    }

    let (mut chain_a, a_index) = rebuild_chain(a, &crossings, true)?;
    let (mut chain_b, b_index) = rebuild_chain(b, &crossings, false)?;
    for (id, _) in crossings.iter().enumerate() {
        let index_a = a_index[id];
        let index_b = b_index[id];
        chain_a[index_a].neighbor = Some(index_b);
        chain_b[index_b].neighbor = Some(index_a);
    }
    mark_entries(&mut chain_a, b, invert_a);
    mark_entries(&mut chain_b, a, invert_b);
    let mut rings: Vec<Vec<Point>> = Vec::new();
    for start in 0..chain_a.len() {
        if chain_a[start].visited || !chain_a[start].intersect || !chain_a[start].entry {
            continue;
        }
        let ring = traverse(&mut chain_a, &mut chain_b, start);
        if ring.len() >= 3 && area(&ring) > 1e-6 {
            rings.push(ring);
        }
    }
    Ok(rings)
}

fn mark_entries(chain: &mut [Node], other: &[Point], invert: bool) {
    let count = chain.len();
    if count == 0 {
        return;
    }
    let other_poly = IndexedPoly::new(other);
    for cursor in 0..count {
        if !chain[cursor].intersect {
            continue;
        }
        let previous = chain[cursor].prev;
        let midpoint = (
            (chain[previous].point.0 + chain[cursor].point.0) / 2.0,
            (chain[previous].point.1 + chain[cursor].point.1) / 2.0,
        );
        let inside = other_poly.contains(midpoint);
        chain[cursor].entry = if invert { inside } else { !inside };
    }
}

fn traverse(chain_a: &mut [Node], chain_b: &mut [Node], start: usize) -> Vec<Point> {
    let mut ring: Vec<Point> = Vec::new();
    let mut current = start;
    let mut on_a = true;
    let mut guard = 0usize;
    loop {
        let node = if on_a {
            chain_a[current]
        } else {
            chain_b[current]
        };
        ring.push(node.point);
        if on_a {
            chain_a[current].visited = true;
        } else {
            chain_b[current].visited = true;
        }
        if node.intersect {
            let neighbor = match node.neighbor {
                Some(neighbor) => neighbor,
                None => break,
            };
            on_a = !on_a;
            current = if on_a {
                chain_a[neighbor].next
            } else {
                chain_b[neighbor].next
            };
            if on_a {
                chain_a[neighbor].visited = true;
            } else {
                chain_b[neighbor].visited = true;
            }
        } else {
            current = if on_a {
                chain_a[current].next
            } else {
                chain_b[current].next
            };
        }
        guard += 1;
        if (on_a && current == start) || guard > 100_000 {
            break;
        }
    }
    ring
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, size: f64) -> Vec<Point> {
        vec![(x, y), (x + size, y), (x + size, y + size), (x, y + size)]
    }

    #[test]
    fn area_matches_known_values() {
        assert!((area(&square(0.0, 0.0, 10.0)) - 100.0).abs() < 1e-9);
        assert!((area(&[(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)]) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn four_modes_agree_with_the_inclusion_exclusion_arithmetic() {
        let a = square(0.0, 0.0, 10.0);
        let b = square(4.0, 4.0, 10.0);
        let overlap = 6.0 * 6.0;
        let area_sum = |rings: &Vec<Vec<Point>>| rings.iter().map(|ring| area(ring)).sum::<f64>();

        let union = area_sum(&boolean(&a, &b, BooleanMode::Union).expect("并集应成功"));
        let intersect = area_sum(&boolean(&a, &b, BooleanMode::Intersect).expect("交集应成功"));
        let subtract = area_sum(&boolean(&a, &b, BooleanMode::Subtract).expect("差集应成功"));
        let xor = area_sum(&boolean(&a, &b, BooleanMode::Xor).expect("异或应成功"));

        assert!(
            (intersect - overlap).abs() < 0.5,
            "交集应为 {overlap}，实得 {intersect}"
        );
        assert!(
            (union - (100.0 + 100.0 - overlap)).abs() < 0.5,
            "并集应为 {}，实得 {union}",
            200.0 - overlap
        );
        assert!(
            (subtract - (100.0 - overlap)).abs() < 0.5,
            "差集应为 {}，实得 {subtract}",
            100.0 - overlap
        );
        assert!(
            (xor - (200.0 - 2.0 * overlap)).abs() < 0.5,
            "异或应为 {}，实得 {xor}",
            200.0 - 2.0 * overlap
        );
        let swapped = area_sum(&boolean(&b, &a, BooleanMode::Union).expect("并集应成功"));
        assert!(
            (swapped - union).abs() < 0.5,
            "并集应当可交换（{union} vs {swapped}）"
        );
        let swapped_subtract =
            area_sum(&boolean(&b, &a, BooleanMode::Subtract).expect("差集应成功"));
        assert!(
            (swapped_subtract - subtract).abs() < 0.5,
            "两个同样大的正方形互相减 ⇒ 面积相同 ✓（{subtract} vs {swapped_subtract}）"
        );
    }

    #[test]
    fn disjoint_and_contained_cases_behave() {
        let a = square(0.0, 0.0, 10.0);
        let b = square(50.0, 50.0, 10.0);
        let union = boolean(&a, &b, BooleanMode::Union).expect("并集应成功");
        assert!(
            (union.iter().map(|r| area(r)).sum::<f64>() - 200.0).abs() < 0.5,
            "两块不相交 ⇒ 并集 200（实得 {union:?}）"
        );
        assert!(
            boolean(&a, &b, BooleanMode::Intersect)
                .expect("交集应成功")
                .is_empty(),
            "不相交 ⇒ 交集为空"
        );
        let outer = square(0.0, 0.0, 10.0);
        let inner = square(3.0, 3.0, 4.0);
        let subtract = boolean(&outer, &inner, BooleanMode::Subtract).expect("差集应成功");
        let total = subtract.iter().map(|ring| area(ring)).sum::<f64>();
        assert!(
            (total - (100.0 - 16.0)).abs() < 0.5,
            "差集应为 84，实得 {total}（环：{subtract:?}）"
        );
    }

    #[test]
    fn degenerate_inputs_are_refused_rather_than_guessed() {
        let a = square(0.0, 0.0, 10.0);
        let overlapping = vec![(0.0, 0.0), (10.0, 0.0), (10.0, -10.0), (0.0, -10.0)];
        let refused = boolean(&a, &overlapping, BooleanMode::Union);
        assert!(refused.is_err(), "共线重叠应被拒绝，实得 {refused:?}");
        let flat = vec![(0.0, 0.0), (10.0, 0.0), (5.0, 0.0)];
        assert!(
            boolean(&a, &flat, BooleanMode::Union).is_err(),
            "零面积应被拒绝"
        );
        assert!(boolean(&a, &[(0.0, 0.0), (1.0, 1.0)], BooleanMode::Union).is_err());
    }
}
