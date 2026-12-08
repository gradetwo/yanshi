//! **`get_log` 的计数参数：负数要响亮、整数浮点要接受**（第 716 轮；外部审计 S-01）
mod common;
use common::{registry, workspace};
use serde_json::json;
use yanshi_server::{NewDocument, ToolContext, Workspace};

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_log", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

fn setup(workspace: &mut Workspace) {
    workspace
        .create_document(
            NewDocument::new("doc_log", 32, 32),
            "human:1",
            "session:test",
        )
        .expect("create_document");
    for index in 0..3 {
        let registry = registry();
        let mut ctx = context(workspace);
        let response = registry.call(
            &mut ctx,
            "draw_stroke",
            &json!({"layer_id": "layer_default", "object_id": format!("s{index}"),
                    "data": {"points": [[4.0, 4.0 + index as f64 * 4.0],
                                        [20.0, 4.0 + index as f64 * 4.0]],
                             "size": 4.0, "hardness": 1.0,
                             "color": {"r": 10, "g": 20, "b": 30, "a": 255}}}),
        );
        assert_eq!(response["ok"], json!(true), "{response}");
    }
}

#[test]
fn a_negative_since_seq_is_rejected_instead_of_silently_meaning_zero() {
    let mut workspace = workspace();
    setup(&mut workspace);
    let registry = registry();
    let mut ctx = context(&mut workspace);
    let response = registry.call(&mut ctx, "get_log", &json!({"since_seq": -1}));
    assert_eq!(
        response["ok"],
        json!(false),
        "since_seq: -1 被接受了 ⇒ 静默当成 0（返回全量而回执正常）：{response}"
    );
    assert_eq!(
        response["error_code"],
        json!("invalid_argument"),
        "错误码必须是 invalid_argument：{response}"
    );
    let mut ctx = context(&mut workspace);
    let response = registry.call(&mut ctx, "get_log", &json!({"limit": 5.0}));
    assert_eq!(
        response["ok"],
        json!(true),
        "limit: 5.0 应当被接受：{response}"
    );
    let mut ctx = context(&mut workspace);
    let response = registry.call(&mut ctx, "get_log", &json!({}));
    assert_eq!(response["ok"], json!(true), "不传参数应当照常：{response}");
}

/// **`blob_gc.ttl_days` 与试画的 `margin` 同样不许静默**（第 717 轮；外部审计 S-01）
#[test]
fn negative_count_arguments_are_rejected_on_blob_gc_too() {
    let mut workspace = workspace();
    setup(&mut workspace);
    let registry = registry();
    let mut ctx = context(&mut workspace);
    let response = registry.call(
        &mut ctx,
        "blob_gc",
        &json!({"ttl_days": -1, "dry_run": true}),
    );
    assert_eq!(
        response["ok"],
        json!(false),
        "ttl_days: -1 被接受了 ⇒ 静默当成缺省 7 天：{response}"
    );
    assert_eq!(
        response["error_code"],
        json!("invalid_argument"),
        "{response}"
    );
    let mut ctx = context(&mut workspace);
    let response = registry.call(&mut ctx, "blob_gc", &json!({"dry_run": true}));
    assert_eq!(
        response["ok"],
        json!(true),
        "不传 ttl_days 应当照常：{response}"
    );
}
