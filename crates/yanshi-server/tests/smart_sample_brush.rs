//! **`smart_sample.brush` 必须真的能传进去**（第 720 轮；外部审计 S-02 第 ② 组）
mod common;
use common::{registry, workspace};
use serde_json::json;
use yanshi_server::{NewDocument, ToolContext, Workspace};

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_smart", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

#[test]
fn smart_sample_accepts_the_brush_argument_its_handler_reads() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_smart", 32, 32),
            "human:1",
            "session:test",
        )
        .expect("create_document");
    let registry = registry();
    let mut ctx = context(&mut workspace);
    let response = registry.call(
        &mut ctx,
        "smart_sample",
        &json!({
            "layer_id": "layer_default",
            "ref": "layer_default",
            "shape": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 16.0, "h": 16.0}},
            "brush": "calligraphy",
        }),
    );
    let text = response.to_string();
    assert!(
        !text.contains("不接受参数 brush"),
        "注册表没声明 brush ⇒ 换笔刷这个能力被校验拦掉了（handler 却一直在读）：{response}"
    );
}
