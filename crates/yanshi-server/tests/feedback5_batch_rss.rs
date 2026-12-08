//! **报告 5 第 8 项**：batch 回执带实时信号 `server_rss_mb` 与 `memory_pressure`（事前预警）。

mod common;
use common::{registry};
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

fn make_workspace() -> Workspace {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_batch_rss", 160, 120),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

/// **档位恒等式**（与实现同一阈值定义：<50% low、<75% moderate、<100% high、≥100% critical）——
fn expected_level(rss_mb: u64, limit_mb: u64) -> &'static str {
    let ratio_x100 = rss_mb as u128 * 100 / limit_mb as u128;
    if ratio_x100 >= 100 {
        "critical"
    } else if ratio_x100 >= 75 {
        "high"
    } else if ratio_x100 >= 50 {
        "moderate"
    } else {
        "low"
    }
}

fn run_batch(workspace: &mut Workspace, calls: serde_json::Value) -> serde_json::Value {
    let mut ctx = ToolContext::new(workspace, "doc_batch_rss", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    registry().call(&mut ctx, "batch", &json!({ "calls": calls }))
}

fn run_describe(workspace: &mut Workspace) -> serde_json::Value {
    let mut ctx = ToolContext::new(workspace, "doc_batch_rss", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    registry().call(&mut ctx, "describe_canvas", &json!({}))
}

/// 两新字段都在、且档位与“RSS / 限额”自洽；返回 RSS 供同口径比对。
fn assert_memory_signal(receipt: &serde_json::Value, limit_mb: u64) -> u64 {
    let rss = receipt["server_rss_mb"]
        .as_u64()
        .unwrap_or_else(|| panic!("batch 回执必须带正整数 server_rss_mb：{receipt}"));
    assert!(rss > 0, "测试进程 RSS 不可能为 0：{receipt}");
    let level = receipt["memory_pressure"]
        .as_str()
        .unwrap_or_else(|| panic!("batch 回执必须带字符串 memory_pressure：{receipt}"));
    assert!(
        ["low", "moderate", "high", "critical", "unknown"].contains(&level),
        "档位必须在取值集合内：{receipt}"
    );
    assert_eq!(
        level,
        expected_level(rss, limit_mb),
        "档位必须等于 RSS / 当前限额的分档：{receipt}"
    );
    rss
}

#[test]
fn batch_receipt_carries_live_rss_and_pressure_level() {
    std::env::remove_var("YANSHI_BATCH_RSS_LIMIT_MB");

    let mut workspace = make_workspace();
    let made = run_batch(
        &mut workspace,
        json!([
            {"tool": "list_layers", "arguments": {}},
            {"tool": "list_layers", "arguments": {}},
            {"tool": "list_layers", "arguments": {}},
            {"tool": "list_layers", "arguments": {}},
            {"tool": "list_layers", "arguments": {}},
        ]),
    );
    assert_eq!(made["ok"], json!(true), "小批应当跑完：{made}");
    assert_eq!(
        made["memory_limits"]["batch_rss_limit_mb"],
        json!(4096),
        "旧限额字段语义不动：{made}"
    );
    let batch_rss = assert_memory_signal(&made, 4096);
    let described = run_describe(&mut workspace);
    let describe_rss = described["server_rss_mb"]
        .as_u64()
        .unwrap_or_else(|| panic!("describe_canvas 必须带 server_rss_mb：{described}"));
    let drift = batch_rss.abs_diff(describe_rss);
    assert!(
        drift <= 256,
        "batch 的 server_rss_mb 必须与 describe_canvas 同口径（同进程两次采样，漂移应远小于 256MB）：batch={batch_rss} describe={describe_rss}"
    );

    let mut workspace = make_workspace();
    let failed = run_batch(
        &mut workspace,
        json!([
            {"tool": "list_layers", "arguments": {}},
            {"tool": "no_such_tool_xyz", "arguments": {}},
        ]),
    );
    assert_eq!(
        failed["ok"],
        json!(false),
        "含失败子调用的批顶层 ok 须为 false：{failed}"
    );
    assert_eq!(failed["fail_count"], json!(1), "失败数须为 1：{failed}");
    assert_eq!(failed["count"], json!(2), "总数须为 2：{failed}");
    assert_memory_signal(&failed, 4096);

    std::env::set_var("YANSHI_BATCH_RSS_LIMIT_MB", "1");
    let mut workspace = make_workspace();
    let stopped = run_batch(
        &mut workspace,
        json!([
            {"tool": "list_layers", "arguments": {}},
            {"tool": "list_layers", "arguments": {}},
        ]),
    );
    assert_eq!(
        stopped["stopped_early"],
        json!(true),
        "1MB 限额下批应当提前停：{stopped}"
    );
    assert_eq!(
        stopped["memory_limits"]["batch_rss_limit_mb"],
        json!(1),
        "触发回执报的须是覆盖后的限额：{stopped}"
    );
    let stopped_rss = assert_memory_signal(&stopped, 1);
    assert_eq!(
        stopped["memory_pressure"],
        json!("critical"),
        "真实 RSS {stopped_rss}MB 远大于 1MB 限额，档位必须是 critical：{stopped}"
    );
    std::env::remove_var("YANSHI_BATCH_RSS_LIMIT_MB");

    let mut workspace = make_workspace();
    let empty = run_batch(&mut workspace, json!([]));
    assert_eq!(empty["ok"], json!(false), "空批应当被拒：{empty}");
    assert_eq!(
        empty["error_code"],
        json!("invalid_argument"),
        "空批拒单须是 invalid_argument：{empty}"
    );
    let detail = empty["context"]["detail"].as_str().unwrap_or("");
    assert!(
        detail.contains("至少需要一个调用"),
        "空批拒单文案须指明至少需要一个调用：{empty}"
    );
}
