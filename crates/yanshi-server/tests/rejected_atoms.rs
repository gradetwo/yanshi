//! **被拒绝的操作不该在日志里留下痕迹** ✓ —— 子 agent 报的 G2 后半：

mod common;
use common::{registry, workspace};
use serde_json::json;
use yanshi_server::{NewDocument, ToolContext, Workspace};

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_reject", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

fn head(workspace: &mut Workspace) -> u64 {
    let mut ctx = context(workspace);
    let summary = registry().call(&mut ctx, "get_document", &json!({"preview_size": false}));
    summary["head_seq"].as_u64().unwrap_or(0)
}

/// 被拒的操作必须**完全不改变** `head_seq` ✓（提交时校验与折叠时校验两条路径都算 ✓）。
#[test]
fn rejected_operations_do_not_advance_the_head() {
    let mut workspace = workspace();
    workspace
        .create_document(
            NewDocument::new("doc_reject", 64, 64),
            "human:1",
            "session:test",
        )
        .unwrap();
    let registry = registry();
    {
        let mut ctx = context(&mut workspace);
        registry.call(
            &mut ctx,
            "create_layer",
            &json!({"layer_id": "L", "name": "L"}),
        );
    }

    let before = head(&mut workspace);
    {
        let mut ctx = context(&mut workspace);
        let rejected = registry.call(
            &mut ctx,
            "create_layer",
            &json!({"layer_id": "L", "name": "dup"}),
        );
        assert_eq!(
            rejected["ok"],
            json!(false),
            "存活图层不该能重复创建：{rejected}"
        );
    }
    let after = head(&mut workspace);
    assert_eq!(
        after, before,
        "被拒的 create_layer 不该推进 head（{before} → {after}）"
    );

    {
        let mut ctx = context(&mut workspace);
        registry.call(&mut ctx, "delete_layer", &json!({"layer_id": "L"}));
    }
    let before_deleted = head(&mut workspace);
    {
        let mut ctx = context(&mut workspace);
        let rejected = registry.call(
            &mut ctx,
            "draw_shape",
            &json!({"layer_id": "L", "object_id": "x",
                    "data": {"geometry": {"kind": "rect", "bbox": {"x": 1.0, "y": 1.0, "w": 4.0, "h": 4.0}},
                             "color": {"r": 0, "g": 0, "b": 0, "a": 255}}}),
        );
        assert_eq!(
            rejected["ok"],
            json!(false),
            "已删除图层不该能落笔：{rejected}"
        );
    }
    let after_deleted = head(&mut workspace);
    assert_eq!(
        after_deleted, before_deleted,
        "被拒的 draw_shape 不该推进 head（{before_deleted} → {after_deleted}）"
    );

    {
        let mut ctx = context(&mut workspace);
        let created = registry.call(
            &mut ctx,
            "create_layer",
            &json!({"layer_id": "M", "name": "M"}),
        );
        assert_eq!(created["ok"], json!(true), "{created}");
    }
    assert!(
        head(&mut workspace) > after_deleted,
        "成功的操作必须推进 head（否则本用例会假通过 ✗）"
    );
}
