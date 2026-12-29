//! 项目包校验/导入与文档生命周期工具（从 `tools.rs` 拆出）。

use super::*;

pub(super) fn write_verify_package(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let path = require_str(args, "path")?;
    let export_dir = export_root_for(ctx.workspace.root_path());
    let (bytes, _) = crate::file_source::resolve_package_path(
        &path,
        ctx.workspace.root_path(),
        &export_dir,
        crate::file_source::max_upload_bytes(),
    )?;
    let workspace = &*ctx.workspace;
    let report = crate::verify::verify_package_bytes(&bytes, &|payload| {
        let origin_drawn = match payload.get("origin").and_then(Value::as_str) {
            Some(origin) => origin == "drawn",
            None => payload
                .get("source")
                .and_then(|source| source.get("brush"))
                .and_then(Value::as_str)
                .is_some(),
        };
        origin_drawn
            && payload
                .get("source")
                .is_some_and(|source| brush_source_is_replayable(workspace, source))
    })?;
    Ok(json!({
        "ok": true,
        "path": path,
        "complete": report.complete,
        "referenced": report.referenced,
        "present": report.present,
        "present_and_referenced": report.present_and_referenced,
        "missing_total": report.missing_total,
        "missing_body": report.missing_body,
        "missing_derived": report.missing_derived,
        "omitted": report.omitted,
        "omitted_declared": report.omitted_declared,
        "unparsable_lines": report.unparsable_lines,
        "missing_body_hashes": report.missing_body_hashes,
        "missing_derived_hashes": report.missing_derived_hashes,
        "omitted_hashes": report.omitted_hashes,
        "warnings": report.warnings,
        "stroke_count": report.stroke_count,
        "stroke_reverted_excluded": report.stroke_reverted_excluded,
    }))
}

pub(super) fn write_import_project(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let path = require_str(args, "path")?;
    let doc_id = optional_str(args, "doc_id");
    if let Some(target) = &doc_id {
        crate::ensure_doc_scope(&ctx.doc_id, ctx.role, target)?;
    }
    let export_dir = export_root_for(ctx.workspace.root_path());
    let (bytes, _) = crate::file_source::resolve_package_path(
        &path,
        ctx.workspace.root_path(),
        &export_dir,
        crate::file_source::max_upload_bytes(),
    )?;
    let missing_blob_policy =
        optional_str(args, "missing_blob_policy").unwrap_or_else(|| "error".to_owned());
    let value = ctx.workspace.import_project_with_policy(
        &bytes,
        doc_id.as_deref(),
        &missing_blob_policy,
    )?;
    Ok(value)
}

pub(super) fn write_delete_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    if !ctx.owner && !matches!(ctx.role, crate::token::Role::Owner) {
        return Err(err_detail!(
            PermissionDenied,
            format!(
                "delete_document 需要 owner 角色（当前角色：{}）",
                ctx.role.as_str()
            )
        ));
    }
    let document_id = require_str(args, "document_id")?;
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &document_id)?;
    ctx.workspace.delete_document(&document_id)
}

pub(super) fn write_release_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let document_id = require_str(args, "document_id")?;
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &document_id)?;
    if !ctx.workspace.document_exists(&document_id) {
        return Err(err_detail!(
            ReferenceNotFound,
            format!("文档 {document_id} 不存在（内存里没有、磁盘上也没有），没有什么可放下")
        ));
    }
    let closed = ctx.workspace.close_document(&document_id);
    let persisted = ctx.workspace.document_exists(&document_id);
    Ok(json!({
        "document_id": document_id,
        "closed": closed,
        "persisted": persisted,
        "deleted": false,
        "note": if persisted {
            "已关闭内存中的文档；磁盘上的工作区仍然保留（要真删请用 delete_document）"
        } else {
            "已关闭内存中的文档；工作区没有文件后端，磁盘上没有保留"
        },
    }))
}

pub(super) fn write_reopen_document(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let document_id = require_str(args, "document_id")?;
    crate::ensure_doc_scope(&ctx.doc_id, ctx.role, &document_id)?;
    let was_open = ctx.workspace.document(&document_id).is_some();
    let document = ctx.workspace.open_document(&document_id)?;
    let (width, height) = {
        let state = document.state();
        (state.width, state.height)
    };
    let atoms = document.atom_count();
    let head_seq = document.head_seq();
    Ok(json!({
        "document_id": document_id,
        "opened": true,
        "reopened": !was_open,
        "width": width,
        "height": height,
        "atoms": atoms,
        "head_seq": head_seq,
        "note": if was_open {
            "该文档已在内存里，直接返回，未重复加载"
        } else {
            "已从磁盘原子日志重新装入内存"
        },
    }))
}
