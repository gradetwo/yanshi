//! 渲染器级最小用例：选区「约束落笔」。

use serde_json::json;
use yanshi_core::{DocumentState, Layer, LayerType, Object, ObjectType, Transform};
use yanshi_render::Renderer;

const SIZE: u32 = 64;

fn layer(id: &str) -> Layer {
    Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        layer_type: LayerType::Raster,
        parent_id: None,
        z_index: 0,
        blend_mode: "normal".to_owned(),
        opacity: 1.0,
        visible: true,
        locked: false,
        alpha_lock: false,
        clipping_mask: false,
        mask_id: None,
        transform: Transform::IDENTITY,
        medium: None,
        style: None,
        metadata: serde_json::Value::Null,
        blobs: Vec::new(),
        created_by: "01AAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        updated_by: None,
        deleted_by: None,
    }
}

fn base_object(id: &str, layer_id: &str, object_type: ObjectType, created_by: &str) -> Object {
    Object {
        seq: 0,
        id: id.to_owned(),
        layer_id: layer_id.to_owned(),
        object_type,
        z_index: 0,
        visible: true,
        enabled: true,
        locked: false,
        metadata: serde_json::Value::Null,
        transform: Transform::IDENTITY,
        style: None,
        versions: vec![created_by.to_owned()],
        current_version: Some(created_by.to_owned()),
        created_by: created_by.to_owned(),
        deleted_by: None,
        data: json!({}),
        blobs: Vec::new(),
    }
}

/// 文档：底色形状（最早）→ 选区 → 一条横贯整幅的笔画（最晚）。
fn document(with_selection: bool) -> DocumentState {
    let mut state = DocumentState::empty();
    state.doc_id = Some("doc_clip".to_owned());
    state.width = SIZE;
    state.height = SIZE;
    state.background = json!({"r": 255, "g": 255, "b": 255, "a": 255});
    state.layers.insert("layer_1".to_owned(), layer("layer_1"));

    let mut background = base_object(
        "obj_a_background",
        "layer_1",
        ObjectType::Shape,
        "01BBBBBBBBBBBBBBBBBBBBBBBBBB",
    );
    background.data = json!({
        "geometry": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": SIZE as f64, "h": SIZE as f64}},
        "color": [0.1, 0.4, 0.8, 1.0]
    });
    state.objects.insert(background.id.clone(), background);

    if with_selection {
        let mut selection = yanshi_core::Selection {
            id: "sel_1".to_owned(),
            shape: json!({"kind": "rect",
                          "bbox": {"x": 40.0, "y": 0.0, "w": 16.0, "h": SIZE as f64}}),
            feather: 0.0,
            mode: "new".to_owned(),
            invert: false,
            linked_layer: None,
            refined_edges: false,
            blobs: Vec::new(),
            patches: Vec::new(),
            created_by: "01CCCCCCCCCCCCCCCCCCCCCCCCCC".to_owned(),
            deleted_by: None,
        };
        selection.id = "sel_1".to_owned();
        state.selections.insert("sel_1".to_owned(), selection);
    }

    let mut stroke = base_object(
        "obj_z_stroke",
        "layer_1",
        ObjectType::Stroke,
        "01DDDDDDDDDDDDDDDDDDDDDDDDDD",
    );
    stroke.data = json!({
        "points": [[0.0, 32.0], [SIZE as f64, 32.0]],
        "size": 12.0,
        "hardness": 1.0,
        "color": [1.0, 0.9, 0.0, 1.0]
    });
    state.objects.insert(stroke.id.clone(), stroke);
    state
}

fn render(state: &DocumentState) -> Vec<u8> {
    let grid = yanshi_render::TileGrid::new(32, SIZE, SIZE).expect("tile grid 应可创建");
    let mut renderer = Renderer::with_budget(grid, 64 * 1024 * 1024);
    renderer
        .render_document(state, &yanshi_core::blob::MemoryBlobStore::new())
        .expect("渲染应成功")
        .rgba8
}

fn pixel(data: &[u8], x: usize, y: usize) -> [u8; 4] {
    let index = (y * SIZE as usize + x) * 4;
    [
        data[index],
        data[index + 1],
        data[index + 2],
        data[index + 3],
    ]
}

#[test]
fn selection_clips_new_painting_inside_and_leaves_older_content_alone() {
    let with = render(&document(true));
    let without = render(&document(false));

    eprintln!(
        "调试：无选区 (48,32)={:?} (10,32)={:?}",
        pixel(&without, 48, 32),
        pixel(&without, 10, 32)
    );
    eprintln!(
        "调试：有选区 (48,32)={:?} (10,32)={:?}",
        pixel(&with, 48, 32),
        pixel(&with, 10, 32)
    );

    assert_eq!(
        pixel(&with, 48, 32),
        pixel(&without, 48, 32),
        "选区内的落笔必须与无选区时相同（上一轮接线失败时这里会丢掉笔画）"
    );
    let outside = pixel(&with, 10, 32);
    let outside_without = pixel(&without, 10, 32);
    assert_ne!(
        outside, outside_without,
        "选区外不应有新落笔（应当仍是底色）"
    );
    assert_eq!(
        pixel(&with, 4, 4),
        pixel(&without, 4, 4),
        "选区不得改写已有内容（角落应完全一致）"
    );
}
