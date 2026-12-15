use super::*;

fn server() -> Server {
    Server::new(McpOptions {
        doc_id: "doc_test".to_owned(),
        width: 32,
        height: 32,
        ..McpOptions::default()
    })
    .expect("测试用的 Server 应能建成")
}

fn call(server: &mut Server, id: u64, method: &str, params: Value) -> Value {
    let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    server.handle_message(&message).expect("请求应有响应")
}

fn tool(server: &mut Server, name: &str, arguments: Value) -> Value {
    let response = call(
        server,
        1,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    );
    assert_eq!(response["error"], Value::Null, "{response}");
    response["result"].clone()
}

fn text_of(result: &Value) -> Value {
    let text = result["content"][0]["text"].as_str().unwrap_or("{}");
    serde_json::from_str(text).expect("工具文本是 JSON")
}

#[test]
fn initialize_and_tools_list_follow_mcp_shape() {
    let mut server = server();
    let response = call(&mut server, 1, "initialize", json!({}));
    assert_eq!(response["result"]["protocolVersion"], PROTOCOL_VERSION);
    assert_eq!(response["result"]["serverInfo"]["name"], SERVER_NAME);
    assert!(response["result"]["capabilities"]["tools"].is_object());

    let response = call(&mut server, 2, "tools/list", json!({}));
    let tools = response["result"]["tools"].as_array().unwrap();
    let registry: Vec<String> =
        yanshi_server::ToolRegistry::with_profiles(yanshi_server::Profile::DEFAULT.as_ref())
            .tools()
            .iter()
            .map(|tool| tool.name.to_owned())
            .collect();
    assert_eq!(
        tools.len(),
        registry.len(),
        "MCP 暴露的工具数应与核心注册表一致（注册表 {} 个）",
        registry.len()
    );
    assert!(
        tools.len() >= 20,
        "核心工具数明显偏少（{}），列表可能没生成出来",
        tools.len()
    );
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected in [
        "get_document",
        "get_state",
        "render_region",
        "draw_stroke",
        "draw_shape",
        "fill",
        "erase",
        "update_stroke",
        "batch",
        "get_job",
        "get_render_status",
        "cancel_job",
    ] {
        assert!(names.contains(&expected), "缺少 {expected}: {names:?}");
    }
    let schema = &tools[0]["inputSchema"];
    assert_eq!(schema["type"], "object");
    assert!(schema["properties"].is_object());
}

#[test]
fn yanshi_help_returns_full_contracts_and_topic_guides() {
    let mut server = server();
    let result = text_of(&tool(
        &mut server,
        "yanshi_help",
        json!({"names": ["brush_stroke"]}),
    ));
    assert_eq!(result["ok"], json!(true), "names 应成功：{result}");
    assert_eq!(result["tools"][0]["name"], json!("brush_stroke"));
    assert!(
        result["tools"][0]["description"]
            .as_str()
            .unwrap_or("")
            .contains("MyPaint"),
        "完整契约的 description 必须是完整 summary：{result}"
    );
    assert!(
        result["tools"][0]["inputSchema"]["properties"]["brush_params"]["description"].is_string(),
        "完整契约必须带 brush_params 的长描述：{result}"
    );
    assert!(
        result["tools"][0].get("example").is_some(),
        "完整契约必须带 example：{result}"
    );
    let listed = call(&mut server, 2, "tools/list", json!({}));
    let slim = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "brush_stroke")
        .expect("清单里有 brush_stroke");
    assert!(slim.get("example").is_none(), "清单条目不许带 example");
    assert!(
        slim["description"].as_str().unwrap_or("").chars().count() <= 120,
        "清单条目必须是摘要"
    );
    assert!(
        serde_json::to_string(slim).unwrap().len()
            < serde_json::to_string(&result["tools"][0]).unwrap().len(),
        "清单条目必须严格短于完整契约"
    );
    let guide = text_of(&tool(&mut server, "yanshi_help", json!({"topic": "photo"})));
    assert_eq!(guide["ok"], json!(true), "topic=photo 应成功：{guide}");
    assert_eq!(guide["topic"], json!("photo"));
    assert!(
        !guide["tools"].as_array().unwrap().is_empty(),
        "photo 组指引不能为空"
    );
    let response = call(
        &mut server,
        3,
        "tools/call",
        json!({"name": "yanshi_help", "arguments": {"names": ["frobnicate_canvas"]}}),
    );
    assert_eq!(
        response["result"]["isError"],
        json!(true),
        "未知工具名必须报 isError：{response}"
    );
    let response_text = serde_json::to_string(&response).unwrap();
    assert!(
        response_text.contains("reference_not_found"),
        "未知工具名的报错必须是 reference_not_found：{response}"
    );
    assert!(
        response_text.contains("最接近的候选"),
        "未知工具名的报错要列候选：{response}"
    );
}

#[test]
fn notifications_and_pings_are_handled() {
    let mut server = server();
    assert!(server
        .handle_message(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .is_none());
    let response = call(&mut server, 3, "ping", json!({}));
    assert_eq!(response["result"], json!({}));
    let response = call(&mut server, 4, "no/such", json!({}));
    assert_eq!(response["error"]["code"], error_code::METHOD_NOT_FOUND);
    let response = call(&mut server, 5, "tools/call", json!({"name": "nope"}));
    assert_eq!(response["error"]["code"], error_code::INVALID_PARAMS);
}

#[test]
fn end_to_end_draw_render_and_poll() {
    let mut server = server();
    let document = text_of(&tool(&mut server, "get_document", json!({})));
    assert_eq!(document["width"], json!(32));
    assert_eq!(document["head_seq"], json!(1));

    let layer = text_of(&tool(
        &mut server,
        "create_layer",
        json!({"layer_id": "layer_1", "name": "ink"}),
    ));
    assert_eq!(layer["ok"], json!(true));
    assert_eq!(layer["seq"], json!(2));
    assert!(layer["preview"]["thumb_url"]
        .as_str()
        .unwrap()
        .starts_with("yanshi://blob/"));

    let stroke = text_of(&tool(
        &mut server,
        "draw_stroke",
        json!({
            "layer_id": "layer_1",
            "data": {"points": [[4.0, 4.0], [20.0, 16.0]], "size": 4.0, "color": [0.0, 0.0, 0.0, 1.0]},
        }),
    ));
    assert_eq!(stroke["dirty_kind"], json!("geometry"));

    let render = tool(
        &mut server,
        "render_region",
        json!({"region": {"x": 0, "y": 0, "w": 8, "h": 8}, "include_image": true}),
    );
    let render_json = text_of(&render);
    assert_eq!(render_json["width"], json!(8));
    assert!(render_json.get("image").is_none(), "内嵌图像从文本里移除");
    assert_eq!(render["content"][1]["type"], json!("image"));
    assert_eq!(render["content"][1]["mimeType"], json!("image/png"));

    let status = text_of(&tool(
        &mut server,
        "get_render_status",
        json!({"atom_id": stroke["atom_id"]}),
    ));
    assert_eq!(status["rendered"], json!(true));
    let log = text_of(&tool(&mut server, "get_log", json!({"since_seq": 0})));
    assert_eq!(
        log["count"],
        json!(3),
        "create_document + create_layer + draw_stroke"
    );
}

#[test]
fn unknown_objects_and_missing_params_return_5_7_errors() {
    let mut server = server();
    let result = tool(
        &mut server,
        "delete_object",
        json!({"object_id": "obj_missing"}),
    );
    let error = text_of(&result);
    assert_eq!(result["isError"], json!(true));
    assert_eq!(error["ok"], json!(false));
    assert_eq!(error["error_code"], json!("reference_not_found"));
    assert!(error["retryable"].is_boolean());

    let response = call(
        &mut server,
        9,
        "tools/call",
        json!({"name": "delete_object", "arguments": {}}),
    );
    let error = text_of(&response["result"]);
    assert_eq!(error["error_code"], json!("invalid_argument"));
}

#[test]
fn profiles_gate_tool_visibility() {
    let mut server = Server::new(McpOptions {
        profiles: vec![Profile::Core, Profile::Annotation, Profile::History],
        ..McpOptions::default()
    })
    .expect("测试用的 Server 应能建成");
    let response = call(&mut server, 1, "tools/list", json!({}));
    let tools = response["result"]["tools"].as_array().unwrap().len();
    assert!(tools > 27, "启用扩展组后工具应更多：{tools}");
    let names: Vec<String> = response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    assert!(names.contains(&"create_annotation".to_owned()));
    assert!(names.contains(&"checkpoint".to_owned()));
    assert!(
        !names.contains(&"inpaint_region".to_owned()),
        "未实现的语义工具不注册"
    );

    let created = text_of(&tool(
        &mut server,
        "create_annotation",
        json!({
            "type": "region",
            "intent": "modify",
            "target": {"target": "region", "bbox": {"x": 0, "y": 0, "w": 4, "h": 4}},
            "content": "这里太亮",
        }),
    ));
    let annotation_id = created["annotation_id"].as_str().unwrap().to_owned();
    let listed = text_of(&tool(
        &mut server,
        "list_annotations",
        json!({"status": "pending"}),
    ));
    assert_eq!(listed["count"], json!(1));
    let resolved = text_of(&tool(
        &mut server,
        "resolve_annotation",
        json!({ "annotation_id": annotation_id }),
    ));
    assert_eq!(resolved["annotation"]["status"], json!("resolved"));
    assert_eq!(resolved["pending"], json!(0));
}

#[test]
fn batch_shares_one_changeset() {
    let mut server = server();
    let batch = text_of(&tool(
        &mut server,
        "batch",
        json!({
            "calls": [
                {"tool": "create_layer", "arguments": {"layer_id": "layer_1"}},
                {"tool": "draw_stroke", "arguments": {"layer_id": "layer_1", "data": {"points": [[1.0, 1.0]], "size": 2.0}}},
            ]
        }),
    ));
    assert_eq!(batch["count"], json!(2));
    let changeset = batch["changeset_id"].as_str().unwrap().to_owned();
    let log = text_of(&tool(&mut server, "get_log", json!({})));
    let matching: Vec<&Value> = log["atoms"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|atom| atom["changeset_id"].as_str() == Some(changeset.as_str()))
        .collect();
    assert_eq!(matching.len(), 2, "batch 内原子共享变更集");

    let nested = tool(
        &mut server,
        "batch",
        json!({"calls": [{"tool": "batch", "arguments": {"calls": []}}]}),
    );
    assert_eq!(nested["isError"], json!(true));
}

#[test]
fn wait_for_render_false_defers_jobs() {
    let mut server = Server::new(McpOptions {
        doc_id: "doc_jobs".to_owned(),
        width: 32,
        height: 32,
        profiles: vec![Profile::Core, Profile::History],
        wait_for_render: false,
        ..McpOptions::default()
    })
    .expect("测试用的 Server 应能建成");
    tool(&mut server, "create_layer", json!({"layer_id": "layer_1"}));
    tool(
        &mut server,
        "draw_stroke",
        json!({"layer_id": "layer_1", "data": {"points": [[2.0, 2.0], [8.0, 8.0]], "size": 3.0}}),
    );
    let log = text_of(&tool(&mut server, "get_log", json!({})));
    let first_atom = log["atoms"][0]["atom_id"].as_str().unwrap().to_owned();
    let head = text_of(&tool(
        &mut server,
        "revert_to",
        json!({ "atom_id": first_atom }),
    ));
    let job_id = head["job_id"]
        .as_str()
        .expect("重型原子应产生 job")
        .to_owned();
    assert_eq!(head["job_status"], json!("submitted"));

    let job = text_of(&tool(&mut server, "get_job", json!({ "job_id": job_id })));
    assert_eq!(job["status"], json!("submitted"));
    assert_eq!(job["terminal"], json!(false));

    let status = text_of(&tool(
        &mut server,
        "get_render_status",
        json!({"atom_id": head["atom_id"]}),
    ));
    assert_eq!(status["rendered"], json!(false));

    let render = tool(
        &mut server,
        "render_region",
        json!({"region": {"x": 0, "y": 0, "w": 4, "h": 4}}),
    );
    assert_eq!(text_of(&render)["width"], json!(4));
    let status = text_of(&tool(
        &mut server,
        "get_render_status",
        json!({"atom_id": head["atom_id"]}),
    ));
    assert_eq!(status["rendered"], json!(true), "渲染后水位推进");
}

#[test]
fn parse_errors_and_option_parsing() {
    let mut server = server();
    let response = server.handle_line("{not json").unwrap();
    assert!(response.contains("-32700"));
    assert!(server.handle_line("").is_none());
    assert!(server.handle_line("   ").is_none());

    let options = McpOptions::parse_args([
        "--root",
        "/tmp/yanshi-mcp",
        "--doc",
        "doc_x",
        "--width",
        "64",
        "--height",
        "48",
        "--profile",
        "core,annotation",
        "--no-wait",
        "--wait-budget",
        "1200",
    ])
    .unwrap();
    assert_eq!(options.doc_id, "doc_x");
    assert_eq!((options.width, options.height), (64, 48));
    assert!(options.profiles.contains(&Profile::Annotation));
    assert!(!options.wait_for_render);
    assert_eq!(options.wait_budget_ms, 1200);
    assert!(options.root.is_some());
    assert!(McpOptions::parse_args(["--bogus"]).is_err());
    assert!(McpOptions::parse_args(["--width"]).is_err());
    assert!(McpOptions::help().contains("yanshi-mcp"));
}

#[test]
fn serve_loop_reads_and_writes_lines() {
    let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"get_document\",\"arguments\":{}}}\n"
        );
    let mut output = Vec::new();
    serve(
        std::io::Cursor::new(input.as_bytes()),
        &mut output,
        McpOptions {
            doc_id: "doc_stdio".to_owned(),
            width: 16,
            height: 16,
            ..McpOptions::default()
        },
    )
    .unwrap();
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "通知不产生响应行");
    assert!(lines[0].contains("protocolVersion"));
    assert!(lines[1].contains("doc_stdio"));
}

/// 第 1440 轮审计：文件存储失败曾**静默**回退内存 ⇒ 承诺的「警告」必须有信号。
#[test]
fn file_store_fallback_warns_instead_of_failing_silently() {
    let root = std::env::temp_dir().join(format!(
        "yanshi-mcp-fallback-{}.not-a-dir",
        std::process::id()
    ));
    std::fs::write(&root, b"i am a file, not a directory").unwrap();
    let before = yanshi_server::diagnostics::log_lines().len();
    let _server = Server::new(McpOptions {
        root: Some(root.clone()),
        doc_id: "doc_fallback".to_owned(),
        ..McpOptions::default()
    })
    .expect("测试用的 Server 应能建成");
    let lines = yanshi_server::diagnostics::log_lines();
    assert!(
        lines.len() > before,
        "回退必须在诊断环里留下一行（静默回退 = 本仓禁忌）"
    );
    let marker = root.file_name().unwrap().to_string_lossy().to_string();
    assert!(
        lines
            .iter()
            .any(|line| line.contains(&marker) && line.contains("回退")),
        "警告行要点名失败的 root 与「回退」，实测 {lines:?} 里没有"
    );
    std::fs::remove_file(&root).ok();
}

/// P-13（paint-fix-p7）：写锁冲突时 `Server::new` 必须**启动失败**，不回退内存。
#[test]
fn write_lock_conflict_fails_startup_instead_of_falling_back_to_memory() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let live_pid = child.id();
    let root = std::env::temp_dir().join(format!("yanshi-mcp-locked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join(".yanshi-write.lock"), format!("{live_pid}\n")).unwrap();
    let error = match Server::new(McpOptions {
        root: Some(root.clone()),
        doc_id: "doc_locked".to_owned(),
        ..McpOptions::default()
    }) {
        Ok(_) => panic!("写锁冲突时 Server::new 必须启动失败，不应回退内存"),
        Err(error) => error,
    };
    assert!(
        error.contains(&live_pid.to_string()),
        "启动失败要说清是哪个进程占着 root，实测：{error}"
    );
    assert!(
        error.contains("只许一个写进程"),
        "启动失败要说清是写锁冲突，实测：{error}"
    );
    child.kill().unwrap();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&root);
}

/// P-11（paint-fix-p3）：重复 initialize 只加 note，不改变行为 ——
#[test]
fn repeated_initialize_only_adds_a_note_and_batch_still_works() {
    let mut server = server();
    let first = call(&mut server, 1, "initialize", json!({}));
    assert_eq!(first["error"], Value::Null);
    assert_eq!(
        first["result"]["note"],
        Value::Null,
        "首次 initialize 不带 note"
    );
    let second = call(&mut server, 2, "initialize", json!({}));
    assert_eq!(
        second["error"],
        Value::Null,
        "重复 initialize 不能报错：{second}"
    );
    assert!(
        second["result"]["note"]
            .as_str()
            .unwrap_or("")
            .contains("会话已经初始化"),
        "重复 initialize 回执要写明会话已经初始化：{second}"
    );
    let third = call(&mut server, 3, "initialize", json!({}));
    assert_eq!(third["error"], Value::Null);
    assert!(
        third["result"]["note"]
            .as_str()
            .unwrap_or("")
            .contains("会话已经初始化"),
        "第三次 initialize 同样只加 note：{third}"
    );

    tool(&mut server, "create_layer", json!({"layer_id": "layer_1"}));
    let batch = text_of(&tool(
        &mut server,
        "batch",
        json!({
            "calls": [
                {"tool": "draw_stroke", "arguments": {"layer_id": "layer_1", "data": {"points": [[1.0, 1.0]], "size": 2.0}}},
                {"tool": "draw_stroke", "arguments": {"layer_id": "layer_1", "data": {"points": [[2.0, 2.0]], "size": 2.0}}},
                {"tool": "draw_stroke", "arguments": {"layer_id": "layer_1", "data": {"points": [[3.0, 3.0]], "size": 2.0}}},
            ]
        }),
    ));
    assert_eq!(
        batch["ok"],
        json!(true),
        "重复 initialize 后 batch 应全成：{batch}"
    );
    assert_eq!(batch["count"], json!(3));
    assert_eq!(batch["fail_count"], json!(0));
    let log = text_of(&tool(&mut server, "get_log", json!({})));
    assert_eq!(
        log["count"],
        json!(5),
        "3 笔 batch 之后日志应有 5 个原子：{log}"
    );
}

#[test]
fn failed_batch_carries_structured_receipt() {
    let mut server = server();
    tool(&mut server, "create_layer", json!({"layer_id": "layer_1"}));
    let result = tool(
        &mut server,
        "batch",
        json!({
            "calls": [
                {"tool": "brush_stroke", "arguments": {"layer_id": "layer_1", "brush": "oil-01-paint", "size": 2.0, "color": {"r": 120, "g": 60, "b": 30, "a": 255}, "points": [[14.0, 14.0, 0.8], [16.0, 16.0, 0.95], [18.0, 18.0, 0.9]], "wait_for_render": false}},
                {"tool": "brush_stroke", "arguments": {"layer_id": "layer_1", "brush": "oil-01-paint", "size": 2.0, "color": {"r": 120, "g": 60, "b": 30, "a": 255}, "points": [[-402.0, 10.0, 0.8], [-400.0, 10.0, 0.95], [-398.0, 10.0, 0.9]], "wait_for_render": false}},
            ]
        }),
    );
    assert_eq!(result["isError"], json!(true));
    assert_eq!(result["content"][0]["type"], json!("text"));
    let text_receipt = text_of(&result);
    assert_eq!(text_receipt["ok"], json!(false));
    assert_eq!(text_receipt["all_ok"], json!(false));
    assert_eq!(text_receipt["ok_count"], json!(1));
    assert_eq!(text_receipt["fail_count"], json!(1));
    assert_eq!(text_receipt["failed_calls"].as_array().unwrap().len(), 1);
    let structured = &result["structuredContent"];
    assert!(
        structured.is_object(),
        "失败批应带 structuredContent：{result}"
    );
    assert_eq!(structured["all_ok"], json!(false));
    assert_eq!(structured["failed_calls"].as_array().unwrap().len(), 1);
    assert_eq!(
        structured, &text_receipt,
        "structuredContent 应与 text 块同一份回执"
    );
    assert!(
        !text_receipt["atom_ids"].as_array().unwrap().is_empty(),
        "好笔应照常落上：{text_receipt}"
    );
    let failed_entry = serde_json::to_string(&structured["failed_calls"][0]).unwrap();
    assert!(
        failed_entry.contains("外面"),
        "失败原因应是越界：{failed_entry}"
    );
}

#[test]
fn ok_batch_has_no_structured_content() {
    let mut server = server();
    tool(&mut server, "create_layer", json!({"layer_id": "layer_1"}));
    let result = tool(
        &mut server,
        "batch",
        json!({
            "calls": [
                {"tool": "brush_stroke", "arguments": {"layer_id": "layer_1", "brush": "oil-01-paint", "size": 2.0, "color": {"r": 120, "g": 60, "b": 30, "a": 255}, "points": [[14.0, 14.0, 0.8], [16.0, 16.0, 0.95], [18.0, 18.0, 0.9]], "wait_for_render": false}},
                {"tool": "brush_stroke", "arguments": {"layer_id": "layer_1", "brush": "oil-01-paint", "size": 2.0, "color": {"r": 120, "g": 60, "b": 30, "a": 255}, "points": [[20.0, 20.0, 0.8], [22.0, 22.0, 0.95], [24.0, 24.0, 0.9]], "wait_for_render": false}},
            ]
        }),
    );
    assert_eq!(result["isError"], json!(false));
    assert_eq!(
        result["structuredContent"],
        Value::Null,
        "成功批不应带 structuredContent（行为不变）：{result}"
    );
    let receipt = text_of(&result);
    assert_eq!(receipt["all_ok"], json!(true));
    assert_eq!(receipt["fail_count"], json!(0));
}

#[test]
fn ux04_protocol_negotiation_and_capabilities() {
    let mut server = Server::new(McpOptions::default()).expect("mcp server");
    let reply_str = server
            .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#)
            .expect("init reply");
    let reply: Value = serde_json::from_str(&reply_str).expect("parse init reply");
    assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
    assert!(reply["result"]["capabilities"]["resources"].is_object());
    assert!(reply["result"]["capabilities"]["prompts"].is_object());
    assert!(reply["result"]["capabilities"]["logging"].is_object());
    let res_str = server
        .handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"resources/list"}"#)
        .expect("resources/list");
    let res: Value = serde_json::from_str(&res_str).expect("parse resources/list");
    assert_eq!(
        res["result"]["resources"][0]["uri"],
        "yanshi://document/current"
    );
}
