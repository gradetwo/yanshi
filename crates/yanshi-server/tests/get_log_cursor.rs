//! **`get_log` 的 `next_since` 必须是本页最大的 seq**（第 734 轮；外部审计 S-07 第 ① 项）
mod common;
use common::{registry, workspace};
use serde_json::json;
use yanshi_server::{NewDocument, ToolContext, Workspace};

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_gl", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

#[test]
fn the_log_cursor_is_the_largest_seq_on_the_page_whatever_the_order() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_gl", 32, 32),
            "human:1",
            "session:test",
        )
        .expect("create_document");
    let registry = registry();
    let mut ctx = context(&mut workspace);
    for index in 0..3 {
        let drawn = registry.call(
            &mut ctx,
            "draw_stroke",
            &json!({
                "layer_id": "layer_default", "object_id": format!("s{index}"),
                "data": {"points": [[4.0, 4.0 + index as f64 * 4.0], [20.0, 4.0 + index as f64 * 4.0]],
                         "size": 3.0, "hardness": 1.0,
                         "color": {"r": 10, "g": 20, "b": 30, "a": 255}},
            }),
        );
        assert_eq!(drawn["ok"], json!(true), "{drawn}");
    }

    for order in ["desc", "newest_first"] {
        for limit in [1_u64, 2, 3] {
            let page = registry.call(
                &mut ctx,
                "get_log",
                &json!({"order": order, "limit": limit}),
            );
            assert_eq!(page["ok"], json!(true), "{order}/{limit}: {page}");
            let atoms = page["atoms"].as_array().cloned().unwrap_or_default();
            assert!(
                !atoms.is_empty(),
                "{order}/{limit}: 一条都没有 ⇒ 判据测不到东西"
            );
            let max_seq = atoms
                .iter()
                .filter_map(|atom| atom["seq"].as_u64())
                .max()
                .expect("至少一条带 seq");
            assert_eq!(
                page["next_since"].as_u64(),
                Some(max_seq),
                "{order}/{limit}：next_since 不是本页最大 seq（{max_seq}）⇒ 游标会往回退"
            );
        }
    }
}
