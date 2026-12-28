//! 画布取色、锚点校准、文档/对象查询、帮助与诊断工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn read_sample_colors(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let raw_points = args
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                "缺少 points ⇒ 形如 [[120,64], [200,80]]（画布坐标，像素）"
            )
        })?;
    let mut points: Vec<(f64, f64)> = Vec::with_capacity(raw_points.len());
    for (index, point) in raw_points.iter().enumerate() {
        let pair = point.as_array().ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("points[{index}] 应为 [x,y]，实际 {point}")
            )
        })?;
        let x = pair
            .first()
            .and_then(Value::as_f64)
            .ok_or_else(|| err_detail!(InvalidArgument, format!("points[{index}][0] 不是数字")))?;
        let y = pair
            .get(1)
            .and_then(Value::as_f64)
            .ok_or_else(|| err_detail!(InvalidArgument, format!("points[{index}][1] 不是数字")))?;
        points.push((x, y));
    }
    if points.is_empty() {
        return Err(err_detail!(InvalidArgument, "points 不能为空"));
    }
    let (mut ax, mut ay) = (f64::INFINITY, f64::INFINITY);
    let (mut bx, mut by) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (x, y) in &points {
        ax = ax.min(*x);
        ay = ay.min(*y);
        bx = bx.max(*x);
        by = by.max(*y);
    }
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
    let x0 = ax.floor().max(0.0);
    let y0 = ay.floor().max(0.0);
    let w = ((bx.floor() - x0) + 1.0)
        .max(1.0)
        .min((canvas_w - x0).max(1.0));
    let h = ((by.floor() - y0) + 1.0)
        .max(1.0)
        .min((canvas_h - y0).max(1.0));
    let region = Bbox::new(x0, y0, w, h);
    ctx.count_region_render();
    let render_started = std::time::Instant::now();
    let (_, _, raw) = ctx.workspace.render_region_raw(&ctx.doc_id, region)?;
    ctx.time(Phase::Render, render_started);
    let stride = (w as usize) * 4;
    let mut samples = Vec::with_capacity(points.len());
    let mut outside_count = 0usize;
    for (index, (x, y)) in points.iter().enumerate() {
        let outside = *x < 0.0 || *y < 0.0 || *x >= canvas_w || *y >= canvas_h;
        let rgba = if outside {
            outside_count += 1;
            Value::Null
        } else {
            let px = ((x.floor() as i64) - (x0 as i64)).max(0) as usize;
            let py = ((y.floor() as i64) - (y0 as i64)).max(0) as usize;
            let offset = py * stride + px * 4;
            match raw.get(offset..offset + 4) {
                Some(chunk) => json!([chunk[0], chunk[1], chunk[2], chunk[3]]),
                None => Value::Null,
            }
        };
        samples.push(json!({"index": index, "x": x, "y": y, "rgba": rgba, "outside": outside}));
    }
    let warnings = if outside_count > 0 {
        vec![format!(
            "{outside_count} 个点在画布**外面** ⇒ 它们的 rgba 是 null ✓（画布 {canvas_w}×{canvas_h}，\
             原点在**左上角** ✓）。这不是「画布边缘的颜色」✗ —— 那会让人以为取色成功 ✓。"
        )]
    } else {
        Vec::new()
    };
    Ok(json!({
        "ok": true,
        "count": samples.len(),
        "outside_count": outside_count,
        "warnings": warnings,
        "region": {"x": x0, "y": y0, "w": w, "h": h},
        "samples": samples,
    }))
}

pub(super) fn read_sample_color(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let number = |key: &str| -> Result<f64> {
        args.get(key).and_then(Value::as_f64).ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("缺少 {key}（画布坐标，像素 ⇒ 例如 {{\"x\": 120, \"y\": 64}}）")
            )
        })
    };
    let (x, y) = (number("x")?, number("y")?);
    let region = Bbox::new(x, y, 1.0, 1.0);
    let rendered = ctx.workspace.render_region(&ctx.doc_id, region)?;
    let (_, _, raw) = ctx.workspace.render_region_raw(&ctx.doc_id, region)?;
    let rgba = match raw.first_chunk::<4>() {
        Some(chunk) => json!([chunk[0], chunk[1], chunk[2], chunk[3]]),
        None => Value::Null,
    };
    Ok(json!({
        "ok": true,
        "x": x,
        "y": y,
        "rgba": rgba,
        "bbox": rendered.bbox,
        "width": rendered.width,
        "height": rendered.height,
        "mime_type": rendered.mime_type,
        "blob_hash": rendered.blob_hash.to_string(),
    }))
}

pub(super) fn require_f64(args: &Value, key: &str) -> Result<f64> {
    args.get(key)
        .and_then(Value::as_f64)
        .ok_or_else(|| err_detail!(InvalidArgument, format!("{key} 必须是数值")))
}

pub(super) fn write_set_anchor(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let name = require_str(args, "name")?;
    if name.is_empty() {
        return Err(err_detail!(InvalidArgument, "name 不能为空"));
    }
    let x = require_f64(args, "x")?;
    let y = require_f64(args, "y")?;
    let mut payload = json!({"name": name, "x": x, "y": y});
    if let Some(note) = optional_str(args, "note") {
        payload["note"] = json!(note);
    }
    let result = ctx.commit(AtomKind::SetAnchor, payload)?;
    finish_mutation(ctx, &result, None)
}

pub(super) fn write_delete_anchor(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let name = require_str(args, "name")?;
    {
        let document = open_doc(ctx)?;
        if !document.state().anchors.contains_key(&name) {
            bail_invalid!(
                "找不到锚点 {name} ⇒ 现有锚点：{}",
                document
                    .state()
                    .anchors
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    let result = ctx.commit(AtomKind::DeleteAnchor, json!({ "name": name }))?;
    finish_mutation(ctx, &result, None)
}

pub(super) fn write_calibrate(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let (width, height) = {
        let document = open_doc(ctx)?;
        (
            document.state().width as f64,
            document.state().height as f64,
        )
    };
    if width <= 0.0 || height <= 0.0 {
        return Err(err_detail!(InvalidArgument, "画布尺寸为 0 ⇒ 先建文档"));
    }
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .unwrap_or(16.0)
        .clamp(4.0, 96.0);
    let tolerance = args
        .get("tolerance")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .max(0.0);
    let cleanup = args.get("cleanup").and_then(Value::as_bool).unwrap_or(true);
    let inset = size * 2.0;
    let expected: Vec<(f64, f64)> = match args.get("points").and_then(Value::as_array) {
        Some(items) if !items.is_empty() => items
            .iter()
            .filter_map(|item| {
                let pair = item.as_array()?;
                Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
            })
            .collect(),
        _ => vec![
            (inset, inset),
            (width - inset, inset),
            (width / 2.0, height / 2.0),
            (inset, height - inset),
            (width - inset, height - inset),
        ],
    };
    if expected.is_empty() {
        return Err(err_detail!(
            InvalidArgument,
            "points 解析后为空 ⇒ 每项要是 [x, y]"
        ));
    }
    let layer_id = match optional_str(args, "layer_id") {
        Some(explicit) => explicit,
        None => {
            let seq = ctx
                .workspace
                .document(&ctx.doc_id)
                .map(|document| document.state().head_seq)
                .unwrap_or(0);
            format!("__calibration_{seq}")
        }
    };
    let seq_before = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.state().head_seq)
        .unwrap_or(0);
    ctx.commit(
        AtomKind::CreateLayer,
        json!({"layer_id": layer_id, "name": "__calibration"}),
    )?;
    for (index, (x, y)) in expected.iter().enumerate() {
        ctx.commit(
            AtomKind::DrawShape,
            json!({
                "layer_id": layer_id,
                "object_id": format!("{layer_id}_{index}"),
                "data": {
                    "geometry": {
                        "kind": "rect",
                        "bbox": {"x": x - size / 2.0, "y": y - size / 2.0, "w": size, "h": size},
                    },
                    "color": {"r": 255, "g": 0, "b": 255, "a": 255},
                },
            }),
        )?;
    }
    let region = Bbox::new(0.0, 0.0, width, height);
    let (_, _, raw) = ctx.workspace.render_region_raw(&ctx.doc_id, region)?;
    let stride = width.max(1.0) as usize;
    let mut marks: Vec<Value> = Vec::new();
    let mut worst = 0.0f64;
    for (x, y) in &expected {
        let radius = size * 2.0;
        let x0 = ((x - radius).floor().max(0.0)) as usize;
        let x1 = ((x + radius).ceil().min(width)) as usize;
        let y0 = ((y - radius).floor().max(0.0)) as usize;
        let y1 = ((y + radius).ceil().min(height)) as usize;
        let (mut sum_x, mut sum_y, mut pixels) = (0.0f64, 0.0f64, 0u32);
        for py in y0..y1 {
            for px in x0..x1 {
                let at = (py * stride + px) * 4;
                if at + 2 >= raw.len() {
                    continue;
                }
                if raw[at] > 160 && raw[at + 1] < 96 && raw[at + 2] > 160 {
                    sum_x += px as f64 + 0.5;
                    sum_y += py as f64 + 0.5;
                    pixels += 1;
                }
            }
        }
        let actual = if pixels > 0 {
            Some((sum_x / f64::from(pixels), sum_y / f64::from(pixels)))
        } else {
            None
        };
        let (dx, dy, ok) = match actual {
            Some((ax, ay)) => {
                let dx = ax - x;
                let dy = ay - y;
                let ok = dx.abs() <= tolerance && dy.abs() <= tolerance;
                if dx.abs().max(dy.abs()) > worst {
                    worst = dx.abs().max(dy.abs());
                }
                (Some(dx), Some(dy), ok)
            }
            None => (None, None, false),
        };
        marks.push(json!({
            "expected": {"x": x, "y": y},
            "actual": actual.map(|(ax, ay)| json!({"x": ax, "y": ay})),
            "dx": dx,
            "dy": dy,
            "pixels": pixels,
            "ok": ok,
        }));
    }
    let passed = marks
        .iter()
        .all(|mark| mark.get("ok").and_then(Value::as_bool) == Some(true));
    let mut undone = 0u64;
    if cleanup {
        let targets: Vec<String> = ctx
            .workspace
            .document(&ctx.doc_id)
            .map(|document| {
                document
                    .log()
                    .iter()
                    .filter(|atom| atom.seq > seq_before)
                    .map(|atom| atom.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for atom_id in targets.iter().rev() {
            let undone_result = write_history_atom(
                ctx,
                &json!({ "atom_id": atom_id }),
                AtomKind::Revert,
                "atom_id",
            )?;
            if undone_result.get("ok").and_then(Value::as_bool) == Some(true) {
                undone += 1;
            }
        }
    }
    Ok(json!({
        "ok": true,
        "canvas": {"width": width, "height": height},
        "size": size,
        "tolerance": tolerance,
        "marks": marks,
        "max_deviation": worst,
        "passed": passed,
        "layer_id": layer_id,
        "cleanup": {"requested": cleanup, "undone": undone},
        "note": "偏差在 tolerance 内 ⇒ 这条链（写原子→折叠→栅格化→取像素）没有引入偏移 ✓；                 超出 ⇒ 先看 marks 里哪个点偏、偏多少 ✓（这就是排查的起点 ✓）。                 校准通过而画面仍错位 ⇒ 问题在调用方的坐标估算上 ✓。",
    }))
}

pub(super) fn read_get_anchors(ctx: &mut ToolContext<'_>, _args: &Value) -> Result<Value> {
    let document = open_doc(ctx)?;
    let anchors = document.state().anchors.clone();
    Ok(json!({
        "ok": true,
        "anchors": anchors,
        "count": anchors.len(),
    }))
}

pub(super) fn read_get_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mut summary = ctx.workspace.summary_json(&ctx.doc_id)?;
    let explicitly_asked_for_image = args.get("preview_size").is_some();
    let requested_preview = args
        .get("preview_size")
        .and_then(Value::as_f64)
        .filter(|value| *value > 0.0);
    let size = args
        .get("preview_size")
        .map(DocThumbSize::parse)
        .unwrap_or(DocThumbSize::S256);
    let needs_preview = !ctx.workspace.document_thumbnail_is_current(&ctx.doc_id);
    let already_deferred = ctx.workspace.mark_preview_deferred(&ctx.doc_id);
    let first_preview = needs_preview && !already_deferred;
    let preview_started = std::time::Instant::now();
    let mut preview_gen_ms: u64 = 0;
    let mut preview_state = ctx.workspace.preview_state(&ctx.doc_id, size)?;
    match &preview_state {
        crate::service::PreviewState::Ready(url) => {
            summary["thumb_url"] = json!(url);
            summary["thumb_size"] = json!(size.kind().size());
        }
        crate::service::PreviewState::Pending => {
            if already_deferred || explicitly_asked_for_image {
                let preview_started = std::time::Instant::now();
                if let Some(url) = ctx.workspace.ensure_document_thumbnail(&ctx.doc_id, size)? {
                    summary["thumb_url"] = json!(url);
                    summary["thumb_size"] = json!(size.kind().size());
                    preview_state = crate::service::PreviewState::Ready(url);
                }
                preview_gen_ms = preview_started
                    .elapsed()
                    .as_secs_f64()
                    .mul_add(1000.0, 0.0)
                    .round() as u64;
            }
        }
        crate::service::PreviewState::Unavailable => {}
    }
    ctx.time(Phase::Preview, preview_started);
    summary["preview_size"] = json!(size.kind().size());
    summary["first_preview"] = json!(first_preview);
    summary["preview_state"] = json!(match &preview_state {
        crate::service::PreviewState::Ready(_) => "ready",
        crate::service::PreviewState::Pending => "pending",
        crate::service::PreviewState::Unavailable => "unavailable",
    });
    summary["first_preview_ms"] = json!(preview_gen_ms);
    if let Some(document) = ctx.workspace.document(&ctx.doc_id) {
        let (renders, full_canvas) = document.preview_render_counts();
        summary["preview_renders"] = json!(renders);
        summary["full_canvas_renders"] = json!(full_canvas);
        summary["thumbnail_renders"] = json!(document.thumbnail_render_count());
        summary["open_ms"] = json!(document.open_ms());
        let cache = document.cache_stats();
        summary["cache_evictions"] = json!(cache.evictions);
        summary["cache_used_bytes"] = json!(cache.used_bytes);
    }
    if let Some(requested) = requested_preview {
        let effective = summary
            .get("thumb_size")
            .and_then(Value::as_u64)
            .map(|value| value as f64)
            .unwrap_or(0.0);
        if effective > 0.0 {
            summary["preview_size_requested"] = json!(requested);
            summary["preview_size_effective"] = json!(effective);
            if requested > effective {
                summary["preview_size_capped"] = json!(true);
                let text = format!(
                    "preview_size 要了 {requested}px，而缩略图目前只有 64/128/256 三档 ⇒ 本次**实际给的是 {effective}px** \
                     （**这不是静默夹**：这两个字段就是让你看见 ✓）。要更高分辨率的局部预览请用 `render_region`（可 `max_px`）✓，\
                     整幅导出请用 `export_png` ✓"
                );
                match summary.get_mut("warnings").and_then(Value::as_array_mut) {
                    Some(list) => list.push(json!(text)),
                    None => summary["warnings"] = json!([text]),
                }
            }
        }
    }
    summary["session_doc_id"] = json!(ctx.doc_id.clone());
    let documents_started = std::time::Instant::now();
    let documents_result = documents_summary_json(ctx.workspace);
    ctx.time(Phase::Fold, documents_started);
    if let Ok(documents) = documents_result {
        summary["documents_count"] = json!(documents.len());
        summary["documents"] = json!(documents);
    }
    Ok(summary)
}

pub(super) fn read_get_state(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let include_objects = optional_bool(args, "include_objects").unwrap_or(false);
    let include_hidden = optional_bool(args, "include_hidden").unwrap_or(false);
    let state = document_state(ctx)?;
    let layers: Vec<Value> = state
        .alive_layers()
        .into_iter()
        .filter(|layer| include_hidden || layer.visible)
        .map(|layer| {
            json!({
                "layer_id": layer.id,
                "name": layer.name,
                "type": layer.layer_type,
                "z_index": layer.z_index,
                "visible": layer.visible,
                "opacity": layer.opacity,
                "blend_mode": layer.blend_mode,
                "locked": layer.locked,
                "mask_id": layer.mask_id,
            })
        })
        .collect();
    let mut value = json!({
        "doc_id": ctx.doc_id,
        "head_seq": state.head_seq,
        "width": state.width,
        "height": state.height,
        "color_space": state.color_space,
        "layers": layers,
        "checkpoints": state.checkpoints.len(),
    });
    if include_objects {
        value["objects"] = json!(state
            .alive_objects()
            .into_iter()
            .filter(|object| include_hidden || object.visible)
            .map(summary_object)
            .collect::<Vec<_>>());
    }
    let size = args
        .get("preview_size")
        .map(DocThumbSize::parse)
        .unwrap_or(DocThumbSize::S256);
    let preview_started = std::time::Instant::now();
    if let Some(url) = ctx.workspace.ensure_document_thumbnail(&ctx.doc_id, size)? {
        value["thumb_url"] = json!(url);
    }
    ctx.time(Phase::Preview, preview_started);
    Ok(value)
}

pub(super) fn validate_medium(data: &Value) -> Result<()> {
    let Some(medium) = data.get("medium") else {
        return Ok(());
    };
    let object = medium.as_object().ok_or_else(|| {
        err_detail!(
            InvalidArgument,
            "medium 必须是对象，形如 {\"id\": \"oil\", \"version\": 1}"
        )
    })?;
    let id = object.get("id").and_then(Value::as_str).unwrap_or_default();
    if id.is_empty() {
        return Err(err_detail!(InvalidArgument, "medium.id 不能为空"));
    }
    if !id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-')
    {
        bail_invalid!("medium.id 只允许字母、数字、点、下划线与连字符，得到 {id}");
    }
    match object.get("version").and_then(Value::as_u64) {
        Some(version) if version >= 1 => {}
        _ => {
            return Err(err_detail!(
                InvalidArgument,
                "medium.version 必须是 ≥1 的整数"
            ))
        }
    }
    Ok(())
}

pub(super) fn medium_of(object: &yanshi_core::Object) -> Option<Value> {
    object.data.get("medium").cloned()
}

pub(super) fn summary_object(object: &yanshi_core::Object) -> Value {
    json!({
        "object_id": object.id,
        "layer_id": object.layer_id,
        "type": object.object_type,
        "z_index": object.z_index,
        "visible": object.visible,
        "enabled": object.enabled,
        "locked": object.locked,
        "current_version": object.current_version,
        "versions": object.versions.len(),
        "bbox": yanshi_render::object_bbox(object).map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
        "medium": medium_of(object),
    })
}

pub(super) fn documents_summary_json(workspace: &Workspace) -> Result<Vec<Value>> {
    Ok(workspace
        .list_documents()?
        .into_iter()
        .map(|summary| {
            json!({
                "doc_id": summary.doc_id,
                "width": summary.width,
                "height": summary.height,
                "layers": summary.layers,
                "objects": summary.objects,
            })
        })
        .collect())
}

pub(super) fn read_list_documents(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let started = std::time::Instant::now();
    let documents = documents_summary_json(ctx.workspace);
    ctx.time(Phase::Fold, started);
    let documents = documents?;
    Ok(json!({ "documents": documents, "count": documents.len() }))
}

pub(super) fn read_memory_status(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let status = ctx.workspace.session_memory_status();
    Ok(json!({ "memory_status": status }))
}

/// 给错工具名时列出最接近的 3 个候选（`explain_tool`、`yanshi_help` 与 HTTP 工具详情共用，
pub fn nearest_tool_names(name: &str) -> Vec<&'static str> {
    let specs = tools_registry::ALL_TOOLS;
    let lowered = name.to_lowercase();
    let mut near: Vec<&'static str> = specs
        .iter()
        .map(|spec| spec.name)
        .filter(|candidate| {
            candidate.contains(lowered.as_str())
                || lowered.contains(*candidate)
                || candidate
                    .split('_')
                    .any(|part| !part.is_empty() && lowered.contains(part))
        })
        .take(3)
        .collect();
    if near.is_empty() {
        near = specs.iter().map(|spec| spec.name).take(3).collect();
    }
    near
}

pub(super) fn read_explain_tool(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let _ = ctx; // 只读：不需要画布状态
    let name = match args.get("name").and_then(Value::as_str) {
        Some(name) => name.to_string(),
        None => match args.get("tool").and_then(Value::as_str) {
            Some(tool) => tool.to_string(),
            None => {
                return Err(err_detail!(
                    InvalidArgument,
                    "缺少 name（要查的工具名，如 `stroke_path`；也接受 `tool` 这个写法）"
                        .to_string()
                ));
            }
        },
    };
    let name = name.as_str();
    let specs = tools_registry::ALL_TOOLS;
    let Some(spec) = specs.iter().find(|spec| spec.name == name) else {
        let near = nearest_tool_names(name);
        return Err(err_detail!(ReferenceNotFound, format!("没有工具叫 `{name}` ⇒ 最接近的候选：{} ⇒ **要看全部**用 `GET /api/tools`（HTTP）或 `tools/list`（MCP）的精简清单；要某工具的完整参数面与示例 ⇒ `yanshi_help` 或 `GET /api/tools/{{name}}`", near.join("／"))));
    };
    let required: Vec<&str> = spec
        .params
        .iter()
        .filter(|param| param.required)
        .map(|param| param.name)
        .collect();
    let optional: Vec<&str> = spec
        .params
        .iter()
        .filter(|param| !param.required)
        .map(|param| param.name)
        .collect();
    Ok(json!({
        "ok": true,
        "name": spec.name,
        "profile": format!("{:?}", spec.profile).to_lowercase(),
        "mutating": spec.mutating,
        "summary": spec.summary,
        "required": required,
        "optional": optional,
        "params": spec.params.iter().map(|param| json!({
            "name": param.name,
            "type": format!("{:?}", param.kind),
            "required": param.required,
            "doc": param.description,
        })).collect::<Vec<_>>(),
        "example": tools_examples::TOOL_EXAMPLES
            .iter()
            .find(|(tool, _)| *tool == spec.name)
            .map(|(_, example)| *example)
            .unwrap_or(""),
        "returns_hint": "返回字段没有一份权威表（**别信猜的** ✗）：\
                         实际返回用一次真调用看（响应里的键就是全部），\
                         或读 `docs/design/tool-examples.md` 里同一个工具的示例",
        "how_to_call": if required.is_empty() {
            "这个工具**没有必填参数** ⇒ 只给 optional 里的键即可".to_owned()
        } else {
            format!(
                "**必填**：{}（缺了会明确报错）⇒ 其余键都在 optional 里，按需给",
                required.join("、")
            )
        },
    }))
}

pub(super) fn read_yanshi_help(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let _ = ctx; // 只读：不需要画布状态；查的是注册表（ALL_TOOLS，与 explain_tool 同口径）
    let names = args.get("names").filter(|value| !value.is_null());
    let topic = args.get("topic").and_then(Value::as_str);
    let full = args.get("full").and_then(Value::as_bool).unwrap_or(true);
    match (names, topic) {
        (Some(_), Some(_)) => Err(err_detail!(InvalidArgument, "`names` 与 `topic` 二选一：要么查 1–3 个工具的完整契约（`names`），要么取一组工具的指引（`topic`）" .to_string())),
        (None, None) => Err(err_detail!(InvalidArgument, "缺少 `names` 或 `topic`：`names: [\"brush_stroke\"]` 查完整契约，`topic: \"core\"` 取一组工具的指引（core／history／changeset／retouch／conflict／annotation／collab／structure／photo）" .to_string())),
        (Some(names), None) => {
            let list = names.as_array().ok_or_else(|| {
                err_detail!(InvalidArgument, "`names` 必须是工具名数组，如 `[\"brush_stroke\"]`".to_string())
            })?;
            if list.is_empty() || list.len() > 3 {
                bail_invalid!("`names` 只能 1–3 个工具，得到 {} 个", list.len());
            }
            let mut tools = Vec::new();
            for name in list {
                let name = name.as_str().ok_or_else(|| {
                    err_detail!(InvalidArgument, "`names` 里的每一项都必须是工具名字符串".to_string())
                })?;
                let Some(spec) = tools_registry::ALL_TOOLS
                    .iter()
                    .find(|spec| spec.name == name)
                else {
                    let near = nearest_tool_names(name);
                    return Err(err_detail!(ReferenceNotFound, format!("没有工具叫 `{name}` ⇒ 最接近的候选：{} ⇒ **要看全部**用 `GET /api/tools`（HTTP）或 `tools/list`（MCP）的精简清单", near.join("／"))));
                };
                if full {
                    if let Some(full) = tool_full_value(name) {
                        tools.push(full);
                    }
                } else {
                    tools.push(slim_tool_value(spec));
                }
            }
            Ok(json!({ "ok": true, "tools": tools }))
        }
        (None, Some(topic)) => {
            if args.get("full").filter(|value| !value.is_null()).is_some() {
                return Err(err_detail!(InvalidArgument, "`full` 只与 `names` 联用：`topic` 模式下不要给 `full`".to_string()));
            }
            topic_help(topic)
        }
    }
}

pub(super) fn topic_help(topic: &str) -> Result<Value> {
    const TOPICS: &str =
        "core／history／changeset／retouch／conflict／annotation／collab／structure／photo／oil／watercolor／sketch／ink／pastel／svg／study／all";
    let by_profile = |profile: Profile| -> Vec<&'static ToolSpec> {
        tools_registry::ALL_TOOLS
            .iter()
            .filter(|tool| tool.profile == profile)
            .collect()
    };
    let by_names = |names: &[&str]| -> Vec<&'static ToolSpec> {
        names
            .iter()
            .filter_map(|name| {
                tools_registry::ALL_TOOLS
                    .iter()
                    .find(|tool| tool.name == *name)
            })
            .collect()
    };
    let (intro, tools): (&str, Vec<&ToolSpec>) = match topic {
        "core" => ("核心层：默认注册的工具。", by_profile(Profile::Core)),
        "history" => ("历史与检查点。", by_profile(Profile::History)),
        "changeset" => ("变更集与事务。", by_profile(Profile::Changeset)),
        "retouch" => ("修图。", by_profile(Profile::Retouch)),
        "conflict" => ("冲突解决。", by_profile(Profile::Conflict)),
        "annotation" => ("标注。", by_profile(Profile::Annotation)),
        "collab" => ("协作评论与建议。", by_profile(Profile::Collab)),
        "structure" => (
            "结构修改（属性、路径、笔刷）。",
            by_profile(Profile::Structure),
        ),
        "photo" => (
            "照片修复/精修预设包含的工具（白名单）。",
            by_names(tools_registry::PHOTO_TOOLS),
        ),
        "svg" => (
            "矢量/SVG 工作面预设包含的工具（白名单）。",
            by_names(tools_registry::SVG_TOOLS),
        ),
        "oil" => ("油画媒介预设工具。", by_profile(Profile::Oil)),
        "watercolor" => ("水彩媒介预设工具。", by_profile(Profile::Watercolor)),
        "sketch" => ("素描媒介预设工具。", by_profile(Profile::Sketch)),
        "ink" => ("水墨媒介预设工具。", by_profile(Profile::Ink)),
        "pastel" => ("粉彩媒介预设工具。", by_profile(Profile::Pastel)),
        "study" => ("临摹/色卡学习预设工具。", by_profile(Profile::Study)),
        "all" => (
            "全部已实现工具（除预留的 semantic 组外）。",
            tools_registry::ALL_TOOLS
                .iter()
                .filter(|tool| tool.profile != Profile::Semantic)
                .collect(),
        ),
        _ => {
            bail_invalid!("未知 topic `{topic}` ⇒ 可用的 topic：{TOPICS}");
        }
    };
    Ok(json!({
        "ok": true,
        "topic": topic,
        "guide": format!(
            "【{topic}】{intro}共 {} 个工具。每个工具只给一句话摘要；\
             要某工具的完整参数面与示例，用 `yanshi_help` 的 `names` 或 HTTP `GET /api/tools/{{name}}`。\
             当前会话实际启用的组以 `tools/list` 的 `profiles` 字段为准。",
            tools.len()
        ),
        "tools": tools
            .iter()
            .map(|tool| json!({
                "name": tool.name,
                "summary": short_summary(tool.name).unwrap_or(tool.summary),
            }))
            .collect::<Vec<_>>(),
    }))
}

pub(super) fn estimate_memory_bytes(
    rss_mb: Option<u64>,
    rss_per_atom: u64,
    atom_total: usize,
    alive_objects: usize,
) -> u64 {
    if rss_per_atom > 0 {
        return rss_per_atom.saturating_mul(atom_total as u64);
    }
    if let Some(mb) = rss_mb {
        return mb.saturating_mul(1_024 * 1_024);
    }
    (alive_objects as u64).saturating_mul(180)
}

pub(super) fn read_describe_canvas(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let (width, height) = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| (document.state().width, document.state().height))
        .unwrap_or((0, 0));
    let state = document_state(ctx)?;
    let mut masks: Vec<Value> = state
        .masks
        .values()
        .map(|mask| {
            json!({
                "mask_id": mask.id,
                "mode": mask.mode,
                "feather": mask.feather,
                "shape": mask.shape,
            })
        })
        .collect();
    masks.sort_by(|a, b| {
        a.get("mask_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .cmp(b.get("mask_id").and_then(Value::as_str).unwrap_or(""))
    });
    let mut selections: Vec<Value> = state
        .selections
        .values()
        .filter(|selection| !selection.is_deleted())
        .map(|selection| {
            json!({
                "selection_id": selection.id,
                "mode": selection.mode,
                "feather": selection.feather,
                "invert": selection.invert,
                "shape": selection.shape,
            })
        })
        .collect();
    selections.sort_by(|a, b| {
        a.get("selection_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .cmp(b.get("selection_id").and_then(Value::as_str).unwrap_or(""))
    });
    let atom_total = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.log().len())
        .unwrap_or(0);
    let rss_mb = proc_rss_mb();
    const MIN_ATOMS_FOR_AVERAGE: usize = 100;
    let rss_per_atom = match (rss_mb, atom_total) {
        (Some(mb), n) if n >= MIN_ATOMS_FOR_AVERAGE => (mb * 1_024 * 1_024) / n as u64,
        _ => 0,
    };
    let estimated_memory_bytes =
        estimate_memory_bytes(rss_mb, rss_per_atom, atom_total, state.alive_object_count());
    Ok(json!({
        "ok": true,
        "width": width,
        "height": height,
        "layers": state.alive_layers().into_iter().map(|layer| json!({
            "layer_id": layer.id,
            "name": layer.name,
            "type": layer.layer_type,
            "kind": layer.layer_type,
            "visible": layer.visible,
            "opacity": layer.opacity,
            "blend_mode": layer.blend_mode,
            "locked": layer.locked,
            "mask_id": layer.mask_id,
            "objects": state.objects_in_layer(&layer.id).len(),
        })).collect::<Vec<_>>(),
        "selections": selections,
        "masks": masks,
        "estimated_memory_bytes": estimated_memory_bytes,
        "server_rss_mb": rss_mb,
        "bytes_per_atom_avg": rss_per_atom,
        "counts": {
            "layers": state.alive_layer_count(),
            "selections": selections.len(),
            "masks": masks.len(),
            "atoms": atom_total,
        },
    }))
}

pub(super) fn proc_rss_mb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1_024);
        }
    }
    None
}

pub(super) fn proc_mem_available_mb() -> Option<u64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemAvailable:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1_024);
        }
    }
    None
}

pub(super) fn read_list_layers(ctx: &mut ToolContext<'_>) -> Result<Value> {
    let state = document_state(ctx)?;
    Ok(json!({
        "layers": state.alive_layers().into_iter().map(|layer| json!({
            "layer_id": layer.id,
            "name": layer.name,
            "metadata": layer.metadata,
            "type": layer.layer_type,
            "kind": layer.layer_type,
            "parent_id": layer.parent_id,
            "z_index": layer.z_index,
            "visible": layer.visible,
            "opacity": layer.opacity,
            "blend_mode": layer.blend_mode,
            "locked": layer.locked,
            "alpha_lock": layer.alpha_lock,
            "clipping_mask": layer.clipping_mask,
            "mask_id": layer.mask_id,
            "objects": state.objects_in_layer(&layer.id).len(),
        })).collect::<Vec<_>>(),
        "count": state.alive_layer_count(),
    }))
}

pub(super) fn read_list_objects(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_filter = optional_str(args, "layer_id");
    let type_filter = optional_str(args, "type");
    let include_hidden = optional_bool(args, "include_hidden").unwrap_or(false);
    let state = document_state(ctx)?;
    let objects: Vec<Value> = state
        .alive_objects()
        .into_iter()
        .filter(|object| {
            layer_filter
                .as_deref()
                .is_none_or(|id| object.layer_id == id)
        })
        .filter(|object| {
            type_filter
                .as_deref()
                .is_none_or(|kind| object_type_name(object.object_type) == kind)
        })
        .filter(|object| include_hidden || object.visible)
        .map(summary_object)
        .collect();
    Ok(json!({"objects": objects, "count": objects.len()}))
}

pub(super) fn read_get_object(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let object_id = require_str(args, "object_id")?;
    let include_history = optional_bool(args, "include_history").unwrap_or(false);
    let state = document_state(ctx)?;
    let object = state.objects.get(&object_id).ok_or_else(|| {
        err_detail!(ReferenceNotFound, format!("对象 {object_id} 不存在"))
            .with_object(object_id.clone())
    })?;
    let mut value = summary_object(object);
    value["data"] = object.data.clone();
    value["transform"] =
        json!({"matrix": object.transform.matrix, "pivot": object.transform.pivot});
    value["created_by"] = json!(object.created_by);
    value["deleted_by"] = json!(object.deleted_by);
    value["blobs"] = json!(object
        .blobs
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>());
    if include_history {
        value["version_chain"] = json!(object.versions);
    }
    Ok(value)
}

pub(super) fn read_collect_garbage(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let confirm = args
        .get("confirm")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let now = ctx.now;
    let ttl = args
        .get("ttl_seconds")
        .and_then(Value::as_i64)
        .map(|value| value.max(0))
        .unwrap_or_else(|| ctx.workspace.settings().orphan_ttl_seconds);
    let (report, plan) = if confirm {
        let (report, plan) = ctx.workspace.collect_garbage_with_ttl(now, ttl)?;
        (Some(report), plan)
    } else {
        (None, ctx.workspace.plan_garbage_with_ttl(now, ttl)?)
    };

    let expiring_bytes: u64 = plan.expiring.iter().map(|entry| entry.size).sum();
    let orphan_bytes: u64 = plan.orphans.iter().map(|entry| entry.size).sum();
    let historical_bytes: u64 = plan.historical.iter().map(|entry| entry.size).sum();

    let mut response = json!({
        "dry_run": !confirm,
        "ttl_seconds": ttl,
        "scanned": plan.active.len() + plan.historical.len() + plan.orphans.len(),
        "active": plan.active.len(),
        "historical": plan.historical.len(),
        "historical_bytes": historical_bytes,
        "orphans": plan.orphans.len(),
        "orphan_bytes": orphan_bytes,
        "expiring": plan.expiring.len(),
        "expiring_bytes": expiring_bytes,
        "reclaimed_blobs": 0,
        "reclaimed_bytes": 0,
        "note": if confirm {
            "已回收超过 TTL 的孤儿；日志与 Manifest 引用的 blob 不会被删除"
        } else {
            "干跑：未删除任何 blob；确认回收请传 confirm=true"
        },
    });

    if let Some(report) = report {
        response["reclaimed_blobs"] = json!(report.deleted.len());
        response["reclaimed_bytes"] = json!(report.bytes_reclaimed);
        response["scanned"] = json!(report.scanned);
        response["retained_active"] = json!(report.retained_active);
        response["retained_historical"] = json!(report.retained_historical);
    }
    Ok(response)
}

pub(super) fn medium_brush_keywords(medium: &str) -> Option<&'static [&'static str]> {
    match medium {
        "oil" => Some(&[
            "oil-",
            "oil_",
            "flat",
            "mop",
            "knife",
            "smudge",
            "smear",
            "detail_brush",
            "imp_details",
            "classic-knife",
        ]),
        "watercolor" => Some(&[
            "watercolor",
            "water-",
            "water_",
            "wet_",
            "wet-",
            "thin_watercolor",
            "wateryflat",
            "acrylic",
        ]),
        "sketch" => Some(&["pencil", "2b", "4h", "8b", "charcoal", "sketch", "chalk"]),
        "ink" => Some(&[
            "maobi",
            "calligraphy",
            "ink",
            "textured_ink",
            "sumi",
            "dip-pen",
            "brushpen",
            "kabura",
            "penbrush",
        ]),
        "pastel" => Some(&["pastel", "chalk", "smudge", "smear", "charcoal-blur"]),
        "marker" => Some(&["marker", "felt", "chisel", "brushpen"]),
        "pencil" => Some(&["pencil", "graphite", "charcoal", "crayon", "2b", "4h", "8b"]),
        "pixel" => Some(&["pixel", "block", "hard-edge", "square"]),
        _ => None,
    }
}

pub(super) fn read_list_brushes(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let limit = optional_count(args, "limit")?;
    let offset = optional_count(args, "offset")?.unwrap_or(0) as usize;
    let filter = args
        .get("filter")
        .and_then(Value::as_str)
        .map(|value| value.to_lowercase());
    let medium_keywords = args
        .get("medium")
        .and_then(Value::as_str)
        .and_then(|m| medium_brush_keywords(&m.to_lowercase()));
    let entries = ctx.workspace.list_assets("brush").unwrap_or_default();
    let mut brushes: Vec<Value> = Vec::new();
    for entry in entries {
        let name = entry.name.clone();
        let name_lower = name.to_lowercase();
        if let Some(needle) = filter.as_ref() {
            if !name_lower.contains(needle.as_str()) {
                continue;
            }
        }
        if let Some(keywords) = medium_keywords {
            if !keywords.iter().any(|kw| name_lower.contains(kw)) {
                continue;
            }
        }
        let parsed = ctx
            .workspace
            .resolve_asset("brush", &name)
            .ok()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| hokusai::myb::from_str(&text).ok());
        match parsed {
            Some(brush) => {
                let (pressure_sensitive, pressure_settings) = brush_pressure_response(&brush);
                let smudge = f64::from(brush.get(hokusai::BrushSetting::Smudge).base_value);
                let meta = brush_introspection_metadata(&name, &brush);
                let mut entry = json!({
                    "name": name,
                    "reads_canvas": brush_reads_the_canvas(&brush),
                    "pressure_sensitive": pressure_sensitive,
                    "pressure_settings": pressure_settings,
                    "params": canonical_param_summary(&brush),
                    "smudge": smudge,
                    "medium": meta.medium,
                    "tip_shape": meta.tip_shape,
                    "effective_visibility": meta.effective_visibility,
                    "visibility_tier": meta.visibility_tier,
                    "smooth_smudge": meta.smooth_smudge,
                    "recommended_size_range": meta.recommended_size_range,
                    "recommended_dabs_per_actual_radius": meta.recommended_dabs_per_actual_radius,
                    "min_arc_to_size_ratio": meta.min_arc_to_size_ratio,
                    "safe_on_empty_alpha": meta.safe_on_empty_alpha,
                    "relative_cost": meta.relative_cost,
                });
                if smudge > 0.0 {
                    entry["smudge_note"] = json!("涂抹类：须先有颜料");
                }
                brushes.push(entry);
            }
            None => brushes.push(json!({
                "name": name,
                "params": null,
                "reads_canvas": null,
                "pressure_sensitive": null,
                "pressure_settings": null,
                "smudge": null,
                "note": "读不到或解析失败",
            })),
        }
    }
    brushes.sort_by(|a, b| {
        a.get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .cmp(b.get("name").and_then(Value::as_str).unwrap_or_default())
    });
    let total = brushes.len();
    let page: Vec<Value> = match limit {
        Some(max) => brushes
            .into_iter()
            .skip(offset)
            .take(max as usize)
            .collect(),
        None => brushes.into_iter().skip(offset).collect(),
    };
    let count = page.len();
    let end = offset.saturating_add(count);
    let has_more = end < total;
    let next_offset = if has_more { Some(end) } else { None };
    Ok(json!({
        "brushes": page,
        "count": count,
        "total": total,
        "offset": offset,
        "has_more": has_more,
        "next_offset": next_offset,
        "brushes_available": total > 0,
        "filter": filter,
        "canonical_param_names": hokusai::BrushSetting::ALL
            .iter()
            .map(|setting| setting.cname())
            .collect::<Vec<_>>(),
        "note": "列的是 assets/brushes 与工作区缓存里的 .myb（MyPaint 物理）。要覆盖其中任意字段 => 用 brush_stroke 的 brush_params{规范名: 数值}。内核自带的 4 支光栅笔刷（round/soft_round/jitter/dashed）不在这个列表里，它们用 draw_stroke。"
    }))
}

pub(super) fn canonical_param_summary(brush: &hokusai::Brush) -> Value {
    let defaults = hokusai::Brush::new();
    let mut out = serde_json::Map::new();
    for setting in hokusai::BrushSetting::ALL {
        let value = brush.get(*setting).base_value;
        if value != defaults.get(*setting).base_value {
            out.insert(setting.cname().to_owned(), json!(value));
        }
    }
    Value::Object(out)
}

pub(super) fn read_collect_diagnostics(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let mut limits = crate::diagnostics::Limits::default();
    if let Some(include) = optional_bool(args, "include_thumbnail") {
        limits.include_thumbnail = include;
    }
    if let Some(max_bytes) = optional_count(args, "max_bytes")? {
        if max_bytes < 64 * 1024 {
            return Err(err_detail!(
                InvalidArgument,
                "max_bytes 太小（至少 65536）⇒ 诊断包至少要装得下 README 与元数据"
            ));
        }
        limits.max_archive_bytes = max_bytes as usize;
        limits.max_content_bytes = ((max_bytes as usize) / 4 * 3).max(32 * 1024);
    }
    let facts =
        ctx.diagnostics_facts()
            .cloned()
            .unwrap_or_else(|| crate::diagnostics::SurfaceFacts {
                surface: "tool".to_owned(),
                ..Default::default()
            });
    let request = crate::diagnostics::DiagnosticsRequest {
        doc_id: ctx.doc_id.clone(),
        facts,
        limits,
        include_other_docs: matches!(ctx.role, crate::Role::Owner),
    };
    let bundle = crate::diagnostics::collect(ctx.workspace, &request)?;
    let zip = bundle.zip()?;
    let hash = yanshi_core::BlobHash::from_bytes(&zip);
    let mut value = json!({
        "doc_id": ctx.doc_id,
        "format": "zip (deflate)",
        "bytes": zip.len(),
        "content_bytes": bundle.content_bytes,
        "sha256": hash.as_str(),
        "entries": bundle.entry_names(),
        "entry_sizes": bundle.entry_sizes(),
        "notes": bundle.notes,
        "privacy": bundle.privacy,
        "max_archive_bytes": limits.max_archive_bytes,
        "not_captured": [
            "进程 fd 2 上第三方/panic 直接写出的原始字节（本 crate 禁止 unsafe，无法接管 stderr）",
            "已被 stderr 环形缓冲覆盖掉的更早行（只在 stderr.meta.json 里报数量）",
            "已被截断掉的更早原子（见 atoms.meta.json 的 total / first_included_seq）",
            "全量像素与全部 blob（需要时用 export_project 单独导出）",
        ],
        "hint": "archive_base64 就是 zip 的全部字节：base64 解码后另存为 .zip，任何 zip 读取器都能打开，包内先读 README.txt",
    });
    match optional_str(args, "path") {
        Some(raw) => {
            let path = guarded_output_path(ctx, &raw)?;
            std::fs::write(&path, &zip).map_err(|error| {
                err_detail!(
                    InvalidArgument,
                    format!("写诊断包失败：{} ⇒ {error}", path.display())
                )
            })?;
            value["archive_path"] = json!(path);
        }
        None => {
            value["archive_base64"] = json!(crate::base64::encode(&zip));
        }
    }
    Ok(value)
}

struct BrushIntrospectionMeta {
    medium: &'static str,
    tip_shape: &'static str,
    effective_visibility: f64,
    visibility_tier: &'static str,
    smooth_smudge: bool,
    recommended_size_range: [u32; 2],
    recommended_dabs_per_actual_radius: f64,
    /// ENG-02: Minimum path-arc / brush-size ratio to guarantee >= 1 dab without underflow.
    min_arc_to_size_ratio: f64,
    /// ENG-02: Whether this brush deposits cleanly on empty transparent layers (alpha == 0).
    safe_on_empty_alpha: bool,
    /// ENG-02: Relative rendering cost multiplier (1.0 = lightweight ink/pencil, ~4.5 = heavy watercolor/smudge).
    relative_cost: f64,
}

fn brush_introspection_metadata(name: &str, brush: &hokusai::Brush) -> BrushIntrospectionMeta {
    let lower = name.to_lowercase();
    let opaque = f64::from(brush.get(hokusai::BrushSetting::Opaque).base_value).clamp(0.0, 2.0);
    let linearize =
        f64::from(brush.get(hokusai::BrushSetting::OpaqueLinearize).base_value).clamp(0.0, 2.0);
    let dpar = f64::from(
        brush
            .get(hokusai::BrushSetting::DabsPerActualRadius)
            .base_value,
    )
    .max(0.0);
    let dpbr = f64::from(
        brush
            .get(hokusai::BrushSetting::DabsPerBasicRadius)
            .base_value,
    )
    .max(0.0);
    let scatter = f64::from(brush.get(hokusai::BrushSetting::OffsetByRandom).base_value).max(0.0);
    let ratio = f64::from(
        brush
            .get(hokusai::BrushSetting::EllipticalDabRatio)
            .base_value,
    )
    .max(1.0);
    let smudge = f64::from(brush.get(hokusai::BrushSetting::Smudge).base_value).clamp(0.0, 1.0);
    let eraser = f64::from(brush.get(hokusai::BrushSetting::Eraser).base_value).clamp(0.0, 1.0);
    let radius_px = f64::from(brush.get(hokusai::BrushSetting::Radius).base_value)
        .exp()
        .clamp(1.0, 400.0);

    let medium = if eraser >= 0.8 || lower.contains("eraser") {
        "eraser"
    } else if lower.contains("water") || lower.contains("wash") || lower.contains("aquarel") {
        "watercolor"
    } else if lower.contains("ink") || lower.contains("sumi") || lower.contains("callig") {
        "ink"
    } else if lower.contains("charcoal") || lower.contains("chalk") || lower.contains("pastel") {
        "charcoal"
    } else if lower.contains("pencil") || lower.contains("graphite") || lower.contains("sketch") {
        "pencil"
    } else if lower.contains("pen") || lower.contains("marker") || lower.contains("liner") {
        "pen"
    } else if lower.contains("oil")
        || lower.contains("impasto")
        || lower.contains("knife")
        || lower.contains("bristle")
        || lower.contains("acrylic")
        || lower.contains("flat")
    {
        "oil"
    } else {
        "general"
    };

    let tip_shape = if lower.contains("knife") || lower.contains("blade") {
        "knife"
    } else if scatter >= 0.65
        || lower.contains("spray")
        || lower.contains("splatter")
        || lower.contains("texture")
    {
        "scatter"
    } else if lower.contains("bristle") || lower.contains("rake") || lower.contains("dry") {
        "bristle"
    } else if ratio >= 2.0
        || lower.contains("flat")
        || lower.contains("chisel")
        || lower.contains("filbert")
    {
        "flat"
    } else {
        "round"
    };

    let dabs_density = (dpar + dpbr).max(1.0);
    let linearize_factor = 1.0 / (1.0 + linearize * (dabs_density.min(10.0) - 1.0) * 0.25);
    let deposit_factor = (1.0 - smudge * 0.75).max(0.1);
    let raw_vis = (opaque.min(1.0) * linearize_factor * deposit_factor).clamp(0.0, 1.0);
    let effective_visibility = (raw_vis * 1000.0).round() / 1000.0;
    let visibility_tier = if effective_visibility >= 0.55 {
        "high"
    } else if effective_visibility >= 0.25 {
        "medium"
    } else {
        "low"
    };

    let smooth_smudge = smudge > 0.05 && scatter < 0.4;
    let base_dia = (radius_px * 2.0).round() as u32;
    let min_sz = (base_dia / 3).clamp(2, 64);
    let max_sz = (base_dia * 4).clamp(min_sz + 12, 320);
    let recommended_dpar = if dpar > 0.5 {
        (dpar.clamp(2.5, 8.0) * 10.0).round() / 10.0
    } else {
        4.0
    };

    // ENG-02: Anti-pitfall parameter profile
    let dabs_sum = (dpar + dpbr).max(0.25);
    let min_arc_to_size_ratio = ((0.55 / dabs_sum).clamp(0.05, 2.5) * 1000.0).round() / 1000.0;
    let safe_on_empty_alpha = eraser < 0.5 && (smudge < 0.05 || (opaque >= 0.35 && smudge <= 0.45));
    let mut cost = 1.0_f64;
    cost += (dabs_density - 1.5).max(0.0) * 0.35;
    cost += smudge * 2.2;
    cost += scatter * 0.4;
    if matches!(medium, "watercolor") {
        cost *= 1.45;
    } else if matches!(medium, "oil") {
        cost *= 1.15;
    }
    let relative_cost = ((cost.clamp(0.5, 8.0)) * 10.0).round() / 10.0;

    BrushIntrospectionMeta {
        medium,
        tip_shape,
        effective_visibility,
        visibility_tier,
        smooth_smudge,
        recommended_size_range: [min_sz, max_sz],
        recommended_dabs_per_actual_radius: recommended_dpar,
        min_arc_to_size_ratio,
        safe_on_empty_alpha,
        relative_cost,
    }
}

/// Feat-3: 轻量画布视觉快照（默认宽 640px，毫秒级缩放编码，避免 4K export_png 耗时）。
pub(super) fn read_preview_canvas(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let started = std::time::Instant::now();
    let doc_id = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &doc_id)?;
    let target_w = optional_count(args, "width")?
        .map(|v| v as u32)
        .unwrap_or(640)
        .clamp(64, 2048);
    let include_image = args
        .get("include_image")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let output_path = optional_str(args, "output_path");

    let (source_w, source_h) = {
        let document = ctx
            .workspace
            .document(&doc_id)
            .ok_or_else(|| err_detail!(ReferenceNotFound, format!("文档 {doc_id} 未打开")))?;
        let state = document.state();
        (state.width, state.height)
    };
    if source_w == 0 || source_h == 0 {
        bail_invalid!("文档 {doc_id} 尺寸不可用（{source_w}×{source_h}）");
    }

    let bbox = yanshi_core::Bbox::new(0.0, 0.0, source_w as f64, source_h as f64);
    let mut lod = 0u32;
    while lod < 3 && (source_w >> (lod + 1)) >= target_w {
        lod += 1;
    }
    let (w, h, rgba) = ctx
        .workspace
        .render_region_raw_with_lod(&doc_id, bbox, lod)?;
    let scale = (target_w as f64 / source_w as f64).min(1.0);
    let out_w = ((source_w as f64 * scale).round() as u32).max(1);
    let out_h = ((source_h as f64 * scale).round() as u32).max(1);
    let scaled = if out_w == w && out_h == h {
        rgba
    } else {
        yanshi_core::resample::resample_rgba(
            &rgba,
            w,
            h,
            out_w,
            out_h,
            yanshi_core::resample::ResampleFilter::Bilinear,
        )
        .ok_or_else(|| err_detail!(InvalidArgument, "preview_canvas 缩放失败"))?
    };
    let png = yanshi_render::png::encode_png(out_w, out_h, &scaled)
        .ok_or_else(|| err_detail!(InvalidArgument, "preview_canvas PNG 编码失败"))?;
    let bytes = png.len();
    let mut saved_path: Option<String> = None;
    if let Some(raw_path) = output_path {
        let guarded = guarded_output_path(ctx, &raw_path)?;
        std::fs::write(&guarded, &png)
            .map_err(|e| err_detail!(PreconditionFailed, format!("写出预览图失败：{e}")))?;
        saved_path = Some(guarded.to_string_lossy().into_owned());
    }
    let mut response = json!({
        "doc_id": doc_id,
        "width": out_w,
        "height": out_h,
        "source_width": source_w,
        "source_height": source_h,
        "bytes": bytes,
        "elapsed_ms": started.elapsed().as_millis() as u64,
    });
    if let Some(p) = saved_path {
        response["path"] = json!(p);
    }
    if include_image {
        let b64 = base64::encode(&png);
        response["mime_type"] = json!("image/png");
        response["data_url"] = json!(format!("data:image/png;base64,{b64}"));
        response["image_base64"] = json!(b64);
    }
    Ok(response)
}

/// Feat-3: 区域覆盖率、平均色、亮度分布与空洞比例快速巡检。
pub(super) fn read_inspect_region(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let started = std::time::Instant::now();
    let doc_id = optional_str(args, "doc_id").unwrap_or_else(|| ctx.doc_id.clone());
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &doc_id)?;
    let layer_id = optional_str(args, "layer_id");
    let (doc_w, doc_h, bg_rgb) = {
        let document = ctx
            .workspace
            .document(&doc_id)
            .ok_or_else(|| err_detail!(ReferenceNotFound, format!("文档 {doc_id} 未打开")))?;
        let state = document.state();
        let bg = &state.background;
        let bg_r = bg.get("r").and_then(Value::as_u64).unwrap_or(255).min(255) as u8;
        let bg_g = bg.get("g").and_then(Value::as_u64).unwrap_or(255).min(255) as u8;
        let bg_b = bg.get("b").and_then(Value::as_u64).unwrap_or(255).min(255) as u8;
        (state.width, state.height, [bg_r, bg_g, bg_b])
    };
    let bbox = if let Some(b) = args.get("bbox").or_else(|| args.get("region")) {
        let (x, y, raw_w, raw_h) = if let Some(arr) = b.as_array() {
            let x = arr.first().and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
            let y = arr.get(1).and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
            let w = arr.get(2).and_then(Value::as_f64).unwrap_or(doc_w as f64);
            let h = arr.get(3).and_then(Value::as_f64).unwrap_or(doc_h as f64);
            (x, y, w, h)
        } else {
            let x = b.get("x").and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
            let y = b.get("y").and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
            let w = b
                .get("width")
                .or_else(|| b.get("w"))
                .and_then(Value::as_f64)
                .unwrap_or(doc_w as f64);
            let h = b
                .get("height")
                .or_else(|| b.get("h"))
                .and_then(Value::as_f64)
                .unwrap_or(doc_h as f64);
            (x, y, w, h)
        };
        let w = raw_w.max(1.0).min((doc_w as f64 - x).max(1.0));
        let h = raw_h.max(1.0).min((doc_h as f64 - y).max(1.0));
        yanshi_core::Bbox::new(x, y, w, h)
    } else {
        yanshi_core::Bbox::new(0.0, 0.0, doc_w as f64, doc_h as f64)
    };

    let (w, h, rgba) = match layer_id.as_deref() {
        Some(lid) => ctx.workspace.render_region_layer_rgba(&doc_id, bbox, lid)?,
        None => ctx.workspace.render_region_raw(&doc_id, bbox)?,
    };
    let total_pixels = (w as usize) * (h as usize);
    if total_pixels == 0 {
        bail_invalid!("inspect_region 区域像素为空");
    }

    let mut ink_pixels: usize = 0;
    let mut sum_r: u64 = 0;
    let mut sum_g: u64 = 0;
    let mut sum_b: u64 = 0;
    let mut sum_a: u64 = 0;
    let mut lum_hist = [0u64; 256];
    let mut lum_sum: f64 = 0.0;
    let mut sat_sum: f64 = 0.0;
    let mut sat_covered_sum: f64 = 0.0;
    let layer_mode = layer_id.is_some();
    let mut lum_plane = Vec::with_capacity(total_pixels);

    for px in rgba.chunks_exact(4) {
        let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
        sum_r += u64::from(r);
        sum_g += u64::from(g);
        sum_b += u64::from(b);
        sum_a += u64::from(a);
        let lum = (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b))
            .round()
            .clamp(0.0, 255.0) as usize;
        lum_hist[lum] += 1;
        lum_sum += lum as f64;
        lum_plane.push(lum as u8);
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let sat = if max_c == 0 {
            0.0
        } else {
            f64::from(max_c - min_c) / f64::from(max_c)
        };
        sat_sum += sat;
        let covered = if layer_mode {
            a > 2
        } else {
            (i32::from(r) - i32::from(bg_rgb[0])).abs() > 3
                || (i32::from(g) - i32::from(bg_rgb[1])).abs() > 3
                || (i32::from(b) - i32::from(bg_rgb[2])).abs() > 3
        };
        if covered {
            ink_pixels += 1;
            sat_covered_sum += sat;
        }
    }

    // GAP-04: Edge fragmentation ratio (short/isolated edge pixels vs total edge pixels)
    let (uw, uh) = (w as usize, h as usize);
    let edge_fragmentation_ratio = if uw >= 3 && uh >= 3 {
        let mut edge_mask = vec![0u8; total_pixels];
        let mut edge_total = 0usize;
        for y in 1..(uh - 1) {
            let row = y * uw;
            for x in 1..(uw - 1) {
                let idx = row + x;
                let gx = (i32::from(lum_plane[idx + 1]) - i32::from(lum_plane[idx - 1])).abs();
                let gy = (i32::from(lum_plane[idx + uw]) - i32::from(lum_plane[idx - uw])).abs();
                if gx + gy >= 28 {
                    edge_mask[idx] = 1;
                    edge_total += 1;
                }
            }
        }
        if edge_total == 0 {
            0.0
        } else {
            let mut fragmented = 0usize;
            for y in 1..(uh - 1) {
                let row = y * uw;
                for x in 1..(uw - 1) {
                    let idx = row + x;
                    if edge_mask[idx] == 0 {
                        continue;
                    }
                    let neighbors = edge_mask[idx - uw - 1]
                        + edge_mask[idx - uw]
                        + edge_mask[idx - uw + 1]
                        + edge_mask[idx - 1]
                        + edge_mask[idx + 1]
                        + edge_mask[idx + uw - 1]
                        + edge_mask[idx + uw]
                        + edge_mask[idx + uw + 1];
                    if neighbors <= 2 {
                        fragmented += 1;
                    }
                }
            }
            ((fragmented as f64 / edge_total as f64) * 10_000.0).round() / 10_000.0
        }
    } else {
        0.0
    };

    let percentile = |pct: f64| -> u8 {
        let target = ((total_pixels as f64) * pct).ceil().max(1.0) as u64;
        let mut acc = 0u64;
        for (val, &cnt) in lum_hist.iter().enumerate() {
            acc += cnt;
            if acc >= target {
                return val as u8;
            }
        }
        255
    };

    let n = total_pixels as f64;
    let coverage_ratio = (ink_pixels as f64 / n * 10_000.0).round() / 10_000.0;
    let empty_ratio = ((1.0 - ink_pixels as f64 / n) * 10_000.0).round() / 10_000.0;

    Ok(json!({
        "doc_id": doc_id,
        "layer_id": layer_id,
        "bbox": {"x": bbox.x, "y": bbox.y, "width": w, "height": h},
        "total_pixels": total_pixels,
        "ink_pixels": ink_pixels,
        "coverage_ratio": coverage_ratio,
        "empty_ratio": empty_ratio,
        "mean_rgb": [
            (sum_r as f64 / n * 10.0).round() / 10.0,
            (sum_g as f64 / n * 10.0).round() / 10.0,
            (sum_b as f64 / n * 10.0).round() / 10.0,
        ],
        "mean_rgba": [
            (sum_r as f64 / n * 10.0).round() / 10.0,
            (sum_g as f64 / n * 10.0).round() / 10.0,
            (sum_b as f64 / n * 10.0).round() / 10.0,
            (sum_a as f64 / n * 10.0).round() / 10.0,
        ],
        "luminance_percentiles": {
            "p5": (f64::from(percentile(0.05)) / 255.0 * 1000.0).round() / 1000.0,
            "p50": (f64::from(percentile(0.50)) / 255.0 * 1000.0).round() / 1000.0,
            "p95": (f64::from(percentile(0.95)) / 255.0 * 1000.0).round() / 1000.0,
        },
        "saturation_mean": ((if ink_pixels > 0 { sat_covered_sum / ink_pixels as f64 } else { sat_sum / n }) * 10_000.0).round() / 10_000.0,
        "edge_fragmentation_ratio": edge_fragmentation_ratio,
        "luminance": {
            "mean": (lum_sum / n * 10.0).round() / 10.0,
            "p05": percentile(0.05),
            "p25": percentile(0.25),
            "p50": percentile(0.50),
            "p75": percentile(0.75),
            "p95": percentile(0.95),
        },
        "elapsed_ms": started.elapsed().as_millis() as u64,
    }))
}

fn point_to_segment_dist(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-9 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
    let cx = ax + t * dx;
    let cy = ay + t * dy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn object_hits_pixel(obj: &yanshi_core::Object, px: f64, py: f64, radius: f64) -> Option<(f64, [f64; 4])> {
    let d = &obj.data;
    // 1. 笔触类对象（含 points 数组）：精确计算点到折线段最小距离并与笔宽半径比对
    if let Some(pts) = d.get("points").and_then(Value::as_array) {
        let mut parsed: Vec<(f64, f64)> = Vec::with_capacity(pts.len());
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for pt in pts {
            let xy = if let Some(a) = pt.as_array() {
                if a.len() >= 2 {
                    match (a[0].as_f64(), a[1].as_f64()) {
                        (Some(x), Some(y)) => Some((x, y)),
                        _ => None,
                    }
                } else {
                    None
                }
            } else if let Some(o) = pt.as_object() {
                match (o.get("x").and_then(Value::as_f64), o.get("y").and_then(Value::as_f64)) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => None,
                }
            } else {
                None
            };
            if let Some((x, y)) = xy {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                parsed.push((x, y));
            }
        }
        if !parsed.is_empty() {
            let stroke_w = d
                .get("size")
                .or_else(|| d.get("width"))
                .and_then(Value::as_f64)
                .unwrap_or(8.0)
                .max(1.0);
            let half_w = stroke_w * 0.5 + radius;
            let bbox = [min_x - half_w, min_y - half_w, max_x + half_w, max_y + half_w];
            if px < bbox[0] || px > bbox[2] || py < bbox[1] || py > bbox[3] {
                return None;
            }
            let mut min_dist = f64::INFINITY;
            if parsed.len() == 1 {
                min_dist = ((px - parsed[0].0).powi(2) + (py - parsed[0].1).powi(2)).sqrt();
            } else {
                for seg in parsed.windows(2) {
                    let dist = point_to_segment_dist(px, py, seg[0].0, seg[0].1, seg[1].0, seg[1].1);
                    if dist < min_dist {
                        min_dist = dist;
                    }
                }
            }
            if min_dist <= half_w {
                return Some((min_dist, [min_x, min_y, max_x - min_x, max_y - min_y]));
            }
            return None;
        }
    }

    // 2. 矩形 / 几何区域 / 位图 / 文字对象：提取 x/y/w/h 或 bounds
    let rect_opt = d
        .get("bounds")
        .or_else(|| d.get("rect"))
        .or_else(|| d.get("geometry"))
        .or(Some(d));
    if let Some(ro) = rect_opt.and_then(Value::as_object) {
        // 2a. 标准 draw_shape geometry.bbox: [x, y, w, h] 或 {x, y, w, h}
        if let Some(bv) = ro.get("bbox") {
            let parsed_bbox = if let Some(arr) = bv.as_array() {
                if arr.len() >= 4 {
                    match (arr[0].as_f64(), arr[1].as_f64(), arr[2].as_f64(), arr[3].as_f64()) {
                        (Some(x0), Some(y0), Some(w), Some(h)) => Some((x0, y0, w, h)),
                        _ => None,
                    }
                } else {
                    None
                }
            } else if let Some(bo) = bv.as_object() {
                match (
                    bo.get("x").and_then(Value::as_f64),
                    bo.get("y").and_then(Value::as_f64),
                    bo.get("w").or_else(|| bo.get("width")).and_then(Value::as_f64),
                    bo.get("h").or_else(|| bo.get("height")).and_then(Value::as_f64),
                ) {
                    (Some(x0), Some(y0), Some(w), Some(h)) => Some((x0, y0, w, h)),
                    _ => None,
                }
            } else {
                None
            };
            if let Some((x0, y0, w, h)) = parsed_bbox {
                if w > 0.0
                    && h > 0.0
                    && px >= x0 - radius
                    && px <= x0 + w + radius
                    && py >= y0 - radius
                    && py <= y0 + h + radius
                {
                    return Some((0.0, [x0, y0, w, h]));
                }
            }
        }
        // 2a-bis. 归一化后的 path geometry.subpaths: [{start:[x,y], segments:[{to:[x,y], c1?, c2?}]}]
        if let Some(subs) = ro.get("subpaths").and_then(Value::as_array) {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            let mut push_pt = |v: Option<&Value>| {
                if let Some(a) = v.and_then(Value::as_array) {
                    if a.len() >= 2 {
                        if let (Some(x), Some(y)) = (a[0].as_f64(), a[1].as_f64()) {
                            min_x = min_x.min(x);
                            max_x = max_x.max(x);
                            min_y = min_y.min(y);
                            max_y = max_y.max(y);
                        }
                    }
                }
            };
            for sp in subs {
                push_pt(sp.get("start"));
                if let Some(segs) = sp.get("segments").and_then(Value::as_array) {
                    for seg in segs {
                        push_pt(seg.get("to"));
                        push_pt(seg.get("c1"));
                        push_pt(seg.get("c2"));
                    }
                }
            }
            if min_x.is_finite()
                && px >= min_x - radius
                && px <= max_x + radius
                && py >= min_y - radius
                && py <= max_y + radius
            {
                return Some((0.0, [min_x, min_y, (max_x - min_x).max(1.0), (max_y - min_y).max(1.0)]));
            }
        }
        // 2b. SVG path 字符串 geometry.d: "M x y C ... Z"
        if let Some(d_str) = ro.get("d").and_then(Value::as_str) {
            let nums: Vec<f64> = d_str
                .split(|c: char| !c.is_ascii_digit() && c != '.' && c != '-' && c != '+')
                .filter(|s| !s.is_empty())
                .filter_map(|s| s.parse::<f64>().ok())
                .collect();
            if nums.len() >= 2 {
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for pair in nums.chunks_exact(2) {
                    min_x = min_x.min(pair[0]);
                    max_x = max_x.max(pair[0]);
                    min_y = min_y.min(pair[1]);
                    max_y = max_y.max(pair[1]);
                }
                if px >= min_x - radius && px <= max_x + radius && py >= min_y - radius && py <= max_y + radius {
                    return Some((0.0, [min_x, min_y, (max_x - min_x).max(1.0), (max_y - min_y).max(1.0)]));
                }
            }
        }
        // 2c. 常规 x/y/w/h 或 cx/cy/rx/ry 或印章 size
        if let (Some(x), Some(y)) = (
            ro.get("x").or_else(|| ro.get("cx")).and_then(Value::as_f64),
            ro.get("y").or_else(|| ro.get("cy")).and_then(Value::as_f64),
        ) {
            let w = ro
                .get("w")
                .or_else(|| ro.get("width"))
                .or_else(|| ro.get("size"))
                .and_then(Value::as_f64)
                .or_else(|| ro.get("rx").and_then(Value::as_f64).map(|r| r * 2.0))
                .unwrap_or(0.0);
            let h = ro
                .get("h")
                .or_else(|| ro.get("height"))
                .or_else(|| ro.get("size"))
                .and_then(Value::as_f64)
                .or_else(|| ro.get("ry").and_then(Value::as_f64).map(|r| r * 2.0))
                .unwrap_or(0.0);
            if w > 0.0 && h > 0.0 {
                let (x0, y0) = if ro.contains_key("cx") {
                    (x - w * 0.5, y - h * 0.5)
                } else {
                    (x, y)
                };
                if px >= x0 - radius && px <= x0 + w + radius && py >= y0 - radius && py <= y0 + h + radius {
                    return Some((0.0, [x0, y0, w, h]));
                }
            }
        }
    }
    None
}

/// 像素级笔迹溯源（`inspect_pixel_ops`）：反查覆盖指定画布像素 `(x, y)` 的所有有效对象/笔触，
/// 按图层 z_index 降序与绘制顺序降序排列（最顶层优先），彻底终结盲翻 JSONL 排查串色/黑点的问题。
pub(super) fn read_inspect_pixel_ops(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let x = args
        .get("x")
        .and_then(Value::as_f64)
        .ok_or_else(|| err_detail!(InvalidArgument, "缺少必填数字参数 x"))?;
    let y = args
        .get("y")
        .and_then(Value::as_f64)
        .ok_or_else(|| err_detail!(InvalidArgument, "缺少必填数字参数 y"))?;
    let radius = args
        .get("radius")
        .and_then(Value::as_f64)
        .unwrap_or(4.0)
        .clamp(0.0, 256.0);
    let layer_filter = optional_str(args, "layer_id");
    let include_hidden = optional_bool(args, "include_hidden").unwrap_or(false);
    let limit = optional_count(args, "limit")?
        .map(|v| (v as usize).clamp(1, 200))
        .unwrap_or(32);

    let state = document_state(ctx)?;
    let mut hits: Vec<(i64, u64, f64, Value)> = Vec::new();
    for obj in state.alive_objects() {
        if !include_hidden && (!obj.visible || !obj.enabled) {
            continue;
        }
        if let Some(ref lf) = layer_filter {
            if obj.layer_id != *lf {
                continue;
            }
        }
        let layer_meta = state.layers.get(&obj.layer_id);
        if !include_hidden && layer_meta.is_some_and(|l| !l.visible) {
            continue;
        }
        if let Some((dist, bbox)) = object_hits_pixel(obj, x, y, radius) {
            let lz = layer_meta.map(|l| l.z_index).unwrap_or(0);
            let lname = layer_meta.map(|l| l.name.as_str()).unwrap_or("");
            let label = obj.metadata.get("label").cloned().unwrap_or(Value::Null);
            let brush = obj.data.get("brush").cloned().unwrap_or(Value::Null);
            let color = obj.data.get("color").cloned().unwrap_or(Value::Null);
            hits.push((
                lz,
                obj.seq,
                dist,
                json!({
                    "object_id": obj.id,
                    "seq": obj.seq,
                    "layer_id": obj.layer_id,
                    "layer_name": lname,
                    "layer_z_index": lz,
                    "type": object_type_name(obj.object_type),
                    "distance_px": (dist * 100.0).round() / 100.0,
                    "bbox": bbox,
                    "label": label,
                    "brush": brush,
                    "color": color,
                    "created_by": obj.created_by,
                }),
            ));
        }
    }
    // 最顶层、最新落笔的对象排在最前面
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let total_hits = hits.len();
    let matches: Vec<Value> = hits.into_iter().take(limit).map(|x| x.3).collect();
    Ok(json!({
        "ok": true,
        "x": x,
        "y": y,
        "radius": radius,
        "total_hits": total_hits,
        "count": matches.len(),
        "matches": matches,
    }))
}
