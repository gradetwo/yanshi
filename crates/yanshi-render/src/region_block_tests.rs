use super::*;

fn block(key: BlockKey, version: u64, fill: u8) -> RegionBlock {
    let data = vec![fill; (key.w as usize) * (key.h as usize) * 4];
    let hash = content_hash(&data);
    RegionBlock {
        key,
        data,
        hash,
        version_atom: version,
        layers: 1,
        objects: 1,
    }
}

/// **命中要按版本判定** ✓：同版本命中 ✓、版本一变立刻未命中 ✓（绝不给旧像素 ✗）。
#[test]
fn hits_require_an_exact_version() {
    let mut cache = RegionBlockCache::new(4);
    let key = BlockKey::from_bbox(0.0, 0.0, 512.0, 512.0);
    cache.put(block(key, 7, 200));
    assert!(cache.get(key, 7).is_some(), "同版本应命中 ✓");
    assert!(cache.get(key, 8).is_none(), "版本变了就不许命中 ✓");
    let stats = cache.stats();
    assert_eq!(
        (stats.hits, stats.misses, stats.stale),
        (1, 1, 1),
        "{stats:?}"
    );
}

/// **内容哈希能认出"字节确实一样"** ✓（这是缓存正确性的自检 ✓）。
#[test]
fn hash_distinguishes_content() {
    assert_eq!(content_hash(&[1, 2, 3]), content_hash(&[1, 2, 3]));
    assert_ne!(content_hash(&[1, 2, 3]), content_hash(&[1, 2, 4]));
}

/// **容量淘汰是确定性的** ✓（并列时按键序 ✓ —— 不用随机序 ✓）。
#[test]
fn eviction_is_deterministic_and_prefers_the_oldest() {
    let mut cache = RegionBlockCache::new(2);
    let a = BlockKey::from_bbox(0.0, 0.0, 64.0, 64.0);
    let b = BlockKey::from_bbox(64.0, 0.0, 64.0, 64.0);
    let c = BlockKey::from_bbox(128.0, 0.0, 64.0, 64.0);
    cache.put(block(a, 1, 10));
    cache.put(block(b, 5, 20));
    cache.put(block(c, 9, 30));
    assert_eq!(cache.len(), 2, "容量 2 ⇒ 只能留两块 ✓");
    assert!(cache.get(a, 1).is_none(), "版本最旧的那块应被淘汰 ✓");
    assert!(cache.get(b, 5).is_some(), "较新的应还在 ✓");
    assert_eq!(cache.stats().evicted, 1);
}

/// **提交之后旧版本块应被清掉** ✓。
#[test]
fn invalidate_before_drops_older_blocks() {
    let mut cache = RegionBlockCache::new(8);
    let a = BlockKey::from_bbox(0.0, 0.0, 64.0, 64.0);
    let b = BlockKey::from_bbox(64.0, 0.0, 64.0, 64.0);
    cache.put(block(a, 3, 10));
    cache.put(block(b, 9, 20));
    assert_eq!(cache.invalidate_before(5), 1, "应只丢掉版本 3 的那块 ✓");
    assert_eq!(cache.len(), 1);
}

/// **只改 `z_index`，指纹必须变（Y-08 期 4，R10）**：重排只改 z，
#[test]
fn fingerprint_changes_when_only_z_index_changes() {
    use serde_json::json;
    use yanshi_core::fold::fold_atoms;
    use yanshi_core::state::DocumentState;
    use yanshi_core::{Atom, AtomKind};

    fn atom(kind: AtomKind, id: &str, payload: serde_json::Value) -> Atom {
        Atom::new(kind, "human:1", "session:a", payload).with_id(id)
    }
    let mut atoms = Vec::new();
    let push = |atoms: &mut Vec<Atom>, atom: Atom| {
        let mut atom = atom;
        atom.seq = atoms.len() as u64 + 1;
        atoms.push(atom);
    };
    push(
        &mut atoms,
        atom(
            AtomKind::CreateDocument,
            "a_doc",
            json!({"doc_id": "doc_1", "width": 16, "height": 16}),
        ),
    );
    push(
        &mut atoms,
        atom(
            AtomKind::CreateLayer,
            "a_layer",
            json!({"layer_id": "layer_1"}),
        ),
    );
    for (id, object_id) in [("a_o1", "obj_1"), ("a_o2", "obj_2")] {
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                id,
                json!({"object_id": object_id, "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
    }
    let before = fold_atoms(DocumentState::empty(), &atoms).state;
    let fp_before = region_fingerprint(&before);
    push(
        &mut atoms,
        atom(
            AtomKind::ReorderObjects,
            "a_reorder",
            json!({"layer_id": "layer_1", "order": ["obj_2", "obj_1"]}),
        ),
    );
    let after = fold_atoms(DocumentState::empty(), &atoms).state;
    assert_eq!(
        after.objects_in_layer("layer_1")[0].id,
        "obj_2",
        "前置：重排须真的改顺序"
    );
    assert_ne!(
        region_fingerprint(&after),
        fp_before,
        "只改 z_index 也必须让指纹变（否则缓存命中旧块）"
    );
}

/// **只改底色，指纹必须变（`rebackground`）**：底色是复合基底 ⇒ 改它不改
#[test]
fn fingerprint_changes_when_only_background_changes() {
    use serde_json::json;
    use yanshi_core::fold::fold_atoms;
    use yanshi_core::state::DocumentState;
    use yanshi_core::{Atom, AtomKind};

    fn atom(kind: AtomKind, id: &str, payload: serde_json::Value) -> Atom {
        Atom::new(kind, "human:1", "session:a", payload).with_id(id)
    }
    let mut atoms = Vec::new();
    let push = |atoms: &mut Vec<Atom>, atom: Atom| {
        let mut atom = atom;
        atom.seq = atoms.len() as u64 + 1;
        atoms.push(atom);
    };
    push(
        &mut atoms,
        atom(
            AtomKind::CreateDocument,
            "a_doc",
            json!({"doc_id": "doc_1", "width": 16, "height": 16,
                    "background": {"r": 255, "g": 255, "b": 255, "a": 255}}),
        ),
    );
    let before = fold_atoms(DocumentState::empty(), &atoms).state;
    let fp_before = region_fingerprint(&before);
    push(
        &mut atoms,
        atom(
            AtomKind::SetBackground,
            "a_bg",
            json!({"background": {"r": 30, "g": 60, "b": 120, "a": 255}}),
        ),
    );
    let after = fold_atoms(DocumentState::empty(), &atoms).state;
    assert_eq!(
        after.background,
        json!({"r": 30, "g": 60, "b": 120, "a": 255}),
        "前置：底色原子须真的改底色"
    );
    assert_ne!(
        region_fingerprint(&after),
        fp_before,
        "只改底色也必须让指纹变（否则缓存命中旧底色的块）"
    );
}

/// **RSS 修复 paint-rss：字节上限淘汰最旧的块，且 `bytes()` 与内容一致**。
#[test]
fn byte_budget_evicts_the_oldest_block() {
    let mut cache = RegionBlockCache::new_with_byte_budget(16, 2 * 1024 * 1024);
    let a = BlockKey::from_bbox(0.0, 0.0, 512.0, 512.0);
    let b = BlockKey::from_bbox(512.0, 0.0, 512.0, 512.0);
    let c = BlockKey::from_bbox(1024.0, 0.0, 512.0, 512.0);
    cache.put(block(a, 1, 10));
    cache.put(block(b, 5, 20));
    assert_eq!(cache.bytes(), 2 * 1024 * 1024, "两块 1 MiB 应正好占满预算");
    cache.put(block(c, 9, 30));
    assert_eq!(cache.len(), 2, "超字节后只能留两块");
    assert_eq!(cache.bytes(), 2 * 1024 * 1024, "字节数必须回到预算内");
    assert!(cache.get(a, 1).is_none(), "版本最旧的 a 应被淘汰");
    assert!(cache.get(b, 5).is_some(), "较新的 b 应还在");
    assert!(cache.get(c, 9).is_some(), "刚放进的 c 应还在");
    assert_eq!(cache.stats().evicted, 1);
}

/// **RSS 修复 paint-rss：单块本身超预算也保留**（不把别的块挤光、不丢刚放的块）。
#[test]
fn single_oversize_block_is_kept() {
    let mut cache = RegionBlockCache::new_with_byte_budget(16, 2 * 1024 * 1024);
    let small = BlockKey::from_bbox(0.0, 0.0, 512.0, 512.0);
    let big = BlockKey::from_bbox(0.0, 0.0, 2048.0, 2048.0); // 16 MiB
    cache.put(block(small, 1, 10));
    cache.put(block(big, 2, 20));
    assert_eq!(cache.len(), 1, "大块进来后小块应被汰掉、只剩大块");
    assert!(cache.get(big, 2).is_some(), "超预算的单块本身必须保留");
    assert_eq!(cache.bytes(), 16 * 1024 * 1024);
}

/// **RSS 修复 paint-rss：同键覆盖与过期丢弃都要维护 `bytes()`**（恒等式：
#[test]
fn bytes_accounting_survives_overwrite_and_stale_drop() {
    let mut cache = RegionBlockCache::new(16);
    let key = BlockKey::from_bbox(0.0, 0.0, 512.0, 512.0);
    cache.put(block(key, 7, 200));
    assert_eq!(cache.bytes(), 1024 * 1024);
    cache.put(block(key, 7, 201));
    assert_eq!(cache.bytes(), 1024 * 1024, "同键覆盖不得虚增字节");
    assert!(cache.get(key, 8).is_none());
    assert_eq!(cache.bytes(), 0, "过期丢弃后字节应归零");
    assert_eq!(cache.len(), 0);
    cache.clear();
    assert_eq!(cache.bytes(), 0);
}

fn tb_layer(id: &str, z: i64) -> yanshi_core::Layer {
    yanshi_core::Layer {
        id: id.to_owned(),
        name: id.to_owned(),
        layer_type: yanshi_core::LayerType::Raster,
        parent_id: None,
        z_index: z,
        blend_mode: "normal".to_owned(),
        opacity: 1.0,
        visible: true,
        locked: false,
        alpha_lock: false,
        clipping_mask: false,
        mask_id: None,
        transform: yanshi_core::Transform::IDENTITY,
        medium: None,
        style: None,
        metadata: serde_json::Value::Null,
        blobs: Vec::new(),
        created_by: "a1".to_owned(),
        updated_by: None,
        deleted_by: None,
    }
}

fn tb_object(id: &str, layer_id: &str, z: i64, seq: u64) -> yanshi_core::Object {
    yanshi_core::Object {
        seq,
        id: id.to_owned(),
        layer_id: layer_id.to_owned(),
        object_type: yanshi_core::ObjectType::Stroke,
        z_index: z,
        visible: true,
        enabled: true,
        locked: false,
        metadata: serde_json::Value::Null,
        transform: yanshi_core::Transform::IDENTITY,
        style: None,
        versions: vec!["a1".to_owned()],
        current_version: Some("a1".to_owned()),
        created_by: "a1".to_owned(),
        deleted_by: None,
        data: serde_json::json!({"points": [[0.0, 0.0]], "size": 1.0}),
        blobs: Vec::new(),
    }
}

fn tb_state() -> yanshi_core::DocumentState {
    let mut state = yanshi_core::DocumentState::empty();
    state.width = 32;
    state.height = 32;
    state.background = serde_json::json!({"r": 255, "g": 255, "b": 255, "a": 255});
    state
        .layers
        .insert("layer_1".to_owned(), tb_layer("layer_1", 0));
    state
        .layers
        .insert("layer_2".to_owned(), tb_layer("layer_2", 1));
    state
        .objects
        .insert("obj_a".to_owned(), tb_object("obj_a", "layer_1", 0, 0));
    state
        .objects
        .insert("obj_b".to_owned(), tb_object("obj_b", "layer_2", 0, 1));
    state
}

/// **只改 B 层时 A 层子哈希不变、文档指纹变**（#1 第一期）：
#[test]
fn layer_fingerprint_stable_when_other_layer_changes() {
    let mut state = tb_state();
    let layer_1 = state.layers.get("layer_1").unwrap().clone();
    let fp_a = layer_fingerprint(&state, &layer_1);
    let fp_doc = region_fingerprint(&state);
    let obj_b = state.objects.get_mut("obj_b").unwrap();
    obj_b.data = serde_json::json!({"points": [[1.0, 1.0]], "size": 2.0});
    obj_b.current_version = Some("a2".to_owned());
    assert_eq!(
        layer_fingerprint(&state, &layer_1),
        fp_a,
        "B 层对象改了，A 层子哈希必须不变"
    );
    assert_ne!(
        region_fingerprint(&state),
        fp_doc,
        "B 层改了，文档指纹必须变（否则缓存命中旧块）"
    );
}

/// **只改变换（不推版本）指纹必须变**（#1 第一期；旧函数已含矩阵，
#[test]
fn fingerprint_detects_transform_only_change() {
    let mut state = tb_state();
    let fp_before = region_fingerprint(&state);
    let obj = state.objects.get_mut("obj_a").unwrap();
    obj.transform.matrix = [1.0, 0.0, 0.0, 1.0, 1.0, 0.0];
    assert_ne!(
        region_fingerprint(&state),
        fp_before,
        "只改矩阵也必须让指纹变（否则缓存命中变换前的旧块）"
    );
}

/// **只改枢轴指纹必须变**（#1 第一期收紧旧缺口）：旧函数只哈希矩阵，
#[test]
fn fingerprint_detects_pivot_only_change() {
    let mut state = tb_state();
    let fp_before = region_fingerprint(&state);
    let obj = state.objects.get_mut("obj_a").unwrap();
    obj.transform.pivot = [5.0, 5.0];
    assert_ne!(
        region_fingerprint(&state),
        fp_before,
        "只改枢轴也必须让指纹变（旧函数漏检，属正确性收紧）"
    );
}

/// **无改动时指纹恒等**（确定性底线：同状态两次哈希必须相等）。
#[test]
fn fingerprint_unchanged_without_changes() {
    let state = tb_state();
    assert_eq!(
        region_fingerprint(&state),
        region_fingerprint(&state),
        "同状态两次文档指纹必须相等"
    );
    let layer_1 = state.layers.get("layer_1").unwrap().clone();
    assert_eq!(
        layer_fingerprint(&state, &layer_1),
        layer_fingerprint(&state, &layer_1),
        "同状态两次层子哈希必须相等"
    );
}

/// **指纹与对象插入顺序无关**（#1 第一期）：层子哈希按对象 id 排序后
#[test]
fn fingerprint_order_independent_of_insertion_order() {
    let mut state1 = yanshi_core::DocumentState::empty();
    state1
        .layers
        .insert("layer_1".to_owned(), tb_layer("layer_1", 0));
    let mut state2 = yanshi_core::DocumentState::empty();
    state2
        .layers
        .insert("layer_1".to_owned(), tb_layer("layer_1", 0));
    for i in 0..8 {
        let id = format!("obj_{i}");
        state1
            .objects
            .insert(id.clone(), tb_object(&id, "layer_1", 0, 7 - i as u64));
        state2
            .objects
            .insert(id.clone(), tb_object(&id, "layer_1", 0, i as u64));
    }
    assert_eq!(
        region_fingerprint(&state1),
        region_fingerprint(&state2),
        "对象插入顺序不同时指纹必须相等（按 id 排序，与存储顺序无关）"
    );
}

/// **只改层参数指纹必须变**（#1 第一期；旧函数已含层参数，此条守住回归）。
#[test]
fn fingerprint_detects_layer_param_change() {
    let mut state = tb_state();
    let fp_before = region_fingerprint(&state);
    let layer_1 = state.layers.get("layer_1").unwrap().clone();
    let fp_layer_before = layer_fingerprint(&state, &layer_1);
    state.layers.get_mut("layer_1").unwrap().opacity = 0.5;
    let layer_1_new = state.layers.get("layer_1").unwrap().clone();
    assert_ne!(
        layer_fingerprint(&state, &layer_1_new),
        fp_layer_before,
        "层 opacity 改了，层子哈希必须变"
    );
    assert_ne!(
        region_fingerprint(&state),
        fp_before,
        "层参数改了，文档指纹必须变"
    );
}
