//! **A 期（paint-r2-A）**：batch 水位环境变量覆盖 + 触发回执报两个上限 ✓。

mod common;
use common::{registry};
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

fn make_workspace() -> Workspace {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_wm_env", 160, 120),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

fn run_batch(workspace: &mut Workspace, count: usize) -> serde_json::Value {
    let calls: Vec<serde_json::Value> = (0..count)
        .map(|_| json!({"tool": "list_layers", "arguments": {}}))
        .collect();
    let mut ctx = ToolContext::new(workspace, "doc_wm_env", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    registry().call(&mut ctx, "batch", &json!({ "calls": calls }))
}

/// 当前文档预算（MB）：与服务端 `memory_budget_bytes` 同口径（缺省 2048），
fn expected_doc_budget_mb() -> u64 {
    std::env::var("YANSHI_DOC_MEMORY_BUDGET_MB")
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .filter(|mb| *mb >= 1)
        .unwrap_or(2_048)
}

#[test]
fn batch_watermark_env_override_and_trigger_receipt_limits() {
    std::env::remove_var("YANSHI_BATCH_RSS_LIMIT_MB");
    let mut workspace = make_workspace();
    let made = run_batch(&mut workspace, 5);
    assert_eq!(made["ok"], json!(true), "缺省水位下小批应当跑完：{made}");
    assert_eq!(
        made["memory_limits"]["batch_rss_limit_mb"],
        json!(4096),
        "缺省 batch 水位必须是 4096（旧硬编码值）：{made}"
    );
    assert_eq!(
        made["memory_limits"]["doc_memory_budget_mb"],
        json!(expected_doc_budget_mb()),
        "文档预算应当是 YANSHI_DOC_MEMORY_BUDGET_MB 的当前值（缺省 2048），与 batch 水位无关：{made}"
    );

    std::env::set_var("YANSHI_BATCH_RSS_LIMIT_MB", "1");
    let mut workspace = make_workspace();
    let made = run_batch(&mut workspace, 5);
    assert_eq!(
        made["stopped_early"],
        json!(true),
        "水位覆盖到 1MB 时应当触发提前停：{made}"
    );
    assert_eq!(
        made["completed_calls"],
        json!(0),
        "第 0 段前触发时已提交 0 笔（与第 2 轮油画 12 批 0 笔提交同形）：{made}"
    );
    assert_eq!(
        made["error_code"],
        json!("resource_exhausted"),
        "触发时错误码应当是 resource_exhausted：{made}"
    );
    assert_eq!(
        made["memory_limits"]["batch_rss_limit_mb"],
        json!(1),
        "触发回执应当报覆盖后的水位 1，而不是缺省 4096：{made}"
    );
    assert_eq!(
        made["memory_limits"]["doc_memory_budget_mb"],
        json!(expected_doc_budget_mb()),
        "触发回执应当同时报文档预算当前值：{made}"
    );

    std::env::remove_var("YANSHI_BATCH_RSS_LIMIT_MB");
}
