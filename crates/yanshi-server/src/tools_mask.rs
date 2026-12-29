//! **蒙版工具**（`create_mask` / `paint_mask` / `delete_mask`）。

use super::*;

pub(super) fn write_paint_mask(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mask_id = require_str(args, "mask_id")?;
    let mut points = parse_brush_points(args)?;
    if points.len() == 1 {
        let (x, y, p) = points[0];
        let size = args.get("size").and_then(Value::as_f64).unwrap_or(20.0);
        let nudge = crate::tools::deposit_nudge(size);
        points.push((x + nudge, y, p));
    }
    let mode = optional_str(args, "mode").unwrap_or_else(|| "paint".to_owned());
    if mode != "paint" && mode != "erase" {
        crate::tools::bail_invalid!("mode 必须是 paint/erase，得到 {mode}");
    }
    let default_value = if mode == "paint" { 1.0 } else { 0.0 };
    let mask_value = args
        .get("mask_value")
        .and_then(Value::as_f64)
        .unwrap_or(default_value);
    if !(0.0..=1.0).contains(&mask_value) {
        crate::tools::bail_invalid!("mask_value 必须在 [0, 1] 内，得到 {mask_value}");
    }
    let target_u8 = (mask_value * 255.0).round() as u8;

    let mut brush = match optional_str(args, "preset") {
        Some(preset) => load_brush(ctx.workspace, &preset)?.1,
        None => {
            let mut b = hokusai::Brush::new();
            b.set(
                hokusai::BrushSetting::DabsPerBasicRadius,
                hokusai::SettingValue::constant(2.0),
            );
            b.set(
                hokusai::BrushSetting::DabsPerActualRadius,
                hokusai::SettingValue::constant(2.0),
            );
            b.set(
                hokusai::BrushSetting::EllipticalDabRatio,
                hokusai::SettingValue::constant(1.0),
            );
            b.set(
                hokusai::BrushSetting::AntiAliasing,
                hokusai::SettingValue::constant(1.0),
            );
            b
        }
    };
    brush.set(
        hokusai::BrushSetting::ColorH,
        hokusai::SettingValue::constant(0.0),
    );
    brush.set(
        hokusai::BrushSetting::ColorS,
        hokusai::SettingValue::constant(0.0),
    );
    brush.set(
        hokusai::BrushSetting::ColorV,
        hokusai::SettingValue::constant(1.0),
    );
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(20.0);
    if size <= 0.0 {
        crate::tools::bail_invalid!("size 必须大于 0，得到 {size}");
    }
    brush.set(
        hokusai::BrushSetting::Radius,
        hokusai::SettingValue::constant((size / 2.0).ln() as f32),
    );
    let softness = args
        .get("softness")
        .and_then(Value::as_f64)
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    brush.set(
        hokusai::BrushSetting::Hardness,
        hokusai::SettingValue::constant((1.0 - softness) as f32),
    );
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let flow = args
        .get("flow")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    brush.set(
        hokusai::BrushSetting::Opaque,
        hokusai::SettingValue::constant((opacity * flow) as f32),
    );

    if args
        .get("humanize")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        apply_humanize_envelope(&mut points);
    }

    let region = PaintRegion::from_bounds(brush_stroke_region(&points, Some(size)));
    let region_width = region.width;
    let region_height = region.height;
    let region_x0 = region.x0;
    let region_y0 = region.y0;
    let rgba = brush_deposit_mask(&brush, size, &points, region, &[]);
    let mut deposit = vec![0u8; region_width * region_height];
    for (index, pixel) in rgba.chunks_exact(4).enumerate() {
        deposit[index] = pixel[3];
    }

    let Some((tx0, ty0, tx1, ty1)) = tight_bbox_u8(&deposit, region_width, region_height) else {
        return Ok(json!({
            "ok": true,
            "mask_id": mask_id,
            "deposited": false,
            "note": "笔刷沉积为空，未提交原子",
        }));
    };
    let tw = tx1 - tx0;
    let th = ty1 - ty0;
    let mut trimmed = vec![0u8; tw * th];
    for y in 0..th {
        for x in 0..tw {
            trimmed[y * tw + x] = deposit[(ty0 + y) * region_width + (tx0 + x)];
        }
    }
    let canvas_tx0 = region_x0 + tx0 as i32;
    let canvas_ty0 = region_y0 + ty0 as i32;

    let state = document_state(ctx)?;
    let mask = state
        .masks
        .get(&mask_id)
        .or_else(|| state.selections.get(&mask_id))
        .ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, format!("蒙版或选区 {mask_id} 不存在"))
        })?;

    let (op, bbox, png_bytes) = if mask.patches.len() >= 32 {
        match bake_mask_snapshot(
            ctx, &state, mask, &trimmed, tw, th, canvas_tx0, canvas_ty0, target_u8,
        )? {
            Some(snapshot) => snapshot,
            None => {
                let png = yanshi_render::png::encode_png_l8(tw as u32, th as u32, &trimmed)
                    .ok_or_else(|| {
                        crate::tools::err_detail!(
                            InvalidArgument,
                            "内存 PNG 编码失败（尺寸或缓冲长度不合法）"
                        )
                    })?;
                (
                    "lerp_deposit",
                    [canvas_tx0, canvas_ty0, tw as i32, th as i32],
                    png,
                )
            }
        }
    } else {
        let png =
            yanshi_render::png::encode_png_l8(tw as u32, th as u32, &trimmed).ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    "内存 PNG 编码失败（尺寸或缓冲长度不合法）"
                )
            })?;
        (
            "lerp_deposit",
            [canvas_tx0, canvas_ty0, tw as i32, th as i32],
            png,
        )
    };

    let blob_hash = ctx.workspace.store().put(&png_bytes)?;
    let blob_str = blob_hash.to_string();
    let payload = json!({
        "mask_id": mask_id,
        "patch": {
            "bbox": bbox,
            "target_u8": target_u8,
            "op": op,
            "blob": blob_str,
        },
        "refs": { "blobs": [blob_str] },
    });
    let result = ctx.commit(AtomKind::UpdateMask, payload)?;
    let region = region_of(&result);
    let mut response = finish_mutation(ctx, &result, region)?;
    response["deposited"] = json!(true);
    response["patch_op"] = json!(op);
    Ok(response)
}

#[allow(clippy::too_many_arguments)]
type MaskSnapshotBlob = (&'static str, [i32; 4], Vec<u8>);
#[allow(clippy::too_many_arguments)]
fn bake_mask_snapshot(
    ctx: &mut ToolContext<'_>,
    state: &DocumentState,
    mask: &yanshi_core::Selection,
    trimmed: &[u8],
    tw: usize,
    th: usize,
    canvas_tx0: i32,
    canvas_ty0: i32,
    target_u8: u8,
) -> Result<Option<MaskSnapshotBlob>> {
    use yanshi_render::selection::CompiledMask;
    let load_blob = |s: &str| {
        s.parse::<yanshi_core::BlobHash>()
            .ok()
            .and_then(|hash| ctx.workspace.store().get(&hash).ok())
    };
    let compiled = CompiledMask::build(mask, state.width as i32, state.height as i32, &load_blob);
    let default_v: u8 = if mask.invert { 255 } else { 0 };

    let [cbx, cby, cbw, cbh] = compiled.bbox;
    let sx0 = cbx.min(canvas_tx0);
    let sy0 = cby.min(canvas_ty0);
    let sx1 = (cbx + cbw).max(canvas_tx0 + tw as i32);
    let sy1 = (cby + cbh).max(canvas_ty0 + th as i32);
    let sw = (sx1 - sx0).max(0) as usize;
    let sh = (sy1 - sy0).max(0) as usize;
    if sw == 0 || sh == 0 {
        return Ok(None);
    }
    let mut grid = vec![default_v; sw * sh];
    let cbw_u = cbw.max(0) as usize;
    let cbh_u = cbh.max(0) as usize;
    if cbw_u > 0 && cbh_u > 0 {
        let dst_x0 = (cbx - sx0) as usize;
        let dst_y0 = (cby - sy0) as usize;
        for y in 0..cbh_u {
            let dst = (dst_y0 + y) * sw + dst_x0;
            let src = y * cbw_u;
            grid[dst..dst + cbw_u].copy_from_slice(&compiled.grid[src..src + cbw_u]);
        }
    }
    if tw > 0 && th > 0 {
        let dst_x0 = (canvas_tx0 - sx0) as usize;
        let dst_y0 = (canvas_ty0 - sy0) as usize;
        for y in 0..th {
            let dst = (dst_y0 + y) * sw + dst_x0;
            let src = y * tw;
            yanshi_render::simd::lerp_deposit_u8_row(
                &mut grid[dst..dst + tw],
                &trimmed[src..src + tw],
                target_u8,
            );
        }
    }
    let Some((bx0, by0, bx1, by1)) = tight_bbox_u8_ne(&grid, sw, sh, default_v) else {
        return Ok(None);
    };
    let bw = bx1 - bx0;
    let bh = by1 - by0;
    let mut snap = vec![0u8; bw * bh];
    for y in 0..bh {
        let src = (by0 + y) * sw + bx0;
        let dst = y * bw;
        snap[dst..dst + bw].copy_from_slice(&grid[src..src + bw]);
    }
    let png = yanshi_render::png::encode_png_l8(bw as u32, bh as u32, &snap).ok_or_else(|| {
        crate::tools::err_detail!(InvalidArgument, "内存 PNG 编码失败（尺寸或缓冲长度不合法）")
    })?;
    Ok(Some((
        "replace_all",
        [sx0 + bx0 as i32, sy0 + by0 as i32, bw as i32, bh as i32],
        png,
    )))
}

fn tight_bbox_u8(grid: &[u8], w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
    tight_bbox_u8_ne(grid, w, h, 0)
}

#[inline]
fn first_ne_in_slice(slice: &[u8], neq: u8) -> Option<usize> {
    let splat = u64::from_ne_bytes([neq; 8]);
    let mut i = 0usize;
    let n = slice.len();
    while i + 8 <= n {
        let w = u64::from_ne_bytes(slice[i..i + 8].try_into().unwrap());
        if w != splat {
            return slice[i..i + 8]
                .iter()
                .position(|&b| b != neq)
                .map(|off| i + off);
        }
        i += 8;
    }
    slice[i..].iter().position(|&b| b != neq).map(|off| i + off)
}

#[inline]
fn last_ne_in_slice(slice: &[u8], neq: u8) -> Option<usize> {
    let splat = u64::from_ne_bytes([neq; 8]);
    let mut end = slice.len();
    while end >= 8 {
        let start = end - 8;
        let w = u64::from_ne_bytes(slice[start..end].try_into().unwrap());
        if w != splat {
            return slice[start..end]
                .iter()
                .rposition(|&b| b != neq)
                .map(|off| start + off);
        }
        end = start;
    }
    slice[..end].iter().rposition(|&b| b != neq)
}

fn tight_bbox_u8_ne(
    grid: &[u8],
    w: usize,
    h: usize,
    neq: u8,
) -> Option<(usize, usize, usize, usize)> {
    if w == 0 || h == 0 {
        return None;
    }
    // Top-down scan to find y0.
    let mut y0 = 0usize;
    let mut x0 = w;
    let mut x1 = 0usize;
    let mut found = false;
    while y0 < h {
        let row = &grid[y0 * w..(y0 + 1) * w];
        if let Some(lx) = first_ne_in_slice(row, neq) {
            x0 = lx;
            x1 = last_ne_in_slice(row, neq).unwrap_or(lx) + 1;
            found = true;
            break;
        }
        y0 += 1;
    }
    if !found {
        return None;
    }
    // Bottom-up scan to find y1.
    let mut y1 = h;
    while y1 > y0 + 1 {
        let row = &grid[(y1 - 1) * w..y1 * w];
        if let Some(lx) = first_ne_in_slice(row, neq) {
            if lx < x0 {
                x0 = lx;
            }
            if let Some(rx) = last_ne_in_slice(&row[x1..], neq) {
                x1 += rx + 1;
            }
            break;
        }
        y1 -= 1;
    }
    // Scan interior rows (y0 + 1 .. y1 - 1), inspecting only [0..x0) and [x1..w).
    for y in (y0 + 1)..y1.saturating_sub(1) {
        if x0 == 0 && x1 == w {
            break;
        }
        let row = &grid[y * w..(y + 1) * w];
        if x0 > 0 {
            if let Some(lx) = first_ne_in_slice(&row[..x0], neq) {
                x0 = lx;
            }
        }
        if x1 < w {
            if let Some(rx) = last_ne_in_slice(&row[x1..], neq) {
                x1 += rx + 1;
            }
        }
    }
    Some((x0, y0, x1, y1))
}

pub(super) fn write_delete_mask(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mask_id = require_str(args, "mask_id")?;
    let payload = json!({ "mask_id": mask_id });
    let result = ctx.commit(AtomKind::DeleteMask, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn validate_mask_path_shape(ctx: &mut ToolContext<'_>, shape: &Value) -> Result<()> {
    let invalid = |message: String| crate::tools::err_detail!(InvalidArgument, message);
    let inline = shape.get("subpaths");
    let object_id = shape.get("object_id").and_then(Value::as_str);
    match (inline, object_id) {
        (Some(_), Some(_)) => Err(invalid(
            "shape.subpaths 与 shape.object_id 只能给一个（二选一）".to_owned(),
        )),
        (None, None) => Err(invalid(
            "kind=path 的蒙版 shape 必须给 subpaths（内联子路径）、d（SVG path 字符串）或 object_id（引用已有 path 形状）之一"
                .to_owned(),
        )),
        (Some(_), None) => {
            yanshi_render::object::parse_path_subpaths(shape)
                .map_err(|reason| invalid(format!("shape 非法：{reason}")))?;
            Ok(())
        }
        (None, Some(id)) => {
            let state = document_state(ctx)?;
            let Some(object) = state.objects.get(id) else {
                return Err(crate::tools::err_detail!(ReferenceNotFound, format!("shape.object_id 引用的对象 {id} 不存在" )));
            };
            if object.deleted_by.is_some() {
                return Err(crate::tools::err_detail!(ReferenceNotFound, format!("shape.object_id 引用的对象 {id} 已被删除" )));
            }
            match yanshi_render::object::parse_object(object) {
                yanshi_render::object::Primitive::Shape {
                    kind: yanshi_render::object::ShapeKind::Path,
                    ..
                } => Ok(()),
                _ => Err(invalid(format!(
                    "shape.object_id 引用的对象 {id} 不是 path 形状（只认 draw_shape 建的 kind=path 对象）"
                ))),
            }
        }
    }
}

fn validate_mask_shape_kind(kind: &str, shape: &Value) -> Result<()> {
    let invalid = |message: String| crate::tools::err_detail!(InvalidArgument, message);
    match kind {
        "rect" | "ellipse" | "circle" | "polygon" | "lasso" | "path" | "bitmap" => Ok(()),
        "linear_gradient" => {
            if !shape_point_ok(shape.get("start")) || !shape_point_ok(shape.get("end")) {
                return Err(invalid(
                    "linear_gradient 的 shape 必须给 start/end（[x, y] 数组或 {x, y} 对象，均为有限数）"
                        .to_owned(),
                ));
            }
            let (sx, sy) = shape_point_coords(shape.get("start").expect("已验存在"));
            let (ex, ey) = shape_point_coords(shape.get("end").expect("已验存在"));
            if sx == ex && sy == ey {
                return Err(invalid(
                    "linear_gradient 的 start 与 end 重合（零长轴），渐变没有方向".to_owned(),
                ));
            }
            Ok(())
        }
        "radial_gradient" => {
            let bbox = shape.get("bbox").and_then(Value::as_object);
            let Some(bbox) = bbox else {
                return Err(invalid(
                    "radial_gradient 的 shape 必须给 bbox（{x, y, w, h}，w/h 大于 0）".to_owned(),
                ));
            };
            let w = bbox
                .get("w")
                .or_else(|| bbox.get("width"))
                .and_then(Value::as_f64);
            let h = bbox
                .get("h")
                .or_else(|| bbox.get("height"))
                .and_then(Value::as_f64);
            if !matches!((w, h), (Some(w), Some(h)) if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0)
            {
                return Err(invalid(
                    "radial_gradient 的 bbox 宽高必须大于 0".to_owned(),
                ));
            }
            if let Some(falloff) = shape.get("falloff").and_then(Value::as_f64) {
                if !falloff.is_finite() || !(0.0..=1.0).contains(&falloff) {
                    return Err(invalid(format!(
                        "radial_gradient 的 falloff 必须在 [0, 1] 内，得到 {falloff}"
                    )));
                }
            }
            Ok(())
        }
        other => Err(invalid(format!(
            "未知蒙版形状 kind「{other}」⇒ 可用：rect / ellipse（circle 同义）/ polygon（lasso 同义）/ path / bitmap / linear_gradient / radial_gradient"
        ))),
    }
}

fn shape_point_ok(point: Option<&Value>) -> bool {
    let Some(point) = point else {
        return false;
    };
    if let Some(pair) = point.as_array() {
        return pair.len() >= 2
            && pair[0].as_f64().is_some_and(|x| x.is_finite())
            && pair[1].as_f64().is_some_and(|y| y.is_finite());
    }
    if let Some(object) = point.as_object() {
        return object
            .get("x")
            .and_then(Value::as_f64)
            .is_some_and(|x| x.is_finite())
            && object
                .get("y")
                .and_then(Value::as_f64)
                .is_some_and(|y| y.is_finite());
    }
    false
}

fn validate_mask_rect_ellipse_fields(shape: &Value, kind: &str) -> Result<()> {
    let invalid = |message: String| crate::tools::err_detail!(InvalidArgument, message);
    const LOOKALIKES: [&str; 10] = ["x0", "y0", "x1", "y1", "x2", "y2", "cx", "cy", "rx", "ry"];
    let mut found: Vec<&str> = Vec::new();
    for key in LOOKALIKES {
        if shape.get(key).is_some()
            || shape
                .get("bbox")
                .and_then(Value::as_object)
                .is_some_and(|bbox| bbox.contains_key(key))
        {
            found.push(key);
        }
    }
    if !found.is_empty() {
        return Err(invalid(format!(
            "{kind} 的 shape 带 {}，但解析器只认 bbox{{x, y, w|width, h|height}} 或顶层 x/y/w/h（{} 不被采纳）",
            found.join("、"),
            found.join("、")
        )));
    }
    let num = |value: &Value, key: &str| value.get(key).and_then(Value::as_f64);
    let quad = |value: &Value| {
        (
            num(value, "x"),
            num(value, "y"),
            num(value, "w").or_else(|| num(value, "width")),
            num(value, "h").or_else(|| num(value, "height")),
        )
    };
    let complete = |q: &(Option<f64>, Option<f64>, Option<f64>, Option<f64>)| {
        q.0.is_some() && q.1.is_some() && q.2.is_some() && q.3.is_some()
    };
    let bbox_value = shape.get("bbox");
    let bbox_quad = bbox_value.filter(|v| v.is_object()).map(quad);
    let (source_name, (x, y, w, h)) = match bbox_quad.as_ref() {
        Some(q) if complete(q) => ("bbox", *q),
        _ => ("顶层", quad(shape)),
    };
    match (x, y, w, h) {
        (Some(x), Some(y), Some(w), Some(h)) => {
            if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
                return Err(invalid(format!(
                    "{kind} 的 {source_name} 坐标/宽高必须为有限数，得到 x={x} y={y} w={w} h={h}"
                )));
            }
            if w <= 0.0 || h <= 0.0 {
                return Err(invalid(format!(
                    "{kind} 的 {source_name} 宽高必须大于 0（零/负面积不许静默成空），得到 w={w} h={h}"
                )));
            }
            Ok(())
        }
        _ => {
            let mut missing: Vec<&str> = Vec::new();
            if x.is_none() {
                missing.push("x");
            }
            if y.is_none() {
                missing.push("y");
            }
            if w.is_none() {
                missing.push("w|width");
            }
            if h.is_none() {
                missing.push("h|height");
            }
            let mut message = format!(
                "{kind} 的 shape 缺 {source_name} 几何：缺 {}，须给 bbox{{x, y, w|width, h|height}} 或顶层 x/y/w/h（均为有限数、宽高大于 0）",
                missing.join("、")
            );
            if bbox_value.is_some_and(|v| !v.is_object()) {
                message.push_str("（bbox 给了非对象值，须为 {x, y, w|width, h|height} 对象）");
            } else if matches!(&bbox_quad, Some(q) if !complete(q)) {
                message.push_str(
                    "（bbox 对象缺字段，已按顶层读；bbox 须给齐 {x, y, w|width, h|height}）",
                );
            }
            Err(invalid(message))
        }
    }
}

fn shape_point_coords(point: &Value) -> (f64, f64) {
    if let Some(pair) = point.as_array() {
        return (
            pair[0].as_f64().unwrap_or(0.0),
            pair[1].as_f64().unwrap_or(0.0),
        );
    }
    (
        point.get("x").and_then(Value::as_f64).unwrap_or(0.0),
        point.get("y").and_then(Value::as_f64).unwrap_or(0.0),
    )
}

pub(super) fn write_create_mask(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mask_id = require_str(args, "mask_id")?;
    #[allow(clippy::type_complexity)]
    let from_sel: Option<(Value, f64, bool, Vec<String>, Vec<Value>)> =
        if let Some(sel_id_in) = optional_str(args, "from_selection") {
            let state = document_state(ctx)?;
            let sel_id = if sel_id_in == "latest" {
                let mut ordered: Vec<(&String, &yanshi_core::Selection)> = state
                    .selections
                    .iter()
                    .filter(|(_, s)| !s.is_deleted())
                    .collect();
                ordered.sort_by(|a, b| a.1.created_by.as_str().cmp(b.1.created_by.as_str()));
                ordered.last().map(|(k, _)| (*k).clone()).ok_or_else(|| {
                    crate::tools::err_detail!(ReferenceNotFound, "没有可转换的选区".to_owned())
                })?
            } else {
                sel_id_in
            };
            let sel = state.selections.get(&sel_id).ok_or_else(|| {
                crate::tools::err_detail!(ReferenceNotFound, format!("选区 {sel_id} 不存在"))
            })?;
            let blobs: Vec<String> = sel.blobs.iter().map(|b| b.to_string()).collect();
            let patches: Vec<Value> = sel
                .patches
                .iter()
                .filter_map(|p| serde_json::to_value(p).ok())
                .collect();
            Some((sel.shape.clone(), sel.feather, sel.invert, blobs, patches))
        } else {
            None
        };
    let mut shape = if let Some((s, _, _, _, _)) = &from_sel {
        if args.get("shape").and_then(Value::as_object).is_some() {
            require_object(args, "shape")?.clone()
        } else {
            s.clone()
        }
    } else {
        if args.get("shape").and_then(Value::as_object).is_none() {
            return Err(crate::tools::err_detail!(InvalidArgument, "缺少 shape（几何），或改用 from_selection（传 selection_id 或 \"latest\" 从已有选区转换，此时形状/羽化/反选/位图一并克隆）" .to_owned()));
        }
        require_object(args, "shape")?.clone()
    };
    let effective_kind = shape
        .get("kind")
        .and_then(Value::as_str)
        .or_else(|| shape.get("type").and_then(Value::as_str))
        .map(str::to_owned);
    let Some(effective_kind) = effective_kind else {
        return Err(crate::tools::err_detail!(InvalidArgument, "shape 必须带 kind 或 type（rect/ellipse/polygon/path/bitmap/linear_gradient/radial_gradient），from_selection 时可省略" .to_owned()));
    };
    if shape.get("kind").and_then(Value::as_str).is_none() {
        if let Some(obj) = shape.as_object_mut() {
            obj.insert("kind".to_owned(), Value::String(effective_kind.clone()));
        }
    }
    if effective_kind == "path" {
        if let Some(d) = shape.get("d").and_then(Value::as_str).map(str::to_owned) {
            if shape.get("subpaths").is_some() {
                return Err(crate::tools::err_detail!(
                    InvalidArgument,
                    "shape 的 d 与 subpaths 只能给一个（二选一）".to_owned()
                ));
            }
            let subpaths = super::tools_pathd::parse_svg_d(&d).map_err(|reason| {
                crate::tools::err_detail!(InvalidArgument, format!("shape 的 d 非法：{reason}"))
            })?;
            if let Some(obj) = shape.as_object_mut() {
                obj.insert("subpaths".to_owned(), subpaths);
                obj.remove("d");
            }
        }
        validate_mask_path_shape(ctx, &shape)?;
    }
    validate_mask_shape_kind(&effective_kind, &shape)?;
    let shape_from_selection =
        from_sel.is_some() && args.get("shape").and_then(Value::as_object).is_none();
    if !shape_from_selection && matches!(effective_kind.as_str(), "rect" | "ellipse" | "circle") {
        validate_mask_rect_ellipse_fields(&shape, &effective_kind)?;
    }
    if matches!(
        effective_kind.as_str(),
        "linear_gradient" | "radial_gradient"
    ) {
        let effective_feather = args
            .get("feather")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| from_sel.as_ref().map(|(_, f, _, _, _)| *f).unwrap_or(0.0));
        if effective_feather != 0.0 {
            crate::tools::bail_invalid!("渐变遮罩（{effective_kind}）不收 feather（过渡带就是渐变本身），得到 feather={effective_feather}" );
        }
    }
    let feather = args
        .get("feather")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| from_sel.as_ref().map(|(_, f, _, _, _)| *f).unwrap_or(0.0));
    if !(0.0..=512.0).contains(&feather) {
        crate::tools::bail_invalid!("feather 必须在 [0, 512] 内，得到 {feather}");
    }
    let mode = optional_str(args, "mode").unwrap_or_else(|| "new".to_owned());
    if !["new", "add", "subtract", "intersect"].contains(&mode.as_str()) {
        crate::tools::bail_invalid!("mode 必须是 new/add/subtract/intersect，得到 {mode}");
    }
    let mut payload = json!({
        "mask_id": mask_id,
        "shape": shape,
        "feather": feather,
        "mode": mode,
        "invert": args.get("invert").and_then(Value::as_bool).unwrap_or_else(|| {
            from_sel.as_ref().map(|(_, _, inv, _, _)| *inv).unwrap_or(false)
        }),
    });
    if let Some(linked) = optional_str(args, "linked_layer") {
        payload["linked_layer"] = json!(linked);
    }
    if let Some((_, _, _, blobs, patches)) = &from_sel {
        if !blobs.is_empty() {
            payload["refs"] = json!({ "blobs": blobs });
        }
        if !patches.is_empty() {
            payload["patches"] = Value::Array(patches.clone());
        }
    }
    if mode != "new" {
        let state = document_state(ctx)?;
        if let Some(existing) = state.masks.get(&mask_id) {
            if existing.is_deleted() {
                return Err(crate::tools::err_detail!(
                    PreconditionFailed,
                    format!("蒙版 {mask_id} 已删除，无法 mode={mode}")
                ));
            }
            let old_json = existing.shape.clone();
            let new_json = shape.clone();
            if let Some((bbox, blob_hash, png_len)) =
                merge_selection_shapes(ctx, &old_json, &new_json, &mode)?
            {
                let merged_shape = json!({
                    "kind": "bitmap",
                    "bbox": [bbox[0], bbox[1], bbox[2], bbox[3]],
                    "blob": blob_hash,
                });
                payload["shape"] = merged_shape;
                payload["merged_from"] = json!(mode);
                payload["merged_bytes"] = json!(png_len);
                let mut blobs_vec: Vec<String> = payload
                    .get("refs")
                    .and_then(|r| r.get("blobs"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                if !blobs_vec.contains(&blob_hash) {
                    blobs_vec.push(blob_hash);
                }
                payload["refs"] = json!({ "blobs": blobs_vec });
            } else {
                crate::tools::bail_invalid!(
                    "mode={mode} 的合并结果是**空蒙版**（两个形状没有重叠或都是空的）⇒ 没有可提交的蒙版。若你要的是清空，请用 delete_mask。"
                );
            }
        }
    }
    let result = ctx.commit(AtomKind::CreateMask, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

enum RangeBake {
    /// 明度带：`low..=high`（0..1，sRGB 编码值的 Rec709 加权），
    Luminance {
        low: f32,
        high: f32,
        smoothness: f32,
    },
    /// 色相带：中心色相 `hue`（度，0..360），窗全宽 `width`（度），
    Color {
        hue: f32,
        width: f32,
        smoothness: f32,
    },
}

fn smoothstep01(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn srgb_luma(r: u8, g: u8, b: u8) -> f32 {
    (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) / 255.0
}

#[cfg(test)]
fn luminance_window(luma: f32, low: f32, high: f32, smoothness: f32) -> f32 {
    let s = smoothness.clamp(0.0, (high - low) / 2.0);
    if s <= 0.0 {
        return if (low..=high).contains(&luma) {
            1.0
        } else {
            0.0
        };
    }
    let up = smoothstep01((luma - (low - s)) / (2.0 * s));
    let down = 1.0 - smoothstep01((luma - (high - s)) / (2.0 * s));
    (up * down).clamp(0.0, 1.0)
}

#[cfg(test)]
fn rgb_hue_sat(r: u8, g: u8, b: u8) -> (f32, f32) {
    let (r, g, b) = (
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let sat = if max <= 0.0 { 0.0 } else { delta / max };
    if delta <= 0.0 {
        return (0.0, 0.0);
    }
    let hue = if (max - r).abs() < f32::EPSILON {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() < f32::EPSILON {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    (hue.rem_euclid(360.0), sat)
}

#[cfg(test)]
fn hue_window(hue: f32, sat: f32, center: f32, width: f32, smoothness: f32) -> f32 {
    if sat < 0.1 {
        return 0.0;
    }
    let mut d = (hue - center).abs();
    if d > 180.0 {
        d = 360.0 - d;
    }
    let half = width / 2.0;
    let inner = half * (1.0 - smoothness.clamp(0.0, 1.0));
    if d <= inner {
        1.0
    } else if d >= half {
        0.0
    } else {
        1.0 - smoothstep01((d - inner) / (half - inner))
    }
}

fn bake_range_grid(
    rgba: &[u8],
    width: usize,
    height: usize,
    range: &RangeBake,
    invert: bool,
) -> Vec<u8> {
    let mut grid = vec![0u8; width * height];
    let out_zero = if invert { 255u8 } else { 0u8 };
    let out_one = if invert { 0u8 } else { 255u8 };
    match *range {
        RangeBake::Luminance {
            low,
            high,
            smoothness,
        } => {
            let s = smoothness.clamp(0.0, (high - low) / 2.0);
            if s <= 0.0 {
                for (dst, pixel) in grid.iter_mut().zip(rgba.chunks_exact(4)) {
                    if pixel[3] == 0 {
                        continue;
                    }
                    let luma = srgb_luma(pixel[0], pixel[1], pixel[2]);
                    *dst = if (low..=high).contains(&luma) {
                        out_one
                    } else {
                        out_zero
                    };
                }
            } else {
                let lo_edge = low - s;
                let lo_end = low + s;
                let hi_edge = high - s;
                let hi_end = high + s;
                let two_s = 2.0 * s;
                for (dst, pixel) in grid.iter_mut().zip(rgba.chunks_exact(4)) {
                    if pixel[3] == 0 {
                        continue;
                    }
                    let luma = srgb_luma(pixel[0], pixel[1], pixel[2]);
                    if luma <= lo_edge || luma >= hi_end {
                        *dst = out_zero;
                    } else if luma >= lo_end && luma <= hi_edge {
                        *dst = out_one;
                    } else {
                        let up = smoothstep01((luma - lo_edge) / two_s);
                        let down = 1.0 - smoothstep01((luma - hi_edge) / two_s);
                        let coverage = (up * down).clamp(0.0, 1.0);
                        let value = if invert { 1.0 - coverage } else { coverage };
                        *dst = (value * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
        RangeBake::Color {
            hue: center,
            width: band_width,
            smoothness,
        } => {
            let half = band_width / 2.0;
            let inner = half * (1.0 - smoothness.clamp(0.0, 1.0));
            let span = half - inner;
            let u8_f32: [f32; 256] = std::array::from_fn(|i| i as f32 / 255.0);
            for (dst, pixel) in grid.iter_mut().zip(rgba.chunks_exact(4)) {
                if pixel[3] == 0 {
                    continue;
                }
                let (r_u, g_u, b_u) = (pixel[0], pixel[1], pixel[2]);
                let max_u = r_u.max(g_u).max(b_u);
                let min_u = r_u.min(g_u).min(b_u);
                if max_u == min_u {
                    *dst = out_zero;
                    continue;
                }
                let max_f = u8_f32[max_u as usize];
                let delta = max_f - u8_f32[min_u as usize];
                if delta / max_f < 0.1 {
                    *dst = out_zero;
                    continue;
                }
                let r = u8_f32[r_u as usize];
                let g = u8_f32[g_u as usize];
                let b = u8_f32[b_u as usize];
                let raw_hue = if max_u == r_u {
                    let mut h = (g - b) / delta;
                    if h < 0.0 {
                        h += 6.0;
                    }
                    60.0 * h
                } else if max_u == g_u {
                    60.0 * ((b - r) / delta + 2.0)
                } else {
                    60.0 * ((r - g) / delta + 4.0)
                };
                let hue = if raw_hue >= 360.0 {
                    raw_hue - 360.0
                } else if raw_hue < 0.0 {
                    raw_hue + 360.0
                } else {
                    raw_hue
                };
                let mut d = (hue - center).abs();
                if d > 180.0 {
                    d = 360.0 - d;
                }
                if d <= inner {
                    *dst = out_one;
                } else if d >= half {
                    *dst = out_zero;
                } else {
                    let coverage = 1.0 - smoothstep01((d - inner) / span);
                    let value = if invert { 1.0 - coverage } else { coverage };
                    *dst = (value * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    grid
}

pub(super) fn write_create_range_mask(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mask_id = require_str(args, "mask_id")?;
    let layer_id = require_str(args, "layer_id")?;
    let range_name = optional_str(args, "range").unwrap_or_else(|| "luminance".to_owned());
    let invalid = |message: String| crate::tools::err_detail!(InvalidArgument, message);
    let number_in = |key: &str, lo: f64, hi: f64, default: Option<f64>| -> Result<f64> {
        match args.get(key).and_then(Value::as_f64) {
            Some(value) if value.is_finite() && (lo..=hi).contains(&value) => Ok(value),
            Some(value) => Err(invalid(format!(
                "{key} 必须在 [{lo}，{hi}] 内，得到 {value}"
            ))),
            None => match default {
                Some(value) => Ok(value),
                None => Err(invalid(format!("{key} 是必填参数"))),
            },
        }
    };
    let range = match range_name.as_str() {
        "luminance" => {
            let low = number_in("low", 0.0, 1.0, Some(0.0))? as f32;
            let high = number_in("high", 0.0, 1.0, Some(1.0))? as f32;
            if low > high {
                return Err(invalid(format!(
                    "low 必须 ≤ high，得到 low={low}、high={high}"
                )));
            }
            let smoothness = number_in("smoothness", 0.0, 0.5, Some(0.05))? as f32;
            RangeBake::Luminance {
                low,
                high,
                smoothness,
            }
        }
        "color" => {
            let hue = number_in("hue", 0.0, 360.0, None)? as f32;
            let width = number_in("hue_width", 0.0, 360.0, Some(60.0))? as f32;
            if width <= 0.0 {
                return Err(invalid(format!(
                    "hue_width 必须大于 0（窗全宽），得到 {width}"
                )));
            }
            let smoothness = number_in("smoothness", 0.0, 1.0, Some(0.25))? as f32;
            RangeBake::Color {
                hue,
                width,
                smoothness,
            }
        }
        other => {
            return Err(invalid(format!(
                "range 只收 luminance / color，得到 {other}"
            )));
        }
    };
    let invert = args.get("invert").and_then(Value::as_bool).unwrap_or(false);
    let state = document_state(ctx)?;
    require_alive_layer(&state, &layer_id)?;
    let (canvas_w, canvas_h) = (state.width, state.height);
    let alive = state.alive_objects();
    let layer_objects: Vec<_> = alive
        .iter()
        .filter(|object| object.layer_id == layer_id)
        .collect();
    if layer_objects.is_empty() {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!("图层 {layer_id} 没有任何对象 ⇒ 没有可采样的像素")
        ));
    }
    if layer_objects.iter().all(|object| {
        matches!(
            object.object_type,
            ObjectType::Adjustment | ObjectType::Filter
        )
    }) {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!("图层 {layer_id} 只有调整/滤镜对象，没有可采样的像素")
        ));
    }
    let pixels = (canvas_w as u64).saturating_mul(canvas_h as u64);
    let estimated = pixels.saturating_mul(5);
    let budget = Workspace::memory_budget_bytes();
    if estimated > budget {
        return Err(crate::tools::err_detail!(ResourceExhausted, format!("范围遮罩估算内存 {} MB 超过文档内存预算 {} MB（{}×{} 像素 × 5 B/px）⇒ 拒绝烘焙（调大 YANSHI_DOC_MEMORY_BUDGET_MB 或先缩小画布）", estimated / 1_024 / 1_024, budget / 1_024 / 1_024, canvas_w, canvas_h, )));
    }
    let bbox = Bbox::new(0.0, 0.0, canvas_w as f64, canvas_h as f64);
    let (width, height, source) =
        match ctx
            .workspace
            .render_region_raw_layer(&ctx.doc_id, bbox, &layer_id)
        {
            Ok(rendered) => rendered,
            Err(error) if error.code == ErrorCode::ReferenceNotFound => {
                return Err(crate::tools::err_detail!(
                    PreconditionFailed,
                    format!(
                        "图层 {layer_id} 渲染为空 ⇒ 它是空层或纯调整层，没有可采样的像素：{error}"
                    )
                ));
            }
            Err(error) => return Err(error),
        };
    if source.chunks_exact(4).all(|pixel| pixel[3] == 0) {
        return Err(crate::tools::err_detail!(
            PreconditionFailed,
            format!("图层 {layer_id} 全幅透明 ⇒ 没有可采样的像素")
        ));
    }
    let grid = bake_range_grid(&source, width as usize, height as usize, &range, invert);
    let matched = grid.iter().filter(|&&v| v > 0).count();
    let mean = grid.iter().map(|&v| f64::from(v)).sum::<f64>() / (grid.len() as f64 * 255.0);
    let png = yanshi_render::png::encode_png_l8(width, height, &grid).ok_or_else(|| {
        crate::tools::err_detail!(InvalidArgument, "内存 PNG 编码失败（尺寸或缓冲长度不合法）")
    })?;
    let blob_hash = ctx.workspace.put_blob(&png)?;
    let payload = json!({
        "mask_id": mask_id,
        "shape": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": canvas_w, "h": canvas_h}},
        "feather": 0.0,
        "mode": "new",
        "invert": false,
        "patches": [{
            "bbox": [0, 0, width as i32, height as i32],
            "target_u8": 255,
            "op": "replace_all",
            "blob": blob_hash,
        }],
        "refs": { "blobs": [blob_hash] },
    });
    let result = ctx.commit(AtomKind::CreateMask, payload)?;
    let region = region_of(&result);
    let mut response = finish_mutation(ctx, &result, region)?;
    response["range"] = json!(range_name);
    response["source_layer_id"] = json!(layer_id);
    response["coverage_matched_pixels"] = json!(matched);
    response["coverage_matched_ratio"] = json!(matched as f64 / grid.len() as f64);
    response["coverage_mean"] = json!(mean);
    match &range {
        RangeBake::Luminance {
            low,
            high,
            smoothness,
        } => {
            response["baked"] = json!({
                "range": "luminance",
                "low": low,
                "high": high,
                "smoothness": smoothness,
                "invert": invert,
            });
        }
        RangeBake::Color {
            hue,
            width,
            smoothness,
        } => {
            response["baked"] = json!({
                "range": "color",
                "hue": hue,
                "hue_width": width,
                "smoothness": smoothness,
                "invert": invert,
            });
        }
    }
    response["note"] = json!(
        "烘焙快照：遮罩取自源图层当前渲染的像素，源图层此后的修改不传播；明度为 sRGB 编码值的 Rec709 加权（显示空间）；invert 已烤进网格。挂到调整层：set_property{layer_id, key: \"mask_id\", value: <mask_id>}。"
    );
    Ok(response)
}

#[cfg(test)]
mod range_mask_tests {
    use super::{bake_range_grid, hue_window, luminance_window, rgb_hue_sat, srgb_luma, RangeBake};

    #[test]
    fn luminance_window_band_plateau_and_smooth_edges() {
        assert_eq!(luminance_window(0.3, 0.2, 0.4, 0.05), 1.0);
        assert_eq!(luminance_window(0.1, 0.2, 0.4, 0.05), 0.0);
        assert_eq!(luminance_window(0.5, 0.2, 0.4, 0.05), 0.0);
        assert!((luminance_window(0.2, 0.2, 0.4, 0.05) - 0.5).abs() < 1e-6);
        assert!((luminance_window(0.4, 0.2, 0.4, 0.05) - 0.5).abs() < 1e-6);
        assert_eq!(luminance_window(0.2, 0.2, 0.4, 0.0), 1.0);
        assert_eq!(luminance_window(0.199, 0.2, 0.4, 0.0), 0.0);
        assert_eq!(luminance_window(0.4, 0.2, 0.4, 0.0), 1.0);
        assert_eq!(luminance_window(0.401, 0.2, 0.4, 0.0), 0.0);
        assert_eq!(luminance_window(0.32, 0.3, 0.34, 0.05), 1.0);
        assert!((luminance_window(0.3, 0.3, 0.34, 0.05) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn srgb_luma_rec709_weights() {
        assert!((srgb_luma(255, 255, 255) - 1.0).abs() < 1e-6);
        assert_eq!(srgb_luma(0, 0, 0), 0.0);
        assert!((srgb_luma(255, 0, 0) - 0.2126).abs() < 1e-6);
        assert!((srgb_luma(0, 255, 0) - 0.7152).abs() < 1e-6);
        assert!((srgb_luma(0, 0, 255) - 0.0722).abs() < 1e-6);
    }

    #[test]
    fn bake_luminance_grid_selects_dark_band_only() {
        let rgba = vec![
            0, 0, 0, 255, // 明度 0
            77, 77, 77, 255, // 明度 ≈0.302
            255, 255, 255, 255, // 明度 1
            255, 0, 0, 0, // 透明 ⇒ 恒 0（红本身明度 0.21 在带内也不选）
        ];
        let grid = bake_range_grid(
            &rgba,
            4,
            1,
            &RangeBake::Luminance {
                low: 0.2,
                high: 0.4,
                smoothness: 0.0,
            },
            false,
        );
        assert_eq!(grid, vec![0, 255, 0, 0]);
        let inv = bake_range_grid(
            &rgba,
            4,
            1,
            &RangeBake::Luminance {
                low: 0.2,
                high: 0.4,
                smoothness: 0.0,
            },
            true,
        );
        assert_eq!(inv, vec![255, 0, 255, 0]);
    }

    #[test]
    fn hue_window_selects_hue_band_and_rejects_gray() {
        let (red_h, red_s) = rgb_hue_sat(255, 0, 0);
        assert!((red_h - 0.0).abs() < 1e-6);
        assert!((red_s - 1.0).abs() < 1e-6);
        assert_eq!(hue_window(red_h, red_s, 0.0, 60.0, 0.25), 1.0);
        let (green_h, green_s) = rgb_hue_sat(0, 255, 0);
        assert!((green_h - 120.0).abs() < 1e-6);
        assert_eq!(hue_window(green_h, green_s, 0.0, 60.0, 0.25), 0.0);
        let (gray_h, gray_s) = rgb_hue_sat(128, 128, 128);
        assert_eq!(gray_s, 0.0);
        assert_eq!(hue_window(gray_h, gray_s, 0.0, 60.0, 0.25), 0.0);
        let (near_red_h, near_red_s) = rgb_hue_sat(255, 0, 5);
        assert!(
            near_red_h > 355.0,
            "近红的色相应在 355° 以上，实测 {near_red_h}"
        );
        assert_eq!(hue_window(near_red_h, near_red_s, 0.0, 60.0, 0.25), 1.0);
        let (yellow_h, yellow_s) = rgb_hue_sat(255, 255, 0);
        assert!((yellow_h - 60.0).abs() < 1e-6);
        let mid = hue_window(yellow_h, yellow_s, 0.0, 140.0, 0.25);
        assert!(mid > 0.0 && mid < 1.0, "过渡带内应为中间值，实测 {mid}");
    }
}

#[cfg(test)]
mod mask_bbox_tests {
    use super::tight_bbox_u8_ne;

    fn naive_bbox_ne(
        grid: &[u8],
        w: usize,
        h: usize,
        neq: u8,
    ) -> Option<(usize, usize, usize, usize)> {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
        for y in 0..h {
            for x in 0..w {
                if grid[y * w + x] != neq {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
        }
        if x0 == usize::MAX {
            None
        } else {
            Some((x0, y0, x1, y1))
        }
    }

    #[test]
    fn tight_bbox_u8_ne_matches_naive_across_shapes() {
        for &(w, h, neq) in &[
            (0, 0, 0),
            (1, 1, 0),
            (17, 13, 0),
            (64, 48, 255),
            (103, 77, 42),
        ] {
            let empty = vec![neq; w * h];
            assert_eq!(tight_bbox_u8_ne(&empty, w, h, neq), None);
            if w == 0 || h == 0 {
                continue;
            }
            // Single pixel
            let mut one = vec![neq; w * h];
            one[(h / 2) * w + (w / 2)] = neq ^ 1;
            assert_eq!(
                tight_bbox_u8_ne(&one, w, h, neq),
                naive_bbox_ne(&one, w, h, neq)
            );
            // Sparse interior rectangle + isolated corners
            let mut g = vec![neq; w * h];
            for y in (h / 4)..(h * 3 / 4).max(1) {
                for x in (w / 3)..(w * 2 / 3).max(1) {
                    g[y * w + x] = neq.wrapping_add(7);
                }
            }
            assert_eq!(
                tight_bbox_u8_ne(&g, w, h, neq),
                naive_bbox_ne(&g, w, h, neq)
            );
            // Full edges
            g[0] = neq ^ 3;
            g[w * h - 1] = neq ^ 5;
            assert_eq!(
                tight_bbox_u8_ne(&g, w, h, neq),
                naive_bbox_ne(&g, w, h, neq)
            );
        }
    }
}
