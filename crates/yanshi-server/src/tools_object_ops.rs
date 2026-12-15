//! 路径编辑、对象移动/删除、任务取消与图层混合/锁定工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn write_path_edit(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let op = require_str(args, "op")?;
    let object_id = require_str(args, "object_id")?;
    match op.as_str() {
        "reverse" | "close" => {}
        "join" | "merge" => {}
        "split" => {}
        "convert_to_shape" => {
            return write_convert_to_shape(ctx, args);
        }
        "boolean" => {
            return write_path_boolean(ctx, args);
        }
        "convert_to_path" => {
            return write_convert_to_path(ctx, args);
        }
        other => {
            bail_invalid!("未知的 path_edit 算子 {other}（已实现：reverse / close / join / merge / split / convert_to_path / convert_to_shape / boolean）");
        }
    }

    if op == "split" {
        return write_path_split(ctx, args);
    }

    let (object_type, mut points, data) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {object_id} 不存在")
            ));
        };
        match object.object_type {
            yanshi_core::ObjectType::Stroke => {
                let points: Vec<Value> = object
                    .data
                    .get("points")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                (object.object_type, points, object.data.clone())
            }
            yanshi_core::ObjectType::Path => {
                let nodes: Vec<Value> = object
                    .data
                    .get("nodes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                (object.object_type, nodes, object.data.clone())
            }
            _ => {
                return Err(err_detail!(
                    InvalidArgument,
                    format!("{object_id} 既不是笔迹也不是路径（path_edit 作用于它们的点/节点）")
                ))
            }
        }
    };
    let is_path = object_type == yanshi_core::ObjectType::Path;
    if points.is_empty() {
        return Err(err_detail!(
            InvalidArgument,
            if is_path {
                format!("{object_id} 没有 nodes")
            } else {
                format!("{object_id} 没有 points")
            }
        ));
    }

    match op.as_str() {
        "reverse" => {
            if is_path {
                points.reverse();
                for node in points.iter_mut() {
                    if let Some(map) = node.as_object_mut() {
                        let (incoming, outgoing) = (
                            map.get("in").cloned().unwrap_or(json!([0.0, 0.0])),
                            map.get("out").cloned().unwrap_or(json!([0.0, 0.0])),
                        );
                        map.insert("in".to_owned(), outgoing);
                        map.insert("out".to_owned(), incoming);
                    }
                }
            } else {
                points.reverse();
            }
            let mut data = data;
            let key = if is_path { "nodes" } else { "points" };
            data[key] = json!(points);
            let result = ctx.commit(
                AtomKind::Supersede,
                json!({"object_id": object_id, "data": data}),
            )?;
            let head = result.head_seq;
            return Ok(json!({"ok": true, "op": "reverse", "object_id": object_id,
                             "kind": if is_path { "path" } else { "stroke" },
                             "count": points.len(), "head": head}));
        }
        "close" => {
            if is_path {
                let already = data.get("closed").and_then(Value::as_bool).unwrap_or(false);
                if already {
                    return Ok(json!({"ok": true, "op": "close", "object_id": object_id,
                                     "kind": "path", "closed": true, "changed": false}));
                }
                let mut data = data;
                data["closed"] = json!(true);
                let result = ctx.commit(
                    AtomKind::Supersede,
                    json!({"object_id": object_id, "data": data}),
                )?;
                let head = result.head_seq;
                return Ok(json!({"ok": true, "op": "close", "object_id": object_id,
                                 "kind": "path", "closed": true, "changed": true, "head": head}));
            }
            let already = points.len() >= 2 && points.first() == points.last();
            if already {
                return Ok(json!({"ok": true, "op": "close", "object_id": object_id,
                                 "kind": "stroke", "closed": true, "changed": false}));
            }
            let first = points[0].clone();
            points.push(first);
            let mut data = data;
            data["points"] = json!(points);
            let result = ctx.commit(
                AtomKind::Supersede,
                json!({"object_id": object_id, "data": data}),
            )?;
            let head = result.head_seq;
            return Ok(json!({"ok": true, "op": "close", "object_id": object_id,
                             "kind": "stroke", "closed": true, "changed": true,
                             "count": points.len(), "head": head}));
        }
        _ => {}
    }

    let is_merge = op == "merge";
    let other_id = require_str(args, "other_id")?;
    if other_id == object_id {
        return Err(err_detail!(
            InvalidArgument,
            "join 的两个对象不能是同一个".to_owned()
        ));
    }
    let other_points: Vec<Value> = {
        let state = document_state(ctx)?;
        let Some(other) = state.objects.get(other_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {other_id} 不存在")
            ));
        };
        if other.object_type != object_type {
            bail_invalid!(
                "{other_id} 与 {object_id} 不是同一类对象（join 要求同类：笔迹接笔迹、路径接路径）"
            );
        }
        if !matches!(
            other.object_type,
            yanshi_core::ObjectType::Stroke | yanshi_core::ObjectType::Path
        ) {
            bail_invalid!("{other_id} 既不是笔迹也不是路径");
        }
        let key = if other.object_type == yanshi_core::ObjectType::Path {
            "nodes"
        } else {
            "points"
        };
        other
            .data
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    if other_points.is_empty() {
        bail_invalid!("{other_id} 没有 points");
    }
    let mut other_nodes = other_points;
    let deduped = {
        let same_point = match (points.last(), other_nodes.first()) {
            (Some(last), Some(first)) => {
                let (ax, ay) = if is_path {
                    node_xy(last)
                } else {
                    point_xy(last)
                };
                let (bx, by) = if is_path {
                    node_xy(first)
                } else {
                    point_xy(first)
                };
                (ax - bx).abs() <= 1e-6 && (ay - by).abs() <= 1e-6
            }
            _ => false,
        };
        if same_point && other_nodes.len() > 1 {
            other_nodes.remove(0);
            true
        } else {
            false
        }
    };
    let joined = points.len() + other_nodes.len();
    let seam = points.len();
    points.extend(other_nodes);
    if is_merge {
        if !is_path {
            return Err(err_detail!(
                InvalidArgument,
                "merge 只作用于路径（笔迹没有控制柄，接缝无从平滑；请用 join）".to_owned()
            ));
        }
        let (sx, sy) = node_xy(&points[seam - 1]);
        let (nx, ny) = node_xy(&points[seam]);
        let chord = ((nx - sx).powi(2) + (ny - sy).powi(2)).sqrt();
        let scale = chord / 3.0;
        let (px, py) = if seam >= 2 {
            node_xy(&points[seam - 2])
        } else {
            (sx - (nx - sx), sy - (ny - sy))
        };
        let (qx, qy) = if seam + 1 < points.len() {
            node_xy(&points[seam + 1])
        } else {
            (nx + (nx - sx), ny + (ny - sy))
        };
        let incoming = normalize_dir(sx - px, sy - py);
        let outgoing = normalize_dir(qx - nx, qy - ny);
        if let Some(map) = points[seam - 1].as_object_mut() {
            map.insert(
                "out".to_owned(),
                json!([incoming.0 * scale, incoming.1 * scale]),
            );
        }
        if let Some(map) = points[seam].as_object_mut() {
            map.insert(
                "in".to_owned(),
                json!([-outgoing.0 * scale, -outgoing.1 * scale]),
            );
        }
    }
    let mut data = data;
    let key = if is_path { "nodes" } else { "points" };
    data[key] = json!(points);
    let changeset = yanshi_core::Changeset::new_id();
    let previous_changeset = ctx.changeset.replace(changeset.clone());
    let updated = ctx.commit(
        AtomKind::Supersede,
        json!({"object_id": object_id, "data": data}),
    );
    let removed = updated
        .as_ref()
        .ok()
        .map(|_| ctx.commit(AtomKind::Tombstone, json!({ "object_id": other_id })));
    ctx.changeset = previous_changeset;
    let updated = updated?;
    let removed = removed.expect("接上成功后才 tombstone 第二条")?;
    Ok(
        json!({"ok": true, "op": op, "object_id": object_id, "joined_from": other_id,
              "points": joined, "seam_deduplicated": deduped, "changeset_id": changeset,
              "head": updated.head_seq.max(removed.head_seq)}),
    )
}

pub(super) fn write_move_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let mut payload = json!({ "object_id": object_id });
    if let Some(delta) = args.get("delta") {
        let dx = delta.get("dx").and_then(Value::as_f64).unwrap_or(0.0);
        let dy = delta.get("dy").and_then(Value::as_f64).unwrap_or(0.0);
        payload["delta"] = json!({"dx": dx, "dy": dy});
        let (dx, dy) = (
            delta.get("dx").and_then(Value::as_f64).unwrap_or(0.0),
            delta.get("dy").and_then(Value::as_f64).unwrap_or(0.0),
        );
        payload["transform"] = json!({"matrix": [1.0, 0.0, 0.0, 1.0, dx, dy], "pivot": [0.0, 0.0]});
    }
    if let Some(transform) = args.get("transform") {
        payload["transform"] = transform.clone();
    }
    if payload.get("transform").is_none() {
        return Err(err_detail!(
            InvalidArgument,
            "move_object 需要 delta 或 transform"
        ));
    }
    let result = ctx.commit(AtomKind::Move, payload)?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn write_tombstone(ctx: &mut ToolContext<'_>, args: &Value, key: &str) -> Result<Value> {
    let id = require_str(args, key)?;
    let result = ctx.commit(AtomKind::Tombstone, json!({ key: id }))?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn write_history_atom(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    kind: AtomKind,
    key: &str,
) -> Result<Value> {
    let target = require_str(args, key)?;
    if kind == AtomKind::Revert {
        guard_revert_missing_historical_blob(ctx, &target)?;
    }
    let result = ctx.commit(kind, json!({ "target": target }))?;
    let region = region_of(&result);
    let mut receipt = finish_mutation(ctx, &result, region)?;
    if kind == AtomKind::Revert {
        if let Some((bake_seq, note)) = bake_fold_note_for_revert(ctx, &target) {
            receipt["bake_folded"] = json!(true);
            receipt["bake_atom_seq"] = json!(bake_seq);
            receipt["bake_note"] = json!(note);
        }
    }
    Ok(receipt)
}

pub(super) fn write_cancel_job(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let job_id = require_str(args, "job_id")?;
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let status = document.jobs_mut().cancel(&job_id, ctx.now)?;
    Ok(json!({"job_id": job_id, "status": status}))
}

pub(super) fn read_get_inflight(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let registry = ctx.workspace.inflight();
    let wanted = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &wanted)?;
    let inflight = if wanted == "*" {
        registry.list()
    } else {
        registry.status(&wanted).into_iter().collect()
    };
    Ok(json!({
        "ok": true,
        "doc_id": wanted,
        "inflight": inflight,
        "count": inflight.len(),
        "begun": registry.begun(),
        "rejected": registry.rejected(),
        "cancel_requests": registry.cancel_requests(),
    }))
}

pub(super) fn write_cancel_operation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    if !ctx.role.can_edit() {
        return Err(err_detail!(
            PermissionDenied,
            format!(
                "该 token 的角色是 {} ⇒ 不允许取消别人的操作（读类查询不受限）",
                ctx.role.as_str()
            )
        ));
    }
    let wanted = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &wanted)?;
    let info = match ctx.inflight_op() {
        Some(op) if op.doc_id() == wanted => {
            op.request_cancel();
            Some(op.info(yanshi_core::now_ms()))
        }
        _ => ctx.workspace.inflight().request_cancel(&wanted),
    };
    let cancelled = info.is_some();
    Ok(json!({
        "ok": true,
        "doc_id": wanted,
        "cancelled": cancelled,
        "inflight": info,
        "note": if cancelled {
            "取消请求已受理：它是**协作式**的 ⇒ 操作会在下一个安全点停手（不再提交新的原子；batch 会整体回滚）"
        } else {
            "该文档上当前没有在飞的变更操作 ⇒ 无需取消"
        },
    }))
}

pub(super) fn load_brush_json(ctx: &ToolContext<'_>, brush_name: &str) -> Result<(String, Value)> {
    let (name, _brush) = load_brush(ctx.workspace, brush_name)?;
    let source = ctx.workspace.resolve_asset("brush", &name)?;
    let text = std::fs::read_to_string(&source).map_err(|error| {
        err_detail!(
            ReferenceNotFound,
            format!("读不到笔刷 {}：{error}", source.display())
        )
    })?;
    let data: Value = serde_json::from_str(&text).map_err(|error| {
        err_detail!(
            InvalidArgument,
            format!("{name} 不是合法的 .myb JSON：{error}")
        )
    })?;
    Ok((name, data))
}

pub(super) fn persist_brush_json(
    ctx: &mut ToolContext<'_>,
    name: &str,
    data: &Value,
) -> Result<Value> {
    let bytes = serde_json::to_vec_pretty(data).map_err(|error| {
        err_detail!(
            PreconditionFailed,
            format!("{name} 的笔刷 JSON 序列化失败 ⇒ 未写入任何字节：{error}")
        )
    })?;
    write_import_asset(
        ctx,
        &json!({
            "kind": "brush",
            "name": name,
            "data_base64": crate::base64::encode(&bytes),
            "overwrite": true,
        }),
    )
}

pub(super) fn write_set_layer_blend(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let mode = require_str(args, "mode")?;
    const ALLOWED: [&str; yanshi_render::blend::BlendMode::NAMES.len()] =
        yanshi_render::blend::BlendMode::NAMES;
    let lowered = mode.to_ascii_lowercase();
    if !ALLOWED.contains(&lowered.as_str()) {
        bail_invalid!("未知混合模式 {mode} ⇒ 可用：{}", ALLOWED.join(" / "));
    }
    let applied = write_set_property(
        ctx,
        &json!({"layer_id": layer_id, "key": "blend_mode", "value": lowered}),
    )?;
    Ok(json!({
        "ok": true,
        "layer_id": layer_id,
        "mode": lowered,
        "applied": applied,
        "hint": "normal 是缺省 ✓ ⇒ 不设它就是老行为（逐字节不变）✓",
    }))
}

pub(super) fn write_set_property(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let key = require_str(args, "key")?;
    let value = args.get("value").cloned().unwrap_or(Value::Null);
    let object_id = optional_str(args, "object_id");
    let layer_id = optional_str(args, "layer_id");
    let is_layer = layer_id.is_some();
    if object_id.is_none() && layer_id.is_none() {
        return Err(err_detail!(
            InvalidArgument,
            "set_property 需要 object_id 或 layer_id"
        ));
    }
    let mut payload = json!({"key": key, "value": value});
    if let Some(object_id) = object_id {
        payload["object_id"] = json!(object_id);
    }
    if let Some(layer_id) = layer_id {
        payload["layer_id"] = json!(layer_id);
    }
    let result = ctx.commit(AtomKind::SetProperty, payload)?;
    let region = region_of(&result);
    let mut value = finish_mutation(ctx, &result, region)?;
    if is_layer && key == "background" {
        let note = "图层 set_property 的 background 未生效：图层没有 background 字段，\
            该值只存进图层 metadata，文档底色与渲染像素均未变；改底色目前没有合法入口，\
            不要以本次 ok:true 判断底色已改";
        push_warning(&mut value, note);
    }
    Ok(value)
}

pub(super) fn write_lock_layer(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    locked: bool,
) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"layer_id": layer_id, "key": "locked", "value": locked}),
    )?;
    finish_mutation(ctx, &result, None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EffectKind {
    /// 调整对象（`data.adjustment_type`）。
    Adjustment,
    /// 滤镜对象（`data.filter_name`）。
    Filter,
}

impl EffectKind {
    /// 对象类型名（5.1 `type` 字段）。
    pub(super) const fn object_type(self) -> &'static str {
        match self {
            Self::Adjustment => "adjustment",
            Self::Filter => "filter",
        }
    }

    /// 内核支持的名字（单一来源：`yanshi_render`）。
    pub(super) fn supported(self) -> &'static [&'static str] {
        match self {
            Self::Adjustment => &yanshi_render::ADJUSTMENT_NAMES,
            Self::Filter => &yanshi_render::FILTER_NAMES,
        }
    }

    /// 参数键名（`adjustment_type` / `filter_name`）。
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Adjustment => "adjustment_type",
            Self::Filter => "filter_name",
        }
    }
}

pub(super) fn parse_cube_lut(text: &str) -> Result<(u32, Vec<f32>)> {
    let err = |detail: String| err_detail!(InvalidArgument, detail);
    let mut size: Option<u32> = None;
    let mut domain_min: Option<[f32; 3]> = None;
    let mut domain_max: Option<[f32; 3]> = None;
    let mut table: Vec<f32> = Vec::new();
    for (line_number, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let keyword = words.next().unwrap_or_default();
        match keyword {
            "TITLE" => {}
            "LUT_3D_SIZE" => {
                let count: u32 = words
                    .next()
                    .and_then(|word| word.parse().ok())
                    .ok_or_else(|| err(format!("第 {line_number} 行 LUT_3D_SIZE 后面不是数字")))?;
                if size.replace(count).is_some() {
                    return Err(err("出现两次 LUT_3D_SIZE".to_owned()));
                }
            }
            "LUT_1D_SIZE" | "LUT_1D_INPUT_RANGE" => {
                return Err(err("只支持 3D LUT（.cube 里的 1D 部分不支持）".to_owned()));
            }
            "DOMAIN_MIN" | "DOMAIN_MAX" => {
                let triple: Option<[f32; 3]> = (|| {
                    let mut values = [0.0f32; 3];
                    for slot in values.iter_mut() {
                        *slot = words.next()?.parse().ok()?;
                    }
                    Some(values)
                })();
                let triple = triple.ok_or_else(|| {
                    err(format!("第 {line_number} 行 {keyword} 后面不是三个数字"))
                })?;
                if keyword == "DOMAIN_MIN" {
                    domain_min = Some(triple);
                } else {
                    domain_max = Some(triple);
                }
            }
            _ => {
                let Some(size) = size else {
                    return Err(err(format!(
                        "第 {line_number} 行数据出现在 LUT_3D_SIZE 之前"
                    )));
                };
                let triple: Option<[f32; 3]> = (|| {
                    let mut values = [0.0f32; 3];
                    values[0] = keyword.parse().ok()?;
                    for slot in values.iter_mut().skip(1) {
                        *slot = words.next()?.parse().ok()?;
                    }
                    if words.next().is_some() {
                        return None;
                    }
                    Some(values)
                })();
                let triple = triple
                    .ok_or_else(|| err(format!("第 {line_number} 行不是 `r g b` 三个数字")))?;
                for value in triple {
                    if !(0.0..=1.0).contains(&value) {
                        return Err(err(format!(
                            "第 {line_number} 行 LUT 值必须在 [0,1] 内，得到 {value}"
                        )));
                    }
                }
                if table.len() >= size as usize * size as usize * size as usize * 3 {
                    return Err(err("数据行数超过 LUT_3D_SIZE³".to_owned()));
                }
                table.extend_from_slice(&triple);
            }
        }
    }
    let Some(size) = size else {
        return Err(err("缺少 LUT_3D_SIZE".to_owned()));
    };
    let expected = size as usize * size as usize * size as usize * 3;
    if table.len() != expected {
        return Err(err(format!(
            "数据行数 {} 与 LUT_3D_SIZE³={} 不符（缺 {} 个分量）",
            table.len() / 3,
            size as usize * size as usize * size as usize,
            expected - table.len()
        )));
    }
    if let Some(min) = domain_min {
        if min != [0.0, 0.0, 0.0] {
            return Err(err(format!("DOMAIN_MIN 必须为 0 0 0，得到 {min:?}")));
        }
    }
    if let Some(max) = domain_max {
        if max != [1.0, 1.0, 1.0] {
            return Err(err(format!("DOMAIN_MAX 必须为 1 1 1，得到 {max:?}")));
        }
    }
    Ok((size, table))
}

pub(super) fn resolve_lut_path(
    name: &str,
    params: &mut serde_json::Map<String, Value>,
    root: Option<&std::path::Path>,
) -> Result<()> {
    if name != "color_lut" {
        return Ok(());
    }
    let Some(path) = params
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return Ok(());
    };
    if let Some(scheme) = crate::file_source::url_scheme(&path) {
        return Err(YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail(format!(
                "path 的 scheme 不支持：{scheme}://（本地文件请直接给路径，不要用 file://）"
            )),
        ));
    }
    let (bytes, _resolved) = crate::file_source::resolve_local_path(
        &path,
        root,
        crate::file_source::max_upload_bytes(),
    )?;
    let text = String::from_utf8(bytes).map_err(|_| {
        err_detail!(
            InvalidArgument,
            format!("color_lut 的 path 不是 UTF-8 文本：{path}")
        )
    })?;
    let (size, table) = parse_cube_lut(&text)?;
    if size > 64 {
        bail_invalid!("color_lut 的 LUT_3D_SIZE 不能超过 64，得到 {size}");
    }
    params.insert("size".to_owned(), json!(size));
    params.insert(
        "table".to_owned(),
        Value::Array(table.iter().map(|value| json!(value)).collect()),
    );
    Ok(())
}

pub(super) fn relief_alpha_constant_detail(
    ctx: &mut ToolContext<'_>,
    object_id: &str,
) -> Option<String> {
    let state = document_state(ctx).ok()?;
    let object = state.objects.get(object_id)?;
    if object.object_type != ObjectType::Filter {
        return None;
    }
    let name = object
        .data
        .get("filter_name")
        .and_then(Value::as_str)?
        .to_owned();
    if !matches!(name.as_str(), "relief" | "emboss" | "impasto") {
        return None;
    }
    let params = object
        .data
        .get("params")
        .cloned()
        .unwrap_or_else(|| json!({}));
    match params.get("height_source").and_then(Value::as_str) {
        None | Some("alpha") => {}
        _ => return None,
    }
    let opacity = object
        .data
        .get("opacity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    if opacity <= 0.0 {
        return None;
    }
    let strength = params
        .get("strength")
        .and_then(Value::as_f64)
        .unwrap_or(0.6);
    if strength <= 0.0 {
        return None;
    }
    let layer_id = object.layer_id.clone();
    let filter_key = (object.z_index, object.seq, object.id.clone());
    let mut keep = std::collections::BTreeSet::new();
    for before in state.objects_in_layer(&layer_id) {
        let key = (before.z_index, before.seq, before.id.clone());
        if key < filter_key {
            keep.insert(before.id.clone());
        }
    }
    let bbox = Bbox::new(0.0, 0.0, state.width as f64, state.height as f64);
    let document = ctx.workspace.document_mut(&ctx.doc_id).ok()?;
    let alpha = document
        .below_objects_alpha_constant(bbox, &layer_id, &keep)
        .ok()??;
    let source_note = if params.get("height_source").is_some() {
        "height_source=alpha（显式）"
    } else {
        "height_source 缺省（=alpha）"
    };
    Some(format!(
        "{name}（{source_note}）当前下方内容的 alpha 恒为 {alpha:.3}：高度取 alpha 时高度场无梯度，relief 不产生任何效果；改用 height_source=luminance（高度取 RGB 亮度）即可在全不透明层上见效"
    ))
}

pub(super) fn push_top_warning(
    response: &mut Value,
    result: &CommitResult,
    kind: &str,
    detail: String,
) {
    let warning = json!({
        "atom_id": result.atom_id,
        "seq": result.seq,
        "kind": kind,
        "detail": detail,
    });
    match response.get_mut("warnings").and_then(Value::as_array_mut) {
        Some(list) => list.push(warning),
        None => response["warnings"] = json!([warning]),
    }
}
