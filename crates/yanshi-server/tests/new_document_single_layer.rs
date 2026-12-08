//! **★ 回归判据：`new_document` 必须只产生**一个**默认图层 ✗ ★**（第 305 轮 ✓）。

mod common;
use common::{registry};
use serde_json::json;
use yanshi_server::{DocumentSettings, ToolContext, Workspace};

const DOC: &str = "doc_new";

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, DOC, "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

#[test]
fn new_document_leaves_exactly_one_default_layer() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    let registry = registry();

    let created = {
        let mut ctx = context(&mut workspace);
        registry.call(
            &mut ctx,
            "new_document",
            &json!({"doc_id": DOC, "width": 64, "height": 64}),
        )
    };
    assert_eq!(
        created["ok"],
        json!(true),
        "new_document 必须成功：{created}"
    );

    let listed = {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "list_layers", &json!({}))
    };
    let layers = listed["layers"].as_array().cloned().unwrap_or_default();

    assert_eq!(
        layers.len(),
        1,
        "**∴ 新建文档必须只有 1 个图层** ✗（**∴ bug 时是 2 个 ✓）：{listed}"
    );
    assert_eq!(
        layers[0]["layer_id"],
        json!("layer_default"),
        "**∴ 默认层的 id 必须是 `layer_default`** ✗（**∴ 改回 `layer_1` 时本判据必红 ✓）：{listed}"
    );

    println!(
        "  ★ new_document 后图层数 = {}｜id = {} ★",
        layers.len(),
        layers[0]["layer_id"]
    );
}
