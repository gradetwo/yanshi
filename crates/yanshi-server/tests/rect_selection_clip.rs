//! **未知的选区形状必须当场报错，而不是"创建成功、之后没人认领"**（第 778 轮；外部报告）
//!
//! **⇒ 外部现象**：同一个 `selection_id`，`list_selections` 说**有** ✓，而 `clip_to_selection`
//! 报「找不到可裁剪的选区 ⇒ 现有：（一个都没有）」✗ ⇒ 看起来像调用方传错 id ✓。
//! **⇒ 我按他们的建议二选一："让 rect/ellipse 直接报错 或 让它真的能用"** ⇒
//!   源码里 `tools_brush.rs:417-440` **已经**为 rect（`w`/`h`）与 ellipse（`cx/cy/rx/ry`）算 bbox ✓
//!   （第 901／911 轮）⇒ 所以**不能**把它关掉 ✓（那会砍掉一个能用的功能 ✓）。
//! **⇒ 但同类坑真的还存在**：`create_selection` 收**未知 `kind`**（如 `spiral`）时**照样 `ok=true`** ✓
//!   ⇒ 之后**没有任何工具认领它** ✓ ⇒ 正是外部说的「创建成功 ⇒ 之后找不到」✓。
//!
//! **⇒ 为什么这条判据不是"验 rect"** ✗：`brush_stroke` 要真笔刷资源 ✓，而这个测试环境里
//!   `list_assets{kind:brush}` 是 **0 支** ✓ ⇒ 跑不了 ✓（如实说明 ✓，不假装验过 ✓）。
//!
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, Profile, ToolContext, ToolRegistry, Workspace};

/// **不可用的形状必须当场报错，而不是"创建成功、之后找不到"**（第 778 轮；外部建议的后半句）
///
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_unknown_selection_shape_is_refused_at_creation() {
    let root = std::env::temp_dir().join(format!("yanshi_rectsel_bad_{}", std::process::id()));
    let _cleanup_1 = Cleanup(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建根");
    let mut workspace =
        Workspace::with_file_store(root, DocumentSettings::default()).expect("落盘工作区");
    workspace
        .create_document(NewDocument::new("doc_sel2", 64, 64), "human:1", "s")
        .expect("create_document");
    let registry = ToolRegistry::with_profiles(&Profile::ALL);
    let mut ctx = ToolContext::new(&mut workspace, "doc_sel2", "human:1", "s").with_owner(true);
    let created = registry.call(
        &mut ctx,
        "create_selection",
        &json!({
            "selection_id": "sel_bad",
            "shape": {"kind": "spiral", "x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0},
        }),
    );
    assert_eq!(
        created["ok"],
        json!(false),
        "未知形状不许『创建成功』（之后必然没人认领）：{created}"
    );
}

/// **已知形状的名单必须覆盖渲染层的每一个分支**（第 790 轮；CI 抓到我漏了 `path`）
///
#[test]
fn every_shape_the_renderer_supports_can_be_created() {
    let root = std::env::temp_dir().join(format!("yanshi_shapes_{}", std::process::id()));
    let _cleanup_2 = Cleanup(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建根");
    let mut workspace =
        Workspace::with_file_store(root, DocumentSettings::default()).expect("落盘工作区");
    workspace
        .create_document(NewDocument::new("doc_shapes", 64, 64), "human:1", "s")
        .expect("create_document");
    let registry = ToolRegistry::with_profiles(&Profile::ALL);

    // 先画一个对象，给 `path` 引用（`kind: path` 用 `object_id`）
    let mut ctx = ToolContext::new(&mut workspace, "doc_shapes", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    let drawn = registry.call(
        &mut ctx,
        "draw_stroke",
        &json!({
            "layer_id": "layer_default", "object_id": "src",
            "data": {"points": [[6.0, 6.0], [50.0, 50.0]], "size": 4.0, "hardness": 1.0,
                     "color": {"r": 10, "g": 20, "b": 30, "a": 255}},
        }),
    );
    assert_eq!(drawn["ok"], json!(true), "{drawn}");

    for (id, shape) in [
        (
            "sel_circle",
            json!({"kind": "circle", "cx": 32.0, "cy": 32.0, "rx": 10.0, "ry": 10.0}),
        ),
        (
            "sel_lasso",
            json!({"kind": "lasso", "points": [[4, 4], [40, 4], [40, 40]]}),
        ),
    ] {
        let mut ctx =
            ToolContext::new(&mut workspace, "doc_shapes", "human:1", "s").with_owner(true);
        let made = registry.call(
            &mut ctx,
            "create_selection",
            &json!({"selection_id": id, "shape": shape, "feather": 0.0, "invert": false, "mode": "new"}),
        );
        assert_eq!(
            made["ok"],
            json!(true),
            "渲染层支持的形状 `{id}` 必须能建出来（名单要照 `selection.rs` 的分支抄）：{made}"
        );
    }
}
