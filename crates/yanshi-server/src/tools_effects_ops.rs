//! 调整层/滤镜/修图/液化与效果列表工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn write_add_effect(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    kind: EffectKind,
) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let name = require_str(args, kind.key())?;
    let mut params = args.get("params").cloned().unwrap_or_else(|| json!({}));
    if let Value::Object(map) = &mut params {
        resolve_lut_path(&name, map, ctx.workspace.root_path())?;
        map.remove("path");
    }
    validate_effect(kind, &name, &params)?;
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let opacity = args
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    if ensure_object_slot(ctx, &object_id)? == ObjectSlot::Tombstoned {
        return revive_effect_in_place(
            ctx,
            kind,
            ReviveEffect {
                layer_id: &layer_id,
                object_id: &object_id,
                name: &name,
                params,
                opacity,
                label: optional_str(args, "name"),
            },
        );
    }
    let mut data = json!({
        kind.key(): name,
        "params": params,
        "opacity": opacity,
    });
    if let Some(label) = optional_str(args, "name") {
        data["name"] = json!(label);
    }
    if let Some(marker) = args.get("raw_default_wb").and_then(Value::as_object) {
        data["raw_default_wb"] = Value::Object(marker.clone());
    }
    let z_index = match args.get("z_index").and_then(Value::as_i64) {
        Some(z_index) => z_index,
        None => {
            let state = document_state(ctx)?;
            state
                .alive_objects()
                .iter()
                .filter(|object| object.layer_id == layer_id)
                .map(|object| object.z_index)
                .max()
                .map(|max| max + 1)
                .unwrap_or(0)
        }
    };
    let result = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": object_id.clone(),
            "layer_id": layer_id,
            "type": kind.object_type(),
            "z_index": z_index,
            "data": data,
        }),
    )?;
    let region = region_of(&result);
    let mut response = finish_mutation(ctx, &result, region)?;
    if kind == EffectKind::Filter {
        if let Some(detail) = relief_alpha_constant_detail(ctx, &object_id) {
            push_top_warning(
                &mut response,
                &result,
                "relief_no_effect_constant_alpha",
                detail,
            );
        }
    }
    Ok(response)
}

pub(super) struct ReviveEffect<'a> {
    /// 调用方指定的目标图层（须与墓碑旧身所属图层一致）。
    layer_id: &'a str,
    /// 撞上墓碑的确定性对象 id。
    object_id: &'a str,
    /// 本次要落的效果名（须与墓碑旧身的效果名一致）。
    name: &'a str,
    /// 完整新参数（整组替换旧参数）。
    params: Value,
    /// 不透明度。
    opacity: f64,
    /// 对象显示名（给了才覆盖）。
    label: Option<String>,
}

pub(super) fn revive_effect_in_place(
    ctx: &mut ToolContext<'_>,
    kind: EffectKind,
    revive: ReviveEffect<'_>,
) -> Result<Value> {
    let ReviveEffect {
        layer_id,
        object_id,
        name,
        params,
        opacity,
        label,
    } = revive;
    let state = document_state(ctx)?;
    let existing = state
        .objects
        .get(object_id)
        .expect("墓碑支路已由 ensure_object_slot 确认对象在状态里");
    let want_type = match kind {
        EffectKind::Adjustment => ObjectType::Adjustment,
        EffectKind::Filter => ObjectType::Filter,
    };
    if existing.object_type != want_type {
        return Err(err_detail!(InvalidArgument, format!("对象 {object_id} 已被删除且不是{}对象（实际 {:?}），拒绝以复活名义改型；请先 restore_object 恢复或换 object_id", kind.object_type(), existing.object_type))
        .with_object(object_id.to_owned()));
    }
    let existing_name = existing
        .data
        .get(kind.key())
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if existing_name != name {
        return Err(err_detail!(InvalidArgument, format!("对象 {object_id} 已被删除且效果是「{existing_name}」，与本次要落的「{name}」不一致，拒绝复活改名；请先 restore_object 恢复或换 object_id"))
        .with_object(object_id.to_owned()));
    }
    if existing.layer_id != layer_id && state.layer_alive(&existing.layer_id) {
        return Err(err_detail!(InvalidArgument, format!("对象 {object_id} 已被删除且属于图层 {}（它还在），与本次目标图层 {layer_id} 不一致，复活不跨层；请先 restore_object 恢复后移层，或换 object_id", existing.layer_id))
        .with_object(object_id.to_owned()));
    }
    let orphan: Option<(String, String)> =
        if existing.layer_id != layer_id && !state.layer_alive(&existing.layer_id) {
            state
                .layers
                .get(existing.layer_id.as_str())
                .and_then(|layer| layer.deleted_by.clone())
                .map(|atom| (existing.layer_id.clone(), atom.to_string()))
        } else {
            None
        };
    let opened_here = ctx.changeset.is_none()
        && ctx
            .workspace
            .open_changeset(&ctx.doc_id, &ctx.session)
            .is_none();
    let previous = if opened_here {
        ctx.changeset.replace(yanshi_core::Changeset::new_id())
    } else {
        None
    };
    let outcome = (|| {
        if let Some((_, cascade_atom)) = &orphan {
            ctx.commit(AtomKind::Revert, json!({ "target": cascade_atom }))
                .map_err(|error| {
                    YanshiError::new(
                        error.code,
                        ErrorContext::detail(format!(
                            "对象 {object_id} 的删除来自图层 {} 的级联墓碑 ✗ 而那次级联撤不开 ✗：{}",
                            existing.layer_id, error.context.detail.clone().unwrap_or_default()
                        )),
                    )
                    .with_object(object_id.to_owned())
                })?;
        }
        revive_object(ctx, object_id)?;
        let state = document_state(ctx)?;
        let object = state.objects.get(object_id).ok_or_else(|| {
            err_detail!(
                Conflict,
                format!("复活后对象 {object_id} 未出现在文档状态中")
            )
        })?;
        let mut data = object.data.clone();
        data["params"] = params;
        data["opacity"] = json!(opacity);
        if let Some(label) = &label {
            data["name"] = json!(label);
        }
        let owner_layer = if orphan.is_some() {
            layer_id.to_owned()
        } else {
            object.layer_id.clone()
        };
        let result = ctx.commit(
            AtomKind::Supersede,
            json!({"object_id": object_id, "layer_id": owner_layer, "data": data}),
        )?;
        if let Some((dead_layer, _)) = &orphan {
            ctx.commit(AtomKind::Tombstone, json!({ "layer_id": dead_layer }))?;
        }
        let region = region_of(&result);
        let mut value = finish_mutation(ctx, &result, region)?;
        if kind == EffectKind::Filter {
            if let Some(detail) = relief_alpha_constant_detail(ctx, object_id) {
                push_top_warning(
                    &mut value,
                    &result,
                    "relief_no_effect_constant_alpha",
                    detail,
                );
            }
        }
        value["revived"] = json!(true);
        Ok(value)
    })();
    if opened_here {
        ctx.changeset = previous;
    }
    outcome
}

pub(super) fn write_apply_adjustments(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let items = require_array(args, "adjustments")?;
    if items.is_empty() {
        return Err(err_detail!(InvalidArgument, "adjustments 不能为空"));
    }
    if items.len() > 32 {
        bail_invalid!("一次最多 32 项调整（收到 {}）", items.len());
    }
    let default_layer = optional_str(args, "layer_id");
    let state = document_state(ctx)?;
    struct PreparedAdjustment {
        layer_id: String,
        name: String,
        params: Value,
        opacity: f64,
        object_id: String,
        label: Option<String>,
        z_index: Option<i64>,
    }
    let mut prepared: Vec<PreparedAdjustment> = Vec::with_capacity(items.len());
    let mut seen_ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let wrap = |error: YanshiError| {
            let detail = error
                .context
                .detail
                .clone()
                .unwrap_or_else(|| format!("{:?}", error.code));
            YanshiError::new(
                error.code,
                ErrorContext::detail(format!(
                    "adjustments[{index}]（第 {} 项）非法：{detail}",
                    index + 1
                )),
            )
        };
        let Some(item_object) = item.as_object() else {
            bail_invalid!(
                "adjustments[{index}]（第 {} 项）必须是对象 {{adjustment_type, params, layer_id?}}",
                index + 1
            );
        };
        let item_args = Value::Object(item_object.clone());
        let layer_id = optional_str(&item_args, "layer_id")
            .or_else(|| default_layer.clone())
            .ok_or_else(|| {
                wrap(err_detail!(
                    InvalidArgument,
                    "缺少 layer_id（项内与顶层都没给）"
                ))
            })?;
        if !state.layers.contains_key(&layer_id) {
            return Err(wrap(
                err_detail!(ReferenceNotFound, format!("图层 {layer_id} 不存在"))
                    .with_layer(layer_id.clone()),
            ));
        }
        let name = require_str(&item_args, "adjustment_type").map_err(wrap)?;
        let mut params = item.get("params").cloned().unwrap_or_else(|| json!({}));
        if let Value::Object(map) = &mut params {
            resolve_lut_path(&name, map, ctx.workspace.root_path()).map_err(wrap)?;
            map.remove("path");
        }
        validate_effect(EffectKind::Adjustment, &name, &params).map_err(wrap)?;
        let object_id = optional_str(&item_args, "object_id")
            .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
        if !seen_ids.insert(object_id.clone()) {
            return Err(wrap(err_detail!(
                InvalidArgument,
                format!("object_id {object_id} 在配方内重复")
            )));
        }
        match object_slot(&state, &object_id) {
            ObjectSlot::Alive => {
                return Err(wrap(err_detail!(
                    InvalidArgument,
                    format!("object_id {object_id} 已存在")
                )));
            }
            ObjectSlot::Tombstoned => {
                return Err(wrap(err_detail!(InvalidArgument, format!("object_id {object_id} 已被删除（墓碑）；批量配方只收新 id——先用 restore_object 恢复，或用 add_adjustment 以同 id 复活并换新参数"))));
            }
            ObjectSlot::Absent => {}
        }
        prepared.push(PreparedAdjustment {
            layer_id,
            name,
            params,
            opacity: item
                .get("opacity")
                .and_then(Value::as_f64)
                .unwrap_or(1.0)
                .clamp(0.0, 1.0),
            object_id,
            label: optional_str(&item_args, "name"),
            z_index: item.get("z_index").and_then(Value::as_i64),
        });
    }
    let mut next_z: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    for object in state.alive_objects() {
        let entry = next_z.entry(object.layer_id.clone()).or_insert(i64::MIN);
        *entry = (*entry).max(object.z_index);
    }
    let mut object_ids: Vec<String> = Vec::with_capacity(prepared.len());
    let mut last_result = None;
    for item in &prepared {
        let z_index = match item.z_index {
            Some(z_index) => z_index,
            None => {
                let entry = next_z.entry(item.layer_id.clone()).or_insert(0);
                *entry += 1;
                *entry
            }
        };
        let mut data = json!({
            "adjustment_type": item.name,
            "params": item.params,
            "opacity": item.opacity,
        });
        if let Some(label) = &item.label {
            data["name"] = json!(label);
        }
        let committed = object_ids.len();
        let atom_id = item.object_id.clone();
        let result = ctx.commit(
            AtomKind::CreateObject,
            json!({
                "object_id": item.object_id,
                "layer_id": item.layer_id,
                "type": "adjustment",
                "z_index": z_index,
                "data": data,
            }),
        )
        .map_err(|mut error| {
            if committed == 0 {
                return error;
            }
            error.context = Box::new(yanshi_core::ErrorContext {
                detail: Some(format!(
                    "已提交 {committed} 项后，第 {} 项（{atom_id}）失败 ⇒ **前面的项已经落库**（日志逐条 append，没有多原子事务）",
                    committed + 1
                )),
                ..*error.context
            });
            error
        })?;
        object_ids.push(item.object_id.clone());
        last_result = Some(result);
    }
    let last = last_result.ok_or_else(|| err_detail!(InvalidArgument, "提交列表不能为空"))?;
    let region = region_of(&last);
    let mut value = finish_mutation(ctx, &last, region)?;
    value["created"] = json!(object_ids.len());
    value["object_ids"] = json!(object_ids);
    value["adjustments_applied"] = json!(prepared
        .iter()
        .map(|item| item.name.clone())
        .collect::<Vec<_>>());
    Ok(value)
}

pub(super) fn write_update_effect(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    kind: EffectKind,
) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let patch = require_object(args, "params")?.clone();
    let state = document_state(ctx)?;
    let object = state.objects.get(&object_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在"))
            .with_object(object_id.clone())
    })?;
    if object.object_type
        != match kind {
            EffectKind::Adjustment => ObjectType::Adjustment,
            EffectKind::Filter => ObjectType::Filter,
        }
    {
        let pointer = match object.object_type {
            ObjectType::Filter => "请用 update_filter",
            ObjectType::Adjustment => "请用 update_adjustment",
            _ => "请用 update_filter / update_adjustment",
        };
        bail_invalid!(
            "{object_id} 不是{}对象（它是{}对象）；{pointer}",
            kind.object_type(),
            object_type_name(object.object_type)
        );
    }
    let existing_name = object
        .data
        .get(kind.key())
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut merged = object
        .data
        .get("params")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let (Value::Object(target), Value::Object(patch)) = (&mut merged, &patch) {
        for (key, value) in patch {
            target.insert(key.clone(), value.clone());
        }
    } else {
        merged = patch.clone();
    }
    if let Value::Object(map) = &mut merged {
        resolve_lut_path(&existing_name, map, ctx.workspace.root_path())?;
        map.remove("path");
    }
    validate_effect(kind, &existing_name, &merged)?;
    let mut data = object.data.clone();
    data["params"] = merged;
    if let Some(opacity) = args.get("opacity").and_then(Value::as_f64) {
        data["opacity"] = json!(opacity.clamp(0.0, 1.0));
    }
    let layer_id = object.layer_id.clone();
    let result = ctx.commit(
        AtomKind::Supersede,
        json!({"object_id": object_id.clone(), "layer_id": layer_id, "data": data}),
    )?;
    let region = region_of(&result);
    let mut response = finish_mutation(ctx, &result, region)?;
    if kind == EffectKind::Filter {
        if let Some(detail) = relief_alpha_constant_detail(ctx, &object_id) {
            push_top_warning(
                &mut response,
                &result,
                "relief_no_effect_constant_alpha",
                detail,
            );
        }
    }
    Ok(response)
}

pub(super) fn shape_json_bbox(shape: &Value) -> Option<(f64, f64, f64, f64)> {
    match shape.get("kind").and_then(Value::as_str).unwrap_or("") {
        "rect" | "ellipse" => {
            let n = |k: &str| shape.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            let (x, y, w, h) = (n("x"), n("y"), n("w"), n("h"));
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            Some((x, y, x + w, y + h))
        }
        "polygon" => {
            let pts = shape.get("points").and_then(Value::as_array)?;
            let mut bb = (
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            );
            for p in pts {
                let Some(a) = p.as_array() else { continue };
                let x = a.first().and_then(Value::as_f64)?;
                let y = a.get(1).and_then(Value::as_f64)?;
                bb = (bb.0.min(x), bb.1.min(y), bb.2.max(x), bb.3.max(y));
            }
            (bb.2 > bb.0 && bb.3 > bb.1).then_some(bb)
        }
        "path" => {
            let parsed = yanshi_render::object::parse_path_subpaths(shape).ok()?;
            let (x, y, w, h) = yanshi_render::object::path_control_bbox(&parsed.subpaths)?;
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            Some((x, y, x + w, y + h))
        }
        "bitmap" => bitmap_bbox(shape),
        _ => bitmap_bbox(shape),
    }
}

pub(super) fn bitmap_bbox(shape: &Value) -> Option<(f64, f64, f64, f64)> {
    let a = shape.get("bbox").and_then(Value::as_array)?;
    let n = |i: usize| a.get(i).and_then(Value::as_f64);
    let (x, y, w, h) = (n(0)?, n(1)?, n(2)?, n(3)?);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    Some((x, y, x + w, y + h))
}

pub(super) fn merge_selection_shapes(
    ctx: &mut ToolContext<'_>,
    old_json: &Value,
    new_json: &Value,
    mode: &str,
) -> Result<Option<([i32; 4], String, usize)>> {
    let old = yanshi_render::selection::SelectionShape::from_value(old_json);
    let new = yanshi_render::selection::SelectionShape::from_value(new_json);
    let (Some(ob), Some(nb)) = (shape_json_bbox(old_json), shape_json_bbox(new_json)) else {
        return Ok(None);
    };
    let x0 = ob.0.min(nb.0).floor() as i32;
    let y0 = ob.1.min(nb.1).floor() as i32;
    let x1 = ob.2.max(nb.2).ceil() as i32;
    let y1 = ob.3.max(nb.3).ceil() as i32;
    let (w, h) = ((x1 - x0).max(0) as usize, (y1 - y0).max(0) as usize);
    if w == 0 || h == 0 {
        return Ok(None);
    }
    const MAX_MERGE_PIXELS: usize = 64 * 1024 * 1024; // 8192×8192 = 64 MB
    let pixels = w.saturating_mul(h);
    if pixels > MAX_MERGE_PIXELS {
        bail_invalid!("选区布尔合并的区域过大（{w}×{h} = {pixels} 像素）⇒ 拒绝；                 上限 {MAX_MERGE_PIXELS} 像素。请让两个选区靠近，或先各自裁到画布内");
    }
    let mut out = vec![0u8; pixels];
    let mut any = false;
    for y in 0..h {
        for x in 0..w {
            let px = f64::from(x0) + x as f64 + 0.5;
            let py = f64::from(y0) + y as f64 + 0.5;
            let a = f64::from(old.coverage(px, py)).clamp(0.0, 1.0);
            let b = f64::from(new.coverage(px, py)).clamp(0.0, 1.0);
            let v = match mode {
                "add" => a.max(b),
                "subtract" => (a - b).max(0.0),
                "intersect" => a.min(b),
                _ => a,
            };
            let q = (v * 255.0).round() as u8;
            if q > 0 {
                any = true;
            }
            out[y * w + x] = q;
        }
    }
    if !any {
        return Ok(None);
    }
    let png = yanshi_render::png::encode_png_l8(w as u32, h as u32, &out).ok_or_else(|| {
        crate::tools::err_detail!(InvalidArgument, "内存 PNG 编码失败（尺寸或缓冲长度不合法）")
    })?;
    let png_len = png.len();
    let hash_str = ctx.workspace.store().put(&png)?.to_string();
    yanshi_render::selection::register_bitmap_mask(
        hash_str.clone(),
        std::sync::Arc::new(yanshi_render::selection::DecodedBitmapMask {
            width: w as u32,
            height: h as u32,
            data: out,
        }),
    );
    Ok(Some(([x0, y0, w as i32, h as i32], hash_str, png_len)))
}

pub(super) fn read_list_selections(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let rows: Vec<_> = {
        let state = document_state(ctx)?;
        state
            .selections
            .values()
            .filter(|selection| !selection.is_deleted())
            .map(|selection| {
                (
                    selection.id.clone(),
                    selection.shape.clone(),
                    selection.feather,
                    selection.mode.clone(),
                    selection.invert,
                    selection.linked_layer.clone(),
                    selection.refined_edges,
                    false,
                )
            })
            .collect()
    };
    let mut selections: Vec<Value> = Vec::with_capacity(rows.len());
    for (id, shape, feather, mode, invert, linked_layer, refined_edges, _) in rows {
        let (area, area_exact) = selection_area_px(ctx, &shape);
        selections.push(json!({
            "selection_id": id,
            "shape": shape,
            "area": area,
            "area_exact": area_exact,
            "feather": feather,
            "mode": mode,
            "invert": invert,
            "linked_layer": linked_layer,
            "refined_edges": refined_edges,
        }));
    }
    Ok(json!({"selections": selections, "count": selections.len()}))
}

pub(super) fn write_retouch(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    retouch_type: &str,
) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let points = require_array(args, "points")?;
    if points.is_empty() {
        return Err(err_detail!(InvalidArgument, "修图至少需要一个点"));
    }
    let mut parsed: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for point in points {
        let pair = point
            .as_array()
            .ok_or_else(|| err_detail!(InvalidArgument, "修图的 points 必须是 [[x,y], ...]"))?;
        let x = pair.first().and_then(Value::as_f64);
        let y = pair.get(1).and_then(Value::as_f64);
        match (x, y) {
            (Some(x), Some(y)) => parsed.push([x, y]),
            _ => return Err(err_detail!(InvalidArgument, "修图的点必须是数字")),
        }
    }
    let size_hint = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
    let reach_limit = yanshi_render::MAX_EFFECT_PADDING as f64;
    let enforce_reach = |reach: f64, what: &str| -> Result<()> {
        if reach > reach_limit {
            bail_invalid!("{what} 需要区域外扩 {reach:.0}px，超过内核上限 {reach_limit:.0}px；超出后分块渲染取不到源像素，会导致客户端与服务端结果不一致");
        }
        Ok(())
    };
    let (dx, dy) = if retouch_type == "smudge" {
        let length = args
            .get("smudge_length")
            .and_then(Value::as_f64)
            .unwrap_or(12.0);
        if !(0.5..=512.0).contains(&length) {
            bail_invalid!("smudge_length 必须在 [0.5, 512] 内，得到 {length}");
        }
        enforce_reach(length + size_hint / 2.0 + 2.0, "smudge_length 与 size 组合")?;
        (0.0, 0.0)
    } else {
        let offset = require_array(args, "source_offset")?;
        let dx = offset.first().and_then(Value::as_f64).unwrap_or(0.0);
        let dy = offset.get(1).and_then(Value::as_f64).unwrap_or(0.0);
        if dx == 0.0 && dy == 0.0 {
            return Err(err_detail!(
                InvalidArgument,
                "source_offset 不能是 [0,0]（那样只会自我复制）"
            ));
        }
        enforce_reach(
            dx.abs().max(dy.abs()) + size_hint / 2.0 + 2.0,
            "source_offset 与 size 组合",
        )?;
        (dx, dy)
    };
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(24.0);
    {
        let (canvas_w, canvas_h) = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| {
                (
                    document.state().width as f64,
                    document.state().height as f64,
                )
            })
            .unwrap_or((0.0, 0.0));
        if canvas_w > 0.0 && canvas_h > 0.0 && !parsed.is_empty() {
            let half = size * 0.5;
            let (mut ax, mut ay) = (f64::INFINITY, f64::INFINITY);
            let (mut bx, mut by) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            for point in &parsed {
                ax = ax.min(point[0]);
                ay = ay.min(point[1]);
                bx = bx.max(point[0]);
                by = by.max(point[1]);
            }
            let entirely_outside = bx + half <= 0.0
                || by + half <= 0.0
                || ax - half >= canvas_w
                || ay - half >= canvas_h;
            if entirely_outside {
                bail_invalid!("这次 {retouch_type} 完全在画布**外面** ⇒ 不会有任何像素被揉到 ✓。画布是 {canvas_w}×{canvas_h}（原点在**左上角** ✓），而这条路径的范围是 x {}..{}、y {}..{}（含半径 {half}）", ax - half, bx + half, ay - half, by + half);
            }
        }
    }
    if !(1.0..=1024.0).contains(&size) {
        bail_invalid!("size 必须在 [1, 1024] 内，得到 {size}");
    }
    let hardness = args.get("hardness").and_then(Value::as_f64).unwrap_or(0.6);
    let opacity = args.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
    let deposit = args.get("deposit").and_then(Value::as_f64).unwrap_or(0.0);
    for (key, value) in [("hardness", hardness), ("opacity", opacity)] {
        if !(0.0..=1.0).contains(&value) {
            bail_invalid!("{key} 必须在 [0, 1] 内，得到 {value}");
        }
    }
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let z_index = match args.get("z_index").and_then(Value::as_i64) {
        Some(z_index) => z_index,
        None => {
            let state = document_state(ctx)?;
            state
                .alive_objects()
                .iter()
                .filter(|object| object.layer_id == layer_id)
                .map(|object| object.z_index)
                .max()
                .map(|max| max + 1)
                .unwrap_or(0)
        }
    };
    let result = ctx.commit(
        AtomKind::Retouch,
        json!({
            "object_id": object_id,
            "layer_id": layer_id,
            "z_index": z_index,
            "data": {
                "retouch_type": retouch_type,
                "points": parsed,
                "source_offset": [dx, dy],
                "smudge_length": args.get("smudge_length").and_then(Value::as_f64).unwrap_or(12.0),
                "deposit": deposit,
                "size": size,
                "hardness": hardness,
                "opacity": opacity,
            },
        }),
    )?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn write_patch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let source = parse_bbox(require_object(args, "source_region")?)?;
    if source.w < 1.0 || source.h < 1.0 {
        return Err(err_detail!(InvalidArgument, "source_region 的宽高必须 ≥ 1"));
    }
    let target = require_array(args, "target")?;
    let tx = target.first().and_then(Value::as_f64);
    let ty = target.get(1).and_then(Value::as_f64);
    let (Some(tx), Some(ty)) = (tx, ty) else {
        return Err(err_detail!(InvalidArgument, "target 必须是 [x, y]"));
    };
    let opacity = args.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
    if !(0.0..=1.0).contains(&opacity) {
        bail_invalid!("opacity 必须在 [0, 1] 内，得到 {opacity}");
    }
    let (width, height, pixels) = ctx.workspace.render_region_raw(&ctx.doc_id, source)?;
    let blob_hash = ctx.workspace.store().put(&pixels)?;
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let z_index = match args.get("z_index").and_then(Value::as_i64) {
        Some(z_index) => z_index,
        None => {
            let state = document_state(ctx)?;
            state
                .alive_objects()
                .iter()
                .filter(|object| object.layer_id == layer_id)
                .map(|object| object.z_index)
                .max()
                .map(|max| max + 1)
                .unwrap_or(0)
        }
    };
    let result = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": object_id,
            "layer_id": layer_id,
            "type": "raster_patch",
            "z_index": z_index,
            "data": {
                "bitmap": {
                    "blob_hash": blob_hash.to_string(),
                    "mime_type": yanshi_render::RAW_RGBA_MIME,
                },
                "region": {"x": tx, "y": ty, "w": width, "h": height},
                "width": width,
                "height": height,
                "opacity": opacity,
            },
        }),
    )?;
    let region = region_of(&result).or(Some(Bbox::new(tx, ty, width as f64, height as f64)));
    finish_mutation(ctx, &result, region)
}

pub(super) fn read_estimate_dehaze(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let (width, height) = {
        let state = document_state(ctx)?;
        (state.width, state.height)
    };
    let (raw_width, raw_height, pixels) = ctx.workspace.render_region_raw(
        &ctx.doc_id,
        Bbox::new(0.0, 0.0, width as f64, height as f64),
    )?;
    let (air, dark_mean) =
        yanshi_render::estimate_atmospheric_light(raw_width, raw_height, &pixels)
            .ok_or_else(|| err_detail!(InvalidArgument, "像素数与尺寸不匹配，无法估计"))?;
    let suggested_omega = (0.6 + dark_mean * 0.6).clamp(0.6, 0.95);
    Ok(json!({
        "air": air,
        "dark_channel_mean": dark_mean,
        "suggested": {"omega": suggested_omega, "floor": 0.1},
        "note": "把 air/omega/floor 传给 add_filter {filter_name: \"dehaze\"}；渲染逐像素确定性",
    }))
}

pub(super) fn write_liquify(ctx: &mut ToolContext<'_>, args: &Value, mode: &str) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let points = require_array(args, "points")?;
    if points.is_empty() {
        return Err(err_detail!(InvalidArgument, "liquify 至少需要一个点"));
    }
    let mut parsed: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for point in &points {
        let pair = point
            .as_array()
            .ok_or_else(|| err_detail!(InvalidArgument, "liquify 的 points 必须是 [[x,y], ...]"))?;
        match (
            pair.first().and_then(Value::as_f64),
            pair.get(1).and_then(Value::as_f64),
        ) {
            (Some(x), Some(y)) => parsed.push([x, y]),
            _ => return Err(err_detail!(InvalidArgument, "liquify 的点必须是数字")),
        }
    }
    let (dx, dy) = if mode == "push" {
        let direction = require_array(args, "direction")?;
        let dx = direction.first().and_then(Value::as_f64).unwrap_or(0.0);
        let dy = direction.get(1).and_then(Value::as_f64).unwrap_or(0.0);
        if dx == 0.0 && dy == 0.0 {
            return Err(err_detail!(InvalidArgument, "direction 不能是 [0,0]"));
        }
        (dx, dy)
    } else {
        (0.0, 0.0)
    };
    let size = args.get("size").and_then(Value::as_f64).unwrap_or(80.0);
    if !(2.0..=2048.0).contains(&size) {
        bail_invalid!("size 必须在 [2, 2048] 内，得到 {size}");
    }
    let strength = args.get("strength").and_then(Value::as_f64).unwrap_or(0.5);
    let (low, high) = if mode == "pinch" {
        (-2.0, 2.0)
    } else {
        (0.0, 2.0)
    };
    if !(low..=high).contains(&strength) {
        bail_invalid!("{mode} 的 strength 必须在 [{low}, {high}] 内，得到 {strength}");
    }
    let liquify_reach = size / 2.0 + strength * size + 2.0;
    if liquify_reach > yanshi_render::MAX_EFFECT_PADDING as f64 {
        bail_invalid!(
            "size 与 strength 组合需要区域外扩 {liquify_reach:.0}px，超过内核上限 {}px",
            yanshi_render::MAX_EFFECT_PADDING
        );
    }
    let object_id = optional_str(args, "object_id")
        .unwrap_or_else(|| format!("obj_{}", yanshi_core::Ulid::new().encode()));
    let z_index = match args.get("z_index").and_then(Value::as_i64) {
        Some(z_index) => z_index,
        None => {
            let state = document_state(ctx)?;
            state
                .alive_objects()
                .iter()
                .filter(|object| object.layer_id == layer_id)
                .map(|object| object.z_index)
                .max()
                .map(|max| max + 1)
                .unwrap_or(0)
        }
    };
    let result = ctx.commit(
        AtomKind::Liquify,
        json!({
            "object_id": object_id,
            "layer_id": layer_id,
            "z_index": z_index,
            "data": {
                "liquify_type": mode,
                "points": parsed,
                "size": size,
                "strength": strength,
                "direction": [dx, dy],
            },
        }),
    )?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn read_list_effects(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_filter = optional_str(args, "layer_id");
    let state = document_state(ctx)?;
    let effects: Vec<Value> = state
        .alive_objects()
        .into_iter()
        .filter(|object| {
            matches!(
                object.object_type,
                ObjectType::Adjustment | ObjectType::Filter
            )
        })
        .filter(|object| {
            layer_filter
                .as_deref()
                .is_none_or(|id| object.layer_id == id)
        })
        .map(|object| {
            json!({
                "object_id": object.id,
                "layer_id": object.layer_id,
                "type": object.object_type,
                "name": object.data.get("name"),
                "adjustment_type": object.data.get("adjustment_type"),
                "filter_name": object.data.get("filter_name"),
                "params": object.data.get("params"),
                "opacity": object.data.get("opacity"),
                "enabled": object.enabled,
            })
        })
        .collect();
    Ok(json!({
        "effects": effects,
        "count": effects.len(),
        "supported": {
            "adjustments": yanshi_render::ADJUSTMENT_NAMES,
            "filters": yanshi_render::FILTER_NAMES,
        },
        "filter_aliases": [{
            "name": "impasto",
            "alias_of": "relief",
            "note": "同 relief",
        }],
    }))
}
