//! ## 复核结论（我落地后实测，**与报告不一致** ✗）

//! **Banding 缺陷復現**：大筆觸跨並行 band 邊界時，串行與並行渲染輸出不一致。

mod common;
use common::{layer};
use serde_json::json;
use yanshi_core::blob::MemoryBlobStore;
use yanshi_core::{DocumentState, Object, ObjectType, Transform};
use yanshi_render::render::Renderer;
use yanshi_render::tile::TileGrid;

fn object(id: &str, layer_id: &str, kind: ObjectType, z: i64, data: serde_json::Value) -> Object {
    Object {
        seq: 0,
        id: id.to_owned(),
        layer_id: layer_id.to_owned(),
        object_type: kind,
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

/// 構造文檔：一支 80px 大筆觸縱貫全幅（必跨所有 band 邊界），
fn banding_document(size: u32) -> DocumentState {
    let mut state = DocumentState::empty();
    state.doc_id = Some("doc_banding_repro".to_owned());
    state.width = size;
    state.height = size;
    let s = size as f64;

    state.layers.insert("l1".to_owned(), layer("l1", 0));

    state.objects.insert(
        "bg".to_owned(),
        object(
            "bg",
            "l1",
            ObjectType::Shape,
            0,
            json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": s, "h": s}},
                   "color": {"r": 120, "g": 120, "b": 120, "a": 255}}),
        ),
    );

    let mut points = Vec::new();
    let mut y = 8.0;
    while y < s - 8.0 {
        points.push([s / 2.0, y]);
        y += 4.0;
    }
    state.objects.insert(
        "big_brush".to_owned(),
        object(
            "big_brush",
            "l1",
            ObjectType::Stroke,
            1,
            json!({
                "points": points,
                "size": 80.0,
                "color": {"r": 200, "g": 60, "b": 40, "a": 255},
                "appearance": {
                    "paint": {"paint_load": 0.6, "wetness": 0.7, "mixing": 0.5},
                    "texture": {"kind": "grain", "scale": 3.0, "strength": 0.5, "seed": 42}
                }
            }),
        ),
    );
    state
}

#[test]
fn serial_equals_parallel_with_big_brush_across_bands() {
    let size = 1024u32; // **我改大的** ✗：320 也绿；更大更可能触发，仍绿
    let state = banding_document(size);
    let store = MemoryBlobStore::new();
    let grid = TileGrid::new(64, size, size).unwrap();

    let mut serial = Renderer::with_budget(grid.clone(), 32 * 1024 * 1024).with_max_workers(1);
    let mut parallel = Renderer::with_budget(grid, 32 * 1024 * 1024).with_max_workers(8);

    let a = serial.render_document(&state, &store).unwrap();
    let b = parallel.render_document(&state, &store).unwrap();

    eprintln!(
        "  [定性] serial.parallel_chunks={} parallel.parallel_chunks={}",
        a.stats.parallel_chunks, b.stats.parallel_chunks
    );
    assert_eq!(a.stats.parallel_chunks, 0, "串行渲染不应分块");
    assert!(
        b.stats.parallel_chunks >= 2,
        "并行渲染必须真的分成 ≥2 块，否则本判据是空转（实际 {}）",
        b.stats.parallel_chunks
    );

    assert_eq!(a.width, b.width);
    assert_eq!(a.height, b.height);
    let diff = a
        .rgba8
        .iter()
        .zip(b.rgba8.iter())
        .filter(|(x, y)| x != y)
        .count();
    assert_eq!(
        diff,
        0,
        "並行與串行必須逐字節相同：{diff}/{} 字節不同（banding 缺陷）",
        a.rgba8.len()
    );
}
