//! **`above` 缓存命中时必须跳过上方那些层**（第 714 轮；外部审计 R-01 第 ① 项）
use serde_json::json;
use yanshi_core::blob::MemoryBlobStore;
use yanshi_core::state::{DocumentState, Layer, LayerType, Object, ObjectType, Transform};
use yanshi_core::Bbox;
use yanshi_render::{Renderer, TileGrid};

fn layer(id: &str, z: i64, opacity: f64) -> Layer {
    Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        layer_type: LayerType::Raster,
        parent_id: None,
        z_index: z,
        blend_mode: "normal".to_owned(),
        opacity,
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
        created_by: "a1".to_owned(),
        updated_by: None,
        deleted_by: None,
    }
}

fn rect(id: &str, layer_id: &str, z: i64, bbox: (f64, f64, f64, f64), colour: [u8; 3]) -> Object {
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
        data: json!({
            "geometry": {"kind": "rect",
                         "bbox": {"x": bbox.0, "y": bbox.1, "w": bbox.2, "h": bbox.3}},
            "color": {"r": colour[0], "g": colour[1], "b": colour[2], "a": 255},
        }),
        blobs: Vec::new(),
    }
}

/// **3 层、活动层在中间、那层 `opacity: 0.5` ⇒ `above` 真的会启用** ✓
fn document() -> DocumentState {
    let mut state = DocumentState::empty();
    state.doc_id = Some("above_cache".to_owned());
    state.width = 64;
    state.height = 64;
    state.background = json!({"r": 255, "g": 255, "b": 255, "a": 255});
    state.layers.insert("L0".to_owned(), layer("L0", 20, 1.0));
    state.layers.insert("L1".to_owned(), layer("L1", 10, 0.5)); // 活动层（半透明 ✓）
    state.layers.insert("L2".to_owned(), layer("L2", 0, 1.0));
    state.objects.insert(
        "o0".to_owned(),
        rect("o0", "L0", 0, (0.0, 0.0, 64.0, 64.0), [200, 30, 30]),
    );
    state.objects.insert(
        "o1".to_owned(),
        rect("o1", "L1", 0, (8.0, 8.0, 32.0, 32.0), [30, 200, 30]),
    );
    state.objects.insert(
        "o2".to_owned(),
        rect("o2", "L2", 0, (16.0, 16.0, 32.0, 32.0), [30, 30, 200]),
    );
    state
}

#[test]
fn a_hit_on_the_above_cache_skips_the_layers_it_already_holds() {
    let state = document();
    let store = MemoryBlobStore::new();
    let bbox = Bbox::new(0.0, 0.0, 64.0, 64.0);

    let mut renderer = Renderer::new(TileGrid::new(64, state.width, state.height).unwrap());
    renderer.set_active_layer(Some("L1".to_owned()));

    let first = renderer
        .render_region(&state, &store, bbox)
        .expect("first render");
    let above_before = renderer.above_reuse_count();
    let second = renderer
        .render_region(&state, &store, bbox)
        .expect("second render");
    let above_after = renderer.above_reuse_count();
    assert!(
        above_after > above_before,
        "第二次没有命中 above（{above_before} ⇒ {above_after}）⇒ 这条判据测不到东西（先看夹具）"
    );
    assert_eq!(
        second.stats.layers, 1,
        "above 命中之后渲染了 {} 层（正确值 1 = 只有活动层）⇒ 第 ① 项那句判断还在死代码里",
        second.stats.layers
    );

    let mut fresh = Renderer::new(TileGrid::new(64, state.width, state.height).unwrap());
    fresh.set_active_layer(Some("L1".to_owned()));
    let truth = fresh
        .render_region(&state, &store, bbox)
        .expect("truth render");
    assert_eq!(first.rgba8, truth.rgba8, "第一次渲染与整幅渲染不一致");
    assert_eq!(
        second.rgba8, truth.rgba8,
        "命中 above 之后画面变了 ⇒ 跳过过头或合成错了"
    );
}

/// **空白 tile 也算"缓存里有"**（第 715 轮；外部审计 R-01 第 ② 项）
#[test]
fn an_empty_above_tile_still_counts_as_cached() {
    let mut state = document();
    state.width = 512;
    state.height = 512;
    state.objects.insert(
        "o0".to_owned(),
        rect("o0", "L0", 0, (0.0, 0.0, 512.0, 512.0), [200, 30, 30]),
    );
    state.objects.insert(
        "o1".to_owned(),
        rect("o1", "L1", 0, (0.0, 0.0, 512.0, 512.0), [30, 200, 30]),
    );
    state.objects.insert(
        "o2".to_owned(),
        rect("o2", "L2", 0, (0.0, 0.0, 200.0, 200.0), [30, 30, 200]),
    );
    let store = MemoryBlobStore::new();
    let bbox = Bbox::new(0.0, 0.0, 512.0, 512.0);
    let mut renderer = Renderer::new(TileGrid::new(256, state.width, state.height).unwrap());
    renderer.set_active_layer(Some("L1".to_owned()));
    let _ = renderer
        .render_region(&state, &store, bbox)
        .expect("first render");
    let before = renderer.above_reuse_count();
    let _ = renderer
        .render_region(&state, &store, bbox)
        .expect("second render");
    let after = renderer.above_reuse_count();
    assert!(
        after > before,
        "上方层有一块是空的 ⇒ `above` 就再也不命中了（{before} ⇒ {after}）⇒ 空白块没被算作已缓存"
    );
}

/// **`clear_all_caches` 必须连 `above` 一起清**（第 761 轮；外部审计 R-07 的**运行时判据**）
#[test]
fn clearing_caches_stops_the_above_cache_from_hitting() {
    let state = document();
    let store = MemoryBlobStore::new();
    let bbox = Bbox::new(0.0, 0.0, 64.0, 64.0);
    let mut renderer = Renderer::new(TileGrid::new(32, state.width, state.height).unwrap());
    renderer.set_active_layer(Some("L1".to_owned()));

    let _ = renderer.render_region(&state, &store, bbox).expect("first");
    let _ = renderer
        .render_region(&state, &store, bbox)
        .expect("second");
    let primed = renderer.above_cache_entries();
    assert!(
        primed > 0,
        "连渲两次都没建立 above 缓存（{primed} 条）⇒ 这条判据测不到东西（先看夹具）"
    );

    renderer.clear_all_caches();
    assert_eq!(
        renderer.above_cache_entries(),
        0,
        "`clear_all_caches` 之后 above 缓存必须为空（实测还有 {} 条）",
        renderer.above_cache_entries()
    );

    let _ = renderer.render_region(&state, &store, bbox).expect("third");
    assert!(
        renderer.above_cache_entries() > 0,
        "清完之后再渲一次，缓存应当重新建立（否则清缓存等于永久关掉 above）"
    );
}
