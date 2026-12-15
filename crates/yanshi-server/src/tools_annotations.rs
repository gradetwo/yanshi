//! 文档批注（annotations）增删改查工具（从 `tools.rs` 拆出）。

use super::*;

fn annotation_target(value: &Value) -> Result<AnnotationTarget> {
    let kind = value
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or("region");
    match kind {
        "object" => {
            let object_id = value
                .get("object_id")
                .and_then(Value::as_str)
                .ok_or_else(|| missing("target.object_id"))?;
            Ok(AnnotationTarget::Object {
                object_id: object_id.to_owned(),
            })
        }
        _ => {
            let bbox = value
                .get("bbox")
                .map(parse_bbox)
                .transpose()?
                .or_else(|| Bbox::from_value(value))
                .ok_or_else(|| missing("target.bbox"))?;
            Ok(AnnotationTarget::Region { bbox })
        }
    }
}

pub(super) fn write_create_annotation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let annotation_type = AnnotationType::parse(&require_str(args, "type")?)?;
    let intent = AnnotationIntent::parse(&require_str(args, "intent")?)?;
    let target = annotation_target(require_object(args, "target")?)?;
    let content = optional_str(args, "content").unwrap_or_default();
    let head_seq = ctx
        .workspace
        .document(&ctx.doc_id)
        .map(|document| document.head_seq())
        .unwrap_or(0);
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let id = document.annotations_mut().create(
        &ctx.doc_id,
        &ctx.actor,
        head_seq,
        NewAnnotation {
            annotation_type,
            target,
            content,
            intent,
            suggestion_id: optional_str(args, "suggestion_id"),
        },
        ctx.now,
    );
    let pending = document.annotations().pending_count();
    document.broadcaster_mut().publish_annotations(pending);
    Ok(json!({"annotation_id": id, "pending": pending, "head_seq": head_seq}))
}

pub(super) fn write_update_annotation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let id = require_str(args, "annotation_id")?;
    let content = optional_str(args, "content");
    let intent = optional_str(args, "intent")
        .map(|text| AnnotationIntent::parse(&text))
        .transpose()?;
    let reopen = match optional_str(args, "status") {
        None => false,
        Some(status) if status == "pending" => true,
        Some(other) => {
            return Err(err_detail!(InvalidArgument, format!("update_annotation 的 status 只支持 pending（重开），得到 {other}；解决/拒绝请用 resolve_annotation / reject_annotation")))
        }
    };
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let annotation = document
        .annotations_mut()
        .update(&id, content, intent, None, ctx.now)?;
    let annotation = if reopen {
        document.annotations_mut().reopen(&id, ctx.now)?
    } else {
        annotation
    };
    Ok(json!({"annotation": annotation, "pending": document.annotations().pending_count()}))
}

pub(super) fn write_delete_annotation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let id = require_str(args, "annotation_id")?;
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let annotation = document.annotations_mut().delete(&id, ctx.now)?;
    Ok(json!({ "annotation": annotation }))
}

pub(super) fn write_resolve_annotation(
    ctx: &mut ToolContext<'_>,
    args: &Value,
    status: AnnotationStatus,
) -> Result<Value> {
    let id = require_str(args, "annotation_id")?;
    let atom_id = optional_str(args, "atom_id");
    let document = ctx.workspace.document_mut(&ctx.doc_id)?;
    let annotation = match status {
        AnnotationStatus::Resolved => document.annotations_mut().resolve(&id, atom_id, ctx.now)?,
        _ => document.annotations_mut().reject(&id, ctx.now)?,
    };
    let pending = document.annotations().pending_count();
    Ok(json!({"annotation": annotation, "pending": pending}))
}

fn annotation_filter(args: &Value) -> Result<AnnotationFilter> {
    Ok(AnnotationFilter {
        status: optional_str(args, "status")
            .map(|text| AnnotationStatus::parse(&text))
            .transpose()?,
        actor: optional_str(args, "actor"),
        intent: optional_str(args, "intent")
            .map(|text| AnnotationIntent::parse(&text))
            .transpose()?,
        object_id: optional_str(args, "object_id"),
        suggestion_id: optional_str(args, "suggestion_id"),
    })
}

pub(super) fn read_list_annotations(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let filter = annotation_filter(args)?;
    let document = open_doc(ctx)?;
    let annotations = document.annotations().list(&filter);
    Ok(json!({
        "annotations": annotations,
        "count": annotations.len(),
        "pending": document.annotations().pending_count(),
    }))
}

pub(super) fn read_get_annotation(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let id = require_str(args, "annotation_id")?;
    let document = open_doc(ctx)?;
    let annotation = document.annotations().get(&id)?;
    Ok(json!({
        "annotation": annotation,
        "history": document.annotations().history(&id),
    }))
}
