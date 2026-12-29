use std::io::Cursor;
use yanshi_mcp::{serve, McpOptions, MAX_STDIO_DISCARD_BYTES, MAX_STDIO_LINE_BYTES};

fn over_cap_len() -> usize {
    MAX_STDIO_LINE_BYTES + 1024
}

#[test]
fn a_line_beyond_the_cap_is_answered_with_an_error_and_the_server_survives() {
    let mut input = vec![b'x'; over_cap_len()];
    input.push(b'\n');
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n");
    let mut output: Vec<u8> = Vec::new();
    let result = serve(Cursor::new(input), &mut output, McpOptions::default());
    assert!(
        result.is_ok(),
        "超长行之后 serve 应返回 Ok 而不是杀进程：{result:?}"
    );
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "超长行一条错误回执 + ping 一条响应：{text}");
    let error: serde_json::Value =
        serde_json::from_str(lines[0]).expect("第一行是 JSON-RPC 错误回执");
    assert_eq!(error["jsonrpc"], "2.0");
    assert_eq!(
        error["id"],
        serde_json::Value::Null,
        "垃圾行里没有 id，前缀取不到，回执 id 是 null"
    );
    assert_eq!(error["error"]["code"], -32600, "超限行是非法请求：{error}");
    let message = error["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains(&MAX_STDIO_LINE_BYTES.to_string()) && message.contains("拆成更小的 batch"),
        "错误文案要说清上限并指路拆成更小的 batch：{message}"
    );
    let ping: serde_json::Value = serde_json::from_str(lines[1]).expect("第二行是 ping 响应");
    assert_eq!(ping["id"], 9, "超长行之后 ping 仍有响应：{ping}");
    assert_eq!(ping["result"], serde_json::json!({}));
}

#[test]
fn a_line_beyond_the_cap_without_newline_is_discarded_too() {
    let input = vec![b'x'; over_cap_len()];
    let mut output: Vec<u8> = Vec::new();
    let result = serve(Cursor::new(input), &mut output, McpOptions::default());
    assert!(
        result.is_ok(),
        "无行尾的超长行也应只丢行不杀进程：{result:?}"
    );
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "只应有一条错误回执：{text}");
    assert!(
        lines[0].contains(&MAX_STDIO_LINE_BYTES.to_string())
            && lines[0].contains("拆成更小的 batch"),
        "错误回执要点名上限并指路拆分：{text}"
    );
}

#[test]
fn a_line_without_newline_past_the_discard_cap_still_fails() {
    let input = vec![b'x'; MAX_STDIO_LINE_BYTES + MAX_STDIO_DISCARD_BYTES + 2];
    let mut output: Vec<u8> = Vec::new();
    let result = serve(Cursor::new(input), &mut output, McpOptions::default());
    let error = result.expect_err("丢弃量越过上限仍无行尾时必须返回 Err");
    let text = error.to_string();
    assert!(
        text.contains("上限") && text.contains(&MAX_STDIO_LINE_BYTES.to_string()),
        "错误文案要说清上限：{text}"
    );
    assert!(output.is_empty(), "丢弃上限越过时不应已写出回执");
}

#[test]
fn a_batch_sized_line_under_the_new_cap_is_accepted() {
    let head = "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\",\"params\":{\"pad\":\"";
    let tail = "\"}}";
    let pad = 200_000 - head.len() - tail.len();
    let mut line = String::from(head);
    line.push_str(&"x".repeat(pad));
    line.push_str(tail);
    line.push('\n');
    assert!(
        line.len() > 65_536,
        "这条线必须超过旧的 64KiB 上限，否则测不到抬升"
    );
    assert!(line.len() < MAX_STDIO_LINE_BYTES);
    let mut output: Vec<u8> = Vec::new();
    serve(
        Cursor::new(line.into_bytes()),
        &mut output,
        McpOptions::default(),
    )
    .expect("旧 64KiB 以上、新上限以下的一行必须照常处理");
    let text = String::from_utf8_lossy(&output);
    assert!(
        text.contains("\"id\":3") && !text.contains("字节上限"),
        "不应再按 64KiB 拒绝：{text}"
    );
}

#[test]
fn normal_lines_still_work() {
    let input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\n";
    let mut output: Vec<u8> = Vec::new();
    serve(
        Cursor::new(input.to_vec()),
        &mut output,
        McpOptions::default(),
    )
    .expect("正常的一行必须照常处理");
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("jsonrpc"), "没有回包：{text}");
}

#[test]
fn overlong_line_with_early_id_is_answered_with_that_id() {
    let head = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/call\",\"params\":{\"name\":\"batch\",\"arguments\":{\"calls\":[],\"message\":\"";
    let tail = "\"}}}\n";
    let pad = over_cap_len() - head.len() - tail.len();
    let mut line = String::from(head);
    line.push_str(&"x".repeat(pad));
    line.push_str(tail);
    assert!(line.len() > MAX_STDIO_LINE_BYTES, "测试行必须超限");
    let mut input = line.into_bytes();
    input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n");
    let mut output: Vec<u8> = Vec::new();
    let result = serve(Cursor::new(input), &mut output, McpOptions::default());
    assert!(result.is_ok(), "超长行之后 serve 应返回 Ok：{result:?}");
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "超长行一条错误回执 + ping 一条响应：{text}");
    let error: serde_json::Value =
        serde_json::from_str(lines[0]).expect("第一行是 JSON-RPC 错误回执");
    assert_eq!(
        error["id"], 7,
        "回执 id 必须是从行首取到的请求 id（否则客户端匹配不到）：{error}"
    );
    assert_eq!(error["error"]["code"], -32600, "超限行是非法请求：{error}");
    let ping: serde_json::Value = serde_json::from_str(lines[1]).expect("第二行是 ping 响应");
    assert_eq!(ping["id"], 9, "超长行之后 ping 仍有响应：{ping}");
}

#[test]
fn overlong_line_with_string_id_is_answered_with_that_string_id() {
    let head = "{\"jsonrpc\":\"2.0\",\"id\":\"req-abc\",\"method\":\"tools/call\",\"params\":{\"name\":\"batch\",\"arguments\":{\"calls\":[],\"message\":\"";
    let tail = "\"}}}\n";
    let pad = over_cap_len() - head.len() - tail.len();
    let mut line = String::from(head);
    line.push_str(&"x".repeat(pad));
    line.push_str(tail);
    let mut output: Vec<u8> = Vec::new();
    let result = serve(
        Cursor::new(line.into_bytes()),
        &mut output,
        McpOptions::default(),
    );
    assert!(result.is_ok(), "超长行之后 serve 应返回 Ok：{result:?}");
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "只应有一条错误回执：{text}");
    let error: serde_json::Value =
        serde_json::from_str(lines[0]).expect("第一行是 JSON-RPC 错误回执");
    assert_eq!(error["id"], "req-abc", "字符串 id 也要原样回带：{error}");
}

#[test]
fn overlong_line_with_only_nested_id_still_uses_null() {
    let head = "{\"jsonrpc\":\"2.0\",\"method\":\"tools/call\",\"params\":{\"name\":\"batch\",\"arguments\":{\"id\":123,\"message\":\"";
    let tail = "\"}}}\n";
    let pad = over_cap_len() - head.len() - tail.len();
    let mut line = String::from(head);
    line.push_str(&"x".repeat(pad));
    line.push_str(tail);
    let mut output: Vec<u8> = Vec::new();
    let result = serve(
        Cursor::new(line.into_bytes()),
        &mut output,
        McpOptions::default(),
    );
    assert!(result.is_ok(), "超长行之后 serve 应返回 Ok：{result:?}");
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "只应有一条错误回执：{text}");
    let error: serde_json::Value =
        serde_json::from_str(lines[0]).expect("第一行是 JSON-RPC 错误回执");
    assert_eq!(
        error["id"],
        serde_json::Value::Null,
        "嵌套 id 不能当请求 id：{error}"
    );
}
