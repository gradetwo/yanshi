//! 分块文档导入路由（由 `server.rs` 拆分）。

use super::*;

pub(super) fn import_dir(root: &std::path::Path) -> PathBuf {
    root.join(".imports")
}

pub(super) fn is_safe_upload_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub(super) const DEFAULT_MAX_IMPORT_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const _: () = assert!(DEFAULT_MAX_IMPORT_TOTAL_BYTES > 349 * 1024 * 1024);

pub(super) fn max_import_total_bytes() -> u64 {
    std::env::var("YANSHI_MAX_IMPORT_TOTAL_BYTES")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_MAX_IMPORT_TOTAL_BYTES)
}

pub(super) fn import_document(state: &ServerState, request: &Request) -> Response {
    if let Some(response) = require_write_access(state, request) {
        return response;
    }
    let Some(root) = state.options.root.clone() else {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(
                "导入工程包需要落盘工作区（启动时给 --root）⇒ 纯内存模式没有地方放它".to_owned(),
            ),
        ));
    };
    if request.param("begin").is_some() {
        return import_begin(&root);
    }
    let Some(upload_id) = request.param("upload").map(str::to_owned) else {
        return crate::http::bad_request(
            "导入工程包要分三步：① ?begin=1 建会话；② ?upload=<id>&offset=<已上传字节数> 传分片；\
             ③ ?upload=<id>&finish=1 落盘并签发令牌",
        );
    };
    if !is_safe_upload_id(&upload_id) {
        return crate::http::bad_request("upload id 形状不合法（只允许字母数字与 -_）");
    }
    if request.param("finish").is_some() {
        return import_finish(state, request, &upload_id);
    }
    import_chunk(request, &root, &upload_id)
}

pub(super) fn import_begin(root: &std::path::Path) -> Response {
    let dir = import_dir(root);
    if let Err(error) = std::fs::create_dir_all(&dir) {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!("建不了导入临时目录 {}：{error}", dir.display())),
        ));
    }
    let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(24 * 3600);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let stale = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .map(|modified| modified < cutoff)
                .unwrap_or(false);
            if stale {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let upload_id = yanshi_core::Ulid::new().encode();
    let path = dir.join(format!("{upload_id}.part"));
    if let Err(error) = std::fs::write(&path, []) {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!("建不了上传文件 {}：{error}", asset_label(&path))),
        ));
    }
    Response::json(
        200,
        &json!({
            "ok": true,
            "upload_id": upload_id,
            "received": 0,
            "max_chunk_bytes": crate::http::MAX_BODY_BYTES,
            "max_total_bytes": max_import_total_bytes(),
        }),
    )
}

pub(super) fn import_chunk(request: &Request, root: &std::path::Path, upload_id: &str) -> Response {
    let path = import_dir(root).join(format!("{upload_id}.part"));
    let Ok(metadata) = std::fs::metadata(&path) else {
        return Response::from_error(&YanshiError::new(
            ErrorCode::ReferenceNotFound,
            ErrorContext::detail(format!(
                "上传会话 {upload_id} 不存在（可能已过期被清理）⇒ 请从 ?begin=1 重新开始"
            )),
        ));
    };
    let received = metadata.len();
    let Some(offset) = request
        .param("offset")
        .and_then(|text| text.parse::<u64>().ok())
    else {
        return crate::http::bad_request(
            "分片要带 ?offset=<服务端已收到的字节数>（begin/finish 两回复里都有）",
        );
    };
    if offset != received {
        return Response::from_error(&YanshiError::new(
            ErrorCode::Conflict,
            ErrorContext::detail(format!(
                "分片偏移不符：服务端已经有 {received} 字节，而这一片从 {offset} 开始 ⇒ 请从 {received} 续传（少一段会让导入出来的文档悄悄缺内容）"
            )),
        ));
    }
    let projected = received.saturating_add(request.body.len() as u64);
    let cap = max_import_total_bytes();
    if projected > cap {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!(
                "这一片会让累计上传达到 {projected} 字节，超过单会话上限 {cap} ⇒ 请改用更大的工程包存储位置，或提高环境变量 YANSHI_MAX_IMPORT_TOTAL_BYTES（当前已收到 {received} 字节）"
            )),
        ));
    }
    let appended = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new().append(true).open(&path)?;
        file.write_all(&request.body)?;
        file.flush()
    })();
    if let Err(error) = appended {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PreconditionFailed,
            ErrorContext::detail(format!("写不进上传文件 {}：{error}", asset_label(&path))),
        ));
    }
    Response::json(
        200,
        &json!({
            "ok": true,
            "upload_id": upload_id,
            "received": received + request.body.len() as u64,
        }),
    )
}

pub(super) fn import_finish(state: &ServerState, request: &Request, upload_id: &str) -> Response {
    let Some(root) = state.options.root.as_ref() else {
        return internal("导入收尾时工作区根目录消失了");
    };
    let path = import_dir(root).join(format!("{upload_id}.part"));
    let Ok(bytes) = std::fs::read(&path) else {
        return Response::from_error(&YanshiError::new(
            ErrorCode::ReferenceNotFound,
            ErrorContext::detail(format!(
                "上传会话 {upload_id} 不存在（可能已过期被清理）⇒ 请重新上传"
            )),
        ));
    };
    let _ = std::fs::remove_file(&path);
    if bytes.is_empty() {
        return crate::http::bad_request("上传内容为空 ⇒ 这不是一个 .yanshi 工程包");
    }
    let doc_id = match request.param("doc_id") {
        None => None,
        Some(raw) => {
            if let Err(error) = yanshi_server::persist::FileStore::validate_doc_id(raw) {
                return Response::from_error(&error);
            }
            Some(raw.to_owned())
        }
    };
    let actor = "human:web";
    let Ok(mut workspace) = state.workspace.write() else {
        return internal("工作区锁中毒");
    };
    let imported = match workspace.import_project(&bytes, doc_id.as_deref()) {
        Ok(value) => value,
        Err(error) => return Response::from_error(&error),
    };
    let Some(doc_id) = imported.get("doc_id").and_then(Value::as_str) else {
        return internal("导入成功却没有回 doc_id");
    };
    let (token, evicted) = match workspace.issue_token(doc_id, actor, Role::Editor) {
        Ok(pair) => pair,
        Err(error) => return Response::from_error(&error),
    };
    Response::json(
        200,
        &json!({
            "ok": true,
            "doc_id": doc_id,
            "token": token.as_str(),
            "tokens_evicted": evicted,
            "url": format!("/?doc={doc_id}&token={token}"),
            "atoms": imported.get("atoms").cloned().unwrap_or(Value::Null),
            "blobs": imported.get("blobs").cloned().unwrap_or(Value::Null),
            "entries": imported.get("entries").cloned().unwrap_or(Value::Null),
            "had_render": imported.get("had_render").cloned().unwrap_or(Value::Null),
        }),
    )
}
