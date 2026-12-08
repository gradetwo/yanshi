//! **`blob_gc` 的内存闸**（外部评测包 `B4`）：宁可**拒绝**，也不许被 OOM 杀掉。

mod common;
use common::call_ctx as call;
use serde_json::{json, Value};
use yanshi_server::{DocumentSettings, ToolContext, Workspace};

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_gc_budget", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 8_000)
}

#[test]
fn blob_gc_refuses_instead_of_being_killed_when_the_estimate_exceeds_the_budget() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    {
        let mut ctx = context(&mut workspace);
        call(
            &mut ctx,
            "new_document",
            &json!({"doc_id": "doc_gc_budget", "width": 64, "height": 64}),
        );
        let layers = call(&mut ctx, "list_layers", &json!({}));
        let layer = layers
            .get("layers")
            .and_then(Value::as_array)
            .and_then(|layers| layers.first())
            .and_then(|layer| layer.get("layer_id").or_else(|| layer.get("id")))
            .and_then(Value::as_str)
            .expect("新文档应有图层")
            .to_string();
        let budget_bytes = 1_048_576u64; // 1 MB ⇒ 与下面 `YANSHI_GC_MEMORY_BUDGET_MB=1` 同一口径 ✓
        let need = budget_bytes / yanshi_server::service::BYTES_PER_ATOM + 1;
        for index in 0..need {
            call(
                &mut ctx,
                "fill_region",
                &json!({
                    "layer_id": layer,
                    "shape": {"type": "rect", "x": index % 8 * 8, "y": index / 8 * 8, "w": 8, "h": 8},
                    "color": [10, 20, 30, 255]
                }),
            );
        }
    }

    let mut ctx = context(&mut workspace);
    std::env::set_var("YANSHI_GC_MEMORY_BUDGET_MB", "1");
    let refused = call(&mut ctx, "blob_gc", &json!({"dry_run": true}));
    assert_eq!(
        refused.get("ok").and_then(Value::as_bool),
        Some(false),
        "估算超过上限时必须**拒绝**，而不是硬上（外部 B4 就是被 SIGKILL 的）⇒ {refused}"
    );
    assert_eq!(
        refused.get("error_code").and_then(Value::as_str),
        Some("resource_exhausted"),
        "拒绝的理由必须是 resource_exhausted（可重试/可分阶段跑）⇒ {refused}"
    );
    let detail = refused
        .get("context")
        .and_then(|context| context.get("detail"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        detail.contains("MB") && detail.contains("原子"),
        "文案必须给出**估算值**与**原子数**（他们要据此分阶段跑）：{detail}"
    );

    let alive = call(&mut ctx, "get_log", &json!({}));
    assert_eq!(
        alive.get("ok").and_then(Value::as_bool),
        Some(true),
        "拒绝之后进程必须仍然可用（这正是「拒绝」相对「被杀」的全部意义）：{alive}"
    );

    std::env::set_var("YANSHI_GC_MEMORY_BUDGET_MB", "4096");
    let allowed = call(&mut ctx, "blob_gc", &json!({"dry_run": true}));
    assert_eq!(
        allowed.get("ok").and_then(Value::as_bool),
        Some(true),
        "上限抬高之后必须放行（否则这闸就是「一律拒绝」✗）：{allowed}"
    );
    std::env::remove_var("YANSHI_GC_MEMORY_BUDGET_MB");
}
