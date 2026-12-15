//! WebSocket 握手校验、订阅推送与实时消息处理。

use super::*;

pub(super) fn origin_is_acceptable(origin: &str, request: &Request) -> bool {
    let host_of = |value: &str| -> Option<String> {
        let after_scheme = value.split("://").nth(1).unwrap_or(value);
        let authority = after_scheme.split('/').next().unwrap_or("");
        let host = authority
            .rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or(authority);
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            None
        } else {
            Some(host.to_owned())
        }
    };
    let Some(origin_host) = host_of(origin) else {
        return false;
    };
    let loopback = origin_host.eq_ignore_ascii_case("localhost")
        || origin_host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    if loopback {
        return true;
    }
    match request.header("host").and_then(host_of) {
        Some(request_host) => request_host == origin_host,
        None => false,
    }
}

pub(super) fn handle_websocket(
    state: Arc<ServerState>,
    request: Request,
    mut writer: TcpStream,
    mut reader: BufReader<TcpStream>,
) -> std::io::Result<()> {
    if let Some(origin) = request.header("origin") {
        if !origin_is_acceptable(origin, &request) {
            return Response::from_error(&YanshiError::new(
                ErrorCode::PermissionDenied,
                ErrorContext::detail(format!(
                    "拒绝来自 {origin} 的 WebSocket 升级：跨站连接会把画布暴露给别的网页。                     同源（或本机）页面可正常连接；非浏览器客户端不带 Origin 也会放行"
                )),
            ))
            .write(&mut writer, false);
        }
    }
    let key = request
        .header("sec-websocket-key")
        .unwrap_or_default()
        .to_owned();
    if !is_valid_client_key(&key) {
        return Response::from_error(&YanshiError::new(
            ErrorCode::InvalidArgument,
            ErrorContext::detail("非法 Sec-WebSocket-Key"),
        ))
        .write(&mut writer, false);
    }
    let doc_id = match doc_param(&request) {
        Ok(doc_id) => doc_id,
        Err(response) => return response.write(&mut writer, false),
    };
    let principal = match authorize(&state, &request, &doc_id) {
        Ok(principal) => principal,
        Err(response) => return response.write(&mut writer, false),
    };

    let accept = accept_key(&key);
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    writer.write_all(handshake.as_bytes())?;
    writer.flush()?;
    writer.set_nodelay(true).ok();
    writer
        .set_write_timeout(Some(std::time::Duration::from_secs(10)))
        .ok();

    let session = format!("session:ws:{}", yanshi_core::Ulid::new().encode());
    let subscriber = {
        let Ok(mut workspace) = state.workspace.write() else {
            return Ok(());
        };
        if workspace.document(&doc_id).is_none() {
            let spec = NewDocument::new(doc_id.clone(), state.options.width, state.options.height);
            if workspace
                .open_or_create(spec, &principal.actor, &session)
                .is_err()
            {
                return Ok(());
            }
        }
        match workspace.document_mut(&doc_id) {
            Ok(document) => document.subscribe(&session, PushChannel::WebSocket),
            Err(_) => return Ok(()),
        }
    };

    let subscriber_cell = Arc::new(std::sync::atomic::AtomicU64::new(subscriber));
    let push_subscriber = Arc::clone(&subscriber_cell);
    let closed = Arc::new(AtomicBool::new(false));
    let write_stream = Arc::new(Mutex::new(writer.try_clone()?));

    let push_state = Arc::clone(&state);
    let push_closed = Arc::clone(&closed);
    let push_writer = Arc::clone(&write_stream);
    let push_doc = doc_id.clone();
    let mut watch_tail = if state.options.watch {
        state.options.root.clone().map(|root| {
            let log = root.join("docs").join(push_doc.clone()).join("atoms.jsonl");
            let head = state
                .workspace
                .write()
                .ok()
                .and_then(|mut workspace| {
                    workspace
                        .document_mut(&push_doc)
                        .ok()
                        .map(|document| document.head_seq())
                })
                .unwrap_or(0);
            yanshi_core::watch::TailFollower::new_after(&log, head)
        })
    } else {
        None
    };
    let interval = Duration::from_millis(state.options.push_interval_ms.max(5));
    let ping_interval = Duration::from_secs(30);
    let pusher = thread::spawn(move || {
        let mut last_ping = std::time::Instant::now();
        while !push_closed.load(Ordering::SeqCst) && !push_state.shutdown.load(Ordering::SeqCst) {
            thread::sleep(interval);
            if last_ping.elapsed() >= ping_interval {
                last_ping = std::time::Instant::now();
                if let Ok(mut stream) = push_writer.lock() {
                    if write_frame(&mut *stream, &Frame::ping(b"hb".to_vec())).is_err() {
                        push_closed.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            }
            if let Some(tail) = watch_tail.as_mut() {
                match tail.poll() {
                    Err(error) => {
                        eprintln!(
                            "yanshi-serve --watch: 轮询 {push_doc}/atoms.jsonl 失败: {error}"
                        );
                    }
                    Ok(polled) => {
                        if !polled.atoms.is_empty() || polled.skipped > 0 {
                            if polled.skipped > 0 {
                                eprintln!(
                                    "yanshi-serve --watch: 跳过 {} 条坏行（{push_doc}/atoms.jsonl）⇒ 重载文档以对齐磁盘",
                                    polled.skipped
                                );
                            }
                            if let Ok(mut workspace) = push_state.workspace.write() {
                                if let Err(error) = workspace.reload_document(&push_doc) {
                                    eprintln!(
                                        "yanshi-serve --watch: 重载 {push_doc} 失败: {error}"
                                    );
                                } else if let Ok(document) = workspace.document_mut(&push_doc) {
                                    let fresh =
                                        document.subscribe(&session, PushChannel::WebSocket);
                                    push_subscriber
                                        .store(fresh, std::sync::atomic::Ordering::SeqCst);
                                    for atom in &polled.atoms {
                                        document.broadcaster_mut().publish_atom(atom);
                                    }
                                } else {
                                    eprintln!(
                                        "yanshi-serve --watch: 重载后取不到文档 {push_doc}（可能已被删除）"
                                    );
                                }
                            }
                        }
                    }
                }
            }
            let (events, overflowed) = {
                let Ok(mut workspace) = push_state.workspace.write() else {
                    break;
                };
                let Ok(document) = workspace.document_mut(&push_doc) else {
                    break;
                };
                let subscriber = push_subscriber.load(std::sync::atomic::Ordering::SeqCst);
                let events = document.broadcaster_mut().drain(subscriber);
                let overflowed = document.broadcaster_mut().take_overflowed(subscriber);
                (events, overflowed)
            };
            if overflowed {
                push_closed.store(true, Ordering::SeqCst);
                break;
            }
            if events.is_empty() {
                continue;
            }
            for event in events {
                let payload = json!({"type": "event", "event": event}).to_string();
                let Ok(mut stream) = push_writer.lock() else {
                    push_closed.store(true, Ordering::SeqCst);
                    break;
                };
                if write_frame(&mut *stream, &Frame::text(payload)).is_err() {
                    push_closed.store(true, Ordering::SeqCst);
                    break;
                }
            }
        }
        if let Ok(stream) = push_writer.lock() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });

    loop {
        if state.shutdown.load(Ordering::SeqCst) {
            break;
        }
        let message = match read_message(&mut reader, &mut writer) {
            Ok(message) => message,
            Err(_) => break,
        };
        let Some((opcode, payload)) = message else {
            break;
        };
        if opcode == OpCode::Close {
            break;
        }
        let Ok(text) = String::from_utf8(payload) else {
            break;
        };
        let Ok(request_value) = serde_json::from_str::<Value>(&text) else {
            let _ = send_json(
                &write_stream,
                &json!({"type": "error", "error": {"code": "invalid_argument", "message": "消息不是 JSON"}}),
            );
            continue;
        };
        handle_ws_message(
            &state,
            &write_stream,
            &doc_id,
            &principal.actor,
            principal.role,
            subscriber_cell.load(std::sync::atomic::Ordering::SeqCst),
            &request_value,
        );
    }

    closed.store(true, Ordering::SeqCst);
    let _ = pusher.join();
    if let Ok(mut workspace) = state.workspace.write() {
        if let Ok(document) = workspace.document_mut(&doc_id) {
            document
                .broadcaster_mut()
                .unsubscribe(subscriber_cell.load(std::sync::atomic::Ordering::SeqCst));
        }
    }
    Ok(())
}

pub(super) fn handle_ws_message(
    state: &Arc<ServerState>,
    write_stream: &Arc<Mutex<TcpStream>>,
    doc_id: &str,
    actor: &str,
    role: Role,
    subscriber: u64,
    message: &Value,
) {
    let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "ping" => {
            let _ = send_json(write_stream, &json!({"type": "pong"}));
        }
        "subscribe" => {
            let viewport = message.get("viewport").and_then(Bbox::from_value);
            let zoom = message.get("zoom").and_then(Value::as_f64).unwrap_or(1.0);
            let applied = state
                .workspace
                .write()
                .ok()
                .and_then(|mut workspace| {
                    workspace.document_mut(doc_id).ok().map(|document| {
                        let applied = document
                            .broadcaster_mut()
                            .set_viewport(subscriber, viewport, zoom);
                        if let Some(union) = document.broadcaster().viewport_union() {
                            let _ = document.evict_cache_outside(&union);
                        }
                        applied
                    })
                })
                .unwrap_or(false);
            let _ = send_json(
                write_stream,
                &json!({
                    "type": "subscribed",
                    "doc_id": doc_id,
                    "viewport": message.get("viewport"),
                    "zoom": zoom,
                    "applied": applied,
                }),
            );
        }
        "tool" | "call" => {
            let request_id = message.get("request_id").cloned().unwrap_or(Value::Null);
            let name = message.get("name").and_then(Value::as_str).unwrap_or("");
            let arguments = message
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let result = {
                match control_plane(state, role, doc_id, name, &arguments) {
                    Some((_, value)) => value,
                    None => {
                        let Ok(mut workspace) = state.workspace.write() else {
                            let _ = send_json(
                                write_stream,
                                &json!({"type": "error", "request_id": request_id,
                                        "error": {"code": "resource_exhausted", "message": "工作区锁中毒"}}),
                            );
                            return;
                        };
                        let mut context =
                            ToolContext::new(&mut workspace, doc_id, actor, "session:ws")
                                .with_owner(matches!(role, Role::Owner))
                                .with_role(role)
                                .with_wait_for_render(true, 500);
                        state.registry.call(&mut context, name, &arguments)
                    }
                }
            };
            let result =
                rewrite_blob_urls_value(state, result, doc_id, state.options.rewrite_blob_urls);
            let _ = send_json(
                write_stream,
                &json!({"type": "ack", "request_id": request_id, "result": result}),
            );
        }
        other => {
            let _ = send_json(
                write_stream,
                &json!({"type": "error", "error": {"code": "invalid_argument", "message": format!("未知消息类型 {other}")}}),
            );
        }
    }
}

pub(super) fn rewrite_blob_urls_value(
    state: &ServerState,
    value: Value,
    doc_id: &str,
    rewrite: bool,
) -> Value {
    if rewrite {
        let value = rewrite_blob_urls(value, doc_id, None, None);
        state.record_derived_blobs(&value, doc_id);
        value
    } else {
        value
    }
}

pub(super) fn send_json(stream: &Arc<Mutex<TcpStream>>, value: &Value) -> std::io::Result<()> {
    let Ok(mut stream) = stream.lock() else {
        return Ok(());
    };
    write_frame(&mut *stream, &Frame::text(value.to_string()))
}
