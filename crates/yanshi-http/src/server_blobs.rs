//! Blob 上传、参考图鉴权与读取路由（由 `server.rs` 拆分）。

use super::*;

#[cfg(feature = "raw")]
pub(super) fn raw_upload_probe(body: &[u8]) -> Option<Value> {
    let probe = yanshi_render::probe_raw_source(body)?;
    Some(json!({
        "format": "raw",
        "source_format": probe.source_format,
        "make": probe.make,
        "model": probe.model,
    }))
}

#[cfg(not(feature = "raw"))]
pub(super) fn raw_upload_probe(_body: &[u8]) -> Option<Value> {
    None
}

pub(super) fn blob_upload(state: &ServerState, request: &Request) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    if !principal.role.can_edit() {
        return Response::from_error(&YanshiError::new(
            ErrorCode::PermissionDenied,
            ErrorContext::detail("该 token 不允许上传 blob"),
        ));
    }
    let limit = yanshi_server::file_source::max_upload_bytes();
    if request.body.is_empty() {
        return crate::http::bad_request("上传内容为空");
    }
    if request.body.len() > limit {
        return Response::json(
            413,
            &json!({"ok": false, "error_code": "resource_exhausted", "retryable": false,
                    "context": {"detail": format!("上传 {} 字节超过上限 {limit}", request.body.len())}}),
        );
    }
    let declared_mime = request
        .header("content-type")
        .unwrap_or("application/octet-stream")
        .to_owned();
    let mut mime_type = declared_mime.clone();
    let mut body = std::borrow::Cow::Borrowed(request.body.as_slice());
    let mut decoded_from = Value::Null;
    let encoded_original = request.header("x-yanshi-preserve-encoded") == Some("1");
    if encoded_original {
        mime_type = if request.body.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png".to_owned()
        } else if yanshi_render::jpeg::is_jpeg(&request.body) {
            "image/jpeg".to_owned()
        } else {
            return crate::http::bad_request("保留压缩参考图只支持 PNG/JPEG 字节");
        };
    } else if let Some(summary) = raw_upload_probe(&request.body) {
        decoded_from = summary;
        mime_type = yanshi_render::RAW_SOURCE_MIME.to_owned();
    } else if declared_mime.eq_ignore_ascii_case("image/png") {
        match yanshi_render::png::decode_png(&request.body) {
            Some((width, height, rgba)) => {
                decoded_from = json!({"format": "png", "width": width, "height": height});
                body = std::borrow::Cow::Owned(rgba);
                mime_type = "image/x-yanshi-raw".to_owned();
            }
            None => {
                return crate::http::bad_request(
                    "PNG 解码失败（本仓库只支持 8 位、非隔行的 RGB/RGBA PNG）",
                );
            }
        }
    } else if declared_mime.eq_ignore_ascii_case("image/jpeg")
        || yanshi_render::jpeg::is_jpeg(&request.body)
    {
        match yanshi_render::jpeg::decode_jpeg(&request.body) {
            Some((width, height, rgba)) => {
                decoded_from = json!({"format": "jpeg", "width": width, "height": height});
                body = std::borrow::Cow::Owned(rgba);
                mime_type = "image/x-yanshi-raw".to_owned();
            }
            None => {
                return crate::http::bad_request(
                    "JPEG 解码失败（只支持 baseline/渐进式灰度与 RGB 彩色 JPEG；CMYK 请先转成 PNG）",
                );
            }
        }
    } else if declared_mime.eq_ignore_ascii_case("image/webp") {
        return crate::http::bad_request(
            "本仓库自带的解码器只支持 PNG/JPEG；WebP 请在界面里导入（浏览器会先解码），\
             或先转成 PNG（见设计 791 行）",
        );
    }
    if state.options.read_only {
        return crate::http::forbidden("服务处于只读模式（--read-only）⇒ 拒绝上传 blob");
    }
    let store = {
        let Ok(workspace) = state.workspace.read() else {
            return internal("工作区锁中毒");
        };
        workspace.store()
    };
    // PF-01: perform CAS disk write outside workspace lock
    match store.put(&body) {
        Ok(hash) => {
            if encoded_original {
                let Ok(workspace) = state.workspace.read() else {
                    return internal("工作区锁中毒");
                };
                if let Err(reason) =
                    record_reference_source(state, &workspace, &doc_id, &hash.to_string())
                {
                    return internal(&format!("保存参考图来源归属失败: {reason}"));
                }
            }
            state.record_derived_hash(&hash.to_string(), &doc_id);
            Response::json(
                200,
                &json!({"ok": true, "blob_hash": hash.to_string(), "size": body.len(),
                        "mime_type": mime_type, "decoded_from": decoded_from,
                        "encoded_original": encoded_original}),
            )
        }
        Err(error) => Response::from_error(&error),
    }
}

pub(super) fn reference_document_generation(workspace: &Workspace, doc_id: &str) -> Option<String> {
    workspace
        .document(doc_id)?
        .log()
        .atoms()
        .first()
        .map(|atom| atom.id.to_string())
}

pub(super) fn record_reference_source(
    state: &ServerState,
    workspace: &Workspace,
    doc_id: &str,
    hash: &str,
) -> std::result::Result<(), String> {
    let Some(root) = &state.options.root else {
        return Ok(());
    };
    let generation = reference_document_generation(workspace, doc_id)
        .ok_or_else(|| "参考图文档尚未初始化".to_owned())?;
    let path = root.join(".reference-sources.json");
    let mut registry: std::collections::BTreeMap<String, Value> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| error.to_string())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::collections::BTreeMap::new()
        }
        Err(error) => return Err(error.to_string()),
    };
    let mut sources = std::collections::BTreeSet::<String>::new();
    if let Some(entry) = registry.get(doc_id) {
        if entry.get("generation").and_then(Value::as_str) == Some(generation.as_str()) {
            if let Some(previous) = entry.get("blob_hash").and_then(Value::as_str) {
                sources.insert(previous.to_owned());
            }
            if let Some(previous) = entry.get("blob_hashes").and_then(Value::as_array) {
                sources.extend(previous.iter().filter_map(Value::as_str).map(str::to_owned));
            }
        }
    }
    sources.insert(hash.to_owned());
    registry.insert(
        doc_id.to_owned(),
        json!({"generation": generation, "blob_hashes": sources}),
    );
    let bytes = serde_json::to_vec(&registry).map_err(|error| error.to_string())?;
    let temporary = path.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&temporary).map_err(|error| error.to_string())?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
    }
    std::fs::rename(&temporary, &path).map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn reference_source_owned(
    state: &ServerState,
    workspace: &Workspace,
    doc_id: &str,
    hash: &str,
) -> bool {
    let Some(root) = &state.options.root else {
        return false;
    };
    let Some(generation) = reference_document_generation(workspace, doc_id) else {
        return false;
    };
    let registry = std::fs::read(root.join(".reference-sources.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    registry
        .as_ref()
        .and_then(|value| value.get(doc_id))
        .map(|entry| {
            entry.get("generation").and_then(Value::as_str) == Some(generation.as_str())
                && (entry.get("blob_hash").and_then(Value::as_str) == Some(hash)
                    || entry
                        .get("blob_hashes")
                        .and_then(Value::as_array)
                        .map(|values| values.iter().any(|value| value.as_str() == Some(hash)))
                        .unwrap_or(false))
        })
        .unwrap_or(false)
}

pub(super) fn blob_route(state: &ServerState, request: &Request) -> Response {
    match request.param("hash") {
        Some(hash) => blob_by_hash(state, request, hash),
        None => crate::http::bad_request("缺少 blob hash"),
    }
}

pub(super) fn blob_by_hash(state: &ServerState, request: &Request, hash: &str) -> Response {
    let doc_id = match doc_param(request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response,
    };
    let principal = match authorize(state, request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let Ok(hash) = hash.parse::<yanshi_core::BlobHash>() else {
        return crate::http::bad_request("非法 blob hash");
    };
    let store = {
        let Ok(workspace) = state.workspace.read() else {
            return internal("工作区锁中毒");
        };
        let store = workspace.store();
        if !store.exists(&hash) {
            return crate::http::not_found(format!("blob {hash} 不存在"));
        }
        let allowed = principal.role == Role::Owner
            || state.blob_referenced(&workspace, &doc_id, &hash)
            || state.derived_for_doc(&hash.to_string(), &doc_id)
            || reference_source_owned(state, &workspace, &doc_id, &hash.to_string());
        if !allowed {
            return crate::http::forbidden(format!(
                "blob {hash} 不属于文档 {doc_id}（未被其日志引用、也非其派生产物）⇒ \
                 跨文档读 blob 需要 owner 令牌"
            ));
        }
        store
    };
    // PF-01: read blob bytes from CAS outside workspace lock
    match store.get(&hash) {
        Ok(bytes) => Response::bytes(200, sniff_blob_mime(&bytes), bytes)
            .with_header("Cache-Control", "private, max-age=31536000, immutable"),
        Err(error) => Response::from_error(&error),
    }
}

pub(super) fn sniff_blob_mime(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.len() >= 3 && bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        "image/gif"
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}
