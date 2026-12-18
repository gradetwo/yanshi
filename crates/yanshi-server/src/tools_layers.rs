//! 图层增删改、复制与层级重排工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) const MAX_LAYERS_PER_DOC: usize = 256;

pub(super) fn write_create_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = optional_str(args, "layer_id")
        .unwrap_or_else(|| format!("layer_{}", yanshi_core::Ulid::new().encode()));
    let mut payload = json!({
        "layer_id": layer_id,
        "name": optional_str(args, "name").unwrap_or_else(|| {
            let tail = layer_id.get(layer_id.len().saturating_sub(4)..).unwrap_or("");
            if tail.is_empty() {
                "图层".to_string()
            } else {
                format!("图层 {tail}")
            }
        }),
    });
    let map_kind = |kind: &str| -> Result<&'static str> {
        match kind {
            "raster" => Ok("raster"),
            "vector" => Ok("vector"),
            other => Err(err_detail!(
                InvalidArgument,
                format!("kind=「{other}」不认识：只收 raster / vector（图层组与蒙版请用 type ✓）")
            )),
        }
    };
    let layer_type = match (optional_str(args, "kind"), optional_str(args, "type")) {
        (Some(kind), Some(explicit)) => {
            let mapped = map_kind(&kind)?;
            if mapped != explicit {
                bail_invalid!("kind=「{kind}」与 type=「{explicit}」不一致 ⇒ 说清你要哪种图层");
            }
            Some(mapped.to_owned())
        }
        (Some(kind), None) => Some(map_kind(&kind)?.to_owned()),
        (None, Some(explicit)) => {
            if !matches!(
                explicit.as_str(),
                "raster" | "vector" | "layer_group" | "mask"
            ) {
                bail_invalid!(
                    "type=「{explicit}」不认识：只收 raster / vector / layer_group / mask"
                );
            }
            Some(explicit)
        }
        (None, None) => None,
    };
    if let Some(ref layer_type) = layer_type {
        payload["type"] = json!(layer_type);
    }
    if let Some(value) = optional_str(args, "parent_id") {
        payload["parent_id"] = json!(value);
    }
    if let Some(z_index) = args.get("z_index").and_then(Value::as_i64) {
        payload["z_index"] = json!(z_index);
    }
    let mut metadata_map = match args.get("metadata") {
        Some(value) if !value.is_null() => value
            .as_object()
            .ok_or_else(|| {
                err_detail!(
                    InvalidArgument,
                    "metadata 必须是对象（例如 {\"name_recipe\": {...}}）"
                )
            })?
            .clone(),
        _ => serde_json::Map::new(),
    };
    if let Some(paper_raw) = optional_str(args, "paper_type") {
        let parsed = PaperType::parse(&paper_raw)?;
        metadata_map.insert("paper_type".to_owned(), json!(parsed.as_str()));
    }
    let fill_with_background = optional_bool(args, "fill_with_background").unwrap_or(false);
    let init_color_opt = args.get("init_color").filter(|v| !v.is_null()).cloned();
    let paper_substrate_opt = optional_str(args, "paper_substrate");
    if let Some(ref sub) = paper_substrate_opt {
        metadata_map.insert("paper_substrate".to_owned(), json!(sub));
        if !metadata_map.contains_key("paper_type") {
            let auto_pt = match sub.trim().to_ascii_lowercase().as_str() {
                "xuan_sized_silk" | "silk_weave" | "silk" | "熟宣矾绢" | "矾绢" | "绢本"
                | "cold_gold" | "冷金笺" => "xuan_sized",
                "antique_tea"
                | "仿古茶染"
                | "仿古宣"
                | "茶染纸"
                | "antique_hemp_laid"
                | "古麻硬黄帘纹纸"
                | "硬黄纸"
                | "古麻纸"
                | "帘纹纸"
                | "gold_fleck"
                | "gold_fleck_xuan"
                | "洒金宣"
                | "洒金" => "xuan_semi",
                _ => "xuan_raw",
            };
            metadata_map.insert("paper_type".to_owned(), json!(auto_pt));
        }
    }
    if fill_with_background || init_color_opt.is_some() || paper_substrate_opt.is_some() {
        metadata_map.insert("initialized_fill".to_owned(), json!(true));
    }
    if !metadata_map.is_empty() {
        payload["metadata"] = Value::Object(metadata_map);
    }
    let if_exists = optional_str(args, "if_exists").unwrap_or_default();
    if if_exists == "reuse" {
        let existing = ctx.workspace.document(&ctx.doc_id).and_then(|document| {
            let state = document.state();
            state
                .layers
                .get(&layer_id)
                .map(|layer| (layer.name.clone(), state.layer_alive(&layer_id)))
        });
        if let Some(name) = existing.filter(|(_, alive)| *alive).map(|(name, _)| name) {
            return Ok(json!({
                "ok": true,
                "reused": true,
                "layer_id": layer_id,
                "name": name,
                "detail": format!(
                    "图层 {layer_id} 已存在 ⇒ 按 if_exists=reuse **复用**它 ✓（没有新建、也没有报错 ✓）"
                ),
            }));
        }
    }
    let alive_layers = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| {
            let state = document.state();
            state
                .layers
                .values()
                .filter(|layer| !layer.is_deleted())
                .count()
        })
        .unwrap_or(0);
    if alive_layers >= MAX_LAYERS_PER_DOC {
        return Err(err_detail!(PreconditionFailed, format!("文档 {} 已有 {alive_layers} 个存活图层（上限 {MAX_LAYERS_PER_DOC}）⇒ 先删掉不用的图层再建 ✓", ctx.doc_id)));
    }
    let result = ctx.commit(AtomKind::CreateLayer, payload)?;
    let region = region_of(&result);
    let mut value = finish_mutation(ctx, &result, region)?;
    value["layer_id"] = json!(layer_id);
    value["layer_type"] = json!(layer_type.as_deref().unwrap_or("raster"));

    // P1-1: fill_with_background / init_color — 建层时直接以文档底色或指定色铺底，
    // 消除空白透明层 (alpha=0) 混色白边与溢色，且不污染笔刷 stroke_log。
    let effective_type = layer_type.as_deref().unwrap_or("raster");
    if let Some(ref sub) = paper_substrate_opt {
        if effective_type == "raster" {
            let (doc_w, doc_h, doc_bg) = ctx
                .workspace
                .document(&ctx.doc_id)
                .map(|doc| {
                    let s = doc.state();
                    (s.width, s.height, s.background.clone())
                })
                .unwrap_or((0, 0, Value::Null));
            if doc_w > 0 && doc_h > 0 {
                let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(2026);
                let base_color_val = init_color_opt.as_ref().or(if fill_with_background {
                    Some(&doc_bg)
                } else {
                    None
                });
                let base_rgb_opt = base_color_val.and_then(|v| {
                    if let Some(hex) = v.as_str() {
                        let h = hex.trim().trim_start_matches('#');
                        if h.len() >= 6 {
                            let r = u8::from_str_radix(&h[0..2], 16).ok()?;
                            let g = u8::from_str_radix(&h[2..4], 16).ok()?;
                            let b = u8::from_str_radix(&h[4..6], 16).ok()?;
                            return Some([f64::from(r), f64::from(g), f64::from(b)]);
                        }
                    } else if let Some(obj) = v.as_object() {
                        let r = obj.get("r").and_then(Value::as_f64)?;
                        let g = obj.get("g").and_then(Value::as_f64)?;
                        let b = obj.get("b").and_then(Value::as_f64)?;
                        let scale = if r <= 1.0
                            && g <= 1.0
                            && b <= 1.0
                            && (r > 0.0 || g > 0.0 || b > 0.0)
                        {
                            255.0
                        } else {
                            1.0
                        };
                        return Some([
                            (r * scale).clamp(0.0, 255.0),
                            (g * scale).clamp(0.0, 255.0),
                            (b * scale).clamp(0.0, 255.0),
                        ]);
                    } else if let Some(arr) = v.as_array() {
                        if arr.len() >= 3 {
                            let r = arr[0].as_f64()?;
                            let g = arr[1].as_f64()?;
                            let b = arr[2].as_f64()?;
                            let scale = if r <= 1.0
                                && g <= 1.0
                                && b <= 1.0
                                && (r > 0.0 || g > 0.0 || b > 0.0)
                            {
                                255.0
                            } else {
                                1.0
                            };
                            return Some([
                                (r * scale).clamp(0.0, 255.0),
                                (g * scale).clamp(0.0, 255.0),
                                (b * scale).clamp(0.0, 255.0),
                            ]);
                        }
                    }
                    None
                });
                let patina_strength = args
                    .get("patina_strength")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.35)
                    .clamp(0.0, 1.0);
                let (auto_pt, paper_rgba) = generate_chinese_paper_substrate_rgba_full(
                    sub,
                    doc_w,
                    doc_h,
                    seed,
                    base_rgb_opt,
                    patina_strength,
                )?;
                let blob = ctx.workspace.store().put(&paper_rgba)?;
                let import_args = json!({
                    "source": {"kind": "paper_substrate", "substrate": sub, "seed": seed},
                    "layer_id": layer_id,
                    "bitmap": {
                        "blob_hash": blob.to_string(),
                        "size": paper_rgba.len(),
                        "mime_type": "image/x-yanshi-raw",
                    },
                    "region": {"x": 0, "y": 0, "w": doc_w, "h": doc_h},
                    "preview": false,
                    "wait_for_render": false,
                });
                let _ = write_import_image(ctx, &import_args)?;
                value["filled_initial"] = json!(true);
                value["paper_substrate"] = json!(sub);
                value["paper_type"] = json!(auto_pt);
            }
        }
    } else if (fill_with_background || init_color_opt.is_some()) && effective_type == "raster" {
        let (doc_w, doc_h, doc_bg) = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|doc| {
                let s = doc.state();
                (s.width, s.height, s.background.clone())
            })
            .unwrap_or((0, 0, Value::Null));
        let resolved_color = init_color_opt.unwrap_or_else(|| {
            if doc_bg.is_object() || doc_bg.is_string() || doc_bg.is_array() {
                doc_bg
            } else {
                json!({"r": 255, "g": 255, "b": 255, "a": 255})
            }
        });
        if doc_w > 0 && doc_h > 0 {
            let fill_args = json!({
                "layer_id": layer_id,
                "shape": {"type": "rect", "x": 0, "y": 0, "w": doc_w, "h": doc_h},
                "color": resolved_color,
                "preview": false,
                "wait_for_render": false,
            });
            let _ = write_fill_region(ctx, &fill_args)?;
            value["filled_initial"] = json!(true);
        }
    }
    Ok(value)
}

pub(super) const LAYER_PATCH_KEYS: [&str; 14] = [
    "name",
    "visible",
    "opacity",
    "blend_mode",
    "locked",
    "alpha_lock",
    "clipping_mask",
    "mask_id",
    META_AUTO_BAKE,
    META_ALLOW_AUTO_RASTERIZE,
    META_ALLOW_AUTO_CLIP,
    META_ALLOW_AUTO_FLATTEN,
    "z_index",
    "parent_id",
];

pub(super) fn write_update_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let patch = require_object(args, "patch")?.clone();
    let patch = patch.as_object().ok_or_else(|| missing("patch"))?;
    if let Some(value) = patch.get("blend_mode") {
        let name = value.as_str().ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!(
                    "blend_mode 必须是字符串 ⇒ 可用：{}",
                    yanshi_render::blend::BlendMode::NAMES.join(" / ")
                )
            )
        })?;
        if yanshi_render::blend::BlendMode::parse(name).is_none() {
            bail_invalid!(
                "不支持的混合模式 {name} ⇒ 可用：{}",
                yanshi_render::blend::BlendMode::NAMES.join(" / ")
            );
        }
    }
    if let Some(value) = patch.get("parent_id") {
        if !value.is_null() {
            let parent = value.as_str().ok_or_else(|| {
                err_detail!(
                    InvalidArgument,
                    "parent_id 必须是字符串（图层组 id）或 null（移出组）"
                )
            })?;
            let state = document_state(ctx)?;
            let target = state
                .layers
                .get(parent)
                .filter(|l| !l.is_deleted())
                .ok_or_else(|| {
                    err_detail!(ReferenceNotFound, format!("父图层组 {parent} 不存在"))
                })?;
            if target.layer_type != yanshi_core::LayerType::LayerGroup {
                bail_invalid!(
                    "{parent} 的类型是 {:?} ⇒ parent_id 只能指向 layer_group",
                    target.layer_type
                );
            }
            if parent == layer_id {
                return Err(err_detail!(InvalidArgument, "图层不能以自己为父"));
            }
            let mut cursor = target.parent_id.clone();
            let mut hops = 0;
            while let Some(up) = cursor {
                if up == layer_id {
                    bail_invalid!("{parent} 已经在 {layer_id} 里面 ⇒ 会成环");
                }
                hops += 1;
                if hops > 64 {
                    break;
                }
                cursor = state.layers.get(&up).and_then(|l| l.parent_id.clone());
            }
        }
    }
    if let Some(value) = patch.get("mask_id") {
        if !value.is_null() {
            guard_mask_link_not_flatten_baked(ctx, &layer_id)?;
        }
    }
    for key in [
        META_AUTO_BAKE,
        META_ALLOW_AUTO_RASTERIZE,
        META_ALLOW_AUTO_CLIP,
        META_ALLOW_AUTO_FLATTEN,
    ] {
        if let Some(value) = patch.get(key) {
            if value.as_bool().is_none() {
                bail_invalid!("{key} 必须是布尔（auto-bake 层开关与预授权只接受 true/false）");
            }
        }
    }
    let mut atoms = Vec::new();
    for key in LAYER_PATCH_KEYS {
        if let Some(value) = patch.get(key) {
            atoms.push(Atom::new(
                AtomKind::SetProperty,
                ctx.actor.clone(),
                ctx.session.clone(),
                json!({"layer_id": layer_id, "key": key, "value": value}),
            ));
        }
    }
    if atoms.is_empty() {
        return Err(err_detail!(InvalidArgument, "patch 中没有可修改的图层属性"));
    }
    let changeset = Changeset::new_id();
    let results = ctx.commit_changeset(atoms, changeset.clone())?;
    if [
        META_AUTO_BAKE,
        META_ALLOW_AUTO_RASTERIZE,
        META_ALLOW_AUTO_CLIP,
        META_ALLOW_AUTO_FLATTEN,
    ]
    .iter()
    .any(|key| patch.contains_key(*key))
    {
        clear_auto_bake_state_for_settings_change(ctx, &layer_id);
    }
    let responses: Vec<Value> = results
        .iter()
        .map(|result| commit_response(result, None, None, Vec::new()))
        .collect();
    Ok(json!({
        "changeset_id": changeset,
        "atoms": responses,
        "count": results.len(),
        "head": results.last().map(|result| result.head_seq),
    }))
}

pub(super) fn write_delete_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let result = ctx.commit(AtomKind::Tombstone, json!({ "layer_id": layer_id }))?;
    let region = region_of(&result);
    finish_mutation(ctx, &result, region)
}

pub(super) fn write_duplicate_layer(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    type DupObject = (String, i64, Value, Value, Value, bool, bool, &'static str);
    let layer_id = require_str(args, "layer_id")?;
    let new_layer_id = args
        .get("new_layer_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("layer_{}", yanshi_core::Ulid::new().encode()));
    let (source, objects, order) = {
        let state = document_state(ctx)?;
        let Some(layer) = state.layers.get(layer_id.as_str()) else {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("图层 {layer_id} 不存在")
            ));
        };
        if layer.is_deleted() {
            return Err(err_detail!(
                ReferenceNotFound,
                format!("图层 {layer_id} 已被删除")
            ));
        }
        let mut objects: Vec<DupObject> = state
            .objects
            .values()
            .filter(|object| !object.is_deleted() && object.layer_id == layer_id)
            .map(|object| {
                (
                    object.id.clone(),
                    object.z_index,
                    object.data.clone(),
                    json!(object.transform.matrix.to_vec()),
                    json!(object.transform.pivot.to_vec()),
                    object.visible,
                    object.locked,
                    object_type_name(object.object_type),
                )
            })
            .collect();
        objects.sort_by_key(|object| (object.1, object.0.clone()));
        let order: Vec<String> = state.alive_layers().iter().map(|l| l.id.clone()).collect();
        (
            json!({
                "name": layer.name,
                "type": format!("{:?}", layer.layer_type).to_lowercase(),
                "parent_id": layer.parent_id,
                "blend_mode": layer.blend_mode,
                "opacity": layer.opacity,
                "visible": layer.visible,
                "locked": layer.locked,
                "z_index": layer.z_index,
            }),
            objects,
            order,
        )
    };
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "{} 副本",
                source["name"].as_str().unwrap_or(layer_id.as_str())
            )
        });
    let position = order.iter().position(|id| id == &layer_id).ok_or_else(|| {
        err_detail!(
            ReferenceNotFound,
            format!("图层 {layer_id} 不在存活图层序列里")
        )
    })? + 1;
    let mut target_order = order.clone();
    target_order.insert(position, new_layer_id.clone());
    let changeset = yanshi_core::Changeset::new_id();
    let previous = ctx.changeset.replace(changeset.clone());
    let mut head = 0u64;
    let mut failure: Option<YanshiError> = None;
    let mut created_objects = 0usize;
    let mut skipped_objects = 0usize;
    let mut skipped_reason: Option<String> = None;
    let mut layer_payload = source.clone();
    layer_payload["layer_id"] = json!(new_layer_id);
    layer_payload["name"] = json!(name);
    let source_locked = layer_payload["locked"].as_bool().unwrap_or(false);
    layer_payload["locked"] = json!(false);
    match ctx.commit(AtomKind::CreateLayer, layer_payload) {
        Ok(result) => head = head.max(result.head_seq),
        Err(error) => failure = Some(error),
    }
    if failure.is_none() {
        for (_, z_index, data, matrix, pivot, visible, locked, object_type) in &objects {
            let object_id = format!("obj_{}", yanshi_core::Ulid::new().encode());
            let payload = json!({
                "object_id": object_id,
                "layer_id": new_layer_id,
                "type": object_type,
                "z_index": z_index,
                "visible": visible,
                "locked": locked,
                "transform": {"matrix": matrix, "pivot": pivot},
                "data": data,
            });
            match ctx.commit(AtomKind::CreateObject, payload) {
                Ok(result) => {
                    head = head.max(result.head_seq);
                    created_objects += 1;
                }
                Err(error)
                    if error.code == yanshi_core::ErrorCode::ReferenceNotFound
                        && error.context.blob_hash.is_some() =>
                {
                    skipped_objects += 1;
                    skipped_reason = Some(format!(
                        "对象引用的 blob {} 不在存储里 ⇒ 已跳过该对象（图层其余部分照常复制）",
                        error.context.blob_hash.clone().unwrap_or_default()
                    ));
                }
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
    }
    if failure.is_none() && source_locked {
        match ctx.commit(
            AtomKind::SetProperty,
            json!({"layer_id": new_layer_id, "key": "locked", "value": true}),
        ) {
            Ok(result) => head = head.max(result.head_seq),
            Err(error) => failure = Some(error),
        }
    }
    if failure.is_none() {
        match ctx.commit(AtomKind::ReorderLayers, json!({ "order": target_order })) {
            Ok(result) => head = head.max(result.head_seq),
            Err(error) => failure = Some(error),
        }
    }
    ctx.changeset = previous;
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(json!({
        "ok": true,
        "layer_id": new_layer_id,
        "from": layer_id,
        "name": name,
        "objects": created_objects,
        "skipped_objects": skipped_objects,
        "skipped_reason": skipped_reason,
        "z_index": position,
        "changeset_id": changeset,
        "head": head,
    }))
}

pub(super) fn write_reorder_layers(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let order = require_object(args, "order")?;
    let order = order.as_array().ok_or_else(|| missing("order"))?;
    let ids: Vec<String> = order
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if ids.len() != order.len() {
        return Err(err_detail!(
            InvalidArgument,
            "order 必须全部是图层 id 字符串"
        ));
    }
    let state = document_state(ctx)?;
    let alive: BTreeSet<String> = state
        .alive_layers()
        .iter()
        .map(|layer| layer.id.clone())
        .collect();
    let provided: BTreeSet<String> = ids.iter().cloned().collect();
    if alive != provided {
        bail_invalid!(
            "order 必须是全部存活图层的完整顺序（期望 {} 个，实际 {} 个）",
            alive.len(),
            provided.len()
        );
    }
    let result = ctx.commit(AtomKind::ReorderLayers, json!({ "order": ids }))?;
    finish_mutation(ctx, &result, None)
}

pub(super) fn write_reorder_objects(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_id = require_str(args, "layer_id")?;
    let order = require_object(args, "order")?;
    let order = order.as_array().ok_or_else(|| missing("order"))?;
    let ids: Vec<String> = order
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if ids.len() != order.len() {
        return Err(err_detail!(
            InvalidArgument,
            "order 必须全部是对象 id 字符串"
        ));
    }
    let state = document_state(ctx)?;
    if !state.layer_alive(layer_id.as_str()) {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("图层 {layer_id} 不存在")
        ));
    }
    let alive: Vec<String> = state
        .objects_in_layer(layer_id.as_str())
        .iter()
        .map(|object| object.id.clone())
        .collect();
    if alive.is_empty() {
        bail_invalid!("图层 {layer_id} 没有对象，无可重排");
    }
    let alive_set: BTreeSet<String> = alive.iter().cloned().collect();
    let provided: BTreeSet<String> = ids.iter().cloned().collect();
    if ids.len() != provided.len() {
        return Err(err_detail!(
            InvalidArgument,
            "order 含重复对象 id（重排须携带完整目标 z 序，不许重复）"
        ));
    }
    if alive_set != provided {
        let missing: Vec<&String> = alive_set.difference(&provided).collect();
        let extra: Vec<&String> = provided.difference(&alive_set).collect();
        bail_invalid!("order 必须是图层 {layer_id} 全部存活对象的完整顺序（期望 {} 个，实际 {} 个；缺失：{}；多余：{}）", alive_set.len(), provided.len(), missing .iter() .map(|id| id.as_str()) .collect::<Vec<_>>() .join("、"), extra .iter() .map(|id| id.as_str()) .collect::<Vec<_>>() .join("、"));
    }
    let result = ctx.commit(
        AtomKind::ReorderObjects,
        json!({ "layer_id": layer_id, "order": ids }),
    )?;
    finish_mutation(ctx, &result, None)
}

pub(super) fn build_bitmap_tile_index(
    ctx: &ToolContext<'_>,
    blob_hash: &str,
    mime: &str,
    width: u32,
    height: u32,
) -> Option<String> {
    use yanshi_render::bitmap_tiles::{
        split_into_tiles, BitmapIndex, BITMAP_INDEX_VERSION, BITMAP_TILE,
    };
    if blob_hash.is_empty() || width == 0 || height == 0 {
        return None;
    }
    let hash: yanshi_core::BlobHash = blob_hash.parse().ok()?;
    let store = ctx.workspace.store();
    let bytes = store.get(&hash).ok()?;
    let rgba8 = if mime == "image/png" {
        let (w, h, px) = yanshi_render::png::decode_png(&bytes)?;
        if w != width || h != height {
            return None; // 声明尺寸与像素不符 ⇒ 不切 ✓（宁可走原路 ✓）
        }
        px
    } else if mime == "image/jpeg" {
        let (w, h, px) = yanshi_render::jpeg::decode_jpeg(&bytes)?;
        if w != width || h != height {
            return None; // 声明尺寸与像素不符 ⇒ 不切 ✓（宁可走原路 ✓）
        }
        px
    } else if mime == "image/x-yanshi-raw" {
        bytes
    } else {
        return None;
    };
    let tiles = split_into_tiles(width, height, &rgba8)?;
    let mut hashes = Vec::with_capacity(tiles.len());
    for tile in &tiles {
        hashes.push(store.put(tile).ok()?.to_string());
    }
    let index = BitmapIndex {
        v: BITMAP_INDEX_VERSION,
        tile: BITMAP_TILE,
        width,
        height,
        tiles: hashes,
    };
    if !index.is_consistent() {
        return None;
    }
    let encoded = serde_json::to_vec(&index).ok()?;
    store.put(&encoded).ok().map(|h| h.to_string())
}
