//! **`resample` 的目标尺寸必须受画布上限约束**（第 729 轮；外部审计 S-06）
mod common;
use common::{registry, workspace};
use serde_json::json;
use yanshi_server::{NewDocument, ToolContext, Workspace};

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_rs", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

#[test]
fn resample_refuses_target_sizes_beyond_the_canvas_limits() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_rs", 32, 32),
            "human:1",
            "session:test",
        )
        .expect("create_document");
    let registry = registry();
    let mut bytes = Vec::new();
    for y in 0..8u32 {
        for x in 0..8u32 {
            bytes.extend_from_slice(&[(x * 20) as u8, (y * 20) as u8, 30, 255]);
        }
    }
    let hash = workspace
        .store()
        .put(&bytes)
        .expect("入库应成功")
        .to_string();
    let mut ctx = context(&mut workspace);
    let imported = registry.call(
        &mut ctx,
        "import_image",
        &json!({"layer_id": "layer_default", "object_id": "img_rs",
                "bitmap": {"blob_hash": hash, "size": 8 * 8 * 4,
                           "mime_type": "image/x-yanshi-raw"},
                "region": {"x": 0.0, "y": 0.0, "w": 8.0, "h": 8.0}}),
    );
    assert_eq!(imported["ok"], json!(true), "{imported}");

    let huge = registry.call(
        &mut ctx,
        "resample",
        &json!({"object_id": "img_rs", "width": 60000, "height": 60000}),
    );
    assert_eq!(
        huge["ok"],
        json!(false),
        "60000×60000 被接受了 ⇒ 会去分配 14.4 GB：{huge}"
    );
    let text = huge.to_string();
    assert!(
        text.contains("16384") || text.contains("16_384") || text.contains("上限"),
        "报错里没点出上限 ⇒ 调用方不知道改哪个：{huge}"
    );

    let wrapped = registry.call(
        &mut ctx,
        "resample",
        &json!({"object_id": "img_rs", "width": 4294967297u64, "height": 4294967297u64}),
    );
    assert_eq!(
        wrapped["ok"],
        json!(false),
        "2^32+1 被 u32 回绕成 1×1 ⇒ 静默产出一张错误尺寸的位图：{wrapped}"
    );
    assert!(
        wrapped.to_string().contains("width"),
        "报错里没点出是哪个字段溢出：{wrapped}"
    );
}
