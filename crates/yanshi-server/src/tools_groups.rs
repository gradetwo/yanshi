//! 实例联动、依赖图与分组变换工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn read_get_dependency_graph(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let state = document_state(ctx)?;
    if !state.objects.contains_key(object_id.as_str()) {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("对象 {object_id} 不存在")
        ));
    }
    let dependents = yanshi_render::dirty::dependents_of(&state, &object_id);
    let mut references: Vec<String> = Vec::new();
    let mut cursor = object_id.clone();
    for _ in 0..64 {
        let next = state
            .objects
            .get(&cursor)
            .and_then(|object| object.data.get("master_ref"))
            .and_then(|master_ref| master_ref.get("object_id"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        match next {
            Some(master) => {
                references.push(master.clone());
                cursor = master;
            }
            None => break,
        }
    }
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "dependents": dependents,
        "references": references,
    }))
}

pub(super) fn write_update_sync_policy(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    let policy = require_str(args, "policy")?;
    if policy != "all" && policy != "none" {
        bail_invalid!(
            "本片只支持 policy: all 或 none（收到 {policy}）—— partial 需要设计 9.3 的依赖图传播"
        );
    }
    {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(instance_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("实例 {instance_id} 不存在")
            ));
        };
        if object.object_type != yanshi_core::ObjectType::Instance {
            bail_invalid!("{instance_id} 不是实例");
        }
    }
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": instance_id, "key": "sync_policy", "value": policy}),
    )?;
    Ok(json!({"ok": true, "instance_id": instance_id, "policy": policy, "head": result.head_seq}))
}

pub(super) fn write_update_override(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(instance_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("实例 {instance_id} 不存在")
            ));
        };
        if object.object_type != yanshi_core::ObjectType::Instance {
            bail_invalid!("{instance_id} 不是实例");
        }
    }
    let value = match args.get("transform") {
        Some(transform) if !transform.is_null() => json!({ "transform": transform }),
        _ => json!(null),
    };
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": instance_id, "key": "override", "value": value}),
    )?;
    Ok(json!({"ok": true, "instance_id": instance_id, "override": value, "head": result.head_seq}))
}

pub(super) fn write_detach_instance(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    let new_id = args
        .get("object_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("detached_{}", yanshi_core::Ulid::new().encode()));
    let (layer_id, master_data, transform) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(instance_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("实例 {instance_id} 不存在")
            ));
        };
        if object.object_type != yanshi_core::ObjectType::Instance {
            bail_invalid!("{instance_id} 不是实例");
        }
        let layer_id = object.layer_id.clone();
        let master_id = object
            .data
            .get("master_ref")
            .and_then(|master_ref| master_ref.get("object_id"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err_detail!(InvalidArgument, "实例缺少 master_ref.object_id".to_owned())
            })?;
        let Some(master) = state.objects.get(master_id) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("master {master_id} 不存在，无法脱离")
            ));
        };
        if master.is_deleted() {
            return Err(err_detail!(
                PreconditionFailed,
                format!("master {master_id} 已被删除，无法脱离")
            ));
        }
        let local = object
            .data
            .get("master_ref")
            .and_then(|master_ref| master_ref.get("local_transform"))
            .map(transform_from_json)
            .unwrap_or(yanshi_core::Transform::IDENTITY);
        let composed = compose_transforms(
            &object.transform,
            &compose_transforms(&local, &master.transform),
        );
        (layer_id, master.data.clone(), composed)
    };
    let changeset = yanshi_core::Changeset::new_id();
    let previous_changeset = ctx.changeset.replace(changeset.clone());
    let created = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": new_id,
            "layer_id": layer_id,
            "type": master_data.get("type").cloned().unwrap_or(json!("shape")),
            "data": master_data,
            "transform": {"matrix": transform.matrix, "pivot": transform.pivot},
        }),
    );
    let removed = created
        .as_ref()
        .ok()
        .map(|_| ctx.commit(AtomKind::Tombstone, json!({ "object_id": instance_id })));
    ctx.changeset = previous_changeset;
    let created = created?;
    let removed = removed.expect("创建成功后才提交 tombstone")?;
    Ok(json!({
        "ok": true,
        "detached_id": new_id,
        "removed_instance": instance_id,
        "changeset_id": changeset,
        "head": removed.head_seq,
        "created_head": created.head_seq,
    }))
}

pub(super) fn write_link_to_master(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    let master_id = require_str(args, "master_id")?;
    {
        let state = document_state(ctx)?;
        let Some(instance) = state.objects.get(instance_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("实例 {instance_id} 不存在")
            ));
        };
        if instance.object_type != yanshi_core::ObjectType::Instance {
            bail_invalid!("{instance_id} 不是实例");
        }
        if !state.objects.contains_key(master_id.as_str()) {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("master {master_id} 不存在")
            ));
        }
    }
    let local_transform = {
        let state = document_state(ctx)?;
        state
            .objects
            .get(instance_id.as_str())
            .and_then(|object| object.data.get("master_ref"))
            .and_then(|master_ref| master_ref.get("local_transform"))
            .cloned()
            .unwrap_or_else(
                || json!({"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "pivot": [0.0, 0.0]}),
            )
    };
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({
            "object_id": instance_id,
            "key": "master_ref",
            "value": {"object_id": master_id, "local_transform": local_transform},
        }),
    )?;
    Ok(
        json!({"ok": true, "instance_id": instance_id, "master_id": master_id, "head": result.head_seq}),
    )
}

pub(super) fn read_get_resolved_state(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let (object_type, master_id, local_transform) = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {object_id} 不存在")
            ));
        };
        (
            object.object_type,
            object
                .data
                .get("master_ref")
                .and_then(|master_ref| master_ref.get("object_id"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            object
                .data
                .get("master_ref")
                .and_then(|master_ref| master_ref.get("local_transform"))
                .cloned(),
        )
    };
    let bbox = {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {object_id} 不存在")
            ));
        };
        yanshi_render::object::object_bbox_in(&state, object)
    };
    Ok(json!({
        "ok": true,
        "object_id": object_id,
        "type": format!("{object_type:?}").to_lowercase(),
        "is_instance": object_type == yanshi_core::ObjectType::Instance,
        "master_id": master_id,
        "local_transform": local_transform,
        "bbox": bbox.map(|bbox| json!([bbox.x, bbox.y, bbox.w, bbox.h])),
    }))
}

fn transform_from_json(value: &Value) -> yanshi_core::Transform {
    let mut transform = yanshi_core::Transform::IDENTITY;
    if let Some(matrix) = value.get("matrix").and_then(Value::as_array) {
        if matrix.len() == 6 {
            for (slot, item) in transform.matrix.iter_mut().zip(matrix) {
                *slot = item.as_f64().unwrap_or(0.0);
            }
        }
    }
    if let Some(pivot) = value.get("pivot").and_then(Value::as_array) {
        if pivot.len() == 2 {
            transform.pivot = [
                pivot[0].as_f64().unwrap_or(0.0),
                pivot[1].as_f64().unwrap_or(0.0),
            ];
        }
    }
    transform
}

pub(super) fn compose_transforms(
    outer: &yanshi_core::Transform,
    inner: &yanshi_core::Transform,
) -> yanshi_core::Transform {
    let a = outer.flatten();
    let b = inner.flatten();
    let mut matrix = [0.0f64; 6];
    matrix[0] = a[0] * b[0] + a[2] * b[1];
    matrix[1] = a[1] * b[0] + a[3] * b[1];
    matrix[2] = a[0] * b[2] + a[2] * b[3];
    matrix[3] = a[1] * b[2] + a[3] * b[3];
    matrix[4] = a[0] * b[4] + a[2] * b[5] + a[4];
    matrix[5] = a[1] * b[4] + a[3] * b[5] + a[5];
    yanshi_core::Transform {
        matrix,
        pivot: [0.0, 0.0],
    }
}

pub(super) fn write_create_instance(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let instance_id = require_str(args, "instance_id")?;
    let layer_id = require_str(args, "layer_id")?;
    let master_id = require_str(args, "master_id")?;
    if let Some(override_value) = args.get("override") {
        if !override_value.is_null() {
            return Err(err_detail!(
                InvalidArgument,
                "本片不支持 instance.override（需要设计 9.3 的缓存与依赖图传播）".to_owned()
            ));
        }
    }
    if let Some(policy) = args.get("sync_policy").and_then(Value::as_str) {
        if policy != "all" {
            bail_invalid!(
                "本片只支持 sync_policy: all（收到 {policy}）—— 需要设计 9.3 的依赖图传播"
            );
        }
    }
    {
        let state = document_state(ctx)?;
        if !state.objects.contains_key(master_id.as_str()) {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("master {master_id} 不存在")
            ));
        }
    }
    let local_transform = args
        .get("local_transform")
        .cloned()
        .unwrap_or_else(|| json!({"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "pivot": [0.0, 0.0]}));
    let result = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": instance_id,
            "layer_id": layer_id,
            "type": "instance",
            "data": {
                "master_ref": {"object_id": master_id, "local_transform": local_transform},
                "sync_policy": "all",
            },
        }),
    )?;
    Ok(
        json!({"ok": true, "instance_id": instance_id, "master_id": master_id, "head": result.head_seq}),
    )
}

pub(super) fn write_create_group(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    let layer_id = require_str(args, "layer_id")?;
    let members: Vec<String> = args
        .get("members")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    {
        let state = document_state(ctx)?;
        for member in &members {
            let Some(object) = state.objects.get(member) else {
                return Err(err_detail!(
                    ReferenceNotFound,
                    format!("组成员 {member} 不存在")
                ));
            };
            if object.object_type == yanshi_core::ObjectType::Group {
                bail_invalid!("本片不支持组嵌套（{member} 也是组）—— 需要设计 9.2 的派生解析");
            }
        }
    }
    let result = ctx.commit(
        AtomKind::CreateObject,
        json!({
            "object_id": group_id,
            "layer_id": layer_id,
            "type": "group",
            "data": {
                "members": members,
                "group_transform": {"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "pivot": [0.0, 0.0]},
            },
        }),
    )?;
    Ok(json!({"ok": true, "group_id": group_id, "members": members, "head": result.head_seq}))
}

pub(super) fn write_add_to_group(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    let object_id = require_str(args, "object_id")?;
    check_group_members(ctx, group_id.as_str())?;
    let mut members = group_members(ctx, group_id.as_str()).unwrap_or_default();
    {
        let state = document_state(ctx)?;
        let Some(object) = state.objects.get(object_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("对象 {object_id} 不存在")
            ));
        };
        if object.object_type == yanshi_core::ObjectType::Group {
            return Err(err_detail!(
                InvalidArgument,
                "本片不支持组嵌套（需要设计 9.2 的派生解析）".to_owned()
            ));
        }
    }
    if !members.iter().any(|member| member == &object_id) {
        members.push(object_id.to_owned());
    }
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": group_id, "key": "members", "value": members}),
    )?;
    Ok(json!({"ok": true, "group_id": group_id, "members": members, "head": result.head_seq}))
}

pub(super) fn write_remove_from_group(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    let object_id = require_str(args, "object_id")?;
    check_group_members(ctx, group_id.as_str())?;
    let mut members = group_members(ctx, group_id.as_str()).unwrap_or_default();
    members.retain(|member| member != &object_id);
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": group_id, "key": "members", "value": members}),
    )?;
    Ok(json!({"ok": true, "group_id": group_id, "members": members, "head": result.head_seq}))
}

pub(super) fn write_set_group_transform(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let group_id = require_str(args, "group_id")?;
    check_group_members(ctx, group_id.as_str())?;
    let delta = args.get("delta").cloned().unwrap_or(Value::Null);
    let (Some(dx), Some(dy)) = (
        delta.get("dx").and_then(Value::as_f64),
        delta.get("dy").and_then(Value::as_f64),
    ) else {
        return Err(err_detail!(InvalidArgument, "set_group_transform 需要 {delta: {dx, dy}}（本片只支持平移；一般仿射与嵌套组尚未实现）" .to_owned()));
    };
    let result = ctx.commit(
        AtomKind::SetProperty,
        json!({"object_id": group_id, "key": "group_transform", "value": {"dx": dx, "dy": dy}}),
    )?;
    Ok(
        json!({"ok": true, "group_id": group_id, "delta": {"dx": dx, "dy": dy}, "head": result.head_seq}),
    )
}

pub(super) fn normalize_dir(dx: f64, dy: f64) -> (f64, f64) {
    let length = (dx * dx + dy * dy).sqrt();
    if length <= 1e-12 {
        (0.0, 0.0)
    } else {
        (dx / length, dy / length)
    }
}

pub(super) fn point_xy(point: &Value) -> (f64, f64) {
    if let Some(pair) = point.as_array() {
        return (
            pair.first().and_then(Value::as_f64).unwrap_or(0.0),
            pair.get(1).and_then(Value::as_f64).unwrap_or(0.0),
        );
    }
    (
        point.get("x").and_then(Value::as_f64).unwrap_or(0.0),
        point.get("y").and_then(Value::as_f64).unwrap_or(0.0),
    )
}
