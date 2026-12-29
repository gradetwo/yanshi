//! WebSocket 握手校验、订阅推送与实时消息处理。

use super::*;

pub(super) fn origin_is_acceptable(origin: &str, request: &Request) -> bool {
    let Some(origin_host) = parse_origin_host(origin) else {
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
    match request.header("host").and_then(parse_authority_host) {
        Some(request_host) => request_host.eq_ignore_ascii_case(origin_host),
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
    let ws_token = request.token();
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
    let (subscriber, initial_head_seq) = {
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
            Ok(document) => (
                document.subscribe(&session, PushChannel::WebSocket),
                document.head_seq(),
            ),
            Err(_) => return Ok(()),
        }
    };

    let subscriber_cell = Arc::new(std::sync::atomic::AtomicU64::new(subscriber));
    let push_subscriber = Arc::clone(&subscriber_cell);
    let closed = Arc::new(AtomicBool::new(false));
    let write_stream = Arc::new(Mutex::new(writer.try_clone()?));

    ServerState::ensure_doc_watcher(&state, &doc_id);
    let push_state = Arc::clone(&state);
    let push_closed = Arc::clone(&closed);
    let push_writer = Arc::clone(&write_stream);
    let push_doc = doc_id.clone();
    let ping_interval = Duration::from_secs(30);
    let push_session = session.clone();
    let initial_epoch = state.reload_epoch.load(Ordering::SeqCst);
    let initial_ver = state.event_notify.0.lock().map(|v| *v).unwrap_or(0);
    let pusher = thread::spawn(move || {
        let mut last_ping = std::time::Instant::now();
        let mut seen_epoch = initial_epoch;
        let mut seen_ver = initial_ver;
        let mut last_sent_seq = initial_head_seq;
        let mut last_drain = std::time::Instant::now();
        let fallback_poll = Duration::from_millis(250);
        // Drain any events queued between subscribe and thread start on first iteration.
        let mut check_now = true;
        while !push_closed.load(Ordering::SeqCst) && !push_state.shutdown.load(Ordering::SeqCst) {
            if !check_now {
                let wait_dur = ping_interval
                    .saturating_sub(last_ping.elapsed())
                    .min(fallback_poll);
                if let Ok(guard) = push_state.event_notify.0.lock() {
                    if *guard == seen_ver {
                        let _ = push_state.event_notify.1.wait_timeout(guard, wait_dur);
                    }
                }
            }
            if push_closed.load(Ordering::SeqCst) || push_state.shutdown.load(Ordering::SeqCst) {
                break;
            }
            if last_ping.elapsed() >= ping_interval {
                last_ping = std::time::Instant::now();
                if let Ok(mut stream) = push_writer.lock() {
                    if write_frame(&mut *stream, &Frame::ping(b"hb".to_vec())).is_err() {
                        push_closed.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            }
            let cur_ver = push_state
                .event_notify
                .0
                .lock()
                .map(|v| *v)
                .unwrap_or(seen_ver);
            let cur_epoch = push_state.reload_epoch.load(Ordering::SeqCst);
            let need_drain = check_now
                || cur_ver != seen_ver
                || cur_epoch != seen_epoch
                || last_drain.elapsed() >= fallback_poll;
            check_now = false;
            if !need_drain {
                continue;
            }
            seen_ver = cur_ver;
            last_drain = std::time::Instant::now();
            let (events, overflowed) = {
                let Ok(mut workspace) = push_state.workspace.write() else {
                    break;
                };
                let Ok(document) = workspace.document_mut(&push_doc) else {
                    break;
                };
                let mut events = Vec::new();
                if cur_epoch != seen_epoch {
                    seen_epoch = cur_epoch;
                    let fresh = document.subscribe(&push_session, PushChannel::WebSocket);
                    push_subscriber.store(fresh, std::sync::atomic::Ordering::SeqCst);
                    for atom in document.log().iter().filter(|a| a.seq > last_sent_seq) {
                        events.push(yanshi_server::BroadcastEvent::Atom {
                            atom_id: atom.id.clone(),
                            seq: atom.seq,
                            kind: atom.kind,
                            actor: atom.actor.clone(),
                            session: atom.session.clone(),
                            heavy: atom.is_heavy(),
                            atom: Box::new(atom.clone()),
                        });
                    }
                }
                let subscriber = push_subscriber.load(std::sync::atomic::Ordering::SeqCst);
                for ev in document.broadcaster_mut().drain(subscriber) {
                    if let yanshi_server::BroadcastEvent::Atom { seq, .. } = &ev {
                        if *seq <= last_sent_seq {
                            continue;
                        }
                    }
                    events.push(ev);
                }
                for ev in &events {
                    if let yanshi_server::BroadcastEvent::Atom { seq, .. } = ev {
                        if *seq > last_sent_seq {
                            last_sent_seq = *seq;
                        }
                    }
                }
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
        struct LockedWriter<'a>(&'a Arc<Mutex<TcpStream>>);
        impl std::io::Write for LockedWriter<'_> {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let mut stream = self
                    .0
                    .lock()
                    .map_err(|_| std::io::Error::other("ws write lock poisoned"))?;
                stream.write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                let mut stream = self
                    .0
                    .lock()
                    .map_err(|_| std::io::Error::other("ws write lock poisoned"))?;
                stream.flush()
            }
        }
        let mut locked_writer = LockedWriter(&write_stream);
        let message = match read_message(&mut reader, &mut locked_writer) {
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
            &session,
            ws_token.as_deref(),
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

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_ws_message(
    state: &Arc<ServerState>,
    write_stream: &Arc<Mutex<TcpStream>>,
    doc_id: &str,
    actor: &str,
    session: &str,
    token: Option<&str>,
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
            if let Some(raw_token) = token {
                let valid = state
                    .workspace
                    .read()
                    .ok()
                    .and_then(|ws| {
                        ws.document(doc_id).map(|doc| {
                            yanshi_server::CapabilityToken::parse(raw_token)
                                .ok()
                                .is_some_and(|tok| {
                                    doc.authority()
                                        .authorize(Some(&tok), TransportKind::Http, "")
                                        .is_ok()
                                })
                        })
                    })
                    .unwrap_or(false);
                if !valid {
                    let _ = send_json(
                        write_stream,
                        &json!({"type": "error", "request_id": request_id,
                                "error": {"code": "permission_denied", "message": "令牌已吊销或过期"}}),
                    );
                    return;
                }
            }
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
                        let mut context = ToolContext::new(&mut workspace, doc_id, actor, session)
                            .with_owner(matches!(role, Role::Owner))
                            .with_role(role)
                            .with_wait_for_render(true, 500);
                        state.registry.call(&mut context, name, &arguments)
                    }
                }
            };
            let result = rewrite_blob_urls_value(
                state,
                result,
                doc_id,
                token,
                state.options.rewrite_blob_urls,
            );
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
    token: Option<&str>,
    rewrite: bool,
) -> Value {
    if rewrite {
        let value = rewrite_blob_urls(value, doc_id, token, None);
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
