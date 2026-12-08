//! **★ C5：六类例外各自"不许走缓存" ✗ ★**（第 950 轮 ✓；**设计 §5 的 C5 ✓，**目标第 4 条明文 ✓）。

mod common;
use common::{layer};
use serde_json::json;
use yanshi_core::blob::MemoryBlobStore;
use yanshi_core::state::{DocumentState, LayerType, Object, ObjectType, Transform};
use yanshi_render::{Renderer, TileGrid};

/// 最小图层（**照 `tile_parallel` 的既有写法 ✓**，**字段与 `Layer` 定义一一对应 ✓**）。

/// 最小对象（**同上 ✓**）。
fn object(id: &str, layer_id: &str, z: i64, data: serde_json::Value) -> Object {
    Object {
        seq: 0,
        id: id.to_owned(),
        layer_id: layer_id.to_owned(),
        object_type: ObjectType::Shape,
        z_index: z,
        visible: true,
        enabled: true,
        locked: false,
        metadata: serde_json::Value::Null,
        transform: Transform::IDENTITY,
        style: None,
        versions: vec!["a1".to_owned()],
        current_version: Some("a1".to_owned()),
        created_by: "a1".to_owned(),
        deleted_by: None,
        data,
        blobs: Vec::new(),
    }
}

/// **两层文档** ✓：下层有内容（**∴ 它是"**下方**" ✓）**，上层是**活动层**（**∴ 它是"**当前**" ✓）**。
fn document(exception: Option<&str>) -> DocumentState {
    let mut state = DocumentState::empty();
    state.doc_id = Some("doc_c5".to_owned());
    state.width = 128;
    state.height = 128;
    state.background = json!({"r": 255, "g": 255, "b": 255, "a": 255});
    let content = json!({"geometry": {"kind": "rect",
                                      "bbox": {"x": 16.0, "y": 16.0, "w": 48.0, "h": 48.0}},
                         "color": {"r": 20, "g": 40, "b": 80, "a": 200}});
    state
        .layers
        .insert("layer_bottom".to_owned(), layer("layer_bottom", 0));
    state.objects.insert(
        "rect_bottom".to_owned(),
        object("rect_bottom", "layer_bottom", 0, content.clone()),
    );
    let mut top = layer("layer_top", 1);
    match exception {
        Some("clipping") => top.clipping_mask = true,
        Some("behind") => top.blend_mode = "behind".to_owned(),
        Some("group_opacity") => {
            top.layer_type = LayerType::LayerGroup;
            top.opacity = 0.5;
        }
        Some("parent_group") => top.parent_id = Some("group_outer".to_owned()),
        _ => {}
    }
    state.layers.insert("layer_top".to_owned(), top);
    let mut top_object = object("rect_top", "layer_top", 0, content);
    if exception == Some("canvas_brush") {
        top_object.metadata = json!({"brush": "smudge"});
    }
    state.objects.insert("rect_top".to_owned(), top_object);
    state
}

/// **★ C5：六类例外各自"不许走缓存" ✗ ★**（**一个测试内**顺序测量 ✓）。
#[test]
fn exceptions_never_reuse_below() {
    let measure = |label: &str, exception: Option<&str>| -> usize {
        let state = document(exception);
        let store = MemoryBlobStore::new();
        let mut renderer = Renderer::new(TileGrid::new(64, state.width, state.height).unwrap());
        renderer.render_document(&state, &store).expect("首次渲染");
        let before = renderer.below_reuse_count();
        renderer.render_document(&state, &store).expect("二次渲染");
        let reused = renderer.below_reuse_count() - before;
        eprintln!("C5 {label} ⇒ 二次渲染复用 below {reused} 次");
        reused
    };

    let control = measure("控制组（无例外）", None);
    assert!(
        control > 0,
        "控制组（**没有任何例外**）在第二次渲染时**必须**复用 below ✗；\
         实测增量 0 ⇒ **∴ 要么**判据构造不对 ✗，**要么**缓存根本没工作 ✓"
    );

    for (label, kind) in [
        ("剪贴蒙版", "clipping"),
        ("非可分离混合 behind", "behind"),
        ("穿透组（仅 parent_id）", "parent_group"),
        ("组不透明度 ≠ 1", "group_opacity"),
        ("读画布类笔刷 smudge", "canvas_brush"),
    ] {
        let reused = measure(label, Some(kind));
        assert_eq!(
            reused, 0,
            "{label} **会打破三段分解** ⇒ **∴ 不许走 below 缓存** ✓；\
             实测复用 {reused} 次 ⇒ **∴ 它会返回**错的块 ✓（**宁慢勿错 ✓）"
        );
    }
}
