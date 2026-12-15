//! 协作建议（suggest / preview / accept / reject）工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn write_suggest(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let patch = require_array(args, "patch")?;
    if patch.is_empty() {
        return Err(err_detail!(InvalidArgument, "patch 不能为空"));
    }
    if patch.len() > 64 {
        bail_invalid!("patch 步骤过多（{} > 64）", patch.len());
    }
    for (index, step) in patch.iter().enumerate() {
        let Some(object) = step.as_object() else {
            bail_invalid!("patch[{index}] 必须是对象");
        };
        let Some(tool) = object.get("tool").and_then(Value::as_str) else {
            bail_invalid!("patch[{index}] 缺少 tool");
        };
        if tool.trim().is_empty() {
            bail_invalid!("patch[{index}] 的 tool 为空");
        }
        if let Some(arguments) = object.get("arguments") {
            if !arguments.is_object() {
                bail_invalid!("patch[{index}] 的 arguments 必须是对象");
            }
        }
    }
    let priority = match args.get("priority").and_then(Value::as_i64) {
        None => 5,
        Some(value) if (0..=9).contains(&value) => value,
        Some(value) => {
            return Err(err_detail!(
                InvalidArgument,
                format!("priority 必须在 0..9 内，得到 {value}")
            ))
        }
    };
    let annotation_id = optional_str(args, "annotation_id");
    let result = ctx.commit(
        AtomKind::Suggest,
        json!({
            "patch": patch,
            "annotation_id": annotation_id,
            "summary": optional_str(args, "summary"),
            "priority": priority,
        }),
    )?;
    let mut annotation_linked = false;
    if let Some(annotation_id) = annotation_id.as_deref() {
        let now = ctx.now;
        let document = ctx.workspace.document_mut(&ctx.doc_id)?;
        document
            .annotations_mut()
            .link_suggestion(annotation_id, &result.atom_id, now)?;
        annotation_linked = true;
    }
    Ok(json!({
        "suggestion_id": result.atom_id,
        "seq": result.seq,
        "steps": patch.len(),
        "priority": priority,
        "annotation_id": annotation_id,
        "annotation_linked": annotation_linked,
    }))
}

fn all_implemented_profiles() -> Vec<Profile> {
    vec![
        Profile::Core,
        Profile::History,
        Profile::Annotation,
        Profile::Collab,
        Profile::Structure,
        Profile::Retouch,
    ]
}

pub(super) fn read_preview_suggestion(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let suggestion_id = optional_str(args, "suggestion_id");
    let patch = if let Some(patch) = args.get("patch") {
        patch
            .as_array()
            .cloned()
            .ok_or_else(|| err_detail!(InvalidArgument, "patch 必须是数组"))?
    } else {
        let Some(suggestion_id) = suggestion_id.clone() else {
            return Err(err_detail!(InvalidArgument, "需要 suggestion_id 或 patch"));
        };
        let document = open_doc(ctx)?;
        let atom = document.log().get(&suggestion_id).ok_or_else(|| {
            err_detail!(
                ReferenceNotFound,
                format!("建议 {suggestion_id} 不在日志中")
            )
        })?;
        if atom.kind != AtomKind::Suggest {
            bail_invalid!("{suggestion_id} 不是建议（suggest）原子");
        }
        atom.payload
            .get("patch")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let registry = ToolRegistry::with_profiles(&all_implemented_profiles());
    let mut steps = Vec::new();
    let mut invalid = 0usize;
    let mut aggregate_affects = "none";
    let mut aggregate_region: Option<Bbox> = None;
    let (mut known_layers, mut known_objects) = {
        let state = document_state(ctx)?;
        let layers: BTreeSet<String> = state
            .alive_layers()
            .iter()
            .map(|layer| layer.id.clone())
            .collect();
        let objects: BTreeSet<String> = state
            .alive_objects()
            .iter()
            .map(|object| object.id.clone())
            .collect();
        (layers, objects)
    };
    for (index, step) in patch.iter().enumerate() {
        let tool = step
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let step_args = step.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let (affects, region) = estimate_step_impact(&tool, &step_args);
        let mut entry = json!({
            "index": index,
            "tool": tool,
            "class": tool_class(&tool),
            "affects": affects,
            "estimated_region": region.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
            "layer_id": step_args.get("layer_id").cloned().unwrap_or(Value::Null),
            "object_id": step_args.get("object_id").cloned().unwrap_or(Value::Null),
        });
        match affects {
            "document" => aggregate_affects = "document",
            "layer" if aggregate_affects != "document" => aggregate_affects = "layer",
            "region" if aggregate_affects == "none" => aggregate_affects = "region",
            _ => {}
        }
        if let Some(bbox) = region {
            aggregate_region = Some(match aggregate_region {
                Some(existing) => existing.union(&bbox),
                None => bbox,
            });
        }
        match check_single_step(
            &registry,
            &tool,
            &step_args,
            &mut known_layers,
            &mut known_objects,
        ) {
            Ok(()) => entry["valid"] = json!(true),
            Err(error) => {
                invalid += 1;
                entry["valid"] = json!(false);
                entry["error"] = json!(format!("{:?}", error.context.detail));
            }
        }
        steps.push(entry);
    }
    Ok(json!({
        "suggestion_id": suggestion_id,
        "steps": steps,
        "total_steps": patch.len(),
        "invalid_steps": invalid,
        "applicable": invalid == 0 && !patch.is_empty(),
        "estimated_dirty": aggregate_affects,
        "estimated_region": aggregate_region.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
        "notes": "静态检查：工具存在性、mutating、参数形状与效果类取值范围；\
                  个别工具的运行期限制（如外扩上限）在应用时最终判定",
    }))
}

fn preview_effect_check(tool: &str, args: &Value) -> Result<()> {
    let (kind, key) = match tool {
        "add_adjustment" => (EffectKind::Adjustment, "adjustment_type"),
        "add_filter" => (EffectKind::Filter, "filter_name"),
        _ => return Ok(()),
    };
    let Some(name) = args.get(key).and_then(Value::as_str) else {
        return Ok(());
    };
    let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
    validate_effect(kind, name, &params)
}

pub(super) struct SuggestScope {
    /// `document` / `layer` / `region` / `none`。
    affects: &'static str,
    /// 区域并集。
    region: Option<Bbox>,
    /// 涉及的图层 id。
    layers: BTreeSet<String>,
    /// 涉及的对象 id。
    objects: BTreeSet<String>,
}

pub(super) fn suggestion_scope(patch: &[Value]) -> SuggestScope {
    let mut scope = SuggestScope {
        affects: "none",
        region: None,
        layers: BTreeSet::new(),
        objects: BTreeSet::new(),
    };
    for step in patch {
        let Some(object) = step.as_object() else {
            continue;
        };
        let tool = object
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let args = object
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let (affects, region) = estimate_step_impact(tool, &args);
        match affects {
            "document" => scope.affects = "document",
            "layer" if scope.affects != "document" => scope.affects = "layer",
            "region" if scope.affects == "none" => scope.affects = "region",
            _ => {}
        }
        if let Some(bbox) = region {
            scope.region = Some(match scope.region {
                Some(existing) => existing.union(&bbox),
                None => bbox,
            });
        }
        if let Some(layer_id) = args.get("layer_id").and_then(Value::as_str) {
            scope.layers.insert(layer_id.to_owned());
        }
        if let Some(object_id) = args.get("object_id").and_then(Value::as_str) {
            scope.objects.insert(object_id.to_owned());
        }
    }
    scope
}

pub(super) fn scopes_conflict(a: &SuggestScope, b: &SuggestScope) -> Option<String> {
    if a.affects == "document" || b.affects == "document" {
        return Some("两者之一会改变图层结构（整文档失效）".to_owned());
    }
    if !a.objects.is_disjoint(&b.objects) {
        return Some("两者修改同一个对象".to_owned());
    }
    let layer_level = |scope: &SuggestScope| scope.affects == "layer";
    if layer_level(a) || layer_level(b) {
        if !a.layers.is_disjoint(&b.layers) {
            return Some("同图层上存在作用于整层的改动（调整/滤镜）".to_owned());
        }
        if layer_level(a) && !a.layers.is_disjoint(&b.layers) {
            return Some("一方作用于整层，另一方也改动该层".to_owned());
        }
    }
    match (a.region, b.region) {
        (Some(left), Some(right)) if left.intersects(&right) => {
            Some("两者的影响区域相交".to_owned())
        }
        _ => None,
    }
}

fn check_single_step(
    registry: &ToolRegistry,
    tool: &str,
    args: &Value,
    layers: &mut BTreeSet<String>,
    objects: &mut BTreeSet<String>,
) -> Result<()> {
    let spec = registry
        .get(tool)
        .ok_or_else(|| err_detail!(InvalidArgument, format!("未知工具 {tool}")))?;
    if !spec.mutating {
        bail_invalid!("{tool} 是只读工具，不能作为补丁步骤");
    }
    validate_args(spec, args)?;
    preview_effect_check(tool, args)?;
    check_step_order(tool, args, layers, objects)
}

fn preflight_patch(ctx: &mut ToolContext<'_>, patch: &[Value]) -> Result<()> {
    let registry = ToolRegistry::with_profiles(&all_implemented_profiles());
    let (mut layers, mut objects) = {
        let state = document_state(ctx)?;
        (
            state
                .alive_layers()
                .iter()
                .map(|layer| layer.id.clone())
                .collect::<BTreeSet<String>>(),
            state
                .alive_objects()
                .iter()
                .map(|object| object.id.clone())
                .collect::<BTreeSet<String>>(),
        )
    };
    for step in patch {
        let tool = step
            .get("tool")
            .and_then(Value::as_str)
            .ok_or_else(|| err_detail!(InvalidArgument, "补丁步骤缺少 tool"))?;
        let args = step.get("arguments").cloned().unwrap_or_else(|| json!({}));
        check_single_step(&registry, tool, &args, &mut layers, &mut objects)?;
    }
    Ok(())
}

fn check_step_order(
    tool: &str,
    args: &Value,
    layers: &mut BTreeSet<String>,
    objects: &mut BTreeSet<String>,
) -> Result<()> {
    let layer_id = args.get("layer_id").and_then(Value::as_str);
    let object_id = args.get("object_id").and_then(Value::as_str);
    let creates_layer = tool == "create_layer";
    let creates_object = matches!(
        tool,
        "create_object"
            | "import_image"
            | "draw_stroke"
            | "draw_shape"
            | "draw_text"
            | "fill"
            | "erase"
            | "retouch"
            | "liquify"
            | "clone_stamp"
            | "heal_stamp"
            | "smudge"
            | "patch"
            | "add_adjustment"
            | "add_filter"
    );
    let deletes_layer = tool == "delete_layer";
    let deletes_object = matches!(tool, "delete_object" | "tombstone");

    if !creates_layer && !deletes_layer {
        if let Some(layer_id) = layer_id {
            if !layers.contains(layer_id) {
                return Err(err_detail!(
                    ReferenceNotFound,
                    format!("该步骤引用的图层 {layer_id} 在此时尚未创建（补丁顺序问题）")
                ));
            }
        }
    }
    if !creates_object && !deletes_object {
        if let Some(object_id) = object_id {
            if !objects.contains(object_id) {
                return Err(err_detail!(
                    ReferenceNotFound,
                    format!("该步骤引用的对象 {object_id} 在此时不存在（补丁顺序问题）")
                ));
            }
        }
    }
    if creates_layer {
        if let Some(layer_id) = layer_id {
            layers.insert(layer_id.to_owned());
        }
    }
    if creates_object {
        if let Some(object_id) = object_id {
            objects.insert(object_id.to_owned());
        }
    }
    if deletes_layer {
        if let Some(layer_id) = layer_id {
            layers.remove(layer_id);
        }
    }
    if deletes_object {
        if let Some(object_id) = object_id {
            objects.remove(object_id);
        }
    }
    Ok(())
}

fn estimate_step_impact(tool: &str, args: &Value) -> (&'static str, Option<Bbox>) {
    let number = |key: &str| args.get(key).and_then(Value::as_f64);
    let data = args.get("data");
    let lookup = |key: &str| -> Option<&Value> {
        args.get(key)
            .or_else(|| data.and_then(|data| data.get(key)))
    };
    let points_bbox = |margin: f64| -> Option<Bbox> {
        let points = lookup("points")?.as_array()?;
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for point in points {
            let pair = point.as_array()?;
            let x = pair.first()?.as_f64()?;
            let y = pair.get(1)?.as_f64()?;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        if !min_x.is_finite() {
            return None;
        }
        let margin = margin.max(0.0);
        Some(Bbox::new(
            min_x - margin,
            min_y - margin,
            (max_x - min_x) + margin * 2.0,
            (max_y - min_y) + margin * 2.0,
        ))
    };
    let region_bbox = || -> Option<Bbox> {
        args.get("region")
            .and_then(Bbox::from_value)
            .or_else(|| lookup("bbox").and_then(Bbox::from_value))
            .or_else(|| {
                data.and_then(|data| data.get("geometry"))
                    .and_then(|geometry| geometry.get("bbox"))
                    .and_then(Bbox::from_value)
            })
            .or_else(|| {
                let (x, y) = (number("x")?, number("y")?);
                Some(Bbox::new(x, y, number("w")?, number("h")?))
            })
    };
    if matches!(
        tool,
        "create_layer" | "reorder_layers" | "reorder_objects" | "delete_layer"
    ) {
        return ("document", None);
    }
    if tool.starts_with("add_adjustment")
        || tool.starts_with("add_filter")
        || tool.starts_with("update_adjustment")
        || tool.starts_with("update_filter")
    {
        return ("layer", None);
    }
    if tool == "set_property" {
        let key = args.get("key").and_then(Value::as_str).unwrap_or_default();
        return match key {
            "z_index" | "visible" | "layer_id" | "mask_id" | "style_id" | "type" => ("layer", None),
            _ => ("region", object_bbox_from_args(args)),
        };
    }
    if tool.starts_with("clone_stamp") || tool.starts_with("heal_stamp") || tool == "smudge" {
        let size = number("size").unwrap_or(24.0);
        let reach = number("source_offset")
            .map(f64::abs)
            .unwrap_or(0.0)
            .max(number("smudge_length").unwrap_or(0.0));
        return ("region", points_bbox(size / 2.0 + reach + 2.0));
    }
    if tool.starts_with("liquify") {
        let size = number("size").unwrap_or(80.0);
        let strength = number("strength").unwrap_or(0.5).abs().min(2.0);
        return ("region", points_bbox(size / 2.0 + strength * size + 2.0));
    }
    if tool == "patch" {
        let width = args
            .get("source_region")
            .and_then(Bbox::from_value)
            .map(|bbox| bbox.w)
            .unwrap_or(0.0);
        let height = args
            .get("source_region")
            .and_then(Bbox::from_value)
            .map(|bbox| bbox.h)
            .unwrap_or(0.0);
        let target = args.get("target").and_then(Value::as_array);
        return match target {
            Some(pair) => {
                let x = pair.first().and_then(Value::as_f64).unwrap_or(0.0);
                let y = pair.get(1).and_then(Value::as_f64).unwrap_or(0.0);
                ("region", Some(Bbox::new(x, y, width, height)))
            }
            None => ("region", None),
        };
    }
    if tool.starts_with("draw_") || tool == "fill" || tool == "erase" || tool == "import_image" {
        let size = number("size").unwrap_or(0.0);
        return ("region", points_bbox(size / 2.0 + 2.0).or_else(region_bbox));
    }
    if tool.starts_with("move_") || tool == "transform" || tool.starts_with("delete_") {
        return ("region", object_bbox_from_args(args));
    }
    if tool.starts_with("create_mask") {
        return ("layer", None);
    }
    ("unknown", None)
}

fn object_bbox_from_args(args: &Value) -> Option<Bbox> {
    args.get("region")
        .and_then(Bbox::from_value)
        .or_else(|| args.get("bbox").and_then(Bbox::from_value))
}

fn tool_class(tool: &str) -> &'static str {
    if tool.starts_with("add_adjustment")
        || tool.starts_with("add_filter")
        || tool.starts_with("update_adjustment")
        || tool.starts_with("update_filter")
    {
        "effect"
    } else if tool.starts_with("clone_stamp")
        || tool.starts_with("heal_stamp")
        || tool == "smudge"
        || tool == "patch"
        || tool.starts_with("liquify")
    {
        "retouch"
    } else if tool.starts_with("draw_")
        || tool == "fill"
        || tool == "erase"
        || tool.starts_with("move_")
        || tool == "transform"
    {
        "geometry"
    } else if tool.starts_with("create_")
        || tool.starts_with("reorder_")
        || tool == "set_property"
        || tool.starts_with("delete_")
    {
        "structure"
    } else {
        "other"
    }
}

pub(super) fn write_accept_suggestion(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let suggestion_id = require_str(args, "suggestion_id")?;
    accept_one(ctx, &suggestion_id)
}

pub(super) fn write_accept_suggestions(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let ids = require_array(args, "suggestion_ids")?;
    if ids.is_empty() {
        return Err(err_detail!(InvalidArgument, "suggestion_ids 不能为空"));
    }
    if ids.len() > 64 {
        bail_invalid!("一次最多接受 64 条建议（收到 {}）", ids.len());
    }
    let mut accepted = 0usize;
    let mut results = Vec::new();
    for value in ids {
        let Some(id) = value.as_str() else {
            results.push(json!({"suggestion_id": value, "ok": false, "error": "id 必须是字符串"}));
            continue;
        };
        match accept_one(ctx, id) {
            Ok(result) => {
                accepted += 1;
                results.push(json!({
                    "suggestion_id": id,
                    "ok": true,
                    "applied_atom_ids": result["applied_atom_ids"],
                    "resolved_annotations": result["resolved_annotations"],
                }));
            }
            Err(error) => results.push(json!({
                "suggestion_id": id,
                "ok": false,
                "error_code": error.code.as_str(),
                "detail": error.context.detail,
            })),
        }
    }
    Ok(json!({
        "results": results,
        "accepted": accepted,
        "failed": results.len() - accepted,
        "pending_annotations": 0,
    }))
}

fn accept_one(ctx: &mut ToolContext<'_>, suggestion_id: &str) -> Result<Value> {
    let suggestion_id = suggestion_id.to_owned();
    let (patch, annotation_id) = {
        let document = open_doc(ctx)?;
        let atom = document.log().get(&suggestion_id).ok_or_else(|| {
            err_detail!(
                ReferenceNotFound,
                format!("建议 {suggestion_id} 不在日志中")
            )
            .with_atom(suggestion_id.clone())
        })?;
        if atom.kind != AtomKind::Suggest {
            bail_invalid!("{suggestion_id} 是 {} 原子，不是建议（suggest）", atom.kind);
        }
        let patch = atom
            .payload
            .get("patch")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let annotation_id = atom
            .payload
            .get("annotation_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        (patch, annotation_id)
    };
    if patch.is_empty() {
        return Err(err_detail!(InvalidArgument, "建议没有可重放的步骤"));
    }
    let (accepted_by, rejected_by) = {
        let document = open_doc(ctx)?;
        let mut accepted_by = None;
        let mut rejected_by = None;
        for atom in document.log().iter() {
            let target = atom.payload.get("target_atom_id").and_then(Value::as_str);
            if target != Some(suggestion_id.as_str()) {
                continue;
            }
            match atom.kind {
                AtomKind::AcceptSuggestion => accepted_by = Some(atom.id.clone()),
                AtomKind::RejectSuggestion => rejected_by = Some(atom.id.clone()),
                _ => {}
            }
        }
        (accepted_by, rejected_by)
    };
    if let Some(accept_atom) = accepted_by {
        return Ok(json!({
            "suggestion_id": suggestion_id,
            "applied_atom_ids": Vec::<String>::new(),
            "accept_atom_id": accept_atom,
            "resolved_annotations": Vec::<Value>::new(),
            "already_accepted": true,
            "note": "该建议此前已被接受，本次不重复施加效果",
        }));
    }
    if let Some(reject_atom) = rejected_by {
        return Err(err_detail!(
            PreconditionFailed,
            format!("建议 {suggestion_id} 已被拒绝（原子 {reject_atom}），不能接受已拒绝的建议")
        ));
    }
    preflight_patch(ctx, &patch)?;
    let registry = ToolRegistry::with_profiles(&all_implemented_profiles());
    let mut applied: Vec<String> = Vec::new();
    for (index, step) in patch.iter().enumerate() {
        let tool = step.get("tool").and_then(Value::as_str).unwrap_or_default();
        let step_args = step.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let spec = registry.get(tool).ok_or_else(|| {
            err_detail!(
                InvalidArgument,
                format!("patch[{index}] 引用了未知工具 {tool}")
            )
        })?;
        validate_args(spec, &step_args)?;
        let value = dispatch(spec, ctx, &step_args)?;
        if let Some(atom_id) = value.get("atom_id").and_then(Value::as_str) {
            applied.push(atom_id.to_owned());
        }
    }
    let result = ctx.commit(
        AtomKind::AcceptSuggestion,
        json!({
            "target_atom_id": suggestion_id,
            "applied_atom_ids": applied,
            "annotation_id": annotation_id,
        }),
    )?;
    let accept_atom = result.atom_id.clone();
    let (resolved, pending) = {
        let document = ctx
            .workspace
            .document_mut(&ctx.doc_id)
            .map_err(|_| err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id)))?;
        let filter = AnnotationFilter {
            status: Some(AnnotationStatus::Pending),
            suggestion_id: Some(suggestion_id.clone()),
            ..AnnotationFilter::default()
        };
        let ids: Vec<String> = document
            .annotations()
            .list(&filter)
            .into_iter()
            .map(|annotation| annotation.id)
            .collect();
        let mut resolved = Vec::new();
        for id in ids {
            resolved.push(document.annotations_mut().resolve(
                &id,
                Some(accept_atom.clone()),
                ctx.now,
            )?);
        }
        (resolved, document.annotations().pending_count())
    };
    Ok(json!({
        "suggestion_id": suggestion_id,
        "applied_atom_ids": applied,
        "accept_atom_id": accept_atom,
        "resolved_annotations": resolved,
        "pending_annotations": pending,
    }))
}

pub(super) fn write_reject_suggestion(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let suggestion_id = require_str(args, "suggestion_id")?;
    let reason = optional_str(args, "reason").unwrap_or_default();
    reject_one(ctx, &suggestion_id, &reason)
}

pub(super) fn write_reject_suggestions(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let ids = require_array(args, "suggestion_ids")?;
    if ids.is_empty() {
        return Err(err_detail!(InvalidArgument, "suggestion_ids 不能为空"));
    }
    if ids.len() > 64 {
        bail_invalid!("一次最多拒绝 64 条建议（收到 {}）", ids.len());
    }
    let reason = optional_str(args, "reason").unwrap_or_default();
    let mut rejected = 0usize;
    let mut results = Vec::new();
    for value in ids {
        let Some(id) = value.as_str() else {
            results.push(json!({"suggestion_id": value, "ok": false, "error": "id 必须是字符串"}));
            continue;
        };
        match reject_one(ctx, id, &reason) {
            Ok(result) => {
                rejected += 1;
                results.push(json!({
                    "suggestion_id": id,
                    "ok": true,
                    "already_rejected": result["already_rejected"],
                    "rejected_annotations": result["rejected_annotations"],
                }));
            }
            Err(error) => results.push(json!({
                "suggestion_id": id,
                "ok": false,
                "error_code": error.code.as_str(),
                "detail": error.context.detail,
            })),
        }
    }
    Ok(json!({
        "results": results,
        "rejected": rejected,
        "failed": results.len() - rejected,
    }))
}

fn reject_one(ctx: &mut ToolContext<'_>, suggestion_id: &str, reason: &str) -> Result<Value> {
    {
        let document = open_doc(ctx)?;
        let atom = document.log().get(suggestion_id).ok_or_else(|| {
            err_detail!(
                ReferenceNotFound,
                format!("建议 {suggestion_id} 不在日志中")
            )
            .with_atom(suggestion_id.to_owned())
        })?;
        if atom.kind != AtomKind::Suggest {
            bail_invalid!("{suggestion_id} 是 {} 原子，不是建议（suggest）", atom.kind);
        }
    }
    let (accepted_by, rejected_by) = {
        let document = open_doc(ctx)?;
        let mut accepted_by = None;
        let mut rejected_by = None;
        for atom in document.log().iter() {
            if atom.payload.get("target_atom_id").and_then(Value::as_str) != Some(suggestion_id) {
                continue;
            }
            match atom.kind {
                AtomKind::AcceptSuggestion => accepted_by = Some(atom.id.clone()),
                AtomKind::RejectSuggestion => rejected_by = Some(atom.id.clone()),
                _ => {}
            }
        }
        (accepted_by, rejected_by)
    };
    if let Some(reject_atom) = rejected_by {
        return Ok(json!({
            "suggestion_id": suggestion_id,
            "reason": reason,
            "rejected_annotations": Vec::<Value>::new(),
            "already_rejected": true,
            "reject_atom_id": reject_atom,
            "note": "该建议此前已被拒绝，本次不重复写入",
        }));
    }
    if let Some(accept_atom) = accepted_by {
        return Err(err_detail!(PreconditionFailed, format!("建议 {suggestion_id} 已被接受（原子 {accept_atom}），不能拒绝已接受的建议；如需撤销请用 revert")));
    }
    let result = ctx.commit(
        AtomKind::RejectSuggestion,
        json!({"target_atom_id": suggestion_id, "reason": reason}),
    )?;
    let (rejected_annotations, pending) = {
        let document = ctx
            .workspace
            .document_mut(&ctx.doc_id)
            .map_err(|_| err_detail!(ReferenceNotFound, format!("文档 {} 未打开", ctx.doc_id)))?;
        let filter = AnnotationFilter {
            status: Some(AnnotationStatus::Pending),
            suggestion_id: Some(suggestion_id.to_owned()),
            ..AnnotationFilter::default()
        };
        let ids: Vec<String> = document
            .annotations()
            .list(&filter)
            .into_iter()
            .map(|annotation| annotation.id)
            .collect();
        let mut rejected = Vec::new();
        for id in ids {
            rejected.push(document.annotations_mut().reject(&id, ctx.now)?);
        }
        (rejected, document.annotations().pending_count())
    };
    let _ = result;
    Ok(json!({
        "suggestion_id": suggestion_id,
        "reason": reason,
        "rejected_annotations": rejected_annotations,
        "pending_annotations": pending,
        "already_rejected": false,
    }))
}
