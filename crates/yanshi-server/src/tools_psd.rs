//! **PSD 工具**（`import_psd` / `export_psd_layers` / `import_psd_layers`）。
//!
//! **为什么拆出来**（色彩体系规划 **Phase 2** + 外部评审报告第 15 项「tools.rs 拆分」）。
//! 本模块是**纯搬运**：行为**零变化**（全量测试通过即验收）。
//!
//! **注**：`tools_io.rs` 里的 `export_psd_layers` 曾留在 `tools.rs`，
//! 因为它不在 `export_project`..`export_png` 的连续段内 ⇒ **这一刀把它和两个 import 一起搬** ✓

use super::*;

/// **只读导入 PSD 的合成图** ✓（设计第 17 章把它列为后续项 ✓ —— 这一轮实现 ✓）。
///
pub(super) fn write_import_psd(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let blob_hash = require_str(args, "blob_hash")?;
    let parsed: yanshi_core::BlobHash = blob_hash.parse().map_err(|_| {
        crate::tools::err_detail!(InvalidArgument, "blob_hash 不是合法哈希")
    })?;
    let bytes = ctx.workspace.store().get(&parsed)?;
    let (width, height, rgba) = yanshi_render::psd::decode_psd(&bytes).map_err(|error| {
        crate::tools::err_detail!(InvalidArgument, format!("PSD 解析失败：{}", error.message))
    })?;
    let composite = ctx.workspace.store().put(&rgba)?;
    let mut import_args = json!({
        "layer_id": args.get("layer_id").cloned().unwrap_or(Value::Null),
        "bitmap": {
            "blob_hash": composite.to_string(),
            "size": rgba.len(),
            "mime_type": "image/x-yanshi-raw",
        },
        "region": {"x": 0.0, "y": 0.0, "w": width as f64, "h": height as f64},
    });
    if let Some(object_id) = args.get("object_id") {
        import_args["object_id"] = object_id.clone();
    }
    let mut value = write_import_image(ctx, &import_args)?;
    value["source"] = json!({"format": "psd", "width": width, "height": height,
                             "note": "只导入了合成图；图层结构与蒙版没有导入（只读）"});
    Ok(value)
}

/// **★★★ 按**图层树**导入 PSD ✗ ★★★**（**第 253 轮 ✓；**用户建议的第 ③ 项 ✓）
///
///     ⇒ **∴ 本工具**建图层但不栅格化**✗ 并把每一层**列进 `skipped`** ✓（**不静默 ✓）★
///
pub(super) fn write_export_psd_layers(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    /// **∴ 一层要用的字段 ✗**（**`clippy::type_complexity` ✓）★
    type LayerRow = (
        String,
        String,
        String,
        bool,
        f64,
        String,
        Option<String>,
        i64,
    );
    let (doc_w, doc_h, snapshot) = {
        let state = document_state(ctx)?;
        let mut rows: Vec<LayerRow> = state
            .alive_layers()
            .iter()
            .map(|layer| {
                (
                    layer.id.clone(),
                    layer.name.clone(),
                    format!("{:?}", layer.layer_type).to_ascii_lowercase(),
                    layer.visible,
                    layer.opacity,
                    layer.blend_mode.clone(),
                    layer.parent_id.clone(),
                    layer.z_index,
                )
            })
            .collect();
        rows.sort_by(|a, b| (a.7, &a.0).cmp(&(b.7, &b.0)));
        (state.width, state.height, rows)
    };
    let bbox = yanshi_core::Bbox::new(0.0, 0.0, f64::from(doc_w), f64::from(doc_h));
    let mut pixels: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    let mut rendered_layers = 0usize;
    for (id, _name, kind, _visible, _opacity, _blend, _parent, _z) in &snapshot {
        if kind.contains("group") {
            continue;
        }
        let document = ctx.workspace.document_mut(&ctx.doc_id)?;
        let (w, h, rgba) = document.render_region_layer_rgba(bbox, id)?;
        debug_assert_eq!((w, h), (doc_w, doc_h));
        pixels.insert(id.clone(), rgba);
        rendered_layers += 1;
    }
    let composite = {
        let document = ctx.workspace.document_mut(&ctx.doc_id)?;
        let (_w, _h, rgba) = document.render_region_raw(bbox)?;
        rgba
    };
    //   —— **∴ 库被关在 `yanshi_render::psd` 里 ✓ 换库不波及工具层 ✓）★★
    let make_layer = |id: &str,
                      name: &str,
                      kind: &str,
                      visible: bool,
                      opacity: f64,
                      blend: &str,
                      kids: Option<Vec<yanshi_render::psd::PsdOutLayer>>|
     -> yanshi_render::psd::PsdOutLayer {
        let is_group = kind.contains("group");
        yanshi_render::psd::PsdOutLayer {
            name: name.to_owned(),
            visible,
            opacity,
            blend: blend.to_owned(),
            is_group,
            pixels: if is_group {
                Vec::new()
            } else {
                pixels.get(id).cloned().unwrap_or_default()
            },
            width: doc_w,
            height: doc_h,
            children: kids.unwrap_or_default(),
        }
    };
    let group_ids: Vec<String> = snapshot
        .iter()
        .filter(|(_, _, kind, ..)| kind.contains("group"))
        .map(|(id, ..)| id.clone())
        .collect();
    let mut children_of: std::collections::HashMap<String, Vec<yanshi_render::psd::PsdOutLayer>> =
        std::collections::HashMap::new();
    for (id, name, kind, visible, opacity, blend, parent, _z) in &snapshot {
        if kind.contains("group") {
            continue;
        }
        let layer = make_layer(id, name, kind, *visible, *opacity, blend, None);
        match parent {
            Some(parent_id) if group_ids.contains(parent_id) => children_of
                .entry(parent_id.clone())
                .or_default()
                .push(layer),
            _ => children_of.entry(String::new()).or_default().push(layer),
        }
    }
    let mut roots: Vec<yanshi_render::psd::PsdOutLayer> = Vec::new();
    for (id, name, kind, visible, opacity, blend, parent, _z) in &snapshot {
        let is_child_of_group = parent
            .as_ref()
            .is_some_and(|parent_id| group_ids.contains(parent_id));
        if is_child_of_group {
            continue; // **∴ 已经在所属组的 children 里 ✓）★
        }
        if kind.contains("group") {
            let kids = children_of.remove(id).unwrap_or_default();
            roots.push(make_layer(
                id,
                name,
                kind,
                *visible,
                *opacity,
                blend,
                Some(kids),
            ));
        } else {
            roots.push(make_layer(id, name, kind, *visible, *opacity, blend, None));
        }
    }
    let bytes = yanshi_render::psd::write_layer_tree(doc_w, doc_h, &composite, &roots);
    let blob = ctx.workspace.store().put(&bytes)?;
    let filename = optional_str(args, "filename").unwrap_or_else(|| format!("{}.psd", ctx.doc_id));
    let mut value = json!({
        "ok": true,
        "blob_hash": blob.to_string(),
        "url": format!("yanshi://blob/{blob}"),
        "filename": filename,
        "bytes": bytes.len(),
        "layers": rendered_layers,
        "groups": group_ids.len(),
        "canvas": {"w": doc_w, "h": doc_h},
        "note": "Phase 1：每层 rect 用整幅画布（不做内容裁剪 ⇒ 文件偏大但位置绝对正确）；蒙版／图层效果／智能对象不导出；组只导一层",
    });
    // **出参 path 形态**（设计文档第 4 章 4.2/4.5）：给了 `output_path` 就把同一份
    // 字节再落一份到磁盘（守卫与 export_png 共用 `guarded_output_path`），
    // 响应只多 `path`/`mime_type`/`overwritten` 三个元数据字段，不回字节；
    if let Some(raw_path) = optional_str(args, "output_path") {
        let target = guarded_output_path(&raw_path)?;
        let overwritten = target.exists();
        std::fs::write(&target, &bytes).map_err(|error| {
            crate::tools::err_detail!(InvalidArgument, format!("写文件失败：{} ⇒ {error}", target.display()))
        })?;
        value["path"] = json!(target.display().to_string());
        value["mime_type"] = json!("image/vnd.adobe.photoshop");
        value["overwritten"] = json!(overwritten);
    }
    Ok(value)
}

pub(super) fn write_import_psd_layers(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let blob_hash = require_str(args, "blob_hash")?;
    let parsed: yanshi_core::BlobHash = blob_hash.parse().map_err(|_| {
        crate::tools::err_detail!(InvalidArgument, "blob_hash 不是合法哈希")
    })?;
    let bytes = ctx.workspace.store().get(&parsed)?;
    let tree = yanshi_render::psd::read_layer_tree(&bytes).map_err(|error| {
        crate::tools::err_detail!(InvalidArgument, format!("PSD 图层树解析失败：{}", error.message))
    })?;
    let prefix = optional_str(args, "name_prefix").unwrap_or_default();
    let mut next_z = {
        let state = document_state(ctx)?;
        state
            .layers
            .values()
            .filter(|layer| !layer.is_deleted())
            .map(|layer| layer.z_index)
            .max()
            .unwrap_or(-1)
            + 1
    };
    /// **∴ 计数与如实记账 ✗**（**内部小结构 ✓ 不进 JSON 之前不序列化 ✓）★
    #[derive(Default)]
    struct Stats {
        layers: usize,
        groups: usize,
        pixels: usize,
        skipped: Vec<Value>,
        names: Vec<String>,
    }
    /// **∴ 取一个没被占用的图层 id ✗**（**不依赖回执字段 ⇒ 稳** ✓）★
    fn free_layer_id(ctx: &mut ToolContext<'_>, used: &mut usize) -> Result<String> {
        let taken: Vec<String> = document_state(ctx)?.layers.keys().cloned().collect();
        loop {
            let candidate = format!("psd_L{used}");
            *used += 1;
            if !taken.iter().any(|id| id == &candidate) {
                return Ok(candidate);
            }
        }
    }
    //
    fn walk(
        ctx: &mut ToolContext<'_>,
        nodes: &[yanshi_render::psd::PsdLayerNode],
        parent: Option<&str>,
        prefix: &str,
        next_z: &mut i64,
        used: &mut usize,
        stats: &mut Stats,
    ) -> Result<()> {
        for node in nodes {
            let name = format!("{prefix}{}", node.name);
            let id = free_layer_id(ctx, used)?;
            let kind = if node.is_group {
                "layer_group"
            } else {
                "raster"
            };
            let node_z = *next_z;
            write_create_layer(
                ctx,
                &json!({
                    "layer_id": id,
                    "name": name,
                    "type": kind,
                    "parent_id": parent,
                    "z_index": node_z,
                }),
            )?;
            *next_z += 1;
            if node.is_group {
                stats.groups += 1;
                //   ＋ **∴ 我第一版只对**非组**设了 opacity／visible／blend** ✗
                write_update_layer(
                    ctx,
                    &json!({
                        "layer_id": id,
                        "patch": {
                            "opacity": node.opacity,
                            "visible": node.visible,
                        },
                    }),
                )?;
            } else {
                stats.layers += 1;
                write_update_layer(
                    ctx,
                    &json!({
                        "layer_id": id,
                        "patch": {
                            "opacity": node.opacity,
                            "visible": node.visible,
                            "blend_mode": node.blend,
                        },
                    }),
                )?;
                if !node.pixels.is_empty() && node.width > 0 && node.height > 0 {
                    let blob = ctx.workspace.store().put(&node.pixels)?;
                    write_import_image(
                        ctx,
                        &json!({
                            "layer_id": id,
                            "bitmap": {
                                "blob_hash": blob.to_string(),
                                "size": node.pixels.len(),
                                "mime_type": "image/x-yanshi-raw",
                            },
                            "region": {
                                "x": node.x as f64,
                                "y": node.y as f64,
                                "w": node.width as f64,
                                "h": node.height as f64,
                            },
                        }),
                    )?;
                    stats.pixels += 1;
                } else {
                    stats.skipped.push(json!({
                        "name": name,
                        "why": "这一层在 PSD 里没有像素（调整层／文字层／只有蒙版）⇒ Phase 1 保留图层但不栅格化",
                    }));
                }
            }
            stats.names.push(name);
            if !node.children.is_empty() {
                let mut child_z = node_z + 1;
                walk(
                    ctx,
                    &node.children,
                    Some(&id),
                    prefix,
                    &mut child_z,
                    used,
                    stats,
                )?;
            }
        }
        Ok(())
    }
    let mut stats = Stats::default();
    let mut used = 0usize;
    walk(
        ctx,
        &tree.roots,
        None,
        &prefix,
        &mut next_z,
        &mut used,
        &mut stats,
    )?;
    Ok(json!({
        "ok": true,
        "canvas": {"w": tree.width, "h": tree.height},
        "layers_created": stats.layers,
        "groups_created": stats.groups,
        "layers_with_pixels": stats.pixels,
        "imported": stats.names,
        "skipped": stats.skipped,
        "unmapped_blends": tree.unmapped_blends,
        "note": "Phase 1：调整层／文字层不栅格化（列在 skipped）；蒙版、智能对象、图层效果不导入",
    }))
}
