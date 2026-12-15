//! 路径拆分、形状布尔、格式转换、对象变换与恢复工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn node_xy(node: &Value) -> (f64, f64) {
    (
        node.get("x").and_then(Value::as_f64).unwrap_or(0.0),
        node.get("y").and_then(Value::as_f64).unwrap_or(0.0),
    )
}

pub(super) fn write_path_split(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let at = args.get("at").and_then(Value::as_u64).ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "split 需要 at（切开处的节点下标）".to_owned()
        )
    })? as usize;
    let right_id = args
        .get("right_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("path_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, data, nodes, closed) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {object_id} 不存在")
            ));
        };
        if object.object_type != yanshi_core::ObjectType::Path {
            bail_invalid!("{object_id} 不是路径（split 作用于路径的节点）");
        }
        let nodes: Vec<Value> = object
            .data
            .get("nodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let closed = object
            .data
            .get("closed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        (object.layer_id.clone(), object.data.clone(), nodes, closed)
    };
    if closed {
        return Err(err_detail!(InvalidArgument, "split 不支持闭合路径：闭合环在一个节点处切不开（需要两个切口），而设计未规定第二个切口如何给出 ⇒ 这里明确拒绝，不擅自发明" .to_owned()));
    }
    if at == 0 || at + 1 >= nodes.len() {
        bail_invalid!(
            "at 必须是内部的节点下标（1..{}），两侧都要留节点",
            nodes.len().saturating_sub(2)
        );
    }
    let mut left = nodes[..=at].to_vec();
    let mut right = nodes[at..].to_vec();
    if let Some(map) = left[at].as_object_mut() {
        map.insert("out".to_owned(), json!([0.0, 0.0]));
    }
    if let Some(map) = right[0].as_object_mut() {
        map.insert("in".to_owned(), json!([0.0, 0.0]));
    }
    let mut left_data = data;
    left_data["nodes"] = json!(left);
    left_data["closed"] = json!(false);
    let mut right_data = left_data.clone();
    right_data["nodes"] = json!(right);
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let committed_left = ctx.commit(
        AtomKind::Supersede,
        json!({"object_id": object_id, "data": left_data}),
    );
    let committed_right = committed_left.as_ref().ok().map(|_| {
        ctx.commit(
            AtomKind::CreateObject,
            json!({"object_id": right_id, "layer_id": layer_id,
                   "type": "path", "data": right_data}),
        )
    });
    ctx.changeset = previous;
    let committed_left = committed_left?;
    let committed_right = committed_right.expect("左半成功后才建右半")?;
    Ok(json!({
        "ok": true,
        "op": "split",
        "object_id": object_id,
        "right_id": right_id,
        "at": at,
        "left_nodes": at + 1,
        "right_nodes": nodes.len() - at,
        "changeset_id": changeset,
        "head": committed_left.head_seq.max(committed_right.head_seq),
    }))
}

pub(super) type PrimParts = (
    yanshi_render::object::ShapeKind,
    yanshi_core::Bbox,
    Vec<(f64, f64)>,
    Vec<yanshi_render::path::Subpath>,
    yanshi_render::path::FillRule,
);

pub(super) fn simplify_closed_ring(ring: &[(f64, f64)], eps: f64) -> Vec<(f64, f64)> {
    if eps <= 0.0 || ring.len() < 4 {
        return ring.to_vec();
    }
    let mut open: Vec<(f64, f64)> = ring.to_vec();
    open.push(ring[0]);
    let mut out = yanshi_render::svg::rdp(&open, eps);
    if out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    let mut unique = out.clone();
    unique.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    });
    unique.dedup();
    if unique.len() < 3 {
        return ring.to_vec();
    }
    out
}

pub(super) fn write_combine_shapes(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let invalid = |message: String| err_detail!(InvalidArgument, message);
    let Some(ids) = args.get("object_ids").and_then(Value::as_array) else {
        return Err(invalid(
            "object_ids 必填（形状对象 id 数组，至少 2 个）".to_owned(),
        ));
    };
    if ids.len() < 2 {
        bail_invalid!("object_ids 至少给 2 个形状，得到 {}", ids.len());
    }
    let mut object_ids: Vec<String> = Vec::with_capacity(ids.len());
    for value in ids {
        let Some(id) = value.as_str() else {
            return Err(invalid("object_ids 的元素必须是字符串".to_owned()));
        };
        object_ids.push(id.to_owned());
    }
    let mode = args.get("mode").and_then(Value::as_str).unwrap_or("union");
    if !matches!(mode, "union" | "subtract" | "intersect") {
        bail_invalid!("未知的 mode {mode}（可用：union / subtract / intersect）");
    }
    let engine = args
        .get("engine")
        .and_then(Value::as_str)
        .unwrap_or("bitmap");
    if !matches!(engine, "bitmap" | "vector") {
        bail_invalid!("未知的 engine {engine}（可用：bitmap（缺省）/ vector）");
    }
    let tolerance = args
        .get("tolerance")
        .and_then(Value::as_f64)
        .unwrap_or(0.15);
    if engine == "vector" {
        if !tolerance.is_finite() || tolerance <= 0.0 || tolerance > 5.0 {
            bail_invalid!("tolerance 必须是 (0, 5] 的数（矢量展平容差，像素），得到 {tolerance}");
        }
        if args.get("simplify").is_some() {
            return Err(invalid(
                "engine=vector 时 simplify 不适用（矢量路径不做 RDP 简化，轮廓精度由 tolerance 决定）"
                    .to_owned(),
            ));
        }
    } else if args.get("tolerance").is_some() {
        return Err(invalid(
            "tolerance 只在 engine=vector 时生效——请同时传 engine:\"vector\"".to_owned(),
        ));
    }
    let simplify = args.get("simplify").and_then(Value::as_f64).unwrap_or(0.5);
    if !simplify.is_finite() || simplify < 0.0 {
        bail_invalid!("simplify 必须是 ≥ 0 的数，得到 {simplify}");
    }
    let mut prims: Vec<PrimParts> = Vec::new();
    let mut extent: Option<(f64, f64, f64, f64)> = None;
    let mut first_layer: Option<String> = None;
    let mut first_data: Option<Value> = None;
    {
        let state = document_state(ctx)?;
        for id in &object_ids {
            let Some(object) = state.objects.get(id) else {
                return Err(err_detail!(ReferenceNotFound, format!("对象 {id} 不存在")));
            };
            if object.deleted_by.is_some() {
                return Err(invalid(format!("对象 {id} 已被删除")));
            }
            if first_layer.is_none() {
                first_layer = Some(object.layer_id.clone());
                first_data = Some(object.data.clone());
            }
            match yanshi_render::object::parse_object(object) {
                yanshi_render::object::Primitive::Shape {
                    kind,
                    bbox,
                    points,
                    subpaths,
                    fill_rule,
                    has_fill,
                    ..
                } => {
                    if !has_fill {
                        bail_invalid!(
                            "对象 {id} 没有填充区域（纯描边形状布尔无从谈起；path 要先给填充色）"
                        );
                    }
                    let shape_extent = match kind {
                        yanshi_render::object::ShapeKind::Path => {
                            yanshi_render::object::path_control_bbox(&subpaths)
                                .map(|(x, y, w, h)| (x, y, x + w, y + h))
                        }
                        _ => {
                            let mut e = (bbox.x, bbox.y, bbox.x + bbox.w, bbox.y + bbox.h);
                            for (x, y) in &points {
                                e.0 = e.0.min(*x);
                                e.1 = e.1.min(*y);
                                e.2 = e.2.max(*x);
                                e.3 = e.3.max(*y);
                            }
                            Some(e)
                        }
                    };
                    let Some(shape_extent) = shape_extent else {
                        return Err(invalid(format!("对象 {id} 的填充外延为空")));
                    };
                    extent = Some(match extent {
                        None => shape_extent,
                        Some((a, b, c, d)) => (
                            a.min(shape_extent.0),
                            b.min(shape_extent.1),
                            c.max(shape_extent.2),
                            d.max(shape_extent.3),
                        ),
                    });
                    prims.push((kind, bbox, points, subpaths, fill_rule));
                }
                _ => {
                    bail_invalid!("对象 {id} 不是形状（combine_shapes 只吃 draw_shape 的形状对象；解析多边形布尔见 path_boolean）");
                }
            }
        }
    }
    if engine == "vector" {
        return write_combine_shapes_vector(
            ctx,
            args,
            &prims,
            mode,
            tolerance,
            &object_ids,
            first_layer,
            first_data,
        );
    }
    let (ex0, ey0, ex1, ey1) = extent.expect("至少两个输入已累出外延");
    let x0 = ex0.floor() as i64;
    let y0 = ey0.floor() as i64;
    let x1 = ex1.ceil() as i64;
    let y1 = ey1.ceil() as i64;
    let width = (x1 - x0).max(0) as usize;
    let height = (y1 - y0).max(0) as usize;
    if width * height > 16_777_216 {
        bail_invalid!("形状外延 {width}×{height} 超过位图布尔的场上限（2^24 像素）——请改用 path_boolean（解析法）或先缩小形状");
    }
    let field_bbox =
        yanshi_core::Bbox::new(x0 as f64, y0 as f64, (x1 - x0) as f64, (y1 - y0) as f64);
    let mut field = vec![0.0f32; width * height];
    let mut started = false;
    for (kind, bbox, points, subpaths, fill_rule) in &prims {
        let coverage = match kind {
            yanshi_render::object::ShapeKind::Path => {
                yanshi_render::geometry::path_coverage_clipped(subpaths, 4, &field_bbox, *fill_rule)
            }
            _ => yanshi_render::render::shape_coverage_in(*kind, *bbox, points, &field_bbox),
        };
        if coverage.width == 0 || coverage.height == 0 {
            if started && mode == "intersect" {
                field.iter_mut().for_each(|v| *v = 0.0);
            }
            started = true;
            continue;
        }
        if started && mode == "intersect" {
            for fy in 0..height {
                for fx in 0..width {
                    let value = coverage.at_doc((x0 + fx as i64) as f64, (y0 + fy as i64) as f64);
                    let at = fy * width + fx;
                    field[at] *= value;
                }
            }
            started = true;
            continue;
        }
        let off_x = (coverage.bbox.x as i64 - x0) as usize;
        let off_y = (coverage.bbox.y as i64 - y0) as usize;
        for cy in 0..coverage.height as usize {
            for cx in 0..coverage.width as usize {
                let value = coverage.data[cy * coverage.width as usize + cx];
                let at = (off_y + cy) * width + (off_x + cx);
                field[at] = if !started {
                    value
                } else {
                    match mode {
                        "union" => field[at].max(value),
                        "subtract" => (field[at] - value).max(0.0),
                        _ => unreachable!("intersect 已在上面全场处理"),
                    }
                };
            }
        }
        started = true;
    }
    let loops = yanshi_render::svg::marching_squares(&field, width, height, (x0, y0), 0.5);
    let mut kept: Vec<Vec<(f64, f64)>> = Vec::new();
    for ring in loops {
        if ring.len() < 3 {
            continue;
        }
        let simplified = simplify_closed_ring(&ring, simplify);
        if simplified.len() < 3 {
            continue;
        }
        if yanshi_render::svg::signed_area(&simplified).abs() < 1.0 {
            continue;
        }
        kept.push(simplified);
    }
    if kept.is_empty() {
        return Err(err_detail!(
            PreconditionFailed,
            format!(
                "布尔结果为空集（{} 的 {mode}）—— 空集没有可以落成对象的轮廓",
                object_ids.join(", ")
            )
        ));
    }
    let points_total: usize = kept.iter().map(Vec::len).sum();
    let result_id = args
        .get("result_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("combine_{}", yanshi_core::Ulid::new().encode()));
    let layer_id = args
        .get("layer_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or(first_layer)
        .unwrap_or_else(|| "layer_default".to_owned());
    let (min_x, min_y, max_x, max_y) = kept.iter().flat_map(|ring| ring.iter()).fold(
        (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ),
        |(a, b, c, d), (x, y)| (a.min(*x), b.min(*y), c.max(*x), d.max(*y)),
    );
    let result_bbox = json!({"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y});
    let (kind_name, geometry) = if kept.len() == 1 {
        let ring = &kept[0];
        (
            "polygon",
            json!({
                "kind": "polygon",
                "points": ring.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>(),
                "bbox": result_bbox.clone(),
            }),
        )
    } else {
        let subpaths_json: Vec<Value> = kept
            .iter()
            .map(|ring| {
                json!({
                    "start": [ring[0].0, ring[0].1],
                    "closed": true,
                    "segments": ring[1..].iter().map(|(x, y)| json!({"op": "L", "to": [x, y]})).collect::<Vec<_>>(),
                })
            })
            .collect();
        let geometry = json!({
            "kind": "path",
            "fill_rule": "evenodd",
            "subpaths": subpaths_json,
            "bbox": result_bbox.clone(),
        });
        yanshi_render::object::parse_path_subpaths(&geometry)
            .map_err(|reason| invalid(format!("内部错误：合成的 path 几何未通过校验：{reason}")))?;
        ("path", geometry)
    };
    let mut data = first_data.unwrap_or_else(|| json!({}));
    if !data.is_object() {
        data = json!({});
    }
    if let Some(map) = data.as_object_mut() {
        map.remove("nodes");
        map.remove("points");
        map.remove("closed");
    }
    if let Some(color) = args.get("color") {
        data["color"] = color.clone();
    }
    data["geometry"] = geometry;
    data["bbox"] = result_bbox;
    ctx.commit(
        AtomKind::CreateObject,
        json!({"object_id": result_id, "layer_id": layer_id, "type": "shape", "data": data}),
    )?;
    Ok(json!({
        "ok": true,
        "object_id": result_id,
        "mode": mode,
        "kind": kind_name,
        "loops": kept.len(),
        "points_total": points_total,
        "inputs_kept": true,
    }))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn write_combine_shapes_vector(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    prims: &[PrimParts],
    mode: &str,
    tolerance: f64,
    object_ids: &[String],
    first_layer: Option<String>,
    first_data: Option<Value>,
) -> Result<Value> {
    use yanshi_render::path::{flatten_subpath, FillRule, PathSeg, Subpath};
    use yanshi_render::polygon::BooleanMode;
    let invalid = |message: String| err_detail!(InvalidArgument, message);
    let bool_mode = match mode {
        "union" => BooleanMode::Union,
        "subtract" => BooleanMode::Subtract,
        _ => BooleanMode::Intersect,
    };
    let rings_of = |prim: &PrimParts| -> (Vec<Vec<(f64, f64)>>, FillRule) {
        let (kind, bbox, points, subpaths, fill_rule) = prim;
        match kind {
            yanshi_render::object::ShapeKind::Rect => (
                vec![vec![
                    (bbox.x, bbox.y),
                    (bbox.x + bbox.w, bbox.y),
                    (bbox.x + bbox.w, bbox.y + bbox.h),
                    (bbox.x, bbox.y + bbox.h),
                ]],
                *fill_rule,
            ),
            yanshi_render::object::ShapeKind::Ellipse => {
                const KAPPA: f64 = 0.552_284_749_830_79;
                let (cx, cy) = (bbox.x + bbox.w / 2.0, bbox.y + bbox.h / 2.0);
                let (rx, ry) = (bbox.w / 2.0, bbox.h / 2.0);
                let (dx, dy) = (rx * KAPPA, ry * KAPPA);
                let sub = Subpath {
                    start: (cx + rx, cy),
                    closed: true,
                    segments: vec![
                        PathSeg::Cubic {
                            c1: (cx + rx, cy + dy),
                            c2: (cx + dx, cy + ry),
                            to: (cx, cy + ry),
                        },
                        PathSeg::Cubic {
                            c1: (cx - dx, cy + ry),
                            c2: (cx - rx, cy + dy),
                            to: (cx - rx, cy),
                        },
                        PathSeg::Cubic {
                            c1: (cx - rx, cy - dy),
                            c2: (cx - dx, cy - ry),
                            to: (cx, cy - ry),
                        },
                        PathSeg::Cubic {
                            c1: (cx + dx, cy - ry),
                            c2: (cx + rx, cy - dy),
                            to: (cx + rx, cy),
                        },
                    ],
                };
                (vec![flatten_subpath(&sub, tolerance)], *fill_rule)
            }
            yanshi_render::object::ShapeKind::Polygon => (vec![points.clone()], *fill_rule),
            yanshi_render::object::ShapeKind::Path => (
                subpaths
                    .iter()
                    .map(|sub| flatten_subpath(sub, tolerance))
                    .collect(),
                *fill_rule,
            ),
        }
    };
    type RingSet = (Vec<Vec<(f64, f64)>>, FillRule);
    let mut acc: Option<RingSet> = None;
    let mut acc_empty = false;
    for prim in prims {
        let (rings, rule) = rings_of(prim);
        if acc_empty {
            if bool_mode == BooleanMode::Union {
                acc = Some((rings, rule));
                acc_empty = false;
            }
            continue;
        }
        let Some((acc_rings, acc_rule)) = acc.take() else {
            acc = Some((rings, rule));
            continue;
        };
        let out =
            yanshi_render::vecbool::boolean_rings(&acc_rings, acc_rule, &rings, rule, bool_mode)
                .map_err(|error| invalid(format!("矢量布尔无法进行：{}", error.detail())))?;
        if out.is_empty() {
            acc = Some((Vec::new(), FillRule::EvenOdd));
            acc_empty = true;
        } else {
            acc = Some((out, FillRule::EvenOdd));
        }
    }
    let kept: Vec<Vec<(f64, f64)>> = match acc {
        Some((rings, _)) if !acc_empty => rings,
        _ => {
            return Err(err_detail!(
                PreconditionFailed,
                format!(
                    "布尔结果为空集（{} 的 {mode}）—— 空集没有可以落成对象的轮廓",
                    object_ids.join(", ")
                )
            ));
        }
    };
    let points_total: usize = kept.iter().map(Vec::len).sum();
    let result_id = args
        .get("result_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("combine_{}", yanshi_core::Ulid::new().encode()));
    let layer_id = args
        .get("layer_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or(first_layer)
        .unwrap_or_else(|| "layer_default".to_owned());
    let (min_x, min_y, max_x, max_y) = kept.iter().flat_map(|ring| ring.iter()).fold(
        (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ),
        |(a, b, c, d), (x, y)| (a.min(*x), b.min(*y), c.max(*x), d.max(*y)),
    );
    let result_bbox = json!({"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y});
    let subpaths_json: Vec<Value> = kept
        .iter()
        .map(|ring| {
            json!({
                "start": [ring[0].0, ring[0].1],
                "closed": true,
                "segments": ring[1..].iter().map(|(x, y)| json!({"op": "L", "to": [x, y]})).collect::<Vec<_>>(),
            })
        })
        .collect();
    let geometry = json!({
        "kind": "path",
        "fill_rule": "evenodd",
        "subpaths": subpaths_json,
        "bbox": result_bbox.clone(),
    });
    yanshi_render::object::parse_path_subpaths(&geometry)
        .map_err(|reason| invalid(format!("内部错误：合成的 path 几何未通过校验：{reason}")))?;
    let mut data = first_data.unwrap_or_else(|| json!({}));
    if !data.is_object() {
        data = json!({});
    }
    if let Some(map) = data.as_object_mut() {
        map.remove("nodes");
        map.remove("points");
        map.remove("closed");
    }
    if let Some(color) = args.get("color") {
        data["color"] = color.clone();
    }
    data["geometry"] = geometry;
    data["bbox"] = result_bbox;
    ctx.commit(
        AtomKind::CreateObject,
        json!({"object_id": result_id, "layer_id": layer_id, "type": "shape", "data": data}),
    )?;
    Ok(json!({
        "ok": true,
        "object_id": result_id,
        "mode": mode,
        "engine": "vector",
        "tolerance": tolerance,
        "kind": "path",
        "loops": kept.len(),
        "points_total": points_total,
        "inputs_kept": true,
    }))
}

pub(super) fn write_path_boolean(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    use yanshi_render::polygon::{boolean, BooleanMode};
    let object_id = require_str(args, "object_id")?;
    let other_id = require_str(args, "other_id")?;
    let mode_name = require_str(args, "mode")?;
    let Some(mode) = BooleanMode::parse(&mode_name) else {
        bail_invalid!("未知的布尔模式 {mode_name}（可用：union / intersect / subtract / xor）");
    };
    let result_prefix = args
        .get("result_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("bool_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, first, second) = {
        let state = document_state(ctx)?;
        let read = |id: &str| -> Result<Vec<(f64, f64)>> {
            let Some(object) = state.objects.get(id) else {
                return Err(err_detail!(ReferenceNotFound, format!("对象 {id} 不存在")));
            };
            match object.object_type {
                yanshi_core::ObjectType::Path => {
                    let nodes = object
                        .data
                        .get("nodes")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let closed = object
                        .data
                        .get("closed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    Ok(yanshi_render::object::flatten_path(&nodes, closed))
                }
                yanshi_core::ObjectType::Stroke => Ok(object
                    .data
                    .get("points")
                    .and_then(Value::as_array)
                    .map(|points| points.iter().map(point_xy).collect())
                    .unwrap_or_default()),
                yanshi_core::ObjectType::Shape => {
                    let kind = object
                        .data
                        .get("geometry")
                        .and_then(|geometry| geometry.get("kind"))
                        .and_then(Value::as_str)
                        .unwrap_or("rect");
                    if kind != "polygon" {
                        bail_invalid!(
                            "{id} 是 {kind} 形状 —— 布尔只支持多边形（请先 convert_to_shape）"
                        );
                    }
                    Ok(object
                        .data
                        .get("geometry")
                        .and_then(|geometry| geometry.get("points"))
                        .and_then(Value::as_array)
                        .map(|points| points.iter().map(point_xy).collect())
                        .unwrap_or_default())
                }
                other => Err(err_detail!(
                    InvalidArgument,
                    format!("{id} 是 {other:?} —— 布尔只作用于路径、笔迹或多边形形状")
                )),
            }
        };
        let first = read(&object_id)?;
        let second = read(&other_id)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            unreachable!("上面已确认存在")
        };
        (object.layer_id.clone(), first, second)
    };
    let rings = boolean(&first, &second, mode).map_err(|error| {
        err_detail!(
            InvalidArgument,
            format!("布尔运算无法进行：{}", error.detail())
        )
    })?;
    if rings.is_empty() {
        return Err(err_detail!(
            PreconditionFailed,
            format!(
                "布尔结果为空集（{} 与 {} 的 {}）—— 空集没有可以落成对象的多边形",
                object_id,
                other_id,
                mode.as_str()
            )
        ));
    }
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let style = {
        let state = document_state(ctx)?;
        state
            .objects
            .get(object_id.as_str())
            .map(|object| object.data.clone())
            .unwrap_or(Value::Null)
    };
    let mut created_ids: Vec<String> = Vec::new();
    let mut head = 0u64;
    let mut failure: Option<YanshiError> = None;
    for (index, ring) in rings.iter().enumerate() {
        let id = if index == 0 {
            result_prefix.clone()
        } else {
            format!("{result_prefix}_{}", index + 1)
        };
        let (min_x, min_y, max_x, max_y) = ring.iter().fold(
            (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ),
            |(min_x, min_y, max_x, max_y), (x, y)| {
                (min_x.min(*x), min_y.min(*y), max_x.max(*x), max_y.max(*y))
            },
        );
        let mut data = style.clone();
        if let Some(map) = data.as_object_mut() {
            map.remove("nodes");
            map.remove("points");
            map.remove("closed");
        }
        data["geometry"] = json!({
            "kind": "polygon",
            "points": ring.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>(),
            "bbox": {"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y},
        });
        data["bbox"] = json!({"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y});
        match ctx.commit(
            AtomKind::CreateObject,
            json!({"object_id": id, "layer_id": layer_id, "type": "shape", "data": data}),
        ) {
            Ok(result) => {
                head = head.max(result.head_seq);
                created_ids.push(id);
            }
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    if failure.is_none() {
        for source in [object_id.clone(), other_id.clone()] {
            match ctx.commit(AtomKind::Tombstone, json!({ "object_id": source })) {
                Ok(result) => head = head.max(result.head_seq),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
    }
    ctx.changeset = previous;
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(json!({
        "ok": true,
        "op": "boolean",
        "mode": mode.as_str(),
        "object_id": object_id,
        "other_id": other_id,
        "results": created_ids,
        "rings": rings.len(),
        "area": rings.iter().map(|ring| yanshi_render::polygon::area(ring)).sum::<f64>(),
        "changeset_id": changeset,
        "head": head,
    }))
}

pub(super) fn write_convert_to_shape(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let shape_id = args
        .get("shape_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("shape_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, data, object_type) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {object_id} 不存在")
            ));
        };
        (
            object.layer_id.clone(),
            object.data.clone(),
            object.object_type,
        )
    };
    let points: Vec<(f64, f64)> = match object_type {
        yanshi_core::ObjectType::Path => {
            let nodes = data
                .get("nodes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let closed = data.get("closed").and_then(Value::as_bool).unwrap_or(false);
            yanshi_render::object::flatten_path(&nodes, closed)
        }
        yanshi_core::ObjectType::Stroke => data
            .get("points")
            .and_then(Value::as_array)
            .map(|points| points.iter().map(point_xy).collect())
            .unwrap_or_default(),
        other => {
            return Err(err_detail!(
                InvalidArgument,
                format!(
                    "{object_id} 是 {other:?}（convert_to_shape 只接受路径或笔迹；形状无需再转）"
                )
            ))
        }
    };
    if points.len() < 3 {
        bail_invalid!(
            "多边形至少需要三个顶点（当前 {} 个）—— 少于三个点转成形状没有面积可言",
            points.len()
        );
    }
    let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let mut shape_data = data;
    if let Some(map) = shape_data.as_object_mut() {
        map.remove("nodes");
        map.remove("points");
        map.remove("closed");
    }
    shape_data["geometry"] = json!({
        "kind": "polygon",
        "points": points.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>(),
        "bbox": {"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y},
    });
    shape_data["bbox"] = json!({"x": min_x, "y": min_y, "w": max_x - min_x, "h": max_y - min_y});
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let created = ctx.commit(
        AtomKind::CreateObject,
        json!({"object_id": shape_id, "layer_id": layer_id, "type": "shape", "data": shape_data}),
    );
    let removed = created
        .as_ref()
        .ok()
        .map(|_| ctx.commit(AtomKind::Tombstone, json!({ "object_id": object_id })));
    ctx.changeset = previous;
    let created = created?;
    let removed = removed.expect("建好形状后才 tombstone 原对象")?;
    Ok(json!({
        "ok": true,
        "shape_id": shape_id,
        "from": object_id,
        "vertices": points.len(),
        "bbox": [min_x, min_y, max_x - min_x, max_y - min_y],
        "changeset_id": changeset,
        "head": created.head_seq.max(removed.head_seq),
    }))
}

pub(super) fn write_convert_to_path(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let path_id = args
        .get("path_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("path_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, data) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {object_id} 不存在")
            ));
        };
        if object.object_type != yanshi_core::ObjectType::Stroke {
            bail_invalid!(
                "{object_id} 不是笔迹（本片的 convert_to_path 只从笔迹转换；路径转路径无需转换）"
            );
        }
        (object.layer_id.clone(), object.data.clone())
    };
    let Some(points) = data.get("points").and_then(Value::as_array).cloned() else {
        bail_invalid!("{object_id} 没有 points");
    };
    if points.len() < 2 {
        return Err(err_detail!(
            InvalidArgument,
            "路径至少需要两个节点".to_owned()
        ));
    }
    let nodes: Vec<Value> = points
        .iter()
        .filter_map(|point| {
            let (x, y) = if let Some(pair) = point.as_array() {
                (pair.first()?.as_f64()?, pair.get(1)?.as_f64()?)
            } else {
                (point.get("x")?.as_f64()?, point.get("y")?.as_f64()?)
            };
            Some(json!({"x": x, "y": y, "in": [0.0, 0.0], "out": [0.0, 0.0]}))
        })
        .collect();
    let mut path_data = data;
    if let Some(map) = path_data.as_object_mut() {
        map.remove("points");
    }
    path_data["nodes"] = json!(nodes);
    path_data["closed"] = json!(false);
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let created = ctx.commit(
        AtomKind::CreateObject,
        json!({"object_id": path_id, "layer_id": layer_id, "type": "path", "data": path_data}),
    );
    let removed = created
        .as_ref()
        .ok()
        .map(|_| ctx.commit(AtomKind::Tombstone, json!({ "object_id": object_id })));
    ctx.changeset = previous;
    let created = created?;
    let removed = removed.expect("建好路径后才 tombstone 原笔迹")?;
    Ok(json!({
        "ok": true,
        "path_id": path_id,
        "from": object_id,
        "nodes": nodes.len(),
        "changeset_id": changeset,
        "head": created.head_seq.max(removed.head_seq),
    }))
}

pub(super) fn write_transform_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let compose = optional_bool(args, "compose").unwrap_or(true);
    let (current, bbox) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {object_id} 不存在")
            ));
        };
        (
            object.transform,
            yanshi_render::object::object_bbox_in(&state, object),
        )
    };
    let anchor = match args.get("anchor") {
        Some(anchor) if !anchor.is_null() => {
            let x = anchor.get("x").and_then(Value::as_f64);
            let y = anchor.get("y").and_then(Value::as_f64);
            match (x, y) {
                (Some(x), Some(y)) => (x, y),
                _ => {
                    return Err(err_detail!(
                        InvalidArgument,
                        "anchor 需要 {x, y}".to_owned()
                    ))
                }
            }
        }
        _ => match bbox {
            Some(bbox) => (bbox.x + bbox.w / 2.0, bbox.y + bbox.h / 2.0),
            None => {
                return Err(err_detail!(
                    PreconditionFailed,
                    "对象当前没有可用的包围盒，无法推出缺省 anchor；请显式给出 anchor".to_owned()
                ))
            }
        },
    };
    let requested = ["rotate", "scale", "translate"]
        .iter()
        .filter(|key| {
            args.get(**key)
                .map(|value| !value.is_null())
                .unwrap_or(false)
        })
        .count();
    let mut local = [1.0f64, 0.0, 0.0, 1.0, 0.0, 0.0];
    if let Some(rotate) = args.get("rotate").filter(|value| !value.is_null()) {
        let degrees = rotate
            .get("degrees")
            .and_then(Value::as_f64)
            .ok_or_else(|| err_detail!(InvalidArgument, "rotate 需要 {degrees}".to_owned()))?;
        let radians = degrees.to_radians();
        let (sin, cos) = (radians.sin(), radians.cos());
        local = [cos, sin, -sin, cos, 0.0, 0.0];
    } else if let Some(scale) = args.get("scale").filter(|value| !value.is_null()) {
        let sx = scale.get("x").and_then(Value::as_f64).unwrap_or(1.0);
        let sy = scale.get("y").and_then(Value::as_f64).unwrap_or(sx);
        if sx.abs() < 1e-6 && sy.abs() < 1e-6 {
            return Err(err_detail!(
                InvalidArgument,
                "scale 不能两个方向都为 0（会把对象压成空）".to_owned()
            ));
        }
        local = [sx, 0.0, 0.0, sy, 0.0, 0.0];
    } else if let Some(translate) = args.get("translate").filter(|value| !value.is_null()) {
        local = [
            1.0,
            0.0,
            0.0,
            1.0,
            translate.get("dx").and_then(Value::as_f64).unwrap_or(0.0),
            translate.get("dy").and_then(Value::as_f64).unwrap_or(0.0),
        ];
    }
    if requested != 1 {
        return Err(err_detail!(InvalidArgument, "请给出 rotate / scale / translate **其中之一**（同时给多个会让叠加顺序变成没说清的事）" .to_owned()));
    }
    let about_anchor = yanshi_core::Transform {
        matrix: [
            local[0],
            local[1],
            local[2],
            local[3],
            local[4] + anchor.0 - (local[0] * anchor.0 + local[2] * anchor.1),
            local[5] + anchor.1 - (local[1] * anchor.0 + local[3] * anchor.1),
        ],
        pivot: [0.0, 0.0],
    };
    let final_transform = if compose {
        compose_transforms(&about_anchor, &current)
    } else {
        about_anchor
    };
    let allow_non_uniform_scale = optional_bool(args, "allow_non_uniform_scale").unwrap_or(false);
    {
        let state = document_state(ctx)?;
        if let Some(object) = state.objects.get(object_id.as_str()) {
            if object.data.get("baked_base").and_then(Value::as_bool) == Some(true) {
                yanshi_core::bake::validate_affine(
                    yanshi_core::bake::Affine2D(final_transform.matrix),
                    allow_non_uniform_scale,
                )?;
            }
            if object.object_type == yanshi_core::ObjectType::Liquify {
                return Err(err_detail!(PreconditionFailed, "液化对象未压平：transform_primitive 不变换液化网格，请先 bake_layer 固化液化后再变换"));
            }
        }
    }
    let result = ctx.commit(
        AtomKind::Move,
        json!({"object_id": object_id,
               "transform": {"matrix": final_transform.matrix, "pivot": final_transform.pivot},
               "allow_non_uniform_scale": allow_non_uniform_scale}),
    )?;
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "anchor": [anchor.0, anchor.1],
        "composed": compose,
        "matrix": final_transform.matrix,
        "head": result.head_seq,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ObjectSlot {
    /// 存活：走正常更新路。
    Alive,
    /// 从未存在：走正常新建路。
    Absent,
    /// **墓碑**：对象表里留着已删除条目——fold 的 CreateObject 用
    Tombstoned,
}

pub(super) fn object_slot(state: &DocumentState, object_id: &str) -> ObjectSlot {
    match state.objects.get(object_id) {
        None => ObjectSlot::Absent,
        Some(object) if object.is_deleted() => ObjectSlot::Tombstoned,
        Some(_) => ObjectSlot::Alive,
    }
}

pub(super) fn ensure_object_slot(ctx: &mut ToolContext<'_>, object_id: &str) -> Result<ObjectSlot> {
    let state = document_state(ctx)?;
    Ok(object_slot(&state, object_id))
}

pub(super) fn tombstone_atom_ids(
    document: &crate::document::Document,
    object_id: &str,
) -> Vec<String> {
    let mut tombstones = Vec::new();
    for atom in document.log().iter() {
        if atom.kind != AtomKind::Tombstone {
            continue;
        }
        if atom.payload.get("object_id").and_then(Value::as_str) == Some(object_id) {
            tombstones.push(atom.id.clone());
        }
    }
    tombstones
}

pub(super) fn revive_object(ctx: &mut ToolContext<'_>, object_id: &str) -> Result<Vec<String>> {
    let tombstones = {
        let document = open_doc(ctx)?;
        tombstone_atom_ids(document, object_id)
    };
    let mut reverted = Vec::new();
    for tombstone in &tombstones {
        ctx.commit(AtomKind::Revert, json!({ "target": tombstone }))?;
        reverted.push(tombstone.clone());
    }
    Ok(reverted)
}

pub(super) fn write_restore_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let (tombstones, state_present, alive) = {
        let document = open_doc(ctx)?;
        let tombstones = tombstone_atom_ids(document, object_id.as_str());
        let state = document.state();
        let present = state.objects.contains_key(object_id.as_str());
        let alive = state
            .objects
            .get(object_id.as_str())
            .map(|object| !object.is_deleted())
            .unwrap_or(false);
        (tombstones, present, alive)
    };
    if !state_present {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("对象 {object_id} 从未存在过（日志里没有它的删除记录，也不在状态里）")
        ));
    }
    if tombstones.is_empty() {
        return Err(err_detail!(
            PreconditionFailed,
            format!("对象 {object_id} 没有被删除过，无需恢复")
        ));
    }
    if alive {
        return Ok(
            json!({"ok": true, "object_id": object_id, "restored": false,
                         "note": "对象当前是活的（删除已被撤销过），无需恢复"}),
        );
    }
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut reverted: Vec<String> = Vec::new();
    let mut failure: Option<YanshiError> = None;
    for tombstone in &tombstones {
        match ctx.commit(AtomKind::Revert, json!({ "target": tombstone })) {
            Ok(_) => reverted.push(tombstone.clone()),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    ctx.changeset = previous;
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "restored": true,
        "reverted_tombstones": reverted,
        "changeset_id": changeset,
    }))
}

pub(super) fn atom_object_id(atom: &yanshi_core::Atom) -> Option<&str> {
    atom.payload.get("object_id").and_then(Value::as_str)
}

pub(super) fn atom_layer_id(atom: &yanshi_core::Atom) -> Option<&str> {
    atom.payload.get("layer_id").and_then(Value::as_str)
}

pub(super) fn atom_summary(atom: &yanshi_core::Atom) -> Value {
    json!({
        "atom_id": atom.id,
        "seq": atom.seq,
        "kind": atom.kind,
        "actor": atom.actor,
        "session": atom.session,
        "changeset_id": atom.changeset_id,
        "timestamp": atom.timestamp,
        "object_id": atom_object_id(atom),
        "layer_id": atom_layer_id(atom),
        "heavy": atom.is_heavy(),
        "state_effect": atom.kind.is_state_effect(),
    })
}
