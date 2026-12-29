//! 选区裁剪蒙版预计算、智能形状解析、方向场与选区仿射采样辅助。

use super::*;
use serde_json::Value;
use yanshi_core::Result;

pub(super) fn box_blur_coverage(coverage: &mut yanshi_render::geometry::Coverage, radius: u32) {
    let (w, h) = (coverage.width as usize, coverage.height as usize);
    if w == 0 || h == 0 || radius == 0 || coverage.data.len() < w * h {
        return;
    }
    let r = radius as usize;
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let xl = x.saturating_sub(r);
            let xr = (x + r).min(w - 1);
            let mut sum = 0.0f32;
            let mut n = 0usize;
            for xi in xl..=xr {
                sum += coverage.data[y * w + xi];
                n += 1;
            }
            tmp[y * w + x] = sum / n as f32;
        }
    }
    for y in 0..h {
        for x in 0..w {
            let yt = y.saturating_sub(r);
            let yb = (y + r).min(h - 1);
            let mut sum = 0.0f32;
            let mut n = 0usize;
            for yi in yt..=yb {
                sum += tmp[yi * w + x];
                n += 1;
            }
            coverage.data[y * w + x] = sum / n as f32;
        }
    }
}

/// Q4：为 `smart_*` 批量落笔预热裁剪掩膜缓存。
pub fn precompute_clip_mask(
    ctx: &mut ToolContext<'_>,
    selection_id: &str,
) -> Result<std::sync::Arc<PrecomputedClipMask>> {
    if selection_id == "combined" {
        return Err(err_detail!(
            InvalidArgument,
            "precompute_clip_mask 暂不支持 combined（走慢路径）".to_owned()
        ));
    }
    let state = document_state(ctx)?;
    let sel_id = if selection_id == "latest" {
        let mut ordered: Vec<(&String, &yanshi_core::Selection)> = state
            .selections
            .iter()
            .filter(|(_, s)| !s.is_deleted())
            .collect();
        ordered.sort_by(|a, b| a.1.created_by.as_str().cmp(b.1.created_by.as_str()));
        ordered
            .last()
            .map(|(k, _)| (*k).clone())
            .ok_or_else(|| err_detail!(ReferenceNotFound, "没有可预热的选区".to_owned()))?
    } else {
        selection_id.to_owned()
    };
    let sel = state
        .selections
        .get(&sel_id)
        .ok_or_else(|| err_detail!(ReferenceNotFound, format!("选区 {sel_id} 不存在")))?;

    let (bx, by, bw, bh) = selection_shape_bbox(&sel.shape).unwrap_or((0.0, 0.0, 0.0, 0.0));
    let f = sel.feather.ceil() as i32;
    let x0 = ((bx.floor() as i32) - f).max(0);
    let y0 = ((by.floor() as i32) - f).max(0);
    let x1 = ((bx + bw).ceil() as i32 + f).min(state.width as i32);
    let y1 = ((by + bh).ceil() as i32 + f).min(state.height as i32);
    let w = (x1 - x0).max(0) as u32;
    let h = (y1 - y0).max(0) as u32;
    let mut data = vec![0.0f32; (w * h) as usize];
    if w > 0 && h > 0 {
        if !sel.patches.is_empty() {
            let load_blob = |s: &str| {
                s.parse::<yanshi_core::BlobHash>()
                    .ok()
                    .and_then(|hash| ctx.workspace.store().get(&hash).ok())
            };
            let compiled = yanshi_render::selection::CompiledMask::build(
                sel,
                state.width as i32,
                state.height as i32,
                &load_blob,
            );
            for (i, v) in data.iter_mut().enumerate() {
                *v = compiled.sample(x0 + (i % w as usize) as i32, y0 + (i / w as usize) as i32);
            }
        } else {
            let _ =
                yanshi_render::selection::ensure_bitmap_masks_registered(&[&sel.shape], &|hh| {
                    hh.parse::<yanshi_core::BlobHash>()
                        .ok()
                        .and_then(|hash| ctx.workspace.store().get(&hash).ok())
                });
            let shape = yanshi_render::selection::SelectionShape::from_selection(sel);
            for (i, v) in data.iter_mut().enumerate() {
                let px = x0 as f64 + (i % w as usize) as f64;
                let py = y0 as f64 + (i / w as usize) as f64;
                *v = shape.coverage(px, py);
            }
        }
    }
    let mask = std::sync::Arc::new(PrecomputedClipMask {
        selection_id: sel_id.clone(),
        x0,
        y0,
        width: w,
        height: h,
        data,
    });
    ctx.cached_clip_mask = Some((sel_id, mask.clone()));
    Ok(mask)
}

/// Q4：`smart_*` 生成排线/撒点前的 bbox 早退检查。
pub fn clip_bbox_early_out(
    ctx: &mut ToolContext<'_>,
    clip_id: &str,
    shape_bbox: (f64, f64, f64, f64),
) -> bool {
    if clip_id.is_empty() {
        return false;
    }
    let mask_opt = if let Some((id, m)) = ctx.cached_clip_mask.clone() {
        if id == clip_id {
            Some(m)
        } else {
            None
        }
    } else {
        None
    };
    let mask = match mask_opt {
        Some(m) => m,
        None => match precompute_clip_mask(ctx, clip_id) {
            Ok(m) => m,
            Err(_) => return false,
        },
    };
    let (sx, sy, sw, sh) = shape_bbox;
    let (mx0, my0, mw, mh) = (
        mask.x0 as f64,
        mask.y0 as f64,
        mask.width as f64,
        mask.height as f64,
    );
    sx + sw <= mx0 || mx0 + mw <= sx || sy + sh <= my0 || my0 + mh <= sy
}

/// Clip a straight-alpha RGBA patch to a named selection.
///
/// `origin_*` is the patch top-left in document pixels. Returns how many
/// previously inked pixels were cleared.
pub(super) fn clip_straight_rgba_to_selection(
    ctx: &mut ToolContext<'_>,
    selection_id: &str,
    origin_x: f64,
    origin_y: f64,
    width: usize,
    height: usize,
    rgba: &mut [u8],
) -> Result<usize> {
    if rgba.len() < width.saturating_mul(height).saturating_mul(4) {
        return Err(err_detail!(
            InvalidArgument,
            "clip_to_selection 的补丁尺寸与像素缓冲不一致"
        ));
    }
    let state = document_state(ctx)?;
    let mut alive: Vec<_> = state
        .selections
        .values()
        .filter(|selection| !selection.is_deleted())
        .collect();
    alive.sort_by(|a, b| a.created_by.as_str().cmp(b.created_by.as_str()));
    let has_chain = alive.iter().any(|selection| selection.mode != "new");
    let want_combined = selection_id == "combined"
        || (matches!(selection_id, "1" | "true" | "latest" | "all")
            && alive.len() >= 2
            && has_chain);
    let combined = if want_combined {
        let mut set = yanshi_render::selection::SelectionSet::new();
        for selection in &alive {
            set.push(yanshi_render::selection::SelectionShape::from_selection(
                selection,
            ));
        }
        Some(set)
    } else {
        None
    };
    let resolved_id = if matches!(selection_id, "1" | "true" | "latest" | "all") {
        alive
            .last()
            .map(|selection| selection.id.clone())
            .ok_or_else(|| {
                err_detail!(
                    ReferenceNotFound,
                    "找不到可裁剪的选区 latest ⇒ 现有：（一个都没有）"
                )
            })?
    } else {
        selection_id.to_owned()
    };
    if combined.is_none() && !state.selections.contains_key(&resolved_id) {
        let names: Vec<_> = alive.iter().map(|selection| selection.id.clone()).collect();
        return Err(err_detail!(
            ReferenceNotFound,
            format!(
                "找不到可裁剪的选区 {selection_id} ⇒ 现有：{}",
                if names.is_empty() {
                    "（一个都没有）".to_owned()
                } else {
                    names.join(", ")
                }
            )
        ));
    }
    let invert = if combined.is_some() {
        false
    } else {
        state
            .selections
            .get(&resolved_id)
            .map(|selection| selection.invert)
            .unwrap_or(false)
    };
    let mask = if combined.is_none() {
        Some(precompute_clip_mask(ctx, &resolved_id)?)
    } else {
        None
    };
    let mut dropped = 0usize;
    for y in 0..height {
        for x in 0..width {
            let document_x = origin_x + x as f64;
            let document_y = origin_y + y as f64;
            let mut coverage = if let Some(set) = combined.as_ref() {
                f64::from(set.coverage(document_x, document_y)).clamp(0.0, 1.0)
            } else if let Some(mask) = mask.as_ref() {
                let column = document_x.floor() as i32 - mask.x0;
                let row = document_y.floor() as i32 - mask.y0;
                if column >= 0
                    && row >= 0
                    && (column as u32) < mask.width
                    && (row as u32) < mask.height
                {
                    f64::from(
                        mask.data[row as usize * mask.width as usize + column as usize]
                            .clamp(0.0, 1.0),
                    )
                } else {
                    0.0
                }
            } else {
                1.0
            };
            if invert {
                coverage = 1.0 - coverage;
            }
            let index = (y * width + x) * 4;
            if coverage <= 0.0 {
                if rgba[index + 3] != 0 {
                    dropped += 1;
                }
                rgba[index] = 0;
                rgba[index + 1] = 0;
                rgba[index + 2] = 0;
                rgba[index + 3] = 0;
            } else if coverage < 1.0 {
                rgba[index + 3] = (f64::from(rgba[index + 3]) * coverage)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
    Ok(dropped)
}

pub(super) fn parse_prim_shape(v: &Value, tool: &str) -> Result<PrimShape> {
    if v.get("geometry").is_some() || v.get("bbox").is_some() {
        bail_invalid!("{tool} 的 `shape` 用的是**平铺**形式：{{\"type\":\"rect\",\"x\":…,\"y\":…,\"w\":…,\"h\":…}} ／ {{\"type\":\"circle\",\"x\":…,\"y\":…,\"r\":…}} ／ {{\"type\":\"polygon\",\"points\":[[x,y],…]}} ✓ （`kind` 可以与 `type` 互换 ✓，但**不要**用 `bbox`／`geometry` ✗），而这次收到的是 `draw_shape.geometry` 那一套 ⇒ **不猜、不兜底成 (0,0,100,100)**（那会擦错地方还回 `ok:true` ✗）");
    }
    let t = match v
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| v.get("kind").and_then(Value::as_str))
    {
        Some(t) => t,
        None if v.get("d").is_some() || v.get("subpaths").is_some() => "path",
        None => "rect",
    };
    let num = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    match t {
        "rect" => Ok(PrimShape::Rect {
            x: num("x"),
            y: num("y"),
            w: v.get("w").and_then(Value::as_f64).unwrap_or(100.0),
            h: v.get("h").and_then(Value::as_f64).unwrap_or(100.0),
        }),
        "circle" => {
            let r = v.get("r").and_then(Value::as_f64).unwrap_or(50.0);
            Ok(PrimShape::Ellipse {
                cx: num("cx"),
                cy: num("cy"),
                rx: r,
                ry: r,
            })
        }
        "ellipse" => {
            if v.get("rx").is_some() || v.get("ry").is_some() {
                Ok(PrimShape::Ellipse {
                    cx: num("cx"),
                    cy: num("cy"),
                    rx: v.get("rx").and_then(Value::as_f64).unwrap_or(50.0),
                    ry: v.get("ry").and_then(Value::as_f64).unwrap_or(50.0),
                })
            } else {
                let w = v.get("w").and_then(Value::as_f64).unwrap_or(100.0);
                let h = v.get("h").and_then(Value::as_f64).unwrap_or(100.0);
                Ok(PrimShape::Ellipse {
                    cx: num("x") + w / 2.0,
                    cy: num("y") + h / 2.0,
                    rx: w / 2.0,
                    ry: h / 2.0,
                })
            }
        }
        "polygon" | "polygon_with_holes" => {
            let points: Vec<(f64, f64)> = v
                .get("points")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| {
                            p.as_array().and_then(|pair| {
                                if pair.len() >= 2 {
                                    Some((
                                        pair[0].as_f64().unwrap_or(0.0),
                                        pair[1].as_f64().unwrap_or(0.0),
                                    ))
                                } else {
                                    None
                                }
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(PrimShape::Polygon { points })
        }
        "path" => {
            let invalid = |message: String| {
                err_detail!(InvalidArgument, message)
            };
            let d = v.get("d").and_then(Value::as_str);
            if d.is_some() && v.get("subpaths").is_some() {
                bail_invalid!("「{tool}」shape 的 d 与 subpaths 只能给一个（二选一）");
            }
            let wrapper = match d {
                Some(d) => {
                    let subpaths = parse_svg_d(d)
                        .map_err(|reason| invalid(format!("「{tool}」shape 的 d 非法：{reason}")))?;
                    let mut w = serde_json::Map::new();
                    w.insert("subpaths".to_owned(), subpaths);
                    if let Some(rule) = v.get("fill_rule") {
                        w.insert("fill_rule".to_owned(), rule.clone());
                    }
                    Value::Object(w)
                }
                None if v.get("subpaths").is_some() => v.clone(),
                None => {
                    bail_invalid!("「{tool}」type=path 的 shape 必须给 d（SVG path 字符串）或 subpaths（结构化子路径）之一");
                }
            };
            let parsed = yanshi_render::object::parse_path_subpaths(&wrapper)
                .map_err(|reason| invalid(format!("「{tool}」shape 的 path 非法：{reason}")))?;
            Ok(PrimShape::from_path(parsed.subpaths, parsed.fill_rule))
        }
        _ => Err(err_detail!(InvalidArgument, format!("「{tool}」不支持的 shape type：「{t}」（支持 rect/circle/ellipse/polygon/path；path 两种给法：{{\"type\": \"path\", \"d\": \"M 10,10 C 40,0 60,40 90,30 Z\"}} 或只给 {{\"d\": \"M 10,10 C 40,0 60,40 90,30 Z\"}}（缺 type 时按 d/subpaths 特征键认 path），也可给 subpaths 数组）"))),
    }
}

/// 带孔的智能形状：`outer − holes`。
#[derive(Debug, Clone)]
pub struct ParsedSmartShape {
    /// 外层形状。
    pub outer: PrimShape,
    /// 孔洞列表（`outer − holes`）。
    pub holes: Vec<PrimShape>,
    /// 外层的外接盒 `(x0, y0, x1, y1)`（孔洞不扩大 bbox）。
    pub bbox: (f64, f64, f64, f64),
}

impl ParsedSmartShape {
    /// 点是否在有效区域内（外层内且不在任何孔洞内）。
    #[inline]
    pub fn contains(&self, x: f64, y: f64) -> bool {
        self.outer.contains(x, y) && !self.holes.iter().any(|h| h.contains(x, y))
    }

    /// 有效面积 = 外层面积 − 孔洞面积之和（不小于 0）。
    pub fn area(&self) -> f64 {
        let holes_area: f64 = self.holes.iter().map(|h| h.area()).sum();
        (self.outer.area() - holes_area).max(0.0)
    }
}

/// 解析 smart_* 的 `shape` 参数（含可选 `"holes"`）。
pub fn parse_smart_shape(shape: &Value, tool: &str) -> Result<ParsedSmartShape> {
    let outer = parse_prim_shape(shape, tool)?;
    let mut holes = Vec::new();
    if let Some(arr) = shape.get("holes").and_then(Value::as_array) {
        for h in arr {
            if h.as_array().is_some_and(|a| {
                a.first()
                    .is_some_and(|p| p.as_array().is_some_and(|pair| pair.len() >= 2))
            }) {
                let points: Vec<(f64, f64)> = h
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|p| {
                        p.as_array().and_then(|pair| {
                            if pair.len() >= 2 {
                                Some((
                                    pair[0].as_f64().unwrap_or(0.0),
                                    pair[1].as_f64().unwrap_or(0.0),
                                ))
                            } else {
                                None
                            }
                        })
                    })
                    .collect();
                holes.push(PrimShape::Polygon { points });
            } else if h.is_object() {
                holes.push(parse_prim_shape(h, tool)?);
            }
        }
    }
    let bbox = outer.bbox();
    Ok(ParsedSmartShape { outer, holes, bbox })
}

/// smart_* 共享：方向场（③ 方向场的基础设施）。
#[derive(Debug, Clone)]
pub enum DirectionField {
    /// 全场恒定角度（度）。
    Constant(f64),
    /// `[[x,y,angle_deg],...]` 的带软核单位向量反距离加权插值。
    Guides {
        /// 引导点 `(x, y, angle_deg)`。
        points: Vec<(f64, f64, f64)>,
        /// 软核半径平方。
        eps_sq: f64,
    },
    /// 降采样网格上的逐格角度（`direction_from` 产物）。
    Grid {
        /// 网格覆盖的文档区域 `(x0, y0, x1, y1)`。
        bbox: (f64, f64, f64, f64),
        /// 网格宽。
        w: usize,
        /// 网格高。
        h: usize,
        /// 行主序角度（度）。
        angles: Vec<f32>,
    },
}

impl DirectionField {
    /// 全场恒定角度（度）。
    pub fn constant(deg: f64) -> Self {
        DirectionField::Constant(deg)
    }

    /// 从 `direction_guides` 参数构造。`bbox` 用于计算软核半径。
    pub fn from_guides(v: &Value, bbox: (f64, f64, f64, f64)) -> Option<Self> {
        let arr = v.as_array()?;
        let mut points = Vec::new();
        for g in arr {
            let g = g.as_array()?;
            if g.len() < 3 {
                continue;
            }
            points.push((
                g[0].as_f64().unwrap_or(0.0),
                g[1].as_f64().unwrap_or(0.0),
                g[2].as_f64().unwrap_or(0.0),
            ));
        }
        if points.is_empty() {
            return None;
        }
        let (bx0, by0, bx1, by1) = bbox;
        let max_side = (bx1 - bx0).max(by1 - by0).max(1.0);
        let eps = 0.08 * max_side;
        Some(DirectionField::Guides {
            points,
            eps_sq: eps * eps,
        })
    }

    /// 任意点 (x,y) 处的方向角（度）。Guides 用单位向量 IDW（p=2），
    pub fn angle_at(&self, x: f64, y: f64) -> f64 {
        match self {
            DirectionField::Constant(deg) => *deg,
            DirectionField::Guides { points, eps_sq } => {
                let mut vx = 0.0;
                let mut vy = 0.0;
                for (gx, gy, deg) in points {
                    let rad = deg.to_radians();
                    let dx = x - gx;
                    let dy = y - gy;
                    let w = 1.0 / (dx * dx + dy * dy + eps_sq);
                    vx += w * rad.cos();
                    vy += w * rad.sin();
                }
                if vx.abs() < 1e-12 && vy.abs() < 1e-12 {
                    points[0].2
                } else {
                    vy.atan2(vx).to_degrees()
                }
            }
            DirectionField::Grid { bbox, w, h, angles } => {
                let (bx0, by0, bx1, by1) = *bbox;
                if *w == 0 || *h == 0 || angles.is_empty() {
                    return 0.0;
                }
                let fx =
                    ((x - bx0) / (bx1 - bx0).max(1e-9) * *w as f64).clamp(0.0, (*w - 1) as f64);
                let fy =
                    ((y - by0) / (by1 - by0).max(1e-9) * *h as f64).clamp(0.0, (*h - 1) as f64);
                let ix = fx.round() as usize;
                let iy = fy.round() as usize;
                angles[iy * *w + ix] as f64
            }
        }
    }
}

/// 从 `direction_from` 构造方向场网格：
pub fn direction_field_from_coverage(
    coverage: &dyn Fn(f64, f64) -> f64,
    bbox: (f64, f64, f64, f64),
    mode: &str,
) -> DirectionField {
    let (bx0, by0, bx1, by1) = bbox;
    let bw = (bx1 - bx0).max(1.0);
    let bh = (by1 - by0).max(1.0);
    let scale = (bw.max(bh) / 4.0 / 256.0).clamp(0.25, 1.0);
    let gw = ((bw * scale).round() as usize).clamp(4, 256);
    let gh = ((bh * scale).round() as usize).clamp(4, 256);
    let mut grid = vec![0.0f64; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let x = bx0 + (gx as f64 + 0.5) / gw as f64 * bw;
            let y = by0 + (gy as f64 + 0.5) / gh as f64 * bh;
            grid[gy * gw + gx] = coverage(x, y).clamp(0.0, 1.0);
        }
    }
    let r = ((gw.min(gh) as f64 / 10.0).round() as usize).clamp(1, 6);
    for _ in 0..3 {
        grid = box_blur_1d(&grid, gw, gh, r, true);
        grid = box_blur_1d(&grid, gw, gh, r, false);
    }
    let mut angles = vec![0.0f32; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let at = |x: isize, y: isize| -> f64 {
                let cx = x.clamp(0, gw as isize - 1) as usize;
                let cy = y.clamp(0, gh as isize - 1) as usize;
                grid[cy * gw + cx]
            };
            let gx_ = gx as isize;
            let gy_ = gy as isize;
            let dx = (at(gx_ + 1, gy_ - 1) + 2.0 * at(gx_ + 1, gy_) + at(gx_ + 1, gy_ + 1))
                - (at(gx_ - 1, gy_ - 1) + 2.0 * at(gx_ - 1, gy_) + at(gx_ - 1, gy_ + 1));
            let dy = (at(gx_ - 1, gy_ + 1) + 2.0 * at(gx_, gy_ + 1) + at(gx_ + 1, gy_ + 1))
                - (at(gx_ - 1, gy_ - 1) + 2.0 * at(gx_, gy_ - 1) + at(gx_ + 1, gy_ - 1));
            let ang = if mode == "shape_contour" {
                dx.atan2(-dy)
            } else {
                dy.atan2(dx)
            };
            angles[gy * gw + gx] = ang.to_degrees() as f32;
        }
    }
    DirectionField::Grid {
        bbox,
        w: gw,
        h: gh,
        angles,
    }
}

pub(super) fn box_blur_1d(
    grid: &[f64],
    w: usize,
    h: usize,
    r: usize,
    horizontal: bool,
) -> Vec<f64> {
    let mut out = vec![0.0; w * h];
    if horizontal {
        for y in 0..h {
            for x in 0..w {
                let lo = x.saturating_sub(r);
                let hi = (x + r).min(w - 1);
                let mut s = 0.0;
                for k in lo..=hi {
                    s += grid[y * w + k];
                }
                out[y * w + x] = s / (hi - lo + 1) as f64;
            }
        }
    } else {
        for x in 0..w {
            for y in 0..h {
                let lo = y.saturating_sub(r);
                let hi = (y + r).min(h - 1);
                let mut s = 0.0;
                for k in lo..=hi {
                    s += grid[k * w + x];
                }
                out[y * w + x] = s / (hi - lo + 1) as f64;
            }
        }
    }
    out
}

/// 从 smart_* 的 `args` 解析方向场参数。
pub fn parse_direction_field(
    args: &Value,
    parsed: &ParsedSmartShape,
    fallback_deg: f64,
) -> (DirectionField, Option<f64>) {
    let bbox = parsed.bbox;
    if let Some(g) = args.get("direction_guides") {
        if let Some(field) = DirectionField::from_guides(g, bbox) {
            let mut vx = 0.0;
            let mut vy = 0.0;
            if let DirectionField::Guides { points, .. } = &field {
                for (_, _, deg) in points {
                    let rad = deg.to_radians();
                    vx += rad.cos();
                    vy += rad.sin();
                }
            }
            let mean = if vx.abs() < 1e-12 && vy.abs() < 1e-12 {
                None
            } else {
                Some(vy.atan2(vx).to_degrees())
            };
            return (field, mean);
        }
    }
    if let Some(mode) = args.get("direction_from").and_then(Value::as_str) {
        if matches!(mode, "shape_contour" | "shape_normal" | "mask_gradient") {
            let parsed_clone = parsed.clone();
            let field = direction_field_from_coverage(
                &move |x, y| {
                    if parsed_clone.contains(x, y) {
                        1.0
                    } else {
                        0.0
                    }
                },
                bbox,
                mode,
            );
            return (field, None);
        }
    }
    (DirectionField::Constant(fallback_deg), None)
}

pub(super) fn selection_affine(
    dx: f64,
    dy: f64,
    sx: f64,
    sy: f64,
    theta: f64,
    px: f64,
    py: f64,
) -> Affine2x3 {
    let (cos_t, sin_t) = (theta.cos(), theta.sin());
    [
        cos_t * sx,
        -sin_t * sy,
        -cos_t * sx * px + sin_t * sy * py + px + dx,
        sin_t * sx,
        cos_t * sy,
        -sin_t * sx * px - cos_t * sy * py + py + dy,
    ]
}

pub(super) fn invert_affine(m: &Affine2x3) -> Option<Affine2x3> {
    let [a, b, c, d, e, f] = *m;
    let det = a * e - b * d;
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        e * inv,
        -b * inv,
        (b * f - e * c) * inv,
        -d * inv,
        a * inv,
        (d * c - a * f) * inv,
    ])
}

pub(super) fn bilinear_sample_u8_zero_fill(grid: &[u8], w: usize, h: usize, x: f64, y: f64) -> u8 {
    let x0 = x.floor() as i64;
    let y0 = y.floor() as i64;
    let fx = x - x0 as f64;
    let fy = y - y0 as f64;
    let get = |ix: i64, iy: i64| -> f64 {
        if ix < 0 || iy < 0 || ix >= w as i64 || iy >= h as i64 {
            0.0
        } else {
            grid[iy as usize * w + ix as usize] as f64
        }
    };
    let v = get(x0, y0) * (1.0 - fx) * (1.0 - fy)
        + get(x0 + 1, y0) * fx * (1.0 - fy)
        + get(x0, y0 + 1) * (1.0 - fx) * fy
        + get(x0 + 1, y0 + 1) * fx * fy;
    v.round().clamp(0.0, 255.0) as u8
}

pub(super) fn selection_shape_bbox(shape: &Value) -> Option<(f64, f64, f64, f64)> {
    let kind = shape
        .get("kind")
        .or_else(|| shape.get("type"))
        .and_then(Value::as_str)?;
    match kind {
        "rect" | "ellipse" | "circle" => {
            let src = shape.get("bbox").filter(|v| v.is_object()).unwrap_or(shape);
            let num = |k: &str| src.get(k).and_then(Value::as_f64);
            if let (Some(x), Some(y), Some(w), Some(h)) = (
                num("x"),
                num("y"),
                num("w").or_else(|| num("width")),
                num("h").or_else(|| num("height")),
            ) {
                return Some((x, y, w, h));
            }
            if let (Some(cx), Some(cy), Some(rx), Some(ry)) = (
                shape.get("cx").and_then(Value::as_f64),
                shape.get("cy").and_then(Value::as_f64),
                shape.get("rx").and_then(Value::as_f64),
                shape.get("ry").and_then(Value::as_f64),
            ) {
                return Some((cx - rx, cy - ry, rx * 2.0, ry * 2.0));
            }
            None
        }
        "polygon" | "lasso" => {
            let points = shape.get("points")?.as_array()?;
            let (mut ax, mut ay) = (f64::INFINITY, f64::INFINITY);
            let (mut bx, mut by) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            for p in points {
                let arr = p.as_array()?;
                let x = arr.first()?.as_f64()?;
                let y = arr.get(1)?.as_f64()?;
                ax = ax.min(x);
                ay = ay.min(y);
                bx = bx.max(x);
                by = by.max(y);
            }
            if ax.is_finite() && bx.is_finite() {
                Some((ax, ay, bx - ax, by - ay))
            } else {
                None
            }
        }
        "path" => {
            let parsed = yanshi_render::object::parse_path_subpaths(shape).ok()?;
            yanshi_render::object::path_control_bbox(&parsed.subpaths)
        }
        "bitmap" => {
            let arr = shape.get("bbox")?.as_array()?;
            let n = |i: usize| arr.get(i).and_then(Value::as_f64).unwrap_or(0.0);
            Some((n(0), n(1), n(2), n(3)))
        }
        _ => None,
    }
}

pub(super) fn selection_shape_points(
    shape: &Value,
    bbox: (f64, f64, f64, f64),
) -> Option<Vec<(f64, f64)>> {
    let kind = shape
        .get("kind")
        .or_else(|| shape.get("type"))
        .and_then(Value::as_str)?;
    match kind {
        "polygon" | "lasso" => {
            let points = shape.get("points")?.as_array()?;
            let mut out = Vec::with_capacity(points.len());
            for p in points {
                let arr = p.as_array()?;
                out.push((arr.first()?.as_f64()?, arr.get(1)?.as_f64()?));
            }
            if out.len() >= 3 {
                Some(out)
            } else {
                None
            }
        }
        "rect" => {
            let (x, y, w, h) = bbox;
            Some(vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)])
        }
        "ellipse" | "circle" => {
            let (x, y, w, h) = bbox;
            let (cx, cy, rx, ry) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
            Some(
                (0..64)
                    .map(|i| {
                        let a = i as f64 * std::f64::consts::TAU / 64.0;
                        (cx + rx * a.cos(), cy + ry * a.sin())
                    })
                    .collect(),
            )
        }
        _ => None,
    }
}
