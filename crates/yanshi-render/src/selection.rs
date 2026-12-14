//! 选区几何覆盖度（设计文档 4.4）。

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::png::decode_png_l8;
use yanshi_core::{MaskPatchOp, Selection};

/// 组合模式（设计文档 4.4 的 `mode`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionMode {
    /// `new`（缺省）：清空之前的结果，再设为该形状。
    #[default]
    New,
    /// `add`：并集，`max(基准, 形状)`。
    Add,
    /// `subtract`：差集，`max(0, 基准 - 形状)`。
    Subtract,
    /// `intersect`：交集，`基准 * 形状`。
    Intersect,
}

impl SelectionMode {
    /// 由 `mode` 字段解析；未知或缺失按设计文档缺省为 [`SelectionMode::New`]。
    pub fn from_str_lossy(mode: Option<&str>) -> Self {
        match mode {
            Some("add") => Self::Add,
            Some("subtract") => Self::Subtract,
            Some("intersect") => Self::Intersect,
            _ => Self::New,
        }
    }
}

/// 解析后的单一选区形状：几何 + 羽化 + 反选 + 组合模式。
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionShape {
    /// 解析后的几何（见 [`SelectionGeom`]）。
    pub geom: SelectionGeom,
    /// 羽化半径（像素）。`<= 0` 视为不羽化；非有限值同样不羽化。
    pub feather: f64,
    /// 反选：为真时覆盖度取 `1 - coverage`。
    pub invert: bool,
    /// 组合模式。
    pub mode: SelectionMode,
}

/// 解析后的选区几何。
#[derive(Debug, Clone, PartialEq)]
pub enum SelectionGeom {
    /// 覆盖全部（非法输入的安全退化：宁可多选，不可误删内容）。
    CoverAll,
    /// 空（面积为 0、顶点不足等退化输入）。
    Empty,
    /// 轴对齐矩形，`(x, y, w, h)`，`w`/`h` 均为正。
    Rect {
        /// 外接盒 `(x, y, w, h)`。
        bbox: (f64, f64, f64, f64),
    },
    /// 椭圆的 bbox 内切椭圆，`(x, y, w, h)`，`w`/`h` 均为正。
    Ellipse {
        /// 外接盒 `(x, y, w, h)`。
        bbox: (f64, f64, f64, f64),
    },
    /// 线性渐变遮罩（D1-b）：沿 `start`→`end` 的投影做 smoothstep 过渡。
    LinearGradient {
        /// 渐变起点（覆盖度 1 的一侧），文档坐标。
        start: (f64, f64),
        /// 渐变终点（覆盖度 0 的一侧），文档坐标。
        end: (f64, f64),
    },
    /// 径向渐变遮罩（D1-b）：`bbox` 内切椭圆，中心为 1、边缘外为 0。
    RadialGradient {
        /// 外接盒 `(x, y, w, h)`，文档坐标。
        bbox: (f64, f64, f64, f64),
        /// 过渡带占半径比例，`0..=1`。
        falloff: f64,
    },
    /// 任意多边形（`polygon` / `lasso`），顶点数 `>= 3`。
    Polygon {
        /// 顶点序列，按输入顺序，隐式闭合。
        points: Vec<(f64, f64)>,
    },
    /// 曲线路径（`kind == "path"`，与一期 path 形状同构的载荷）。
    Path {
        /// 展平后的环列（每条子路径一环；填充语义隐式闭合，与 SVG 一致）。
        rings: Vec<Vec<(f64, f64)>>,
        /// 填充规则（`evenodd` / `nonzero`）。
        fill_rule: crate::path::FillRule,
    },
    /// 位图选区（`smart_select` 魔棒生成）：`kind == "bitmap"`。
    Bitmap {
        /// 位图在文档坐标中的紧致外接盒 `[bx, by, bw, bh]`（像素）。
        bbox: [i32; 4],
        /// 已解码的位图（`from_value` 构造时由注册表单次绑定）。
        mask: Option<Arc<DecodedBitmapMask>>,
    },
}

impl SelectionShape {
    /// 容错解析 `Selection.shape`（外加 `feather` / `mode` / `invert`）。
    pub fn from_value(value: &Value) -> Self {
        Self::from_value_with_default(value, SelectionMode::New)
    }

    /// 由完整的 `yanshi_core::Selection` 构造（推荐渲染路径使用）。
    pub fn from_selection(sel: &yanshi_core::Selection) -> Self {
        let mut v = sel.shape.clone();
        if let Some(obj) = v.as_object_mut() {
            obj.insert("feather".to_owned(), serde_json::json!(sel.feather));
            obj.insert("mode".to_owned(), serde_json::json!(sel.mode));
            obj.insert("invert".to_owned(), serde_json::json!(sel.invert));
        }
        Self::from_value(&v)
    }

    /// 同 [`SelectionShape::from_value`]，但可以指定 `mode` 缺失时的缺省模式。
    pub fn from_value_with_default(value: &Value, default_mode: SelectionMode) -> Self {
        let geom = Self::parse_geom(value);
        let feather = value.get("feather").and_then(Value::as_f64).unwrap_or(0.0);
        let mode = SelectionMode::from_str_lossy(value.get("mode").and_then(Value::as_str));
        let mode = if value.get("mode").and_then(Value::as_str).is_none() {
            default_mode
        } else {
            mode
        };
        Self {
            geom,
            feather: if feather.is_finite() && feather > 0.0 {
                feather
            } else {
                0.0
            },
            invert: value
                .get("invert")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            mode,
        }
    }

    /// 解析几何部分。
    fn parse_geom(value: &Value) -> SelectionGeom {
        let Some(kind) = value
            .get("kind")
            .or_else(|| value.get("type"))
            .and_then(Value::as_str)
            .map(|k| if k == "circle" { "ellipse" } else { k })
        else {
            return SelectionGeom::CoverAll;
        };
        match kind {
            "rect" | "ellipse" => {
                let Some(bbox) = parse_bbox(value) else {
                    return SelectionGeom::CoverAll;
                };
                if !has_area(bbox) {
                    return SelectionGeom::Empty;
                }
                if kind == "rect" {
                    SelectionGeom::Rect { bbox }
                } else {
                    SelectionGeom::Ellipse { bbox }
                }
            }
            "polygon" | "lasso" => {
                let points = parse_points(value);
                if points.len() < 3 {
                    SelectionGeom::Empty
                } else {
                    SelectionGeom::Polygon { points }
                }
            }
            "linear_gradient" => {
                let (Some(start), Some(end)) =
                    (parse_point(value, "start"), parse_point(value, "end"))
                else {
                    return SelectionGeom::Empty;
                };
                if start == end {
                    return SelectionGeom::Empty;
                }
                SelectionGeom::LinearGradient { start, end }
            }
            "radial_gradient" => {
                let Some(bbox) = parse_bbox(value) else {
                    return SelectionGeom::Empty;
                };
                if !has_area(bbox) {
                    return SelectionGeom::Empty;
                }
                let falloff = value.get("falloff").and_then(Value::as_f64).unwrap_or(0.0);
                SelectionGeom::RadialGradient {
                    bbox,
                    falloff: if falloff.is_finite() {
                        falloff.clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                }
            }
            "path" => match crate::object::parse_path_subpaths(value) {
                Ok(parsed) => {
                    let rings: Vec<Vec<(f64, f64)>> = parsed
                        .subpaths
                        .iter()
                        .map(|sub| crate::path::flatten_subpath(sub, crate::path::FLATTEN_TOL))
                        .collect();
                    if rings.iter().all(|ring| ring.len() < 2) {
                        SelectionGeom::Empty
                    } else {
                        SelectionGeom::Path {
                            rings,
                            fill_rule: parsed.fill_rule,
                        }
                    }
                }
                Err(_) => SelectionGeom::Empty,
            },
            "bitmap" => {
                let bbox = value
                    .get("bbox")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        let n = |i: usize| arr.get(i).and_then(Value::as_i64).unwrap_or(0) as i32;
                        [n(0), n(1), n(2).max(0), n(3).max(0)]
                    })
                    .unwrap_or([0, 0, 0, 0]);
                if bbox[2] <= 0 || bbox[3] <= 0 {
                    return SelectionGeom::Empty;
                }
                let mask = value
                    .get("blob")
                    .or_else(|| value.get("blob_hash"))
                    .and_then(Value::as_str)
                    .and_then(get_bitmap_mask);
                SelectionGeom::Bitmap { bbox, mask }
            }
            _ => SelectionGeom::CoverAll,
        }
    }

    /// 覆盖度，`0.0 – 1.0`，含羽化与反选。
    pub fn coverage(&self, x: f64, y: f64) -> f32 {
        if x.is_nan() || y.is_nan() {
            return if self.invert { 1.0 } else { 0.0 };
        }
        if let SelectionGeom::Bitmap { bbox, mask } = &self.geom {
            let base = bitmap_coverage(bbox, mask.as_deref(), x, y);
            let value = if self.invert { 1.0 - base } else { base };
            return clamp01(value);
        }
        if let SelectionGeom::LinearGradient { start, end } = &self.geom {
            let base = linear_gradient_coverage(*start, *end, x, y);
            let value = if self.invert { 1.0 - base } else { base };
            return clamp01(value);
        }
        if let SelectionGeom::RadialGradient { bbox, falloff } = &self.geom {
            let base = radial_gradient_coverage(*bbox, *falloff, x, y);
            let value = if self.invert { 1.0 - base } else { base };
            return clamp01(value);
        }
        let base = match &self.geom {
            SelectionGeom::CoverAll => 1.0,
            SelectionGeom::Empty => 0.0,
            _ => feather_coverage(self.signed_distance(x, y), self.feather),
        };
        let value = if self.invert { 1.0 - base } else { base };
        clamp01(value)
    }

    /// 将 `linear_gradient` / `radial_gradient` / `bitmap` 蒙版直接原地乘到图层缓冲（零临时 RGBA 缓冲分配）。
    pub fn apply_mask_to_buffer(&self, layer_buffer: &mut crate::buffer::Buffer) {
        let (origin_x, origin_y) = layer_buffer.origin();
        let w = layer_buffer.width() as usize;
        let h = layer_buffer.height() as usize;
        if w == 0 || h == 0 {
            return;
        }
        let step = layer_buffer.step() as i32;
        let ox = origin_x as i32;
        let oy = origin_y as i32;
        let row_len = w * 4;
        let invert = self.invert;

        match &self.geom {
            SelectionGeom::Bitmap { bbox, mask } if step == 1 => {
                let Some(m) = mask.as_deref() else {
                    if !invert {
                        layer_buffer.pixels_mut().fill(0.0);
                    }
                    return;
                };
                let [bx, by, bw, bh] = *bbox;
                let eff_w = bw.max(0).min(m.width as i32);
                let eff_h = bh.max(0).min(m.height as i32);
                let mw = m.width as usize;
                let data = m.data.as_slice();
                let x_lo = (bx - ox).clamp(0, w as i32) as usize;
                let x_hi = (bx + eff_w - ox).clamp(x_lo as i32, w as i32) as usize;
                let mx0 = (ox + x_lo as i32 - bx).max(0) as usize;
                let overlap = x_hi - x_lo;

                crate::filter::for_each_f32_band_mut(
                    h,
                    row_len,
                    w * h,
                    layer_buffer.pixels_mut(),
                    |y0, rows, band| {
                        for ry in 0..rows {
                            let doc_y = oy + (y0 + ry) as i32;
                            let row = &mut band[ry * row_len..(ry + 1) * row_len];
                            let my = doc_y - by;
                            if my < 0 || my >= eff_h || overlap == 0 {
                                if !invert {
                                    row.fill(0.0);
                                }
                                continue;
                            }
                            let mask_start = (my as usize) * mw + mx0;
                            if mask_start + overlap > data.len() {
                                if !invert {
                                    row.fill(0.0);
                                }
                                continue;
                            }
                            if x_lo > 0 && !invert {
                                row[..x_lo * 4].fill(0.0);
                            }
                            crate::simd::multiply_alpha_u8_row(
                                &mut row[x_lo * 4..x_hi * 4],
                                &data[mask_start..mask_start + overlap],
                                invert,
                            );
                            if x_hi < w && !invert {
                                row[x_hi * 4..].fill(0.0);
                            }
                        }
                    },
                );
            }
            SelectionGeom::LinearGradient { start, end } => {
                let dx = end.0 - start.0;
                let dy = end.1 - start.1;
                let len_sq = dx * dx + dy * dy;
                if len_sq <= 0.0 || !len_sq.is_finite() {
                    if !invert {
                        layer_buffer.pixels_mut().fill(0.0);
                    }
                    return;
                }
                let inv_len_sq = 1.0 / len_sq;
                let dt = f64::from(step) * dx * inv_len_sq;
                let ox_f = f64::from(ox);
                let step_f = f64::from(step);
                let (sx, sy) = *start;

                crate::filter::for_each_f32_band_mut(
                    h,
                    row_len,
                    w * h,
                    layer_buffer.pixels_mut(),
                    |y0, rows, band| {
                        for ry in 0..rows {
                            let y = f64::from(oy + (y0 + ry) as i32 * step);
                            let row = &mut band[ry * row_len..(ry + 1) * row_len];
                            let y_term = (y - sy) * dy;
                            let t0 = ((ox_f - sx) * dx + y_term) * inv_len_sq;
                            if dt == 0.0 {
                                let base = (1.0 - smoothstep01(t0)) as f32;
                                let alpha = clamp01(if invert { 1.0 - base } else { base });
                                if alpha == 0.0 {
                                    row.fill(0.0);
                                } else if alpha != 1.0 {
                                    crate::simd::scale_in_place(row, alpha);
                                }
                                continue;
                            }
                            let (x_lo, x_hi, left_is_one) = if dt > 0.0 {
                                let lo = ((-t0 / dt).floor() as i64).clamp(0, w as i64) as usize;
                                let hi = (((1.0 - t0) / dt).ceil() as i64)
                                    .clamp(lo as i64, w as i64)
                                    as usize;
                                (lo, hi, true)
                            } else {
                                let lo =
                                    (((1.0 - t0) / dt).floor() as i64).clamp(0, w as i64) as usize;
                                let hi =
                                    ((-t0 / dt).ceil() as i64).clamp(lo as i64, w as i64) as usize;
                                (lo, hi, false)
                            };
                            let left_zero = left_is_one == invert;
                            if x_lo > 0 && left_zero {
                                row[..x_lo * 4].fill(0.0);
                            }
                            if x_hi < w && !left_zero {
                                row[x_hi * 4..].fill(0.0);
                            }
                            if x_lo < x_hi {
                                let x_doc0 = ox_f + (x_lo as f64) * step_f;
                                let t_start = ((x_doc0 - sx) * dx + y_term) * inv_len_sq;
                                crate::simd::linear_gradient_mask_span(
                                    &mut row[x_lo * 4..x_hi * 4],
                                    t_start,
                                    dt,
                                    invert,
                                );
                            }
                        }
                    },
                );
            }
            SelectionGeom::RadialGradient { bbox, falloff } if step == 1 => {
                let (bx, by, bw, bh) = *bbox;
                let a = bw * 0.5;
                let b = bh * 0.5;
                if a <= 0.0 || b <= 0.0 || !a.is_finite() || !b.is_finite() {
                    if !invert {
                        layer_buffer.pixels_mut().fill(0.0);
                    }
                    return;
                }
                let cx = bx + a;
                let cy = by + b;
                let inv_a = 1.0 / a;
                let inv_b = 1.0 / b;
                let f = falloff.clamp(0.0, 1.0);
                let inner = 1.0 - f;
                let inner_sq = inner * inner;
                let inv_f = if f > 0.0 { 1.0 / f } else { 0.0 };
                let ox_f = f64::from(ox);

                crate::filter::for_each_f32_band_mut(
                    h,
                    row_len,
                    w * h,
                    layer_buffer.pixels_mut(),
                    |y0, rows, band| {
                        let eval_span =
                            |row: &mut [f32], x_start: usize, x_end: usize, ny2: f64| {
                                if x_start < x_end {
                                    let nx_start = (ox_f + x_start as f64 - cx) * inv_a;
                                    crate::simd::radial_gradient_mask_span(
                                        &mut row[x_start * 4..x_end * 4],
                                        nx_start,
                                        inv_a,
                                        ny2,
                                        inner,
                                        inner_sq,
                                        inv_f,
                                        invert,
                                    );
                                }
                            };
                        for ry in 0..rows {
                            let y = f64::from(oy + (y0 + ry) as i32);
                            let row = &mut band[ry * row_len..(ry + 1) * row_len];
                            let ny = (y - cy) * inv_b;
                            let ny2 = ny * ny;
                            if ny2 >= 1.0 {
                                if !invert {
                                    row.fill(0.0);
                                }
                                continue;
                            }
                            let half_outer = a * (1.0 - ny2).sqrt();
                            let out_lo = ((cx - half_outer - ox_f).floor() as i64)
                                .clamp(0, w as i64)
                                as usize;
                            let out_hi = (((cx + half_outer - ox_f).ceil() as i64) + 1)
                                .clamp(out_lo as i64, w as i64)
                                as usize;
                            if out_lo > 0 && !invert {
                                row[..out_lo * 4].fill(0.0);
                            }
                            if out_hi < w && !invert {
                                row[out_hi * 4..].fill(0.0);
                            }
                            if ny2 < inner_sq {
                                let half_inner = a * (inner_sq - ny2).sqrt();
                                let in_lo = ((cx - half_inner - ox_f).ceil() as i64)
                                    .clamp(out_lo as i64, out_hi as i64)
                                    as usize;
                                let in_hi = ((cx + half_inner - ox_f).floor() as i64)
                                    .clamp(in_lo as i64, out_hi as i64)
                                    as usize;
                                eval_span(row, out_lo, in_lo, ny2);
                                if in_lo < in_hi && invert {
                                    row[in_lo * 4..in_hi * 4].fill(0.0);
                                }
                                eval_span(row, in_hi, out_hi, ny2);
                            } else {
                                eval_span(row, out_lo, out_hi, ny2);
                            }
                        }
                    },
                );
            }
            _ => {
                crate::filter::for_each_f32_band_mut(
                    h,
                    row_len,
                    w * h,
                    layer_buffer.pixels_mut(),
                    |y0, rows, band| {
                        for ry in 0..rows {
                            let y = f64::from(oy + (y0 + ry) as i32 * step);
                            let row = &mut band[ry * row_len..(ry + 1) * row_len];
                            for (x, p) in row.chunks_exact_mut(4).enumerate() {
                                let c = self.coverage(f64::from(ox + x as i32 * step), y);
                                p[0] *= c;
                                p[1] *= c;
                                p[2] *= c;
                                p[3] *= c;
                            }
                        }
                    },
                );
            }
        }
    }

    /// 到形状边界的有符号距离：内为负、外为正、边界为 0。
    pub fn signed_distance(&self, x: f64, y: f64) -> f64 {
        match &self.geom {
            SelectionGeom::CoverAll => f64::NEG_INFINITY,
            SelectionGeom::Empty => f64::INFINITY,
            SelectionGeom::Rect { bbox } => rect_signed_distance(*bbox, x, y),
            SelectionGeom::Ellipse { bbox } => ellipse_signed_distance(*bbox, x, y),
            SelectionGeom::Polygon { points } => polygon_signed_distance(points, x, y),
            SelectionGeom::Path { rings, fill_rule } => {
                path_signed_distance(rings, *fill_rule, x, y)
            }
            SelectionGeom::Bitmap { .. } => f64::INFINITY,
            SelectionGeom::LinearGradient { .. } | SelectionGeom::RadialGradient { .. } => {
                f64::INFINITY
            }
        }
    }
}

/// 多个选区的**按序**组合（设计文档 4.4 的选区栈）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SelectionSet {
    /// 按序排列的选区形状。
    shapes: Vec<SelectionShape>,
}

impl SelectionSet {
    /// 空集合（任何位置覆盖度都是 0）。
    pub fn new() -> Self {
        Self { shapes: Vec::new() }
    }

    /// 追加一个选区形状（按序参与组合）。
    pub fn push(&mut self, shape: SelectionShape) {
        self.shapes.push(shape);
    }

    /// 是否没有任何选区形状。
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// 已追加的选区数量。
    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    /// 按序组合后的覆盖度，`0.0 – 1.0`。
    pub fn coverage(&self, x: f64, y: f64) -> f32 {
        let mut base: f32 = 0.0;
        for shape in &self.shapes {
            base = combine(base, shape.coverage(x, y), shape.mode);
        }
        clamp01(base)
    }

    /// 整个包围盒是否**完全覆盖**：返回完全覆盖的包围盒 `(x, y, w, h)`，
    pub fn full_coverage_bbox(&self) -> Option<(f64, f64, f64, f64)> {
        let bbox = self.effective_bbox()?;
        if !has_area(bbox) {
            return None;
        }
        if region_fully_covered(self, bbox, 0) {
            Some(bbox)
        } else {
            None
        }
    }

    /// 覆盖度是否**处处为 0**（完全为空）。
    pub fn is_empty_coverage(&self) -> bool {
        const EPS: f32 = 1e-6;
        if self.shapes.is_empty() {
            return true;
        }
        let Some(bbox) = self.effective_bbox() else {
            return self.shapes.iter().all(|shape| {
                shape_sample_points(shape)
                    .iter()
                    .all(|p| shape.coverage(p.0, p.1) <= EPS)
            });
        };
        if !bbox.2.is_finite() || !bbox.3.is_finite() {
            return self.coverage(0.0, 0.0) <= EPS;
        }
        !region_has_coverage(self, bbox, 0, EPS)
    }

    /// 有效包围盒：按序组合各形状 bbox 得到的保守区域。
    fn effective_bbox(&self) -> Option<(f64, f64, f64, f64)> {
        let mut acc: Option<(f64, f64, f64, f64)> = None;
        for shape in &self.shapes {
            let shape_bbox = shape.geom.bbox()?;
            acc = Some(match (acc, shape.mode) {
                (None, _) | (_, SelectionMode::New) => shape_bbox,
                (Some(base), SelectionMode::Add) => union_bbox(base, shape_bbox),
                (Some(base), SelectionMode::Intersect) => intersect_bbox(base, shape_bbox)?,
                (Some(base), SelectionMode::Subtract) => base,
            });
        }
        acc
    }
}

impl SelectionGeom {
    /// 几何的有限 bbox；`CoverAll` 无有限 bbox（返回 `None` 表示"覆盖全部"）。
    fn bbox(&self) -> Option<(f64, f64, f64, f64)> {
        match self {
            SelectionGeom::Rect { bbox } | SelectionGeom::Ellipse { bbox } => Some(*bbox),
            SelectionGeom::LinearGradient { .. } => None,
            SelectionGeom::RadialGradient { bbox, .. } => Some(*bbox),
            SelectionGeom::Polygon { points } => {
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for &(x, y) in points {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
                Some((min_x, min_y, max_x - min_x, max_y - min_y))
            }
            SelectionGeom::Path { rings, .. } => {
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for ring in rings {
                    for &(x, y) in ring {
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                        max_x = max_x.max(x);
                        max_y = max_y.max(y);
                    }
                }
                Some((min_x, min_y, max_x - min_x, max_y - min_y))
            }
            SelectionGeom::Empty => Some((0.0, 0.0, 0.0, 0.0)),
            SelectionGeom::CoverAll => None,
            SelectionGeom::Bitmap { bbox, .. } => Some((
                bbox[0] as f64,
                bbox[1] as f64,
                bbox[2] as f64,
                bbox[3] as f64,
            )),
        }
    }
}

fn combine(base: f32, shape: f32, mode: SelectionMode) -> f32 {
    match mode {
        SelectionMode::New => shape,
        SelectionMode::Add => base.max(shape),
        SelectionMode::Subtract => (base - shape).max(0.0),
        SelectionMode::Intersect => base * shape,
    }
}

fn smoothstep01(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn linear_gradient_coverage(start: (f64, f64), end: (f64, f64), x: f64, y: f64) -> f32 {
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 0.0 || !len_sq.is_finite() {
        return 0.0;
    }
    let t = ((x - start.0) * dx + (y - start.1) * dy) / len_sq;
    (1.0 - smoothstep01(t)) as f32
}

fn radial_gradient_coverage(bbox: (f64, f64, f64, f64), falloff: f64, x: f64, y: f64) -> f32 {
    let (bx, by, bw, bh) = bbox;
    let a = bw / 2.0;
    let b = bh / 2.0;
    if a <= 0.0 || b <= 0.0 || !a.is_finite() || !b.is_finite() {
        return 0.0;
    }
    let nx = (x - (bx + a)) / a;
    let ny = (y - (by + b)) / b;
    let d = (nx * nx + ny * ny).sqrt();
    let f = falloff.clamp(0.0, 1.0);
    if d <= 1.0 - f {
        1.0
    } else if d >= 1.0 {
        0.0
    } else {
        (1.0 - smoothstep01((d - (1.0 - f)) / f)) as f32
    }
}

fn feather_coverage(sdf: f64, feather: f64) -> f32 {
    if feather <= 0.0 || !feather.is_finite() {
        return if sdf <= 0.0 { 1.0 } else { 0.0 };
    }
    let half = feather / 2.0;
    if sdf <= -half {
        return 1.0;
    }
    if sdf >= half {
        return 0.0;
    }
    let t = ((sdf + half) / feather).clamp(0.0, 1.0);
    (1.0 - t * t * (3.0 - 2.0 * t)) as f32
}

fn path_signed_distance(
    rings: &[Vec<(f64, f64)>],
    fill_rule: crate::path::FillRule,
    x: f64,
    y: f64,
) -> f64 {
    let mut min_dist_sq = f64::INFINITY;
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
            let dx = xi - xj;
            let dy = yi - yj;
            let len_sq = dx * dx + dy * dy;
            let d2 = if len_sq <= 0.0 {
                let ex = x - xj;
                let ey = y - yj;
                ex * ex + ey * ey
            } else {
                let t = (((x - xj) * dx + (y - yj) * dy) / len_sq).clamp(0.0, 1.0);
                let ex = x - (xj + t * dx);
                let ey = y - (yj + t * dy);
                ex * ex + ey * ey
            };
            if d2 < min_dist_sq {
                min_dist_sq = d2;
            }
            if (yi > y) != (yj > y) {
                let t = (y - yi) / (yj - yi);
                if x < xi + t * (xj - xi) {
                    crossings += 1;
                    winding += if yj > yi { 1 } else { -1 };
                }
            }
            j = i;
        }
    }
    let min_dist = min_dist_sq.sqrt();
    let inside = match fill_rule {
        crate::path::FillRule::EvenOdd => crossings % 2 == 1,
        crate::path::FillRule::NonZero => winding != 0,
    };
    if inside {
        -min_dist
    } else {
        min_dist
    }
}

fn rect_signed_distance(bbox: (f64, f64, f64, f64), x: f64, y: f64) -> f64 {
    let (bx, by, bw, bh) = bbox;
    let dx = (bx - x).max(x - (bx + bw));
    let dy = (by - y).max(y - (by + bh));
    match (dx > 0.0, dy > 0.0) {
        (true, true) => (dx * dx + dy * dy).sqrt(),
        (true, false) => dx,
        (false, true) => dy,
        (false, false) => dx.max(dy),
    }
}

fn ellipse_signed_distance(bbox: (f64, f64, f64, f64), x: f64, y: f64) -> f64 {
    let (bx, by, bw, bh) = bbox;
    let a = bw / 2.0;
    let b = bh / 2.0;
    let nx = (x - (bx + a)) / a;
    let ny = (y - (by + b)) / b;
    let f = nx * nx + ny * ny - 1.0;
    let gx = 2.0 * nx / a;
    let gy = 2.0 * ny / b;
    let grad = (gx * gx + gy * gy).sqrt();
    if grad > 0.0 && grad.is_finite() {
        f / grad
    } else {
        -a.min(b)
    }
}

fn polygon_signed_distance(points: &[(f64, f64)], x: f64, y: f64) -> f64 {
    let mut min_dist = f64::INFINITY;
    let count = points.len();
    let mut j = count - 1;
    for i in 0..count {
        let d = segment_distance(x, y, points[j], points[i]);
        if d < min_dist {
            min_dist = d;
        }
        j = i;
    }
    if in_polygon(x, y, points) {
        -min_dist
    } else {
        min_dist
    }
}

fn segment_distance(px: f64, py: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
    let (ax, ay) = a;
    let (bx, by) = b;
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 0.0 {
        return (((px - ax) * (px - ax)) + ((py - ay) * (py - ay))).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    let cx = ax + t * dx;
    let cy = ay + t * dy;
    (((px - cx) * (px - cx)) + ((py - cy) * (py - cy))).sqrt()
}

fn in_polygon(x: f64, y: f64, points: &[(f64, f64)]) -> bool {
    let count = points.len();
    if count < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = count - 1;
    for i in 0..count {
        let (xi, yi) = points[i];
        let (xj, yj) = points[j];
        if point_on_segment(x, y, points[j], points[i]) {
            return true;
        }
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

fn point_on_segment(px: f64, py: f64, a: (f64, f64), b: (f64, f64)) -> bool {
    let (ax, ay) = a;
    let (bx, by) = b;
    let dx = bx - ax;
    let dy = by - ay;
    let cross = (px - ax) * dy - (py - ay) * dx;
    let scale = 1.0 + dx.abs() + dy.abs();
    if (cross / scale).abs() > 1e-12 {
        return false;
    }
    let dot = (px - ax) * dx + (py - ay) * dy;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 0.0 {
        return px == ax && py == ay;
    }
    dot >= 0.0 && dot <= len_sq
}

struct PolyMaskEdge {
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    dx: f64,
    dy: f64,
    len_sq: f64,
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

fn build_poly_mask_edges(points: &[(f64, f64)]) -> Vec<PolyMaskEdge> {
    let count = points.len();
    let mut edges = Vec::with_capacity(count);
    let mut j = count - 1;
    for i in 0..count {
        let (ax, ay) = points[j];
        let (bx, by) = points[i];
        let dx = bx - ax;
        let dy = by - ay;
        edges.push(PolyMaskEdge {
            ax,
            ay,
            bx,
            by,
            dx,
            dy,
            len_sq: dx * dx + dy * dy,
            min_x: ax.min(bx),
            max_x: ax.max(bx),
            min_y: ay.min(by),
            max_y: ay.max(by),
        });
        j = i;
    }
    edges.sort_unstable_by(|a, b| a.min_y.total_cmp(&b.min_y));
    edges
}

#[inline]
fn poly_edge_dist_sq(px: f64, py: f64, edge: &PolyMaskEdge) -> f64 {
    if edge.len_sq <= 0.0 {
        let ex = px - edge.ax;
        let ey = py - edge.ay;
        return ex * ex + ey * ey;
    }
    let t = (((px - edge.ax) * edge.dx + (py - edge.ay) * edge.dy) / edge.len_sq).clamp(0.0, 1.0);
    let ex = px - (edge.ax + t * edge.dx);
    let ey = py - (edge.ay + t * edge.dy);
    ex * ex + ey * ey
}

/// Exact horizontal span `[x0, x1)` of pixels on scanline `y` that can possibly be within
/// distance `half` of `edge`. Any point on the segment with `|qy - y| > half` cannot yield
/// `dist_sq < half^2`, so clamping `t` to `{t in [0,1] : |ay + t*dy - y| <= half}` is exact.
#[inline]
fn tight_edge_x_range_for_y(
    edge: &PolyMaskEdge,
    y: f64,
    half: f64,
    ux0: i32,
    bw: usize,
) -> (usize, usize) {
    let (seg_min_x, seg_max_x) = if edge.dy == 0.0 {
        if (y - edge.ay).abs() > half {
            return (0, 0);
        }
        (edge.min_x, edge.max_x)
    } else {
        let t0 = (y - half - edge.ay) / edge.dy;
        let t1 = (y + half - edge.ay) / edge.dy;
        let t_lo = t0.min(t1).max(0.0);
        let t_hi = t0.max(t1).min(1.0);
        if t_lo > t_hi {
            return (0, 0);
        }
        let xa = edge.ax + t_lo * edge.dx;
        let xb = edge.ax + t_hi * edge.dx;
        (xa.min(xb), xa.max(xb))
    };
    let pad = half + 1e-6;
    let x0 = ((seg_min_x - pad).floor() as i32 - ux0).clamp(0, bw as i32) as usize;
    let x1 = ((seg_max_x + pad).ceil() as i32 + 1 - ux0).clamp(0, bw as i32) as usize;
    (x0, x1)
}

#[allow(clippy::too_many_arguments)]
fn rasterize_polygon_band(
    edges: &[PolyMaskEdge],
    feather: f64,
    invert: bool,
    ux0: i32,
    y_start: i32,
    bw: usize,
    band_rows: usize,
    out: &mut [u8],
) {
    let half = if feather > 0.0 && feather.is_finite() {
        feather * 0.5
    } else {
        0.0
    };
    let half_sq = half * half;
    let inside_u8: u8 = if invert { 0 } else { 255 };
    let outside_u8: u8 = if invert { 255 } else { 0 };
    let pad = if half > 0.0 { half } else { 1e-9 };
    let mut crossings: Vec<f64> = Vec::with_capacity(32);
    let mut active: Vec<usize> = Vec::with_capacity(32);
    let first_y = y_start as f64;
    let mut next_edge = edges.partition_point(|e| e.min_y - pad <= first_y);
    for (idx, e) in edges[..next_edge].iter().enumerate() {
        if e.max_y + pad >= first_y {
            active.push(idx);
        }
    }
    let mut min_dist_sq: Vec<f64> = if half > 0.0 {
        vec![half_sq; bw]
    } else {
        Vec::new()
    };

    for rel_y in 0..band_rows {
        let y = (y_start + rel_y as i32) as f64;
        let row = &mut out[rel_y * bw..(rel_y + 1) * bw];

        while next_edge < edges.len() && edges[next_edge].min_y - pad <= y {
            if edges[next_edge].max_y + pad >= y {
                active.push(next_edge);
            }
            next_edge += 1;
        }
        active.retain(|&idx| edges[idx].max_y + pad >= y);

        // 1. 收集当前扫描线的射线交点并排序
        crossings.clear();
        for &idx in &active {
            let edge = &edges[idx];
            let yi = edge.by;
            let yj = edge.ay;
            if (yi > y) != (yj > y) {
                let t = (y - yi) / (yj - yi);
                crossings.push(edge.bx + t * (edge.ax - edge.bx));
            }
        }
        crossings.sort_unstable_by(f64::total_cmp);

        // 2. 用交点区间批量填充内/外初值
        let mut x_cursor = 0usize;
        let mut inside = (crossings.len() & 1) == 1;
        for &xc in &crossings {
            let cut = ((xc.ceil() as i32) - ux0).clamp(0, bw as i32) as usize;
            if cut > x_cursor {
                row[x_cursor..cut].fill(if inside { inside_u8 } else { outside_u8 });
                x_cursor = cut;
            }
            inside = !inside;
        }
        if x_cursor < bw {
            row[x_cursor..bw].fill(if inside { inside_u8 } else { outside_u8 });
        }

        if half <= 0.0 {
            // 无羽化：只需补齐恰好落在边上的点（与 in_polygon::point_on_segment 一致）
            for &idx in &active {
                let edge = &edges[idx];
                let x0 = ((edge.min_x - 1e-9).floor() as i32 - ux0).clamp(0, bw as i32) as usize;
                let x1 = ((edge.max_x + 1e-9).ceil() as i32 + 1 - ux0).clamp(0, bw as i32) as usize;
                for (offset, cell) in row[x0..x1].iter_mut().enumerate() {
                    let x = (ux0 + (x0 + offset) as i32) as f64;
                    if point_on_segment(x, y, (edge.ax, edge.ay), (edge.bx, edge.by)) {
                        *cell = inside_u8;
                    }
                }
            }
            continue;
        }

        // 3. 有羽化：只对活跃边在局部 X 区间更新 min_dist_sq，并只对 min_dist_sq < half_sq 的边界像素算 sqrt + feather。
        let mut touched_min = bw;
        let mut touched_max = 0usize;
        for &idx in &active {
            let edge = &edges[idx];
            let (x0, x1) = tight_edge_x_range_for_y(edge, y, half, ux0, bw);
            if x0 >= x1 {
                continue;
            }
            if touched_min == bw {
                min_dist_sq[x0..x1].fill(half_sq);
                touched_min = x0;
                touched_max = x1;
            } else {
                if x0 < touched_min {
                    min_dist_sq[x0..touched_min].fill(half_sq);
                    touched_min = x0;
                }
                if x1 > touched_max {
                    min_dist_sq[touched_max..x1].fill(half_sq);
                    touched_max = x1;
                }
            }
            crate::simd::min_poly_edge_dist_sq_row(
                &mut min_dist_sq[x0..x1],
                ux0 + x0 as i32,
                y,
                edge.ax,
                edge.ay,
                edge.dx,
                edge.dy,
                edge.len_sq,
            );
        }
        if touched_min < touched_max {
            for xx in touched_min..touched_max {
                let d2 = min_dist_sq[xx];
                if d2 < half_sq {
                    let is_in = row[xx] == inside_u8;
                    let d = d2.sqrt();
                    let sdf = if is_in { -d } else { d };
                    let base = feather_coverage(sdf, feather);
                    let c = clamp01(if invert { 1.0 - base } else { base });
                    row[xx] = (c * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

fn build_path_mask_edges(rings: &[Vec<(f64, f64)>]) -> Vec<PolyMaskEdge> {
    let total: usize = rings
        .iter()
        .map(|r| if r.len() >= 2 { r.len() } else { 0 })
        .sum();
    let mut edges = Vec::with_capacity(total);
    for ring in rings {
        let count = ring.len();
        if count < 2 {
            continue;
        }
        let mut j = count - 1;
        for i in 0..count {
            let (ax, ay) = ring[j];
            let (bx, by) = ring[i];
            let dx = bx - ax;
            let dy = by - ay;
            edges.push(PolyMaskEdge {
                ax,
                ay,
                bx,
                by,
                dx,
                dy,
                len_sq: dx * dx + dy * dy,
                min_x: ax.min(bx),
                max_x: ax.max(bx),
                min_y: ay.min(by),
                max_y: ay.max(by),
            });
            j = i;
        }
    }
    edges.sort_unstable_by(|a, b| a.min_y.total_cmp(&b.min_y));
    edges
}

#[allow(clippy::too_many_arguments)]
fn rasterize_path_band(
    edges: &[PolyMaskEdge],
    fill_rule: crate::path::FillRule,
    feather: f64,
    invert: bool,
    ux0: i32,
    y_start: i32,
    bw: usize,
    band_rows: usize,
    out: &mut [u8],
) {
    let half = if feather > 0.0 && feather.is_finite() {
        feather * 0.5
    } else {
        0.0
    };
    let half_sq = half * half;
    let inside_u8: u8 = if invert { 0 } else { 255 };
    let outside_u8: u8 = if invert { 255 } else { 0 };
    let pad = half;
    let mut crossings: Vec<(f64, i32)> = Vec::with_capacity(64);
    let mut active: Vec<usize> = Vec::with_capacity(64);
    let first_y = y_start as f64;
    let mut next_edge = edges.partition_point(|e| e.min_y - pad <= first_y);
    for (idx, e) in edges[..next_edge].iter().enumerate() {
        if e.max_y + pad >= first_y {
            active.push(idx);
        }
    }
    let mut min_dist_sq: Vec<f64> = if half > 0.0 {
        vec![half_sq; bw]
    } else {
        Vec::new()
    };

    for rel_y in 0..band_rows {
        let y = (y_start + rel_y as i32) as f64;
        let row = &mut out[rel_y * bw..(rel_y + 1) * bw];

        while next_edge < edges.len() && edges[next_edge].min_y - pad <= y {
            if edges[next_edge].max_y + pad >= y {
                active.push(next_edge);
            }
            next_edge += 1;
        }
        active.retain(|&idx| edges[idx].max_y + pad >= y);

        // 1. 收集当前扫描线的射线交点与环绕增量并排序
        crossings.clear();
        for &idx in &active {
            let edge = &edges[idx];
            let yi = edge.by;
            let yj = edge.ay;
            if (yi > y) != (yj > y) {
                let t = (y - yi) / (yj - yi);
                let xc = edge.bx + t * (edge.ax - edge.bx);
                let dw = if yj > yi { 1 } else { -1 };
                crossings.push((xc, dw));
            }
        }
        crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

        // 2. 用交点区间批量填充内/外初值（支持 EvenOdd 与 NonZero）
        let mut x_cursor = 0usize;
        let mut rem_count = crossings.len();
        let mut rem_winding: i32 = crossings.iter().map(|c| c.1).sum();
        for &(xc, dw) in &crossings {
            let cut = ((xc.ceil() as i32) - ux0).clamp(0, bw as i32) as usize;
            if cut > x_cursor {
                let inside = match fill_rule {
                    crate::path::FillRule::EvenOdd => (rem_count & 1) == 1,
                    crate::path::FillRule::NonZero => rem_winding != 0,
                };
                row[x_cursor..cut].fill(if inside { inside_u8 } else { outside_u8 });
                x_cursor = cut;
            }
            rem_count -= 1;
            rem_winding -= dw;
        }
        if x_cursor < bw {
            let inside = match fill_rule {
                crate::path::FillRule::EvenOdd => (rem_count & 1) == 1,
                crate::path::FillRule::NonZero => rem_winding != 0,
            };
            row[x_cursor..bw].fill(if inside { inside_u8 } else { outside_u8 });
        }

        if half <= 0.0 {
            for &idx in &active {
                let edge = &edges[idx];
                let x0 = (edge.min_x.floor() as i32 - ux0).clamp(0, bw as i32) as usize;
                let x1 = (edge.max_x.ceil() as i32 + 1 - ux0).clamp(0, bw as i32) as usize;
                for (offset, cell) in row[x0..x1].iter_mut().enumerate() {
                    let x = (ux0 + (x0 + offset) as i32) as f64;
                    if poly_edge_dist_sq(x, y, edge) == 0.0 {
                        *cell = inside_u8;
                    }
                }
            }
            continue;
        }

        let mut touched_min = bw;
        let mut touched_max = 0usize;
        for &idx in &active {
            let edge = &edges[idx];
            let (x0, x1) = tight_edge_x_range_for_y(edge, y, half, ux0, bw);
            if x0 >= x1 {
                continue;
            }
            if touched_min == bw {
                min_dist_sq[x0..x1].fill(half_sq);
                touched_min = x0;
                touched_max = x1;
            } else {
                if x0 < touched_min {
                    min_dist_sq[x0..touched_min].fill(half_sq);
                    touched_min = x0;
                }
                if x1 > touched_max {
                    min_dist_sq[touched_max..x1].fill(half_sq);
                    touched_max = x1;
                }
            }
            crate::simd::min_poly_edge_dist_sq_row(
                &mut min_dist_sq[x0..x1],
                ux0 + x0 as i32,
                y,
                edge.ax,
                edge.ay,
                edge.dx,
                edge.dy,
                edge.len_sq,
            );
        }
        if touched_min < touched_max {
            for xx in touched_min..touched_max {
                let d2 = min_dist_sq[xx];
                if d2 < half_sq {
                    let is_in = row[xx] == inside_u8;
                    let d = d2.sqrt();
                    let sdf = if is_in { -d } else { d };
                    let base = feather_coverage(sdf, feather);
                    let c = clamp01(if invert { 1.0 - base } else { base });
                    row[xx] = (c * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

fn rasterize_base_shape(
    base_shape: &SelectionShape,
    ux0: i32,
    uy0: i32,
    bw: usize,
    bh: usize,
    grid: &mut [u8],
) {
    match &base_shape.geom {
        SelectionGeom::CoverAll => {
            grid.fill(if base_shape.invert { 0 } else { 255 });
            return;
        }
        SelectionGeom::Empty => {
            grid.fill(if base_shape.invert { 255 } else { 0 });
            return;
        }
        SelectionGeom::Rect { bbox } => {
            let (bx, by, rbw, rbh) = *bbox;
            let bx1 = bx + rbw;
            let by1 = by + rbh;
            let feather = base_shape.feather;
            let invert = base_shape.invert;
            let half = if feather > 0.0 && feather.is_finite() {
                feather * 0.5
            } else {
                0.0
            };
            let inside_u8: u8 = if invert { 0 } else { 255 };
            let outside_u8: u8 = if invert { 255 } else { 0 };
            let ux0_i = ux0 as i64;
            let ux0_f = ux0 as f64;
            let ux1_f = (ux0_i + bw as i64) as f64;
            let clamp_col = |xf: f64| -> usize {
                let c = xf.clamp(ux0_f - 4.0, ux1_f + 4.0) as i64;
                (c - ux0_i).clamp(0, bw as i64) as usize
            };
            let eval_rect = |row_start: usize, rows: usize, band: &mut [u8]| {
                if half == 0.0 {
                    let in_l = clamp_col(bx.ceil());
                    let in_r = clamp_col(bx1.floor() + 1.0).max(in_l);
                    for rel_y in 0..rows {
                        let y = (uy0 + (row_start + rel_y) as i32) as f64;
                        let row = &mut band[rel_y * bw..(rel_y + 1) * bw];
                        let dy = (by - y).max(y - by1);
                        if dy > 0.0 {
                            row.fill(outside_u8);
                            continue;
                        }
                        if in_l > 0 {
                            row[..in_l].fill(outside_u8);
                        }
                        if in_l < in_r {
                            row[in_l..in_r].fill(inside_u8);
                        }
                        if in_r < bw {
                            row[in_r..].fill(outside_u8);
                        }
                    }
                    return;
                }
                let out_l = clamp_col((bx - half).floor() - 1.0);
                let out_r = clamp_col((bx1 + half).ceil() + 1.0).max(out_l);
                let deep_l = clamp_col((bx + half).ceil() + 1.0).clamp(out_l, out_r);
                let deep_r = clamp_col((bx1 - half).floor() - 1.0).clamp(deep_l, out_r);
                let eval_rect_strip =
                    |row: &mut [u8], x_from: usize, x_to: usize, dy: f64, y_deep_in: bool| {
                        for (xx, cell) in row.iter_mut().enumerate().take(x_to).skip(x_from) {
                            let x = (ux0 + xx as i32) as f64;
                            let dx = (bx - x).max(x - bx1);
                            if y_deep_in && dx <= -half {
                                *cell = inside_u8;
                                continue;
                            }
                            let sdf = match (dx > 0.0, dy > 0.0) {
                                (true, true) => (dx * dx + dy * dy).sqrt(),
                                (true, false) => dx,
                                (false, true) => dy,
                                (false, false) => dx.max(dy),
                            };
                            let base = feather_coverage(sdf, feather);
                            let c = clamp01(if invert { 1.0 - base } else { base });
                            *cell = (c * 255.0).round().clamp(0.0, 255.0) as u8;
                        }
                    };
                for rel_y in 0..rows {
                    let y = (uy0 + (row_start + rel_y) as i32) as f64;
                    let row = &mut band[rel_y * bw..(rel_y + 1) * bw];
                    let dy = (by - y).max(y - by1);
                    if dy >= half {
                        row.fill(outside_u8);
                        continue;
                    }
                    if out_l > 0 {
                        row[..out_l].fill(outside_u8);
                    }
                    if out_r < bw {
                        row[out_r..].fill(outside_u8);
                    }
                    let y_deep_in = dy <= -half;
                    if y_deep_in {
                        if deep_l < deep_r {
                            row[deep_l..deep_r].fill(inside_u8);
                        }
                        eval_rect_strip(row, out_l, deep_l, dy, true);
                        eval_rect_strip(row, deep_r, out_r, dy, true);
                    } else {
                        let margin = (-dy).max(0.0);
                        let mid_l = clamp_col((bx + margin).ceil() + 1.0).clamp(out_l, out_r);
                        let mid_r = clamp_col((bx1 - margin).floor() - 1.0).clamp(mid_l, out_r);
                        if mid_l < mid_r {
                            let base = feather_coverage(dy, feather);
                            let c = clamp01(if invert { 1.0 - base } else { base });
                            let mid_u8 = (c * 255.0).round().clamp(0.0, 255.0) as u8;
                            row[mid_l..mid_r].fill(mid_u8);
                        }
                        eval_rect_strip(row, out_l, mid_l, dy, false);
                        eval_rect_strip(row, mid_r, out_r, dy, false);
                    }
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                if workers > 1 && bw * bh >= crate::rows::PARALLEL_MIN_PIXELS {
                    crate::rows::for_each_band_mut(bh, bw, workers, grid, eval_rect);
                    return;
                }
            }
            eval_rect(0, bh, grid);
            return;
        }
        SelectionGeom::Ellipse { bbox } => {
            let (bx, by, ebw, ebh) = *bbox;
            let a = ebw * 0.5;
            let b = ebh * 0.5;
            if a > 0.0 && b > 0.0 && a.is_finite() && b.is_finite() {
                let cx = bx + a;
                let cy = by + b;
                let inv_a = 1.0 / a;
                let inv_b = 1.0 / b;
                let two_inv_a = 2.0 * inv_a;
                let two_inv_b = 2.0 * inv_b;
                let c1 = two_inv_a * two_inv_a;
                let min_ab = -a.min(b);
                let feather = base_shape.feather;
                let invert = base_shape.invert;
                let half = if feather > 0.0 && feather.is_finite() {
                    feather * 0.5
                } else {
                    0.0
                };
                let half_hi = half * 1.0001 + 1e-9;
                let half_hi_sq = half_hi * half_hi;
                let inside_u8: u8 = if invert { 0 } else { 255 };
                let outside_u8: u8 = if invert { 255 } else { 0 };
                let ux0_i = ux0 as i64;
                let ux0_f = ux0 as f64;
                let ux1_f = (ux0_i + bw as i64) as f64;
                let clamp_col = |xf: f64| -> usize {
                    let c = xf.clamp(ux0_f - 4.0, ux1_f + 4.0) as i64;
                    (c - ux0_i).clamp(0, bw as i64) as usize
                };
                let eval_ellipse = |row_start: usize, rows: usize, band: &mut [u8]| {
                    if half == 0.0 {
                        for rel_y in 0..rows {
                            let y = (uy0 + (row_start + rel_y) as i32) as f64;
                            let ny = (y - cy) * inv_b;
                            let ny2 = ny * ny;
                            let row = &mut band[rel_y * bw..(rel_y + 1) * bw];
                            if ny2 > 1.0 {
                                row.fill(outside_u8);
                                continue;
                            }
                            let span = a * (1.0 - ny2).sqrt();
                            let mut lo = clamp_col((cx - span).ceil());
                            let mut hi = clamp_col((cx + span).floor() + 1.0).max(lo);
                            let is_in = |xx: usize| -> bool {
                                let nx = ((ux0 + xx as i32) as f64 - cx) * inv_a;
                                nx * nx + ny2 <= 1.0
                            };
                            while lo > 0 && is_in(lo - 1) {
                                lo -= 1;
                            }
                            while lo < hi && !is_in(lo) {
                                lo += 1;
                            }
                            while hi < bw && is_in(hi) {
                                hi += 1;
                            }
                            while hi > lo && !is_in(hi - 1) {
                                hi -= 1;
                            }
                            if lo > 0 {
                                row[..lo].fill(outside_u8);
                            }
                            if lo < hi {
                                row[lo..hi].fill(inside_u8);
                            }
                            if hi < bw {
                                row[hi..].fill(outside_u8);
                            }
                        }
                        return;
                    }
                    let eval_ell_strip =
                        |row: &mut [u8], x_from: usize, x_to: usize, ny2: f64, gy2: f64| {
                            for (xx, cell) in row.iter_mut().enumerate().take(x_to).skip(x_from) {
                                let nx = ((ux0 + xx as i32) as f64 - cx) * inv_a;
                                let f = nx * nx + ny2 - 1.0;
                                let gx = two_inv_a * nx;
                                let grad_sq = gx * gx + gy2;
                                let sdf = if grad_sq > 0.0 && grad_sq.is_finite() {
                                    f / grad_sq.sqrt()
                                } else {
                                    min_ab
                                };
                                if sdf <= -half {
                                    *cell = inside_u8;
                                } else if sdf >= half {
                                    *cell = outside_u8;
                                } else {
                                    let base = feather_coverage(sdf, feather);
                                    let c = clamp01(if invert { 1.0 - base } else { base });
                                    *cell = (c * 255.0).round().clamp(0.0, 255.0) as u8;
                                }
                            }
                        };
                    for rel_y in 0..rows {
                        let y = (uy0 + (row_start + rel_y) as i32) as f64;
                        let ny = (y - cy) * inv_b;
                        let ny2 = ny * ny;
                        let gy = two_inv_b * ny;
                        let gy2 = gy * gy;
                        let row = &mut band[rel_y * bw..(rel_y + 1) * bw];
                        let d0 = ny2 - 1.0;
                        let b_coef = 2.0 * d0 - half_hi_sq * c1;
                        let c_coef = d0 * d0 - half_hi_sq * gy2;
                        let disc = b_coef * b_coef - 4.0 * c_coef;
                        let center_needs_exact = ny == 0.0 && min_ab > -half;
                        if disc <= 0.0 && !center_needs_exact {
                            row.fill(if d0 > 0.0 { outside_u8 } else { inside_u8 });
                            continue;
                        }
                        if disc > 0.0 {
                            let s = disc.sqrt();
                            let u_hi = (-b_coef + s) * 0.5;
                            let u_lo = ((-b_coef - s) * 0.5).max(0.0);
                            if u_hi <= 0.0 && !center_needs_exact {
                                row.fill(if d0 > 0.0 { outside_u8 } else { inside_u8 });
                                continue;
                            }
                            let dx_outer = a * u_hi.max(0.0).sqrt() + 2.0;
                            let out_l = clamp_col((cx - dx_outer).floor());
                            let out_r = clamp_col((cx + dx_outer).ceil() + 1.0).max(out_l);
                            if out_l > 0 {
                                row[..out_l].fill(outside_u8);
                            }
                            if out_r < bw {
                                row[out_r..].fill(outside_u8);
                            }
                            if u_lo > 0.0 && !center_needs_exact {
                                let dx_inner = (a * u_lo.sqrt() - 2.0).max(0.0);
                                let in_l = clamp_col((cx - dx_inner).ceil()).clamp(out_l, out_r);
                                let in_r =
                                    clamp_col((cx + dx_inner).floor() + 1.0).clamp(in_l, out_r);
                                if in_l < in_r {
                                    row[in_l..in_r].fill(inside_u8);
                                }
                                eval_ell_strip(row, out_l, in_l, ny2, gy2);
                                eval_ell_strip(row, in_r, out_r, ny2, gy2);
                            } else {
                                eval_ell_strip(row, out_l, out_r, ny2, gy2);
                            }
                        } else {
                            eval_ell_strip(row, 0, bw, ny2, gy2);
                        }
                    }
                };
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                    if workers > 1 && bw * bh >= crate::rows::PARALLEL_MIN_PIXELS {
                        crate::rows::for_each_band_mut(bh, bw, workers, grid, eval_ellipse);
                        return;
                    }
                }
                eval_ellipse(0, bh, grid);
                return;
            }
        }
        SelectionGeom::Polygon { points } if points.len() >= 3 => {
            let edges = build_poly_mask_edges(points);
            let feather = base_shape.feather;
            let invert = base_shape.invert;
            #[cfg(not(target_arch = "wasm32"))]
            {
                let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                if workers > 1 && bw * bh >= crate::rows::PARALLEL_MIN_PIXELS {
                    crate::rows::for_each_band_mut(
                        bh,
                        bw,
                        workers,
                        grid,
                        |row_start, rows, band| {
                            rasterize_polygon_band(
                                &edges,
                                feather,
                                invert,
                                ux0,
                                uy0 + row_start as i32,
                                bw,
                                rows,
                                band,
                            );
                        },
                    );
                    return;
                }
            }
            rasterize_polygon_band(&edges, feather, invert, ux0, uy0, bw, bh, grid);
            return;
        }
        SelectionGeom::Path { rings, fill_rule } => {
            let edges = build_path_mask_edges(rings);
            let feather = base_shape.feather;
            let invert = base_shape.invert;
            let rule = *fill_rule;
            if edges.is_empty() {
                grid.fill(if invert { 255 } else { 0 });
                return;
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                if workers > 1 && bw * bh >= crate::rows::PARALLEL_MIN_PIXELS {
                    crate::rows::for_each_band_mut(
                        bh,
                        bw,
                        workers,
                        grid,
                        |row_start, rows, band| {
                            rasterize_path_band(
                                &edges,
                                rule,
                                feather,
                                invert,
                                ux0,
                                uy0 + row_start as i32,
                                bw,
                                rows,
                                band,
                            );
                        },
                    );
                    return;
                }
            }
            rasterize_path_band(&edges, rule, feather, invert, ux0, uy0, bw, bh, grid);
            return;
        }
        _ => {}
    }

    let eval_band = |row_start: usize, rows: usize, band: &mut [u8]| {
        for rel_y in 0..rows {
            let y = (uy0 + (row_start + rel_y) as i32) as f64;
            let row = &mut band[rel_y * bw..(rel_y + 1) * bw];
            for (xx, cell) in row.iter_mut().enumerate() {
                let c = base_shape.coverage((ux0 + xx as i32) as f64, y);
                *cell = (c * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && bw * bh >= crate::rows::PARALLEL_MIN_PIXELS {
            crate::rows::for_each_band_mut(bh, bw, workers, grid, eval_band);
            return;
        }
    }
    eval_band(0, bh, grid);
}

fn parse_bbox(value: &Value) -> Option<(f64, f64, f64, f64)> {
    let source = value.get("bbox").filter(|v| v.is_object()).unwrap_or(value);
    let x = source.get("x").and_then(Value::as_f64);
    let y = source.get("y").and_then(Value::as_f64);
    let w = source
        .get("w")
        .or_else(|| source.get("width"))
        .and_then(Value::as_f64);
    let h = source
        .get("h")
        .or_else(|| source.get("height"))
        .and_then(Value::as_f64);
    match (x, y, w, h) {
        (Some(x), Some(y), Some(w), Some(h)) => Some((x, y, w, h)),
        _ => None,
    }
}

fn has_area(bbox: (f64, f64, f64, f64)) -> bool {
    let (x, y, w, h) = bbox;
    x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0
}

fn parse_points(value: &Value) -> Vec<(f64, f64)> {
    let mut points = Vec::new();
    if let Some(array) = value.get("points").and_then(Value::as_array) {
        for item in array {
            if let Some(pair) = item.as_array() {
                if pair.len() >= 2 {
                    if let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) {
                        if x.is_finite() && y.is_finite() {
                            points.push((x, y));
                        }
                    }
                }
            }
        }
    }
    points
}

fn parse_point(value: &Value, key: &str) -> Option<(f64, f64)> {
    let point = value.get(key)?;
    if let Some(pair) = point.as_array() {
        if pair.len() >= 2 {
            if let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) {
                if x.is_finite() && y.is_finite() {
                    return Some((x, y));
                }
            }
        }
        return None;
    }
    if let Some(object) = point.as_object() {
        if let (Some(x), Some(y)) = (
            object.get("x").and_then(Value::as_f64),
            object.get("y").and_then(Value::as_f64),
        ) {
            if x.is_finite() && y.is_finite() {
                return Some((x, y));
            }
        }
    }
    None
}

fn clamp01(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn bitmap_coverage(bbox: &[i32; 4], mask: Option<&DecodedBitmapMask>, x: f64, y: f64) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    if ix < bbox[0] || iy < bbox[1] || ix >= bbox[0] + bbox[2] || iy >= bbox[1] + bbox[3] {
        return 0.0;
    }
    let Some(m) = mask else {
        return 0.0;
    };
    let dx = (ix - bbox[0]) as usize;
    let dy = (iy - bbox[1]) as usize;
    if dx >= m.width as usize || dy >= m.height as usize {
        return 0.0;
    }
    let idx = dy * (m.width as usize) + dx;
    match m.data.get(idx) {
        Some(&v) => f32::from(v) * (1.0 / 255.0),
        None => 0.0,
    }
}

fn union_bbox(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let x0 = a.0.min(b.0);
    let y0 = a.1.min(b.1);
    let x1 = (a.0 + a.2).max(b.0 + b.2);
    let y1 = (a.1 + a.3).max(b.1 + b.3);
    (x0, y0, x1 - x0, y1 - y0)
}

fn intersect_bbox(
    a: (f64, f64, f64, f64),
    b: (f64, f64, f64, f64),
) -> Option<(f64, f64, f64, f64)> {
    let x0 = a.0.max(b.0);
    let y0 = a.1.max(b.1);
    let x1 = (a.0 + a.2).min(b.0 + b.2);
    let y1 = (a.1 + a.3).min(b.1 + b.3);
    if x1 <= x0 || y1 <= y0 {
        None
    } else {
        Some((x0, y0, x1 - x0, y1 - y0))
    }
}

fn region_samples(bbox: (f64, f64, f64, f64)) -> [(f64, f64); 9] {
    let (x, y, w, h) = bbox;
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    [
        (x, y),
        (x + w, y),
        (x, y + h),
        (x + w, y + h),
        (cx, y),
        (cx, y + h),
        (x, cy),
        (x + w, cy),
        (cx, cy),
    ]
}

fn shape_sample_points(shape: &SelectionShape) -> Vec<(f64, f64)> {
    let mut points = Vec::new();
    if let Some(bbox) = shape.geom.bbox() {
        points.extend(region_samples(bbox));
    } else {
        points.push((0.0, 0.0));
    }
    if let SelectionGeom::Polygon { points: vertices } = &shape.geom {
        let count = vertices.len();
        for i in 0..count {
            let a = vertices[i];
            let b = vertices[(i + 1) % count];
            points.push(a);
            points.push(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0));
        }
    }
    if let SelectionGeom::Path { rings, .. } = &shape.geom {
        for ring in rings {
            let count = ring.len();
            if count < 2 {
                continue;
            }
            for i in 0..count {
                let a = ring[i];
                let b = ring[(i + 1) % count];
                points.push(a);
                points.push(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0));
            }
        }
    }
    points
}

fn region_fully_covered(set: &SelectionSet, bbox: (f64, f64, f64, f64), depth: u32) -> bool {
    const MAX_DEPTH: u32 = 6;
    let covered = region_samples(bbox)
        .iter()
        .all(|&(x, y)| set.coverage(x, y) >= 1.0);
    if !covered {
        return false;
    }
    if depth >= MAX_DEPTH || bbox.2 <= 0.5 || bbox.3 <= 0.5 {
        return true;
    }
    let half_w = bbox.2 / 2.0;
    let half_h = bbox.3 / 2.0;
    let cells = [
        (bbox.0, bbox.1, half_w, half_h),
        (bbox.0 + half_w, bbox.1, half_w, half_h),
        (bbox.0, bbox.1 + half_h, half_w, half_h),
        (bbox.0 + half_w, bbox.1 + half_h, half_w, half_h),
    ];
    cells
        .iter()
        .all(|&cell| region_fully_covered(set, cell, depth + 1))
}

fn region_has_coverage(
    set: &SelectionSet,
    bbox: (f64, f64, f64, f64),
    depth: u32,
    eps: f32,
) -> bool {
    const MAX_DEPTH: u32 = 6;
    if region_samples(bbox)
        .iter()
        .any(|&(x, y)| set.coverage(x, y) > eps)
    {
        return true;
    }
    if depth >= MAX_DEPTH || bbox.2 <= 0.5 || bbox.3 <= 0.5 {
        return false;
    }
    let half_w = bbox.2 / 2.0;
    let half_h = bbox.3 / 2.0;
    let cells = [
        (bbox.0, bbox.1, half_w, half_h),
        (bbox.0 + half_w, bbox.1, half_w, half_h),
        (bbox.0, bbox.1 + half_h, half_w, half_h),
        (bbox.0 + half_w, bbox.1 + half_h, half_w, half_h),
    ];
    cells
        .iter()
        .any(|&cell| region_has_coverage(set, cell, depth + 1, eps))
}

/// 整数精确除 255（`round(x / 255)`）。
#[inline(always)]
pub const fn div255(x: u32) -> u8 {
    debug_assert!(x <= 65025);
    let t = x + 128;
    ((t + (t >> 8)) >> 8) as u8
}

/// 编译后的蒙版位图。
#[derive(Debug, Clone)]
pub struct CompiledMask {
    /// `[x, y, w, h]` 画布像素坐标（几何 ∪ patch 的并集，裁剪到画布）。
    pub bbox: [i32; 4],
    /// bbox 之外的默认值（`0.0` 或 `1.0`，由 `invert` 决定）。
    pub default_outside: f32,
    /// 行主序灰度值，`len = w * h`。
    pub grid: Vec<u8>,
}

fn geom_bbox_extent(
    geom: &SelectionGeom,
    canvas_w: i32,
    canvas_h: i32,
) -> Option<(f64, f64, f64, f64)> {
    match geom {
        SelectionGeom::CoverAll => Some((0.0, 0.0, canvas_w as f64, canvas_h as f64)),
        SelectionGeom::Empty => None,
        SelectionGeom::Rect { bbox } | SelectionGeom::Ellipse { bbox } => Some(*bbox),
        SelectionGeom::LinearGradient { .. } => Some((0.0, 0.0, canvas_w as f64, canvas_h as f64)),
        SelectionGeom::RadialGradient { bbox, .. } => Some(*bbox),
        SelectionGeom::Polygon { points } => {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for &(x, y) in points {
                if x < min_x {
                    min_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                if x > max_x {
                    max_x = x;
                }
                if y > max_y {
                    max_y = y;
                }
            }
            if min_x > max_x {
                None
            } else {
                Some((min_x, min_y, max_x - min_x, max_y - min_y))
            }
        }
        SelectionGeom::Path { rings, .. } => {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for ring in rings {
                for &(x, y) in ring {
                    if x < min_x {
                        min_x = x;
                    }
                    if y < min_y {
                        min_y = y;
                    }
                    if x > max_x {
                        max_x = x;
                    }
                    if y > max_y {
                        max_y = y;
                    }
                }
            }
            if min_x > max_x {
                None
            } else {
                Some((min_x, min_y, max_x - min_x, max_y - min_y))
            }
        }
        SelectionGeom::Bitmap { bbox, .. } => Some((
            bbox[0] as f64,
            bbox[1] as f64,
            bbox[2] as f64,
            bbox[3] as f64,
        )),
    }
}

impl CompiledMask {
    /// 由蒙版状态编译。`load_blob` 按 blob 哈希取字节（`&str` 为
    pub fn build(
        mask: &Selection,
        canvas_w: i32,
        canvas_h: i32,
        load_blob: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Self {
        let start_idx = mask
            .patches
            .iter()
            .rposition(|p| p.op == MaskPatchOp::ReplaceAll)
            .unwrap_or(0);
        let has_replace_all =
            mask.patches.get(start_idx).map(|p| p.op) == Some(MaskPatchOp::ReplaceAll);

        let default_outside_u8: u8 = if mask.invert { 255 } else { 0 };

        let mut ux0 = i32::MAX;
        let mut uy0 = i32::MAX;
        let mut ux1 = i32::MIN;
        let mut uy1 = i32::MIN;
        let mut union_box = |x0: i32, y0: i32, x1: i32, y1: i32| {
            if x0 < ux0 {
                ux0 = x0;
            }
            if y0 < uy0 {
                uy0 = y0;
            }
            if x1 > ux1 {
                ux1 = x1;
            }
            if y1 > uy1 {
                uy1 = y1;
            }
        };
        let mut base_shape = SelectionShape::from_value(&mask.shape);
        base_shape.feather = if mask.feather.is_finite() && mask.feather > 0.0 {
            mask.feather
        } else {
            0.0
        };
        base_shape.invert = mask.invert;
        if !has_replace_all {
            if let Some((gx, gy, gw, gh)) = geom_bbox_extent(&base_shape.geom, canvas_w, canvas_h) {
                let f = base_shape.feather;
                union_box(
                    (gx - f).floor() as i32,
                    (gy - f).floor() as i32,
                    (gx + gw + f).ceil() as i32,
                    (gy + gh + f).ceil() as i32,
                );
            }
        }
        for patch in &mask.patches[start_idx..] {
            let [px, py, pw, ph] = patch.bbox;
            if pw > 0 && ph > 0 {
                union_box(px, py, px + pw, py + ph);
            }
        }
        ux0 = ux0.clamp(0, canvas_w);
        uy0 = uy0.clamp(0, canvas_h);
        ux1 = ux1.clamp(0, canvas_w);
        uy1 = uy1.clamp(0, canvas_h);
        let bw = (ux1 - ux0).max(0);
        let bh = (uy1 - uy0).max(0);
        let mut grid = vec![default_outside_u8; (bw as usize) * (bh as usize)];

        if !has_replace_all && bw > 0 && bh > 0 {
            rasterize_base_shape(&base_shape, ux0, uy0, bw as usize, bh as usize, &mut grid);
        }

        if bw > 0 && bh > 0 {
            let bw_usize = bw as usize;
            for patch in &mask.patches[start_idx..] {
                let blob_bytes = match load_blob(patch.blob.as_str()) {
                    Some(b) => b,
                    None => continue,
                };
                let (pw, ph, gray) = match decode_png_l8(&blob_bytes) {
                    Some(t) => t,
                    None => continue,
                };
                let [px, py, bw2, bh2] = patch.bbox;
                if bw2 != pw as i32 || bh2 != ph as i32 {
                    continue; // 尺寸不符：坏数据，跳过
                }
                let x_start = ux0.max(px);
                let y_start = uy0.max(py);
                let x_end = ux1.min(px + pw as i32);
                let y_end = uy1.min(py + ph as i32);
                if x_start >= x_end || y_start >= y_end {
                    continue;
                }
                let copy_w = (x_end - x_start) as usize;
                let src_x0 = (x_start - px) as usize;
                let dst_x0 = (x_start - ux0) as usize;
                match patch.op {
                    MaskPatchOp::ReplaceAll => {
                        for gy in y_start..y_end {
                            let src_off = ((gy - py) as usize) * (pw as usize) + src_x0;
                            let dst_off = ((gy - uy0) as usize) * bw_usize + dst_x0;
                            grid[dst_off..dst_off + copy_w]
                                .copy_from_slice(&gray[src_off..src_off + copy_w]);
                        }
                    }
                    MaskPatchOp::LerpDeposit => {
                        let target_u8 = patch.target_u8;
                        for gy in y_start..y_end {
                            let src_off = ((gy - py) as usize) * (pw as usize) + src_x0;
                            let dst_off = ((gy - uy0) as usize) * bw_usize + dst_x0;
                            let src_row = &gray[src_off..src_off + copy_w];
                            let dst_row = &mut grid[dst_off..dst_off + copy_w];
                            crate::simd::lerp_deposit_u8_row(dst_row, src_row, target_u8);
                        }
                    }
                }
            }
        }

        Self {
            bbox: [ux0, uy0, bw, bh],
            default_outside: f32::from(default_outside_u8) * (1.0 / 255.0),
            grid,
        }
    }

    /// 采样画布坐标 (x, y) 的蒙版值（0.0..1.0）。
    #[inline(always)]
    pub fn sample(&self, x: i32, y: i32) -> f32 {
        let [bx, by, bw, bh] = self.bbox;
        let dx = x.wrapping_sub(bx);
        let dy = y.wrapping_sub(by);
        if dx < 0 || dy < 0 || dx >= bw || dy >= bh {
            return self.default_outside;
        }
        let idx = (dy as usize) * (bw as usize) + (dx as usize);
        match self.grid.get(idx) {
            Some(&v) => f32::from(v) * (1.0 / 255.0),
            None => self.default_outside,
        }
    }

    /// 将已编译蒙版直接原地乘到图层缓冲上（`step == 1` 走 SSE2 + 行带并行热路径）。
    pub fn apply_to_buffer(&self, layer_buffer: &mut crate::buffer::Buffer) {
        let (origin_x, origin_y) = layer_buffer.origin();
        let w = layer_buffer.width() as usize;
        let h = layer_buffer.height() as usize;
        if w == 0 || h == 0 {
            return;
        }
        let step = layer_buffer.step() as i32;
        if step != 1 {
            let ox = origin_x as i32;
            let oy = origin_y as i32;
            let row_len = w * 4;
            crate::filter::for_each_f32_band_mut(
                h,
                row_len,
                w * h,
                layer_buffer.pixels_mut(),
                |y0, rows, band| {
                    for ry in 0..rows {
                        let doc_y = oy + (y0 + ry) as i32 * step;
                        let row = &mut band[ry * row_len..(ry + 1) * row_len];
                        for (x, p) in row.chunks_exact_mut(4).enumerate() {
                            let a = self.sample(ox + x as i32 * step, doc_y);
                            p[0] *= a;
                            p[1] *= a;
                            p[2] *= a;
                            p[3] *= a;
                        }
                    }
                },
            );
            return;
        }
        let [bx, by, bw, bh] = self.bbox;
        let ox = origin_x as i32;
        let oy = origin_y as i32;
        let def = self.default_outside;
        let bw_usize = bw.max(0) as usize;
        let x_lo = (bx - ox).clamp(0, w as i32) as usize;
        let x_hi = (bx + bw - ox).clamp(x_lo as i32, w as i32) as usize;
        let mx0 = (ox + x_lo as i32 - bx).max(0) as usize;
        let overlap = x_hi - x_lo;
        let grid = self.grid.as_slice();
        let row_len = w * 4;

        let apply_outside = |slice: &mut [f32]| {
            if def == 0.0 {
                slice.fill(0.0);
            } else if def != 1.0 {
                crate::simd::scale_in_place(slice, def);
            }
        };

        crate::filter::for_each_f32_band_mut(
            h,
            row_len,
            w * h,
            layer_buffer.pixels_mut(),
            |y0, rows, band| {
                for ry in 0..rows {
                    let doc_y = oy + (y0 + ry) as i32;
                    let row = &mut band[ry * row_len..(ry + 1) * row_len];
                    let my = doc_y - by;
                    if my < 0 || my >= bh || overlap == 0 {
                        apply_outside(row);
                        continue;
                    }
                    let mask_start = (my as usize) * bw_usize + mx0;
                    if mask_start + overlap > grid.len() {
                        apply_outside(row);
                        continue;
                    }
                    if x_lo > 0 {
                        apply_outside(&mut row[..x_lo * 4]);
                    }
                    crate::simd::multiply_alpha_u8_row(
                        &mut row[x_lo * 4..x_hi * 4],
                        &grid[mask_start..mask_start + overlap],
                        false,
                    );
                    if x_hi < w {
                        apply_outside(&mut row[x_hi * 4..]);
                    }
                }
            },
        );
    }
}

/// 解码后的位图选区掩膜（`smart_select` 生成，L8 灰度）。
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedBitmapMask {
    /// 位图宽（像素）。
    pub width: u32,
    /// 位图高（像素）。
    pub height: u32,
    /// 行主序覆盖率（0~255）。
    pub data: Vec<u8>,
}

static BITMAP_MASK_REGISTRY: std::sync::LazyLock<Mutex<HashMap<String, Arc<DecodedBitmapMask>>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// **位图掩膜注册表的条数上限** ✓（第三轮复审 **N3B-01**，P1）
pub const MAX_REGISTERED_MASKS: usize = 256;

static REGISTRY_ORDER: std::sync::LazyLock<Mutex<Vec<String>>> =
    std::sync::LazyLock::new(|| Mutex::new(Vec::new()));

/// 把解码后的位图掩膜注册进全局表（写时 / 渲染准备阶段调用）。
pub fn register_bitmap_mask(blob_hash: String, mask: Arc<DecodedBitmapMask>) {
    let mut guard = BITMAP_MASK_REGISTRY
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut order = REGISTRY_ORDER.lock().unwrap_or_else(|e| e.into_inner());
    if !guard.contains_key(&blob_hash) {
        order.push(blob_hash.clone());
    }
    guard.insert(blob_hash, mask);
    while guard.len() > MAX_REGISTERED_MASKS {
        let Some(oldest) = order.first().cloned() else {
            break;
        };
        order.remove(0);
        guard.remove(&oldest);
    }
}

/// **显式移除一条**（选区被删除时调用 ⇒ 立刻释放，不等淘汰）✓
pub fn unregister_bitmap_mask(blob_hash: &str) {
    BITMAP_MASK_REGISTRY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(blob_hash);
    REGISTRY_ORDER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|h| h != blob_hash);
}

/// 当前注册条数（判据用：证明上限生效）。
pub fn registered_bitmap_mask_count() -> usize {
    BITMAP_MASK_REGISTRY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .len()
}

/// 查已注册的位图掩膜（`from_value` 构造时单次绑定用）。
pub fn get_bitmap_mask(blob_hash: &str) -> Option<Arc<DecodedBitmapMask>> {
    BITMAP_MASK_REGISTRY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(blob_hash)
        .map(Arc::clone)
}

/// `ensure_bitmap_masks_registered` 的预热结果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BitmapMaskEnsureReport {
    /// 解不开（取不到字节或解码失败）的 blob。
    pub failed: Vec<String>,
    /// 本次请求但预热后仍未注册的 blob（多半因 8 条上限被 FIFO 淘汰）。
    pub evicted: Vec<String>,
}

/// 渲染准备阶段：确保给定形状里引用的位图 blob 都已解码注册。
pub fn ensure_bitmap_masks_registered(
    shapes: &[&Value],
    load: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> BitmapMaskEnsureReport {
    let mut failed: Vec<String> = Vec::new();
    let mut requested: Vec<String> = Vec::new();
    for shape in shapes {
        if shape.get("kind").and_then(Value::as_str) != Some("bitmap") {
            continue;
        }
        let Some(blob) = shape
            .get("blob")
            .or_else(|| shape.get("blob_hash"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if !requested.iter().any(|b| b == blob) {
            requested.push(blob.to_owned());
        }
        {
            let guard = BITMAP_MASK_REGISTRY
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.contains_key(blob) {
                continue;
            }
        }
        let Some(bytes) = load(blob) else {
            failed.push(blob.to_owned());
            continue;
        };
        let dims = (
            shape.get("width").and_then(Value::as_u64).map(|v| v as u32),
            shape
                .get("height")
                .and_then(Value::as_u64)
                .map(|v| v as u32),
        );
        let decoded = decode_png_l8(&bytes)
            .or_else(|| {
                crate::png::decode_png(&bytes).map(|(w, h, rgba)| {
                    let data = rgba.chunks(4).map(|px| px[3]).collect();
                    (w, h, data)
                })
            })
            .or_else(|| {
                let (w, h) = (dims.0?, dims.1?);
                let want_rgba = (w as usize) * (h as usize) * 4;
                let want_l8 = (w as usize) * (h as usize);
                if bytes.len() == want_rgba {
                    Some((w, h, bytes.chunks(4).map(|px| px[3]).collect()))
                } else if bytes.len() == want_l8 {
                    Some((w, h, bytes.clone()))
                } else {
                    None
                }
            });
        match decoded {
            Some((w, h, data)) => register_bitmap_mask(
                blob.to_owned(),
                Arc::new(DecodedBitmapMask {
                    width: w,
                    height: h,
                    data,
                }),
            ),
            None => failed.push(blob.to_owned()),
        }
    }
    let guard = BITMAP_MASK_REGISTRY
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let evicted: Vec<String> = requested
        .into_iter()
        .filter(|blob| !failed.contains(blob) && !guard.contains_key(blob))
        .collect();
    BitmapMaskEnsureReport { failed, evicted }
}

#[derive(Debug)]
struct MaskCacheEntry {
    fingerprint: u64,
    base_fingerprint: u64,
    patches_len: usize,
    patches_fingerprint: u64,
    compiled: Arc<CompiledMask>,
}

/// 每个蒙版 ID 保留最近两份编译态（`current` 与 `prev`），使蒙版绘制后的撤回/重做
/// （`Revert`/`Reapply`）可直接 $O(1)$ 命中并交换槽位，无需重解码前 $N-1$ 条补丁。
#[derive(Debug)]
struct MaskCacheSlot {
    current: MaskCacheEntry,
    prev: Option<MaskCacheEntry>,
}

fn mask_base_fingerprint(mask: &Selection, canvas_w: i32, canvas_h: i32) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    canvas_w.hash(&mut h);
    canvas_h.hash(&mut h);
    mask.id.hash(&mut h);
    mask.deleted_by.hash(&mut h);
    mask.invert.hash(&mut h);
    mask.feather.to_bits().hash(&mut h);
    mask.shape.to_string().hash(&mut h);
    h.finish()
}

fn mask_patches_fingerprint(patches: &[yanshi_core::MaskPatchMeta]) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    patches.len().hash(&mut h);
    for patch in patches {
        patch.bbox.hash(&mut h);
        patch.target_u8.hash(&mut h);
        patch.op.hash(&mut h);
        patch.blob.hash(&mut h);
    }
    h.finish()
}

impl CompiledMask {
    /// 在既有编译结果基础上增量追加单条位于当前 `bbox` 内的 `LerpDeposit` 补丁，避免 $O(N^2)$ 全链重解码。
    /// 若补丁会扩张 `bbox`（或当前 `bbox` 为空），返回 `None` 交由 `CompiledMask::build` 重算，
    /// 保证基础形状的闭区间右/下边界像素与全量编译按字节一致。
    fn try_append_lerp_patch_in_bounds(
        &self,
        patch: &yanshi_core::MaskPatchMeta,
        canvas_w: i32,
        canvas_h: i32,
        load_blob: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Option<Self> {
        let [ox, oy, obw, obh] = self.bbox;
        if obw <= 0 || obh <= 0 {
            return None;
        }
        let [px, py, pw, ph] = patch.bbox;
        if pw > 0 && ph > 0 {
            let cx0 = px.clamp(0, canvas_w);
            let cy0 = py.clamp(0, canvas_h);
            let cx1 = (px + pw).clamp(0, canvas_w);
            let cy1 = (py + ph).clamp(0, canvas_h);
            if cx0 < ox || cy0 < oy || cx1 > ox + obw || cy1 > oy + obh {
                return None;
            }
        }

        let mut grid = self.grid.clone();
        if pw > 0 && ph > 0 {
            if let Some(blob_bytes) = load_blob(patch.blob.as_str()) {
                if let Some((dec_w, dec_h, gray)) = decode_png_l8(&blob_bytes) {
                    if pw == dec_w as i32 && ph == dec_h as i32 {
                        let x_start = ox.max(px);
                        let y_start = oy.max(py);
                        let x_end = (ox + obw).min(px + pw);
                        let y_end = (oy + obh).min(py + ph);
                        if x_start < x_end && y_start < y_end {
                            let copy_w = (x_end - x_start) as usize;
                            let src_x0 = (x_start - px) as usize;
                            let dst_x0 = (x_start - ox) as usize;
                            let obw_u = obw as usize;
                            let target_u8 = patch.target_u8;
                            for gy in y_start..y_end {
                                let src_off = ((gy - py) as usize) * (dec_w as usize) + src_x0;
                                let dst_off = ((gy - oy) as usize) * obw_u + dst_x0;
                                let src_row = &gray[src_off..src_off + copy_w];
                                let dst_row = &mut grid[dst_off..dst_off + copy_w];
                                crate::simd::lerp_deposit_u8_row(dst_row, src_row, target_u8);
                            }
                        }
                    }
                }
            }
        }

        Some(Self {
            bbox: self.bbox,
            default_outside: self.default_outside,
            grid,
        })
    }
}

/// 蒙版编译缓存：按 `mask.id` 存双槽位 `(current, prev)`，支持单条 `LerpDeposit` 追加的 $O(1)$ 增量更新
/// 以及相邻撤回/重做的 $O(1)$ 零解码命中。
#[derive(Debug, Default)]
pub struct MaskCache {
    inner: Mutex<HashMap<String, MaskCacheSlot>>,
}

impl MaskCache {
    /// 新建空缓存。
    pub fn new() -> Self {
        Self::default()
    }

    /// 取缓存或编译。`load_blob` 只在缓存未命中时调用。
    pub fn get_or_build(
        &self,
        mask: &Selection,
        canvas_w: i32,
        canvas_h: i32,
        load_blob: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Arc<CompiledMask> {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        canvas_w.hash(&mut hasher);
        canvas_h.hash(&mut hasher);
        mask.hash_fingerprint(&mut hasher);
        let fingerprint = hasher.finish();
        let base_fp = mask_base_fingerprint(mask, canvas_w, canvas_h);
        let mut guard = self.inner.lock().expect("蒙版缓存锁中毒");
        if let Some(slot) = guard.get_mut(&mask.id) {
            if slot.current.fingerprint == fingerprint {
                return Arc::clone(&slot.current.compiled);
            }
            if slot
                .prev
                .as_ref()
                .is_some_and(|prev| prev.fingerprint == fingerprint)
            {
                let prev_entry = slot.prev.take().expect("checked");
                let old_current = std::mem::replace(&mut slot.current, prev_entry);
                slot.prev = Some(old_current);
                return Arc::clone(&slot.current.compiled);
            }
            if slot.current.base_fingerprint == base_fp
                && mask.patches.len() == slot.current.patches_len + 1
                && mask.patches[slot.current.patches_len].op == MaskPatchOp::LerpDeposit
                && mask_patches_fingerprint(&mask.patches[..slot.current.patches_len])
                    == slot.current.patches_fingerprint
            {
                if let Some(updated_mask) = slot.current.compiled.try_append_lerp_patch_in_bounds(
                    &mask.patches[slot.current.patches_len],
                    canvas_w,
                    canvas_h,
                    load_blob,
                ) {
                    let updated = Arc::new(updated_mask);
                    let patches_fp = mask_patches_fingerprint(&mask.patches);
                    let next_entry = MaskCacheEntry {
                        fingerprint,
                        base_fingerprint: base_fp,
                        patches_len: mask.patches.len(),
                        patches_fingerprint: patches_fp,
                        compiled: Arc::clone(&updated),
                    };
                    let old_current = std::mem::replace(&mut slot.current, next_entry);
                    slot.prev = Some(old_current);
                    return updated;
                }
            }
        }
        let compiled = Arc::new(CompiledMask::build(mask, canvas_w, canvas_h, load_blob));
        let patches_fp = mask_patches_fingerprint(&mask.patches);
        let next_entry = MaskCacheEntry {
            fingerprint,
            base_fingerprint: base_fp,
            patches_len: mask.patches.len(),
            patches_fingerprint: patches_fp,
            compiled: Arc::clone(&compiled),
        };
        if let Some(slot) = guard.get_mut(&mask.id) {
            let old_current = std::mem::replace(&mut slot.current, next_entry);
            slot.prev = Some(old_current);
        } else {
            guard.insert(
                mask.id.clone(),
                MaskCacheSlot {
                    current: next_entry,
                    prev: None,
                },
            );
        }
        compiled
    }

    /// 当前缓存的编译蒙版字节之和（`grid` 按分配容量计；含 `current` 与 `prev` 双槽位）。
    pub fn bytes(&self) -> usize {
        let guard = self.inner.lock().expect("蒙版缓存锁中毒");
        guard
            .values()
            .map(|slot| {
                slot.current.compiled.grid.capacity()
                    + slot.prev.as_ref().map_or(0, |p| p.compiled.grid.capacity())
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use yanshi_core::MaskPatchMeta;

    /// 采样点比较的容差。
    const TOL: f32 = 1e-6;

    fn shape(value: Value) -> SelectionShape {
        SelectionShape::from_value(&value)
    }

    fn assert_near(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= TOL,
            "期望 {expected}，实际 {actual}"
        );
    }

    fn rect4() -> SelectionShape {
        shape(json!({"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0}}))
    }

    #[test]
    fn rect_coverage_at_corners_center_and_outside() {
        let s = rect4();
        assert_eq!(s.coverage(0.0, 0.0), 1.0);
        assert_eq!(s.coverage(4.0, 0.0), 1.0);
        assert_eq!(s.coverage(0.0, 4.0), 1.0);
        assert_eq!(s.coverage(4.0, 4.0), 1.0);
        assert_eq!(s.coverage(2.0, 2.0), 1.0);
        assert_eq!(s.coverage(3.999, 2.0), 1.0);
        assert_eq!(s.coverage(-0.001, 2.0), 0.0);
        assert_eq!(s.coverage(4.001, 2.0), 0.0);
        assert_eq!(s.coverage(2.0, -1.0), 0.0);
        assert_eq!(s.coverage(9.0, 9.0), 0.0);
    }

    #[test]
    fn rect_parses_top_level_bbox_aliases() {
        let s = shape(json!({"kind": "rect", "x": 1.0, "y": 1.0, "width": 2.0, "height": 2.0}));
        assert_eq!(s.coverage(2.0, 2.0), 1.0);
        assert_eq!(s.coverage(0.5, 0.5), 0.0);
        let all = shape(json!({"kind": "rect"}));
        assert_eq!(all.coverage(-100.0, 500.0), 1.0);
    }

    #[test]
    fn ellipse_center_inside_and_corner() {
        let s = shape(json!({"kind": "ellipse", "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0}}));
        assert_eq!(s.coverage(2.0, 2.0), 1.0);
        assert_eq!(s.coverage(1.0, 2.0), 1.0);
        assert_eq!(s.coverage(3.0, 2.0), 1.0);
        assert_eq!(s.coverage(2.0, 0.0), 1.0);
        assert_eq!(s.coverage(2.0, 4.0), 1.0);
        for &(x, y) in &[(0.0, 0.0), (4.0, 0.0), (0.0, 4.0), (4.0, 4.0)] {
            assert!(s.coverage(x, y) < 1.0, "角落 ({x},{y}) 不应完全覆盖");
            assert_eq!(s.coverage(x, y), 0.0);
        }
        let e2 =
            shape(json!({"kind": "ellipse", "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 2.0}}));
        assert_eq!(e2.coverage(2.0, 1.0), 1.0);
        assert_eq!(e2.coverage(1.0, 1.0), 1.0);
        assert_eq!(e2.coverage(0.0, 0.0), 0.0);
        assert_eq!(e2.coverage(2.0, 0.0), 1.0);
    }

    #[test]
    fn polygon_inside_outside_and_edge() {
        let s = shape(json!({
            "kind": "polygon",
            "points": [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]
        }));
        assert_eq!(s.coverage(2.0, 2.0), 1.0);
        assert_eq!(s.coverage(1.5, 3.5), 1.0);
        assert_eq!(s.coverage(5.0, 2.0), 0.0);
        assert_eq!(s.coverage(2.0, -0.5), 0.0);
        assert_eq!(s.coverage(-1.0, -1.0), 0.0);
        assert_eq!(s.coverage(2.0, 0.0), 1.0);
        assert_eq!(s.coverage(0.0, 0.0), 1.0);
        assert_eq!(s.coverage(0.0, 2.5), 1.0);
        assert_eq!(s.coverage(4.0, 4.0), 1.0);
    }

    #[test]
    fn polygon_boundary_vertex_on_edge_counts_as_inside() {
        let s = shape(json!({
            "kind": "polygon",
            "points": [[0.0, 0.0], [4.0, 0.0], [2.0, 1.0], [1.0, 2.0],
                       [1.0, 5.0], [3.0, 5.0], [3.0, 2.0], [2.0, 3.0]]
        }));
        assert_eq!(s.signed_distance(1.0, 2.0), 0.0); // 落在边界上
        assert_eq!(s.coverage(1.0, 2.0), 1.0); // 边界算内
        assert_eq!(s.coverage(1.0, 3.5), 1.0); // 同一条边上的普通点
        assert_eq!(s.coverage(2.5, 2.2), 0.0); // 凹口（形状外）
        assert_eq!(s.coverage(2.0, 4.0), 1.0); // 凹口上方的本体
    }

    /// 圆弧段的四点组（起点， c1, c2, 终点），`circle_subpath` 用。
    type Arc4 = ((f64, f64), (f64, f64), (f64, f64), (f64, f64));

    /// 圆弧近似的圆子路径（4 段三次 Bézier，κ 弧常数）：圆心 (cx, cy)、半径 r。
    fn circle_subpath(cx: f64, cy: f64, r: f64, reverse: bool) -> Value {
        const KAPPA: f64 = 0.552_284_749_830_79;
        let d = r * KAPPA;
        let mut arcs: Vec<Arc4> = vec![
            (
                (cx + r, cy),
                (cx + r, cy + d),
                (cx + d, cy + r),
                (cx, cy + r),
            ),
            (
                (cx, cy + r),
                (cx - d, cy + r),
                (cx - r, cy + d),
                (cx - r, cy),
            ),
            (
                (cx - r, cy),
                (cx - r, cy - d),
                (cx - d, cy - r),
                (cx, cy - r),
            ),
            (
                (cx, cy - r),
                (cx + d, cy - r),
                (cx + r, cy - d),
                (cx + r, cy),
            ),
        ];
        if reverse {
            arcs = arcs
                .iter()
                .rev()
                .map(|&(p0, c1, c2, p1)| (p1, c2, c1, p0))
                .collect();
        }
        let segments: Vec<Value> = arcs
            .iter()
            .map(|&(_, c1, c2, to)| {
                json!({"op": "C", "c1": [c1.0, c1.1], "c2": [c2.0, c2.1], "to": [to.0, to.1]})
            })
            .collect();
        let start = arcs[0].0;
        json!({"start": [start.0, start.1], "closed": true, "segments": segments})
    }

    #[test]
    fn path_circle_coverage_and_area_match_analytic() {
        let s = shape(json!({
            "kind": "path",
            "subpaths": [circle_subpath(32.0, 32.0, 16.0, false)],
        }));
        assert_eq!(s.coverage(32.0, 32.0), 1.0, "圆心应在内");
        assert_eq!(s.coverage(47.0, 32.0), 1.0, "距圆心 15 < r 应在内");
        assert_eq!(s.coverage(49.0, 32.0), 0.0, "距圆心 17 > r 应在外");
        assert_eq!(s.coverage(0.0, 0.0), 0.0);
        let mut area = 0.0f64;
        let mut y = 12.0;
        while y < 52.0 {
            let mut x = 12.0;
            while x < 52.0 {
                area += f64::from(s.coverage(x, y)) * 0.25;
                x += 0.5;
            }
            y += 0.5;
        }
        let analytic = std::f64::consts::PI * 16.0 * 16.0;
        assert!(
            (area - analytic).abs() <= analytic * 0.05,
            "path 圆面积 {area} 与解析值 {analytic} 偏差超过 5%"
        );
    }

    #[test]
    fn path_evenodd_concentric_rings_punch_hole() {
        let s = shape(json!({
            "kind": "path",
            "fill_rule": "evenodd",
            "subpaths": [
                circle_subpath(32.0, 32.0, 16.0, false),
                circle_subpath(32.0, 32.0, 6.0, false),
            ],
        }));
        assert_eq!(s.coverage(32.0, 32.0), 0.0, "evenodd 内环应挖空中心");
        assert_eq!(s.coverage(43.0, 32.0), 1.0, "两环之间的环带应覆盖");
        assert_eq!(s.coverage(52.0, 32.0), 0.0, "外环之外不覆盖");
    }

    #[test]
    fn path_nonzero_direction_decides_stacking() {
        let stacked = shape(json!({
            "kind": "path",
            "fill_rule": "nonzero",
            "subpaths": [
                circle_subpath(32.0, 32.0, 16.0, false),
                circle_subpath(32.0, 32.0, 6.0, false),
            ],
        }));
        assert_eq!(stacked.coverage(32.0, 32.0), 1.0, "nonzero 同向应叠加");
        assert_eq!(stacked.coverage(43.0, 32.0), 1.0);
        let cancelled = shape(json!({
            "kind": "path",
            "fill_rule": "nonzero",
            "subpaths": [
                circle_subpath(32.0, 32.0, 16.0, false),
                circle_subpath(32.0, 32.0, 6.0, true),
            ],
        }));
        assert_eq!(
            cancelled.coverage(32.0, 32.0),
            0.0,
            "nonzero 反向应抵消成洞"
        );
        assert_eq!(cancelled.coverage(43.0, 32.0), 1.0);
        let evenodd_reversed = shape(json!({
            "kind": "path",
            "fill_rule": "evenodd",
            "subpaths": [
                circle_subpath(32.0, 32.0, 16.0, false),
                circle_subpath(32.0, 32.0, 6.0, true),
            ],
        }));
        assert_eq!(evenodd_reversed.coverage(32.0, 32.0), 0.0);
    }

    #[test]
    fn path_invalid_payload_is_empty_not_cover_all() {
        for bad in [
            json!({"kind": "path"}),
            json!({"kind": "path", "subpaths": []}),
            json!({"kind": "path", "subpaths": [{"start": [0.0, 0.0], "segments": [{"op": "X", "to": [1.0, 1.0]}]}]}),
            json!({"kind": "path", "fill_rule": "bogus", "subpaths": [circle_subpath(8.0, 8.0, 4.0, false)]}),
        ] {
            let s = shape(bad);
            for &(x, y) in &[(0.0, 0.0), (8.0, 8.0), (32.0, 32.0), (500.0, 500.0)] {
                assert_eq!(s.coverage(x, y), 0.0, "坏 path 载荷应在 ({x},{y}) 为空");
            }
        }
    }

    #[test]
    fn path_signed_distance_sign_and_feather_band() {
        let l_shape = json!({
            "kind": "path",
            "subpaths": [{
                "start": [0.0, 0.0], "closed": true,
                "segments": [
                    {"op": "L", "to": [20.0, 0.0]},
                    {"op": "L", "to": [20.0, 10.0]},
                    {"op": "L", "to": [10.0, 10.0]},
                    {"op": "L", "to": [10.0, 20.0]},
                    {"op": "L", "to": [0.0, 20.0]}
                ]
            }],
        });
        let s = shape(l_shape.clone());
        assert_eq!(s.coverage(5.0, 15.0), 1.0, "左柱内");
        assert_eq!(s.coverage(15.0, 5.0), 1.0, "顶横内");
        assert_eq!(s.coverage(15.0, 15.0), 0.0, "凹口外");
        assert!(s.signed_distance(5.0, 15.0) < 0.0, "内点距离应为负");
        assert!(s.signed_distance(15.0, 15.0) > 0.0, "外点距离应为正");
        assert!(
            (s.signed_distance(15.0, 12.0) - 2.0).abs() < 0.3,
            "凹口内点到边的距离应约 2，实际 {}",
            s.signed_distance(15.0, 12.0)
        );
        let mut feathered = l_shape;
        feathered["feather"] = json!(4.0);
        let sf = shape(feathered);
        assert_near(sf.coverage(5.0, 0.0), 0.5);
    }

    #[test]
    fn path_open_subpath_fill_closes_implicitly() {
        let s = shape(json!({
            "kind": "path",
            "subpaths": [{
                "start": [0.0, 0.0], "closed": false,
                "segments": [
                    {"op": "L", "to": [12.0, 0.0]},
                    {"op": "L", "to": [0.0, 12.0]}
                ]
            }],
        }));
        assert_eq!(s.coverage(2.0, 2.0), 1.0, "隐式闭合的三角内");
        assert_eq!(s.coverage(10.0, 10.0), 0.0, "斜边外");
    }

    #[test]
    fn path_selection_set_subtract_combine() {
        let mut set = SelectionSet::new();
        set.push(shape(json!({
            "kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 64.0, "h": 64.0}
        })));
        set.push(shape(json!({
            "kind": "path", "mode": "subtract",
            "subpaths": [circle_subpath(32.0, 32.0, 10.0, false)],
        })));
        assert_eq!(set.coverage(32.0, 32.0), 0.0, "subtract 的圆心应被挖掉");
        assert_eq!(set.coverage(4.0, 4.0), 1.0, "圆外矩形内应保留");
        assert_eq!(set.coverage(70.0, 70.0), 0.0, "矩形外本就无覆盖");
    }

    #[test]
    fn lasso_is_treated_as_closed_polygon() {
        let s = shape(json!({"kind": "lasso", "points": [[0.0, 0.0], [4.0, 0.0], [0.0, 4.0]]}));
        assert_eq!(s.coverage(1.0, 1.0), 1.0);
        assert_eq!(s.coverage(1.5, 1.5), 1.0); // 恰在斜边 x+y=4 上 → 算内
        assert_eq!(s.coverage(2.0, 2.0), 1.0); // 斜边外侧（x+y=4 之上）
        assert_eq!(s.coverage(3.5, 3.5), 0.0);
        assert_eq!(s.coverage(-0.5, 1.0), 0.0);
    }

    #[test]
    fn feather_is_monotonic_and_continuous() {
        let s = shape(json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0},
            "feather": 2.0
        }));
        assert_eq!(s.coverage(1.5, 2.0), 1.0); // sdf = -1.5
        assert_eq!(s.coverage(1.0, 2.0), 1.0); // sdf = -1.0 → 恰好满覆盖
        assert_near(s.coverage(0.9, 2.0), 0.99275); // sdf = -0.9, t = 0.05
        assert_near(s.coverage(0.75, 2.0), 0.957_031_25); // sdf = -0.75, t = 0.125
        assert_near(s.coverage(0.5, 2.0), 0.84375); // sdf = -0.5, t = 0.25
        assert_near(s.coverage(0.25, 2.0), 0.683_593_75); // sdf = -0.25, t = 0.375
        assert_near(s.coverage(0.0, 2.0), 0.5);
        assert_near(s.coverage(-0.25, 2.0), 0.316_406_25); // sdf = 0.25, t = 0.625
        assert_near(s.coverage(-0.5, 2.0), 0.15625); // sdf = 0.5, t = 0.75
        assert_near(s.coverage(-0.75, 2.0), 0.042_968_75); // sdf = 0.75, t = 0.875
        assert_eq!(s.coverage(-1.0, 2.0), 0.0); // sdf = 1.0 → 恰好在外部半带宽处
        let mut previous = 1.0f32;
        for step in 0..=40 {
            let x = 1.5 - step as f64 * 0.05;
            let c = s.coverage(x, 2.0);
            assert!(
                c <= previous + TOL,
                "x={x} 处覆盖度非单调：{previous} → {c}"
            );
            assert!((0.0..=1.0).contains(&c));
            previous = c;
        }
        assert_eq!(s.coverage(-1.5, 2.0), 0.0);
        assert_eq!(s.coverage(-3.0, 2.0), 0.0);
        assert_eq!(s.coverage(2.0, 9.0), 0.0);
        let a = s.coverage(0.01, 2.0);
        let b = s.coverage(0.02, 2.0);
        assert!((a - b).abs() < 0.01, "0.01 步长内跳变过大：{a} vs {b}");
    }

    #[test]
    fn feather_on_ellipse_and_polygon_shrinks_and_grows() {
        let e = shape(json!({
            "kind": "ellipse",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0},
            "feather": 1.0
        }));
        assert_near(e.coverage(0.0, 2.0), 0.5);
        assert_eq!(e.coverage(0.6, 2.0), 1.0);
        assert_eq!(e.coverage(-1.0, 2.0), 0.0);
        let p = shape(json!({
            "kind": "polygon",
            "points": [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            "feather": 2.0
        }));
        assert_near(p.coverage(0.0, 2.0), 0.5);
        assert_eq!(p.coverage(1.0, 2.0), 1.0);
        assert_eq!(p.coverage(-1.0, 2.0), 0.0);
    }

    #[test]
    fn invert_is_exactly_one_minus_coverage() {
        let plain = shape(json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0},
            "feather": 2.0
        }));
        let inverted = shape(json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0},
            "feather": 2.0,
            "invert": true
        }));
        for &(x, y) in &[
            (2.0, 2.0),
            (0.5, 2.0),
            (0.0, 2.0),
            (-0.5, 2.0),
            (-0.9, 2.0),
            (-3.0, 2.0),
            (9.0, 9.0),
        ] {
            assert_eq!(
                inverted.coverage(x, y),
                1.0 - plain.coverage(x, y),
                "({x},{y}) 处反选不等于 1 - coverage"
            );
        }
        assert_near(inverted.coverage(0.0, 2.0), 0.5);
        assert_eq!(inverted.coverage(2.0, 2.0), 0.0);
        assert_eq!(inverted.coverage(-3.0, 2.0), 1.0);
    }

    #[test]
    fn selection_set_combine_modes() {
        let a = rect4();
        let b = shape(json!({"kind": "rect", "bbox": {"x": 2.0, "y": 0.0, "w": 4.0, "h": 4.0}}));

        let mut add = SelectionSet::new();
        add.push(a.clone());
        let mut b_add = b.clone();
        b_add.mode = SelectionMode::Add;
        add.push(b_add);
        assert_eq!(add.coverage(1.0, 2.0), 1.0); // 只在 A
        assert_eq!(add.coverage(5.0, 2.0), 1.0); // 只在 B
        assert_eq!(add.coverage(3.0, 2.0), 1.0); // 交集
        assert_eq!(add.coverage(7.0, 2.0), 0.0); // 都不在

        let mut sub = SelectionSet::new();
        sub.push(a.clone());
        let mut b_sub = b.clone();
        b_sub.mode = SelectionMode::Subtract;
        sub.push(b_sub);
        assert_eq!(sub.coverage(1.0, 2.0), 1.0);
        assert_eq!(sub.coverage(3.0, 2.0), 0.0);
        assert_eq!(sub.coverage(5.0, 2.0), 0.0);
        assert_eq!(sub.coverage(2.0, 2.0), 0.0); // 边界被减去
        assert_eq!(sub.coverage(1.999, 2.0), 1.0);

        let mut inter = SelectionSet::new();
        inter.push(a.clone());
        let mut b_inter = b.clone();
        b_inter.mode = SelectionMode::Intersect;
        inter.push(b_inter);
        assert_eq!(inter.coverage(1.0, 2.0), 0.0);
        assert_eq!(inter.coverage(3.0, 2.0), 1.0);
        assert_eq!(inter.coverage(5.0, 2.0), 0.0);

        let mut fresh = SelectionSet::new();
        fresh.push(a.clone());
        fresh.push(b.clone()); // mode 缺省 → new
        assert_eq!(fresh.coverage(1.0, 2.0), 0.0);
        assert_eq!(fresh.coverage(5.0, 2.0), 1.0);

        let mut explicit = SelectionSet::new();
        explicit.push(a.clone());
        let mut b_new = b.clone();
        b_new.mode = SelectionMode::New;
        explicit.push(b_new);
        assert_eq!(explicit.coverage(1.0, 2.0), 0.0);
        assert_eq!(explicit.coverage(5.0, 2.0), 1.0);

        let empty = SelectionSet::new();
        assert!(empty.is_empty());
        assert_eq!(empty.coverage(2.0, 2.0), 0.0);

        let mut unknown = SelectionSet::new();
        unknown.push(a);
        unknown.push(shape(json!({
            "mode": "multiply",
            "kind": "rect",
            "bbox": {"x": 2.0, "y": 0.0, "w": 4.0, "h": 4.0}
        })));
        assert_eq!(unknown.coverage(1.0, 2.0), 0.0);
        assert_eq!(unknown.coverage(5.0, 2.0), 1.0);
    }

    #[test]
    fn selection_set_full_coverage_and_empty_queries() {
        let mut set = SelectionSet::new();
        set.push(shape(json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 8.0, "h": 8.0}
        })));
        assert_eq!(set.full_coverage_bbox(), Some((0.0, 0.0, 8.0, 8.0)));
        assert!(!set.is_empty_coverage());

        set.push(shape(json!({
            "mode": "subtract",
            "kind": "rect",
            "bbox": {"x": 6.0, "y": 6.0, "w": 2.0, "h": 2.0}
        })));
        assert_eq!(set.full_coverage_bbox(), None);
        assert!(!set.is_empty_coverage());

        let mut hollow = SelectionSet::new();
        hollow.push(shape(json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0}
        })));
        hollow.push(shape(json!({
            "mode": "subtract",
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0}
        })));
        assert!(hollow.is_empty_coverage());
        assert_eq!(hollow.full_coverage_bbox(), None);

        let mut feathered = SelectionSet::new();
        feathered.push(shape(json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0},
            "feather": 1.0
        })));
        assert_eq!(feathered.full_coverage_bbox(), None);
        assert!(!feathered.is_empty_coverage());

        let mut ellipse = SelectionSet::new();
        ellipse.push(shape(json!({
            "kind": "ellipse",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0}
        })));
        assert_eq!(ellipse.full_coverage_bbox(), None);
        assert_eq!(SelectionSet::new().full_coverage_bbox(), None);
        assert!(SelectionSet::new().is_empty_coverage());
    }

    #[test]
    fn degenerate_inputs_do_not_panic() {
        let zero = shape(json!({"kind": "rect", "bbox": {"x": 1.0, "y": 1.0, "w": 0.0, "h": 4.0}}));
        assert_eq!(zero.coverage(1.0, 2.0), 0.0);
        assert_eq!(zero.coverage(1.0, 1.0), 0.0);
        let negative =
            shape(json!({"kind": "ellipse", "bbox": {"x": 0.0, "y": 0.0, "w": -3.0, "h": 2.0}}));
        assert_eq!(negative.coverage(0.0, 0.0), 0.0);
        let one = shape(json!({"kind": "polygon", "points": [[1.0, 1.0]]}));
        assert_eq!(one.coverage(1.0, 1.0), 0.0);
        let two = shape(json!({"kind": "lasso", "points": [[0.0, 0.0], [1.0, 1.0]]}));
        assert_eq!(two.coverage(0.5, 0.5), 0.0);
        let none = shape(json!({"kind": "polygon", "points": []}));
        assert_eq!(none.coverage(0.0, 0.0), 0.0);
        let junk = shape(json!({"kind": "polygon", "points": "oops"}));
        assert_eq!(junk.coverage(0.0, 0.0), 0.0);
        assert_eq!(shape(json!({})).coverage(3.0, 3.0), 1.0);
        assert_eq!(shape(json!(42)).coverage(3.0, 3.0), 1.0);
        assert_eq!(shape(json!(null)).coverage(0.0, 0.0), 1.0);
        assert_eq!(shape(json!({"kind": "magic_wand"})).coverage(0.0, 0.0), 1.0);
        assert_eq!(
            shape(json!({"kind": "rect", "bbox": "no"})).coverage(0.0, 0.0),
            1.0
        );
        let rect = rect4();
        assert_eq!(rect.coverage(f64::NAN, 2.0), 0.0);
        assert_eq!(rect.coverage(2.0, f64::NAN), 0.0);
        assert_eq!(rect.coverage(f64::NAN, f64::NAN), 0.0);
        assert_eq!(rect.coverage(f64::INFINITY, 2.0), 0.0);
        assert_eq!(rect.coverage(f64::NEG_INFINITY, 2.0), 0.0);
        let inv = shape(json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0},
            "invert": true
        }));
        assert_eq!(inv.coverage(f64::NAN, 0.0), 1.0);
        let null_bbox = shape(json!({
            "kind": "rect",
            "bbox": {"x": null, "y": 0.0, "w": 4.0, "h": 4.0}
        }));
        assert_eq!(null_bbox.coverage(2.0, 2.0), 1.0);
        let mut nan_set = SelectionSet::new();
        nan_set.push(rect4());
        assert_eq!(nan_set.coverage(f64::NAN, 2.0), 0.0);
        assert_eq!(nan_set.coverage(2.0, f64::NAN), 0.0);
        assert_eq!(nan_set.coverage(f64::INFINITY, f64::NEG_INFINITY), 0.0);
        let nan_feather = shape(json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0},
            "feather": f64::NAN
        }));
        assert_eq!(nan_feather.coverage(0.0, 0.0), 1.0);
        assert_eq!(nan_feather.coverage(4.01, 0.0), 0.0);
        let set = {
            let mut set = SelectionSet::new();
            set.push(one);
            set.push(none);
            set.push(zero);
            set
        };
        let _ = set.coverage(f64::NAN, 3.0);
    }

    #[test]
    fn feather_zero_matches_hard_edge() {
        let hard = rect4();
        let soft_zero = shape(json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0},
            "feather": 0.0
        }));
        for &(x, y) in &[(0.0, 0.0), (2.0, 2.0), (4.0, 4.0), (4.5, 2.0), (-1.0, 2.0)] {
            assert_eq!(hard.coverage(x, y), soft_zero.coverage(x, y));
        }
    }

    /// 构造"fold 之后"的 Selection：shape 只有几何，
    fn struct_selection(
        shape: Value,
        mode: &str,
        feather: f64,
        invert: bool,
    ) -> yanshi_core::Selection {
        yanshi_core::Selection {
            id: "sel_test".to_string(),
            shape,
            feather,
            mode: mode.to_string(),
            invert,
            linked_layer: None,
            refined_edges: false,
            blobs: vec![],
            patches: vec![],
            created_by: "atom_test".to_string(),
            deleted_by: None,
        }
    }

    fn test_mask(shape: Value) -> Selection {
        Selection {
            id: "mask_test".to_owned(),
            shape,
            feather: 0.0,
            mode: "new".to_owned(),
            invert: false,
            linked_layer: None,
            refined_edges: false,
            blobs: Vec::new(),
            patches: Vec::new(),
            created_by: "atom_0".to_owned(),
            deleted_by: None,
        }
    }

    #[test]
    fn from_selection_keeps_struct_fields() {
        let sel = struct_selection(
            json!({"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0}}),
            "add",
            8.0,
            true,
        );
        let s = SelectionShape::from_selection(&sel);
        assert_eq!(s.mode, SelectionMode::Add);
        assert!(
            (s.feather - 8.0).abs() < 1e-9,
            "feather 应为 8.0，实际 {}",
            s.feather
        );
        assert!(s.invert, "invert 应为 true");
        let dropped = SelectionShape::from_value(&sel.shape);
        assert_eq!(dropped.mode, SelectionMode::New);
        assert_eq!(dropped.feather, 0.0);
        assert!(!dropped.invert);
    }

    #[test]
    fn from_selection_modes_combine_end_to_end() {
        let base = struct_selection(
            json!({"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0}}),
            "new",
            0.0,
            false,
        );
        let add = struct_selection(
            json!({"kind": "rect", "bbox": {"x": 10.0, "y": 10.0, "w": 4.0, "h": 4.0}}),
            "add",
            0.0,
            false,
        );
        let mut set = SelectionSet::new();
        set.push(SelectionShape::from_selection(&base));
        set.push(SelectionShape::from_selection(&add));
        assert_near(set.coverage(11.0, 11.0), 1.0); // 只在 add 区
        assert_near(set.coverage(2.0, 2.0), 1.0); // base 区
        assert_near(set.coverage(7.0, 7.0), 0.0); // 都不在

        let sub = struct_selection(
            json!({"kind": "rect", "bbox": {"x": 1.0, "y": 1.0, "w": 2.0, "h": 2.0}}),
            "subtract",
            0.0,
            false,
        );
        let mut set2 = SelectionSet::new();
        set2.push(SelectionShape::from_selection(&base));
        set2.push(SelectionShape::from_selection(&sub));
        assert_near(set2.coverage(2.0, 2.0), 0.0); // 被挖掉
        assert_near(set2.coverage(0.5, 0.5), 1.0); // base 剩余
    }

    #[test]
    fn from_selection_invert_flips_coverage() {
        let sel = struct_selection(
            json!({"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0}}),
            "new",
            0.0,
            true,
        );
        let s = SelectionShape::from_selection(&sel);
        assert_near(s.coverage(2.0, 2.0), 0.0); // 矩形内被反选掉
        assert_near(s.coverage(10.0, 10.0), 1.0); // 矩形外被选中
    }

    fn l8_patch(
        blobs: &mut std::collections::HashMap<String, Vec<u8>>,
        bbox: [i32; 4],
        target_u8: u8,
        op: MaskPatchOp,
        gray_value: u8,
    ) -> MaskPatchMeta {
        let w = bbox[2] as usize;
        let h = bbox[3] as usize;
        let gray = vec![gray_value; w * h];
        let png = crate::png::encode_png_l8(bbox[2] as u32, bbox[3] as u32, &gray)
            .expect("测试 PNG 编码不会失败");
        let fake_hash = format!(
            "sha256:{:064x}",
            u64::from(target_u8) * 256 + u64::from(gray_value)
        );
        blobs.insert(fake_hash.clone(), png);
        MaskPatchMeta {
            bbox,
            target_u8,
            op,
            blob: fake_hash.parse().expect("测试哈希合法"),
        }
    }

    fn build_with_blobs(
        mask: &Selection,
        blobs: &std::collections::HashMap<String, Vec<u8>>,
    ) -> CompiledMask {
        let load = |s: &str| blobs.get(s).cloned();
        CompiledMask::build(mask, 64, 64, &load)
    }

    #[test]
    fn div255_matches_round_div() {
        for x in [0u32, 1, 127, 128, 129, 254, 255, 256, 1000, 32768, 65025] {
            let expected = (f64::from(x) / 255.0).round() as u8;
            assert_eq!(div255(x), expected, "x={x}");
        }
        for x in 0..=65025u32 {
            let expected = (f64::from(x) / 255.0).round() as u8;
            assert_eq!(div255(x), expected, "x={x}");
        }
    }

    #[test]
    fn compiled_mask_geometric_base() {
        let mask = test_mask(
            json!({"kind": "rect", "bbox": {"x": 10.0, "y": 10.0, "w": 20.0, "h": 20.0}}),
        );
        let compiled = build_with_blobs(&mask, &std::collections::HashMap::new());
        assert_eq!(compiled.bbox, [10, 10, 20, 20]);
        assert_near(compiled.sample(15, 15), 1.0);
        assert_near(compiled.sample(10, 10), 1.0);
        assert_near(compiled.sample(5, 5), 0.0);
        assert_near(compiled.sample(40, 40), 0.0);
        assert_eq!(compiled.default_outside, 0.0);
    }

    #[test]
    fn compiled_mask_lerp_deposit_chains() {
        let mut blobs = std::collections::HashMap::new();
        let mut mask = test_mask(
            json!({"kind": "rect", "bbox": {"x": 10.0, "y": 10.0, "w": 20.0, "h": 20.0}}),
        );
        mask.patches.push(l8_patch(
            &mut blobs,
            [12, 12, 4, 4],
            0,
            MaskPatchOp::LerpDeposit,
            255,
        ));
        mask.patches.push(l8_patch(
            &mut blobs,
            [14, 14, 4, 4],
            255,
            MaskPatchOp::LerpDeposit,
            128,
        ));
        let compiled = build_with_blobs(&mask, &blobs);
        assert_eq!(compiled.bbox, [10, 10, 20, 20]);
        assert_near(compiled.sample(13, 13), 0.0);
        assert_near(compiled.sample(15, 15), 128.0 / 255.0);
        assert_near(compiled.sample(25, 25), 1.0);
    }

    #[test]
    fn compiled_mask_replace_all_truncates_chain() {
        let mut blobs = std::collections::HashMap::new();
        let mut mask = test_mask(
            json!({"kind": "rect", "bbox": {"x": 10.0, "y": 10.0, "w": 20.0, "h": 20.0}}),
        );
        mask.patches.push(l8_patch(
            &mut blobs,
            [12, 12, 4, 4],
            0,
            MaskPatchOp::LerpDeposit,
            255,
        ));
        mask.patches.push(l8_patch(
            &mut blobs,
            [10, 10, 20, 20],
            200,
            MaskPatchOp::ReplaceAll,
            200,
        ));
        let compiled = build_with_blobs(&mask, &blobs);
        assert_near(compiled.sample(14, 14), 200.0 / 255.0);
        assert_near(compiled.sample(25, 25), 200.0 / 255.0);
        assert_near(compiled.sample(5, 5), 0.0);
    }

    #[test]
    fn compiled_mask_invert_applies_to_geometry_only() {
        let mut blobs = std::collections::HashMap::new();
        let mut mask = test_mask(
            json!({"kind": "rect", "bbox": {"x": 10.0, "y": 10.0, "w": 20.0, "h": 20.0}}),
        );
        mask.invert = true;
        let compiled = build_with_blobs(&mask, &blobs);
        assert_near(compiled.sample(15, 15), 0.0);
        assert_near(compiled.sample(5, 5), 1.0);
        assert_eq!(compiled.default_outside, 1.0);
        mask.patches.push(l8_patch(
            &mut blobs,
            [12, 12, 4, 4],
            255,
            MaskPatchOp::LerpDeposit,
            255,
        ));
        let compiled2 = build_with_blobs(&mask, &blobs);
        assert_near(compiled2.sample(14, 14), 1.0);
    }

    #[test]
    fn mask_cache_incremental_append_matches_full_build_byte_exact() {
        let mut blobs: HashMap<String, Vec<u8>> = HashMap::new();
        let make_patch =
            |blobs: &mut HashMap<String, Vec<u8>>, idx: usize, bbox: [i32; 4], target_u8: u8| {
                let [_, _, w, h] = bbox;
                let mut gray = vec![0u8; (w * h) as usize];
                for y in 1..(h - 1) {
                    for x in 1..(w - 1) {
                        gray[(y * w + x) as usize] =
                            ((idx * 37 + (x + y) as usize * 5) % 256) as u8;
                    }
                }
                let png = crate::png::encode_png_l8(w as u32, h as u32, &gray).unwrap();
                let hash = yanshi_core::BlobHash::from_bytes(&png);
                blobs.insert(hash.as_str().to_owned(), png);
                MaskPatchMeta {
                    bbox,
                    target_u8,
                    op: yanshi_core::MaskPatchOp::LerpDeposit,
                    blob: hash,
                }
            };

        let mut mask = Selection {
            id: "m_inc".to_owned(),
            shape: json!({"kind": "rect", "x": 20, "y": 20, "w": 60, "h": 60}),
            feather: 0.0,
            mode: "new".to_owned(),
            invert: false,
            linked_layer: None,
            refined_edges: false,
            blobs: Vec::new(),
            patches: Vec::new(),
            created_by: "a_1".to_owned(),
            deleted_by: None,
        };

        let cache = MaskCache::new();
        let boxes = [
            [24, 24, 20, 20],
            [30, 30, 24, 24],
            [10, 12, 24, 24], // expands left/top
            [70, 68, 28, 24], // expands right/bottom
            [40, 40, 16, 16],
        ];
        for (i, bbox) in boxes.into_iter().enumerate() {
            let patch = make_patch(&mut blobs, i, bbox, if i % 2 == 0 { 0 } else { 255 });
            mask.patches.push(patch);
            let load = |k: &str| blobs.get(k).cloned();
            let inc = cache.get_or_build(&mask, 128, 128, &load);
            let fresh = CompiledMask::build(&mask, 128, 128, &load);
            assert_eq!(inc.bbox, fresh.bbox, "bbox mismatch at patch {i}");
            assert_eq!(inc.grid, fresh.grid, "grid mismatch at patch {i}");
        }
    }

    #[test]
    fn mask_cache_undo_redo_hits_prev_slot_without_redecode() {
        use std::cell::Cell;
        use std::collections::HashMap;
        use yanshi_core::{MaskPatchMeta, MaskPatchOp, Selection};

        let mut blobs: HashMap<String, Vec<u8>> = HashMap::new();
        let make_patch = |blobs: &mut HashMap<String, Vec<u8>>,
                          id: &str,
                          bbox: [i32; 4],
                          val: u8,
                          target_u8: u8| {
            let png = crate::png::encode_png_l8(
                bbox[2] as u32,
                bbox[3] as u32,
                &vec![val; (bbox[2] * bbox[3]) as usize],
            )
            .expect("encode l8");
            let blob = yanshi_core::BlobHash::from_bytes(&png);
            let _ = id;
            blobs.insert(blob.as_str().to_owned(), png);
            MaskPatchMeta {
                blob,
                bbox,
                target_u8,
                op: MaskPatchOp::LerpDeposit,
            }
        };

        let p1 = make_patch(&mut blobs, "u1", [24, 24, 16, 16], 180, 0);
        let p2 = make_patch(&mut blobs, "u2", [30, 30, 16, 16], 200, 255);
        let p3 = make_patch(&mut blobs, "u3", [70, 68, 28, 24], 220, 255);

        let mut mask = Selection {
            id: "mask_undo_redo".to_owned(),
            shape: serde_json::json!({ "kind": "rect", "x": 20, "y": 20, "w": 60, "h": 60 }),
            feather: 0.0,
            invert: false,
            mode: "replace".to_owned(),
            linked_layer: None,
            refined_edges: false,
            blobs: Vec::new(),
            patches: vec![p1, p2],
            created_by: "a0".to_owned(),
            deleted_by: None,
        };

        let cache = MaskCache::new();
        let calls = Cell::new(0usize);
        let loader = |id: &str| {
            calls.set(calls.get() + 1);
            blobs.get(id).cloned()
        };

        let before = cache.get_or_build(&mask, 128, 128, &loader);
        assert_eq!(calls.get(), 2);

        // Append bbox-expanding patch p3 (triggers full build of 3 patches, saves `before` into `prev`).
        calls.set(0);
        mask.patches.push(p3.clone());
        let after = cache.get_or_build(&mask, 128, 128, &loader);
        assert_eq!(calls.get(), 3);

        // Undo (pop p3): MUST hit `prev` slot with ZERO blob loads!
        calls.set(0);
        mask.patches.pop();
        let undone = cache.get_or_build(&mask, 128, 128, &loader);
        assert_eq!(calls.get(), 0, "undo must hit prev slot with zero decodes");
        assert!(Arc::ptr_eq(&undone, &before));

        // Redo (push p3 back): MUST hit `prev` slot with ZERO blob loads!
        calls.set(0);
        mask.patches.push(p3);
        let redone = cache.get_or_build(&mask, 128, 128, &loader);
        assert_eq!(calls.get(), 0, "redo must hit prev slot with zero decodes");
        assert!(Arc::ptr_eq(&redone, &after));
    }

    #[test]
    fn mask_cache_hit_returns_same_arc() {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::Hasher;
        let cache = MaskCache::new();
        let mask = test_mask(
            json!({"kind": "rect", "bbox": {"x": 10.0, "y": 10.0, "w": 20.0, "h": 20.0}}),
        );
        let blobs: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
        let load = |s: &str| blobs.get(s).cloned();
        let a = cache.get_or_build(&mask, 64, 64, &load);
        let b = cache.get_or_build(&mask, 64, 64, &load);
        assert!(std::sync::Arc::ptr_eq(&a, &b), "指纹未变必须命中缓存");
        let mut mask2 = mask.clone();
        let mut blobs2 = std::collections::HashMap::new();
        mask2.patches.push(l8_patch(
            &mut blobs2,
            [12, 12, 4, 4],
            0,
            MaskPatchOp::LerpDeposit,
            255,
        ));
        let load2 = |s: &str| blobs2.get(s).cloned();
        let c = cache.get_or_build(&mask2, 64, 64, &load2);
        assert!(!std::sync::Arc::ptr_eq(&a, &c), "指纹变了必须重新编译");
        let mut h1 = DefaultHasher::new();
        let mut h2 = DefaultHasher::new();
        mask.hash_fingerprint(&mut h1);
        mask2.hash_fingerprint(&mut h2);
        assert_ne!(h1.finish(), h2.finish());
    }

    fn register_test_bitmap(name: &str, w: u32, h: u32, value: u8) {
        let data = vec![value; (w * h) as usize];
        register_bitmap_mask(
            name.to_owned(),
            Arc::new(DecodedBitmapMask {
                width: w,
                height: h,
                data,
            }),
        );
    }

    fn bitmap_shape(bbox: [i32; 4], blob: &str, mode: &str) -> SelectionShape {
        SelectionShape::from_value(&json!({
            "kind": "bitmap",
            "bbox": bbox,
            "blob": blob,
            "mode": mode,
        }))
    }

    #[test]
    fn bitmap_coverage_samples_registered_mask() {
        let _guard = lock_bitmap_mask_registry_for_test();
        register_test_bitmap("sel_test_bm1", 40, 40, 255);
        let s = bitmap_shape([20, 20, 40, 40], "sel_test_bm1", "new");
        assert_eq!(s.coverage(30.0, 30.0), 1.0);
        assert_eq!(s.coverage(59.0, 59.0), 1.0);
        assert_eq!(s.coverage(10.0, 10.0), 0.0);
        assert_eq!(s.coverage(70.0, 70.0), 0.0);
        let missing = bitmap_shape([20, 20, 40, 40], "sel_test_no_such_blob", "new");
        assert_eq!(missing.coverage(30.0, 30.0), 0.0);
    }

    #[test]
    fn bitmap_half_coverage_interpolates() {
        let _guard = lock_bitmap_mask_registry_for_test();
        register_test_bitmap("sel_test_bm_half", 10, 10, 128);
        let s = bitmap_shape([0, 0, 10, 10], "sel_test_bm_half", "new");
        let c = s.coverage(5.0, 5.0);
        assert!(
            (c - 128.0 / 255.0).abs() < 1e-6,
            "半覆盖应为 128/255，实际 {c}"
        );
    }

    /// 判据 3：几何 + 位图、位图 + 位图的布尔组合。
    #[test]
    fn bitmap_boolean_ops_with_geometry() {
        let _guard = lock_bitmap_mask_registry_for_test();
        register_test_bitmap("sel_test_b1", 40, 40, 255);
        register_test_bitmap("sel_test_b2", 40, 40, 255);
        let mut set = SelectionSet::new();
        set.push(bitmap_shape([20, 20, 40, 40], "sel_test_b1", "new"));
        set.push(bitmap_shape([100, 100, 40, 40], "sel_test_b2", "add"));
        assert_eq!(set.coverage(30.0, 30.0), 1.0); // B1 内
        assert_eq!(set.coverage(110.0, 110.0), 1.0); // B2 内
        assert_eq!(set.coverage(70.0, 70.0), 0.0); // 中间空白

        let mut set2 = SelectionSet::new();
        set2.push(SelectionShape::from_value(&json!({
            "kind": "rect",
            "bbox": {"x": 0.0, "y": 0.0, "w": 50.0, "h": 50.0},
            "mode": "new",
        })));
        set2.push(bitmap_shape([20, 20, 40, 40], "sel_test_b1", "intersect"));
        assert_eq!(set2.coverage(30.0, 30.0), 1.0); // 交集内
        assert_eq!(set2.coverage(10.0, 10.0), 0.0); // 矩形内但位图外
        assert_eq!(set2.coverage(70.0, 70.0), 0.0); // 都在外

        let mut set3 = SelectionSet::new();
        set3.push(bitmap_shape([20, 20, 40, 40], "sel_test_b1", "new"));
        set3.push(bitmap_shape([100, 100, 40, 40], "sel_test_b2", "add"));
        set3.push(bitmap_shape([20, 20, 40, 40], "sel_test_b1", "subtract"));
        assert_eq!(set3.coverage(30.0, 30.0), 0.0); // B1 被减掉
        assert_eq!(set3.coverage(110.0, 110.0), 1.0); // B2 保留

        let inv = SelectionShape {
            geom: SelectionGeom::Bitmap {
                bbox: [20, 20, 40, 40],
                mask: get_bitmap_mask("sel_test_b1"),
            },
            feather: 0.0,
            invert: true,
            mode: SelectionMode::New,
        };
        assert_eq!(inv.coverage(30.0, 30.0), 0.0); // 内点被反选掉
        assert_eq!(inv.coverage(70.0, 70.0), 1.0); // 外点被选中
    }

    #[test]
    fn ensure_bitmap_masks_registered_loads_from_store() {
        let _guard = lock_bitmap_mask_registry_for_test();
        let data = vec![200u8; 16 * 16];
        let png = decode_png_l8(&crate::png::encode_png_l8(16, 16, &data).expect("编码不会失败"))
            .expect("自己编的必须能解");
        assert_eq!(png.2.len(), 16 * 16);
        let shape = json!({
            "kind": "bitmap",
            "bbox": [5, 5, 16, 16],
            "blob": "sel_test_ensure_blob",
        });
        let before = SelectionShape::from_value(&shape);
        assert_eq!(before.coverage(10.0, 10.0), 0.0);
        ensure_bitmap_masks_registered(&[&shape], &|h| {
            if h == "sel_test_ensure_blob" {
                crate::png::encode_png_l8(16, 16, &data)
            } else {
                None
            }
        });
        let after = SelectionShape::from_value(&shape);
        let c = after.coverage(10.0, 10.0);
        assert!((c - 200.0 / 255.0).abs() < 1e-6, "注册后应查到表，实际 {c}");
    }

    #[test]
    fn q2_kind_type_compat() {
        let via_kind = SelectionShape::from_value(
            &json!({"kind": "rect", "x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0}),
        );
        let via_type = SelectionShape::from_value(
            &json!({"type": "rect", "x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0}),
        );
        assert!((via_kind.coverage(5.0, 5.0) - 1.0).abs() < 1e-6);
        assert!((via_type.coverage(5.0, 5.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn q2_circle_ellipse_synonym() {
        let circle = SelectionShape::from_value(
            &json!({"kind": "circle", "x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0}),
        );
        let ellipse = SelectionShape::from_value(
            &json!({"kind": "ellipse", "x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0}),
        );
        let c1 = circle.coverage(5.0, 5.0);
        let c2 = ellipse.coverage(5.0, 5.0);
        assert!((c1 - c2).abs() < 1e-6, "circle={c1} ellipse={c2}");
        assert!((c1 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn linear_gradient_coverage_ramps_along_axis() {
        let s = shape(json!({"kind": "linear_gradient", "start": [0.0, 0.0], "end": [10.0, 0.0]}));
        assert_eq!(s.coverage(-5.0, 0.0), 1.0);
        assert_eq!(s.coverage(0.0, 0.0), 1.0);
        assert_near(s.coverage(5.0, 0.0), 0.5);
        assert_eq!(s.coverage(10.0, 0.0), 0.0);
        assert_eq!(s.coverage(15.0, 0.0), 0.0);
        assert_near(s.coverage(5.0, 7.0), 0.5); // 离轴点投影相同
        assert_near(s.coverage(2.5, 0.0), 0.84375);
        let diag =
            shape(json!({"kind": "linear_gradient", "start": [0.0, 0.0], "end": [10.0, 10.0]}));
        assert_near(diag.coverage(10.0, 0.0), 0.5);
        assert_near(diag.coverage(5.0, 5.0), 0.5);
        let inv = shape(
            json!({"kind": "linear_gradient", "start": [0.0, 0.0], "end": [10.0, 0.0], "invert": true}),
        );
        assert_eq!(inv.coverage(0.0, 0.0), 0.0);
        assert_eq!(inv.coverage(10.0, 0.0), 1.0);
        assert_near(inv.coverage(5.0, 0.0), 0.5);
    }

    #[test]
    fn linear_gradient_bad_payload_is_empty_not_cover_all() {
        let missing = shape(json!({"kind": "linear_gradient", "start": [0.0, 0.0]}));
        assert_eq!(missing.coverage(5.0, 5.0), 0.0);
        let zero =
            shape(json!({"kind": "linear_gradient", "start": [3.0, 3.0], "end": [3.0, 3.0]}));
        assert_eq!(zero.coverage(3.0, 3.0), 0.0);
        let unknown = shape(json!({"kind": "no_such_kind"}));
        assert_eq!(unknown.coverage(5.0, 5.0), 1.0);
    }

    #[test]
    fn radial_gradient_coverage_falloff_bands() {
        let hard = shape(
            json!({"kind": "radial_gradient", "bbox": {"x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0}, "falloff": 0.0}),
        );
        assert_eq!(hard.coverage(5.0, 5.0), 1.0);
        assert_eq!(hard.coverage(9.0, 5.0), 1.0); // d=0.8 < 1
        assert_eq!(hard.coverage(10.0, 5.0), 1.0); // 边界算内（与椭圆同例）
        assert_eq!(hard.coverage(10.5, 5.0), 0.0); // d=1.1 > 1
        assert_eq!(hard.coverage(0.0, 0.0), 0.0); // 角落 d≈1.41
        let full = shape(
            json!({"kind": "radial_gradient", "bbox": {"x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0}, "falloff": 1.0}),
        );
        assert_eq!(full.coverage(5.0, 5.0), 1.0);
        assert_near(full.coverage(7.5, 5.0), 0.5); // d=0.5
        assert_eq!(full.coverage(10.0, 5.0), 0.0);
        let half = shape(
            json!({"kind": "radial_gradient", "bbox": {"x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0}, "falloff": 0.5}),
        );
        assert_eq!(half.coverage(7.0, 5.0), 1.0); // d=0.4
        assert_near(half.coverage(8.75, 5.0), 0.5); // d=0.75
        assert_eq!(half.coverage(10.0, 5.0), 0.0);
        let def = shape(
            json!({"kind": "radial_gradient", "bbox": {"x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0}}),
        );
        assert_eq!(def.coverage(9.0, 5.0), 1.0);
        let clamped = shape(
            json!({"kind": "radial_gradient", "bbox": {"x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0}, "falloff": 2.0}),
        );
        assert_near(clamped.coverage(7.5, 5.0), 0.5);
        let no_bbox = shape(json!({"kind": "radial_gradient"}));
        assert_eq!(no_bbox.coverage(5.0, 5.0), 0.0);
        let flat = shape(
            json!({"kind": "radial_gradient", "bbox": {"x": 0.0, "y": 0.0, "w": 10.0, "h": 0.0}}),
        );
        assert_eq!(flat.coverage(5.0, 5.0), 0.0);
    }

    #[test]
    fn compiled_mask_linear_gradient_spans_full_canvas() {
        let mask =
            test_mask(json!({"kind": "linear_gradient", "start": [0.0, 0.0], "end": [64.0, 0.0]}));
        let load = |_s: &str| None;
        let compiled = CompiledMask::build(&mask, 64, 64, &load);
        assert_eq!(compiled.bbox, [0, 0, 64, 64]);
        assert_eq!(compiled.sample(0, 32), 1.0); // start 一侧
        assert!((compiled.sample(32, 32) - 0.5).abs() < 0.01); // 中点
        assert_eq!(compiled.sample(63, 32), 0.0); // end 一侧
        assert!(compiled.sample(0, 32) >= compiled.sample(32, 32));
        assert!(compiled.sample(32, 32) >= compiled.sample(63, 32));
        let mut inv_mask =
            test_mask(json!({"kind": "linear_gradient", "start": [0.0, 0.0], "end": [64.0, 0.0]}));
        inv_mask.invert = true;
        let inv = CompiledMask::build(&inv_mask, 64, 64, &load);
        assert_eq!(inv.bbox, [0, 0, 64, 64]);
        assert_eq!(inv.sample(0, 32), 0.0);
        assert_eq!(inv.sample(63, 32), 1.0);
    }

    #[test]
    fn compiled_mask_radial_gradient_uses_bbox() {
        let mask = test_mask(
            json!({"kind": "radial_gradient", "bbox": {"x": 8.0, "y": 8.0, "w": 48.0, "h": 48.0}, "falloff": 0.5}),
        );
        let load = |_s: &str| None;
        let compiled = CompiledMask::build(&mask, 64, 64, &load);
        assert_eq!(compiled.bbox, [8, 8, 48, 48]);
        assert_eq!(compiled.sample(32, 32), 1.0); // 中心
        assert_eq!(compiled.sample(0, 0), 0.0); // bbox 外
        let mid = compiled.sample(52, 32); // d≈0.833 ⇒ 约 0.26
        assert!(compiled.sample(32, 32) > mid);
        assert!(mid > compiled.sample(56, 32)); // d=1.0 ⇒ 0
        assert_eq!(compiled.sample(56, 32), 0.0);
    }
}

#[cfg(test)]
fn lock_bitmap_mask_registry_for_test() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod bitmap_mask_registry_tests {
    //! **N3B-01 判据**（第三轮复审 P1）：位图掩膜注册表必须有上限。

    use super::{
        ensure_bitmap_masks_registered, get_bitmap_mask, register_bitmap_mask,
        registered_bitmap_mask_count, unregister_bitmap_mask, DecodedBitmapMask, SelectionShape,
        Value, MAX_REGISTERED_MASKS,
    };
    use serde_json::json;
    use std::sync::Arc;

    fn dummy(w: u32) -> Arc<DecodedBitmapMask> {
        Arc::new(DecodedBitmapMask {
            width: w,
            height: 1,
            data: vec![255; w as usize],
        })
    }

    #[test]
    fn count_never_exceeds_the_cap() {
        let _guard = super::lock_bitmap_mask_registry_for_test();
        let total = MAX_REGISTERED_MASKS + 16;
        for i in 0..total {
            register_bitmap_mask(format!("cap_{i}"), dummy(1));
        }
        let n = registered_bitmap_mask_count();
        assert!(
            n <= MAX_REGISTERED_MASKS,
            "注册表超过上限：{n} > {MAX_REGISTERED_MASKS}"
        );
        for i in 0..total {
            unregister_bitmap_mask(&format!("cap_{i}"));
        }
    }

    #[test]
    fn oldest_is_evicted_first() {
        let _guard = super::lock_bitmap_mask_registry_for_test();
        let total = MAX_REGISTERED_MASKS + 8;
        for i in 0..total {
            register_bitmap_mask(format!("fifo_{i}"), dummy(1));
        }
        assert!(
            get_bitmap_mask("fifo_0").is_none(),
            "最旧的 fifo_0 应当已被淘汰"
        );
        let newest = format!("fifo_{}", total - 1);
        assert!(
            get_bitmap_mask(&newest).is_some(),
            "最新的 {newest} 必须还在"
        );
        for i in 0..total {
            unregister_bitmap_mask(&format!("fifo_{i}"));
        }
    }

    /// 复现：一次批量预热超过上限的位图选区 ⇒ 最早的一条被 FIFO 淘汰，
    #[test]
    fn bulk_ensure_over_capacity_silently_drops_earliest_masks() {
        let _guard = super::lock_bitmap_mask_registry_for_test();
        let names: Vec<String> = (0..=MAX_REGISTERED_MASKS)
            .map(|i| format!("repro_drop_{i}"))
            .collect();
        for name in &names {
            unregister_bitmap_mask(name);
        }
        let shapes: Vec<Value> = names
            .iter()
            .map(|name| {
                json!({
                    "kind": "bitmap",
                    "bbox": [0, 0, 4, 4],
                    "blob_hash": name,
                    "width": 4,
                    "height": 4,
                })
            })
            .collect();
        let refs: Vec<&Value> = shapes.iter().collect();
        let report = ensure_bitmap_masks_registered(&refs, &|_| Some(vec![255u8; 16]));
        assert!(
            report.failed.is_empty(),
            "9 条应全部解码成功，解不开的名单应为空，实际 {:?}",
            report.failed
        );
        assert!(
            report.evicted.contains(&names[0]),
            "最早的 {} 被 FIFO 淘汰后必须进 evicted，实际 {:?}",
            names[0],
            report.evicted
        );
        assert!(
            get_bitmap_mask(&names[0]).is_none(),
            "最早的 {} 应已被 FIFO 淘汰",
            names[0]
        );
        let first = SelectionShape::from_value(&shapes[0]);
        assert_eq!(
            first.coverage(1.0, 1.0),
            0.0,
            "被淘汰选区的覆盖率应退化为 0（即该选区裁剪到的对象不落笔）"
        );
        assert!(
            get_bitmap_mask(&names[8]).is_some(),
            "最新的 {} 必须还在",
            names[8]
        );
        let last = SelectionShape::from_value(&shapes[8]);
        assert_eq!(last.coverage(1.0, 1.0), 1.0);
        for name in &names {
            unregister_bitmap_mask(name);
        }
    }

    #[test]
    fn explicit_unregister_frees_immediately() {
        let _guard = super::lock_bitmap_mask_registry_for_test();
        register_bitmap_mask("solo".to_owned(), dummy(2));
        assert!(get_bitmap_mask("solo").is_some(), "注册后应能查到");
        unregister_bitmap_mask("solo");
        assert!(get_bitmap_mask("solo").is_none(), "移除后不该还能查到");
    }
}
#[test]
fn selection_from_value_path_gives_nonempty_rings() {
    let payload = serde_json::json!({
        "kind": "path",
        "fill_rule": "nonzero",
        "subpaths": [{
            "start": [90.0, 90.0],
            "closed": true,
            "segments": [
                {"op": "L", "to": [210.0, 90.0]},
                {"op": "L", "to": [210.0, 210.0]},
                {"op": "L", "to": [90.0, 210.0]}
            ]
        }]
    });
    let shape = SelectionShape::from_value(&payload);
    let inside = shape.coverage(150.0, 150.0);
    let outside = shape.coverage(20.0, 150.0);
    assert!(inside > 0.5, "中心必须被覆盖 ⇒ 实测 {inside}");
    assert!(outside < 0.5, "外部不该被覆盖 ⇒ 实测 {outside}");
}

#[cfg(test)]
#[test]
fn compiled_mask_polygon_fast_path_matches_naive_coverage() {
    let mut pts = Vec::new();
    for i in 0..32 {
        let ang = (i as f64) * std::f64::consts::TAU / 32.0;
        let r = if i % 2 == 0 { 90.0 } else { 42.0 };
        pts.push(serde_json::json!([
            128.0 + r * libm::cos(ang),
            128.0 + r * libm::sin(ang)
        ]));
    }
    for &(feather, invert) in &[(0.0, false), (12.0, false), (12.0, true)] {
        let sel = Selection {
            id: "parity-poly".to_string(),
            shape: serde_json::json!({"kind": "polygon", "points": pts}),
            feather,
            mode: "new".to_string(),
            invert,
            linked_layer: None,
            refined_edges: false,
            blobs: Vec::new(),
            patches: Vec::new(),
            created_by: "test".to_string(),
            deleted_by: None,
        };
        let compiled = CompiledMask::build(&sel, 256, 256, &|_| None);
        let mut base_shape = SelectionShape::from_value(&sel.shape);
        base_shape.feather = feather;
        base_shape.invert = invert;
        let [ux0, uy0, bw, bh] = compiled.bbox;
        let mut max_diff = 0i32;
        for yy in 0..bh {
            for xx in 0..bw {
                let expected = (base_shape.coverage((ux0 + xx) as f64, (uy0 + yy) as f64) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as i32;
                let actual =
                    i32::from(compiled.grid[(yy as usize) * (bw as usize) + (xx as usize)]);
                let diff = (expected - actual).abs();
                if diff > max_diff {
                    max_diff = diff;
                }
            }
        }
        assert_eq!(
            max_diff, 0,
            "polygon CompiledMask fast path diverged (feather={feather}, invert={invert})"
        );
    }
}

#[cfg(test)]
#[test]
fn compiled_mask_path_fast_path_matches_naive_coverage() {
    let mut subpaths = Vec::new();
    for (cx, cy, r_out, r_in) in [(96.0, 128.0, 72.0, 34.0), (160.0, 128.0, 68.0, 32.0)] {
        let mut segs = Vec::new();
        let mut start_pt = [0.0, 0.0];
        for i in 0..24 {
            let ang = (i as f64) * std::f64::consts::TAU / 24.0;
            let r = if i % 2 == 0 { r_out } else { r_in };
            let pt = [cx + r * libm::cos(ang), cy + r * libm::sin(ang)];
            if i == 0 {
                start_pt = pt;
            } else {
                segs.push(serde_json::json!({"op": "L", "to": pt}));
            }
        }
        subpaths.push(serde_json::json!({
            "start": start_pt,
            "closed": true,
            "segments": segs
        }));
    }
    for &(rule, feather, invert) in &[
        ("nonzero", 0.0, false),
        ("nonzero", 12.0, false),
        ("evenodd", 12.0, true),
    ] {
        let sel = Selection {
            id: "parity-path".to_string(),
            shape: serde_json::json!({"kind": "path", "fill_rule": rule, "subpaths": subpaths}),
            feather,
            mode: "new".to_string(),
            invert,
            linked_layer: None,
            refined_edges: false,
            blobs: Vec::new(),
            patches: Vec::new(),
            created_by: "test".to_string(),
            deleted_by: None,
        };
        let compiled = CompiledMask::build(&sel, 256, 256, &|_| None);
        let mut base_shape = SelectionShape::from_value(&sel.shape);
        base_shape.feather = feather;
        base_shape.invert = invert;
        let [ux0, uy0, bw, bh] = compiled.bbox;
        let mut max_diff = 0i32;
        for yy in 0..bh {
            for xx in 0..bw {
                let expected = (base_shape.coverage((ux0 + xx) as f64, (uy0 + yy) as f64) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as i32;
                let actual =
                    i32::from(compiled.grid[(yy as usize) * (bw as usize) + (xx as usize)]);
                let diff = (expected - actual).abs();
                if diff > max_diff {
                    max_diff = diff;
                }
            }
        }
        assert_eq!(
            max_diff, 0,
            "path CompiledMask fast path diverged (rule={rule}, feather={feather}, invert={invert})"
        );
    }
}

#[cfg(test)]
#[test]
fn apply_mask_to_buffer_matches_scalar_coverage() {
    use serde_json::json;
    let shapes = [
        json!({"kind": "linear_gradient", "start": [5.0, 3.0], "end": [40.0, 28.0]}),
        json!({"kind": "linear_gradient", "start": [40.0, 28.0], "end": [5.0, 3.0]}),
        json!({"kind": "linear_gradient", "start": [10.0, 2.0], "end": [10.0, 30.0]}),
        json!({"kind": "radial_gradient", "bbox": {"x": 4.0, "y": 2.0, "w": 36.0, "h": 24.0}, "falloff": 0.45}),
    ];
    for invert in [false, true] {
        for shape_val in &shapes {
            let mut v = shape_val.clone();
            v.as_object_mut()
                .unwrap()
                .insert("invert".to_owned(), json!(invert));
            let shape = SelectionShape::from_value(&v);
            let mut buf_fast = crate::buffer::Buffer::filled(-4, -3, 56, 40, [0.3, 0.5, 0.7, 0.9]);
            let mut buf_ref = buf_fast.clone();
            shape.apply_mask_to_buffer(&mut buf_fast);
            let (ox, oy) = buf_ref.origin();
            let w = buf_ref.width() as usize;
            for (idx, p) in buf_ref.pixels_mut().chunks_exact_mut(4).enumerate() {
                let x = (idx % w) as i32;
                let y = (idx / w) as i32;
                let c = shape.coverage((ox as i32 + x) as f64, (oy as i32 + y) as f64);
                for ch in p.iter_mut() {
                    *ch *= c;
                }
            }
            for (a, b) in buf_fast.pixels().iter().zip(buf_ref.pixels().iter()) {
                assert!(
                    (a - b).abs() < 1e-6,
                    "apply_mask_to_buffer mismatch for {shape_val} invert={invert}: {a} vs {b}"
                );
            }
        }
    }
}

#[cfg(test)]
#[test]
fn compiled_mask_rect_and_ellipse_fast_path_matches_naive_coverage() {
    let shapes = [
        serde_json::json!({"kind": "rect", "x": 23.3, "y": 31.7, "w": 180.4, "h": 145.6}),
        serde_json::json!({"kind": "rect", "x": 100.0, "y": 100.0, "w": 8.0, "h": 12.0}),
        serde_json::json!({"kind": "ellipse", "x": 23.3, "y": 31.7, "w": 180.4, "h": 145.6}),
        serde_json::json!({"kind": "ellipse", "x": 100.0, "y": 100.0, "w": 8.0, "h": 12.0}),
        serde_json::json!({"kind": "ellipse", "x": 40.0, "y": 60.0, "w": 180.0, "h": 30.0}),
    ];
    for shape in &shapes {
        for &(feather, invert) in &[(0.0, false), (0.0, true), (18.0, false), (18.0, true)] {
            let sel = Selection {
                id: "parity-rect-ellipse".to_string(),
                shape: shape.clone(),
                feather,
                mode: "new".to_string(),
                invert,
                linked_layer: None,
                refined_edges: false,
                blobs: Vec::new(),
                patches: Vec::new(),
                created_by: "test".to_string(),
                deleted_by: None,
            };
            let compiled = CompiledMask::build(&sel, 256, 256, &|_| None);
            let mut base_shape = SelectionShape::from_value(&sel.shape);
            base_shape.feather = feather;
            base_shape.invert = invert;
            let [ux0, uy0, bw, bh] = compiled.bbox;
            for yy in 0..bh {
                for xx in 0..bw {
                    let expected = (base_shape.coverage((ux0 + xx) as f64, (uy0 + yy) as f64)
                        * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    let actual = compiled.grid[(yy as usize) * (bw as usize) + (xx as usize)];
                    assert_eq!(
                        actual,
                        expected,
                        "mismatch at ({}, {}) for shape={shape} feather={feather} invert={invert}",
                        ux0 + xx,
                        uy0 + yy
                    );
                }
            }
        }
    }
}
