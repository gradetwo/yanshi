
mod common;
use common::{registry, workspace};
use serde_json::json;
use yanshi_core::Bbox;
use yanshi_server::{NewDocument, ToolContext, Workspace};

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_pv", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

fn blob_count(workspace: &mut Workspace) -> usize {
    workspace.store().list().expect("应能列出 blob").len()
}

const PREVIEW_LEVELS: usize = 3;

#[test]
fn removing_a_blob_takes_it_out_of_the_listing() {
    let workspace = workspace();
    let bytes = vec![7u8; 128];
    let hash = workspace.store().put(&bytes).expect("入库应成功");
    assert!(workspace.store().exists(&hash), "刚放进去应在 ✓");
    assert!(
        workspace.store().remove(&hash).expect("删除应成功"),
        "删除应报告删掉了 ✓"
    );
    assert!(!workspace.store().exists(&hash), "删掉之后不该还在 ✓");
    assert!(
        !workspace
            .store()
            .list()
            .expect("应能列出")
            .iter()
            .any(|entry| entry.blob_hash == hash),
        "清单里也不该再有它 ✓"
    );
}

#[test]
fn repeated_rendering_keeps_the_preview_count_bounded() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_pv", 64, 64),
            "human:1",
            "session:test",
        )
        .unwrap();
    {
        let mut ctx = context(&mut workspace);
        registry().call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
    }
    for round in 0..5 {
        {
            let mut ctx = context(&mut workspace);
            let drawn = registry().call(&mut ctx, "draw_stroke", &json!({
                "layer_id": "L",
                "data": {"points": [[6.0, 6.0 + round as f64 * 6.0], [50.0, 8.0 + round as f64 * 6.0]],
                         "size": 5.0, "color": {"r": 200, "g": 30 + round as u8 * 20, "b": 40, "a": 255}}}));
            assert_eq!(drawn["ok"], json!(true), "{drawn}");
        }
        let rendered = workspace
            .render_region("doc_pv", Bbox::new(0.0, 0.0, 64.0, 64.0))
            .expect("渲染应成功");
        assert_eq!(rendered.width, 64, "渲染尺寸应对 ✓");
        let count = blob_count(&mut workspace);
        assert!(
            count <= PREVIEW_LEVELS,
            "第 {} 轮之后 CAS 里有 {} 份 blob，超过预览缓存级数 {} ⇒ 淘汰没生效（旧预览没删 ✗）：{}",
            round + 1,
            count,
            PREVIEW_LEVELS,
            "这正是真实工作区里 1912 个孤儿、1.07 GB 的来源 ✓"
        );
    }
    let latest = workspace
        .document("doc_pv")
        .and_then(|document| document.latest_preview_url())
        .expect("应有最新预览指针 ✓");
    let hash = latest.rsplit('/').next().unwrap_or_default().to_owned();
    assert!(
        workspace
            .store()
            .list()
            .expect("应能列出")
            .iter()
            .any(|entry| entry.blob_hash.to_string() == hash),
        "最新预览必须在 CAS 里 ✓（否则客户端会 404 ✗）：{latest}"
    );
}
