/// 选区是"结构性"的：建立与删除都必须**整文档失效** ✓。
#[test]
fn selection_atoms_invalidate_the_whole_document() {
    let mut state = DocumentState::empty();
    state.doc_id = Some("doc_1".to_owned());
    state.width = 64;
    state.height = 64;
    let atom = |kind: AtomKind, id: &str, payload: serde_json::Value| {
        yanshi_core::Atom::new(kind, "human:1", "session:test", payload).with_id(id)
    };

    let create = atom(
        AtomKind::CreateSelection,
        "a_sel",
        json!({"selection_id": "sel_1",
                   "shape": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 8, "h": 8}}}),
    );
    let plan = plan_dirty(&state, Some(&state), &create);
    assert!(
        !matches!(plan.kind, DirtyKind::None),
        "create_selection 必须触发失效（否则画面不更新），实际 {plan:?}"
    );

    let remove = atom(
        AtomKind::Tombstone,
        "a_del",
        json!({"selection_id": "sel_1"}),
    );
    let plan = plan_dirty(&state, Some(&state), &remove);
    assert!(
        !matches!(plan.kind, DirtyKind::None),
        "删除选区必须触发失效（否则画面停在裁剪后的版本），实际 {plan:?}"
    );
}

use super::*;
use serde_json::json;
use yanshi_core::{Layer, LayerType, Object, ObjectType, Transform};

/// **精确位图区域**：当 atom 的像素**已经烘焙成位图**、且 payload 给了 `region` 时，
#[test]
fn an_exact_bitmap_import_only_invalidates_its_own_region() {
    let state = state_with_layers();
    let atom = |kind: AtomKind, id: &str, payload: serde_json::Value| {
        yanshi_core::Atom::new(kind, "human:1", "session:test", payload).with_id(id)
    };
    let empty_bytes =
        json!({"blob_hash": "sha256:00", "size": 4, "mime_type": "image/x-yanshi-raw"});

    let exact = atom(
        AtomKind::ImportImage,
        "a_img_exact",
        json!({"layer_id": "layer_1", "bitmap": empty_bytes,
                   "region": {"x": 40.0, "y": 30.0, "w": 16.0, "h": 8.0}}),
    );
    let plan = plan_dirty(&state, Some(&state), &exact);
    assert_eq!(
        plan.kind,
        DirtyKind::Geometry,
        "应只做几何失效，实际 {plan:?}"
    );
    let bbox = plan.bbox.expect("几何失效必须给 bbox");
    assert_eq!(
        (bbox.x, bbox.y, bbox.w, bbox.h),
        (40.0, 30.0, 16.0, 8.0),
        "失效范围应**只是** region 本身，实际 {plan:?}"
    );
    assert!(
        plan.objects.is_empty(),
        "精确区域不应把整层对象都标脏，实际 {plan:?}"
    );

    let conservative = atom(
        AtomKind::ImportImage,
        "a_img_loose",
        json!({"layer_id": "layer_1", "feather": 12.0,
                   "region": {"x": 40.0, "y": 30.0, "w": 16.0, "h": 8.0}}),
    );
    let plan = plan_dirty(&state, Some(&state), &conservative);
    assert_ne!(
        plan.kind,
        DirtyKind::Geometry,
        "带渲染侧加工的 atom 不能只失效 region，实际 {plan:?}"
    );
}

fn state_with_layers() -> DocumentState {
    let mut state = DocumentState::empty();
    state.width = 128;
    state.height = 128;
    for (index, id) in ["layer_1", "layer_2"].iter().enumerate() {
        state.layers.insert(
            (*id).to_owned(),
            Layer {
                id: (*id).to_owned(),
                name: (*id).to_owned(),
                layer_type: LayerType::Raster,
                parent_id: None,
                z_index: index as i64,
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
                metadata: Value::Null,
                blobs: Vec::new(),
                created_by: "a1".to_owned(),
                updated_by: None,
                deleted_by: None,
            },
        );
    }
    state
}

fn shape(id: &str, layer: &str, z: i64, x: f64, y: f64, w: f64, h: f64) -> Object {
    Object {
        seq: 0,
        id: id.to_owned(),
        layer_id: layer.to_owned(),
        object_type: ObjectType::Shape,
        z_index: z,
        visible: true,
        enabled: true,
        locked: false,
        metadata: Value::Null,
        transform: Transform::IDENTITY,
        style: None,
        versions: vec!["a1".to_owned()],
        current_version: Some("a1".to_owned()),
        created_by: "a1".to_owned(),
        deleted_by: None,
        data: json!({"geometry": {"kind": "rect", "bbox": {"x": x, "y": y, "w": w, "h": h}}}),
        blobs: Vec::new(),
    }
}

fn stroke_atom(kind: AtomKind, payload: Value) -> Atom {
    Atom::new(kind, "human:1", "s", payload).with_id("atom_x")
}

#[test]
fn geometry_change_invalidates_only_object_bbox() {
    let mut state = state_with_layers();
    state.objects.insert(
        "obj_a".to_owned(),
        shape("obj_a", "layer_1", 0, 10.0, 10.0, 20.0, 20.0),
    );
    state.objects.insert(
        "obj_b".to_owned(),
        shape("obj_b", "layer_1", 1, 100.0, 100.0, 10.0, 10.0),
    );
    let atom = stroke_atom(
        AtomKind::DrawStroke,
        json!({"object_id": "obj_a", "layer_id": "layer_1", "data": {"points": [[10.0, 10.0]]}}),
    );
    let dirty = plan_dirty(&state, None, &atom);
    assert_eq!(dirty.kind, DirtyKind::Geometry);
    assert!(dirty.objects.is_empty());
    assert_eq!(dirty.bbox, Some(Bbox::new(10.0, 10.0, 20.0, 20.0)));

    let grid = TileGrid::new(32, 128, 128).unwrap();
    let tiles = invalidated_tiles(&grid, &state, &dirty);
    assert_eq!(tiles, vec![TileKey::new(0, 0)]);
}

#[test]
fn property_change_propagates_through_structure_closure() {
    let mut state = state_with_layers();
    state.objects.insert(
        "obj_a".to_owned(),
        shape("obj_a", "layer_1", 0, 0.0, 0.0, 10.0, 10.0),
    );
    state.objects.insert(
        "obj_b".to_owned(),
        shape("obj_b", "layer_1", 2, 40.0, 40.0, 10.0, 10.0),
    );
    let atom = stroke_atom(
        AtomKind::SetProperty,
        json!({"object_id": "obj_a", "key": "z_index", "value": 5}),
    );
    let dirty = plan_dirty(&state, None, &atom);
    assert_eq!(dirty.kind, DirtyKind::Structure);
    assert!(dirty.objects.contains("obj_a"));
    assert!(dirty.objects.contains("obj_b"));
    let bbox = dirty.bbox.unwrap();
    assert_eq!(bbox, Bbox::new(0.0, 0.0, 50.0, 50.0));
}

#[test]
fn instance_and_group_references_enter_closure() {
    let mut state = state_with_layers();
    state.objects.insert(
        "master".to_owned(),
        shape("master", "layer_1", 0, 0.0, 0.0, 10.0, 10.0),
    );
    let mut instance = shape("inst", "layer_2", 0, 0.0, 0.0, 10.0, 10.0);
    instance.object_type = ObjectType::Instance;
    instance.data = json!({"master_ref": {"object_id": "master", "layer_id": "layer_1"}});
    state.objects.insert("inst".to_owned(), instance);
    let mut group = shape("group", "layer_2", 1, 0.0, 0.0, 10.0, 10.0);
    group.object_type = ObjectType::Group;
    group.data = json!({"members": [{"object_id": "master"}]});
    state.objects.insert("group".to_owned(), group);

    let seeds: BTreeSet<ObjectId> = std::iter::once("master".to_owned()).collect();
    let closure = structure_closure(&state, &seeds);
    assert!(closure.contains("master"));
    assert!(closure.contains("inst"), "实例依赖 master");
    assert!(closure.contains("group"), "组成员依赖 master");
}

#[test]
fn declare_head_and_history_atoms_invalidate_everything() {
    let state = state_with_layers();
    let grid = TileGrid::new(32, 128, 128).unwrap();
    for kind in [AtomKind::DeclareHead, AtomKind::Revert, AtomKind::Reapply] {
        let atom = stroke_atom(
            kind,
            json!({"base": {"type": "atom", "id": "a1"}, "target": "a1"}),
        );
        let dirty = plan_dirty(&state, None, &atom);
        assert!(dirty.is_full(), "{kind} 应全量失效");
        assert_eq!(
            invalidated_tiles(&grid, &state, &dirty).len(),
            grid.tile_count()
        );
    }
}

#[test]
fn tombstone_escalates_to_full_layer_structure() {
    let mut state = state_with_layers();
    let mut previous = state.clone();
    previous.objects.insert(
        "obj_a".to_owned(),
        shape("obj_a", "layer_1", 0, 5.0, 5.0, 10.0, 10.0),
    );
    let mut deleted = shape("obj_a", "layer_1", 0, 5.0, 5.0, 10.0, 10.0);
    deleted.deleted_by = Some("atom_x".to_owned());
    state.objects.insert("obj_a".to_owned(), deleted);

    let atom = stroke_atom(AtomKind::Tombstone, json!({"object_id": "obj_a"}));
    let dirty = plan_dirty(&state, Some(&previous), &atom);
    assert_eq!(dirty.kind, DirtyKind::Structure);
    assert!(dirty.bbox.is_some());
}

#[test]
fn collab_and_annotation_atoms_are_no_ops() {
    let state = state_with_layers();
    for kind in [
        AtomKind::Comment,
        AtomKind::Suggest,
        AtomKind::Tag,
        AtomKind::CreateMask,
    ] {
        let atom = stroke_atom(kind, json!({"target_atom": "a1"}));
        assert!(plan_dirty(&state, None, &atom).is_none(), "{kind} 不应失效");
    }
}

#[test]
fn layer_membership_change_invalidates_whole_document() {
    let mut state = state_with_layers();
    state.objects.insert(
        "obj_a".to_owned(),
        shape("obj_a", "layer_1", 0, 0.0, 0.0, 4.0, 4.0),
    );
    let atom = stroke_atom(
        AtomKind::SetProperty,
        json!({"object_id": "obj_a", "key": "layer_id", "value": "layer_2"}),
    );
    let dirty = plan_dirty(&state, None, &atom);
    assert_eq!(dirty.kind, DirtyKind::Full, "图层归属变更保守全量失效");
    let bbox = dirty.bbox.unwrap();
    assert_eq!((bbox.w, bbox.h), (128.0, 128.0));
}

#[test]
fn dirty_union_takes_most_conservative() {
    let geometry = DirtySet::geometry(Bbox::new(0.0, 0.0, 10.0, 10.0), "g");
    let full = DirtySet::full("f");
    assert!(geometry.clone().union(full).is_full());
    let other = DirtySet::geometry(Bbox::new(5.0, 5.0, 10.0, 10.0), "g2");
    let merged = geometry.union(other);
    assert_eq!(merged.bbox, Some(Bbox::new(0.0, 0.0, 15.0, 15.0)));
    assert!(DirtySet::none().union(DirtySet::none()).is_none());
}

fn path_shape(id: &str, layer: &str, z: i64, x: f64, y: f64, w: f64, h: f64) -> Object {
    let mut object = shape(id, layer, z, x, y, w, h);
    object.data = json!({"geometry": {"kind": "path",
            "subpaths": [{"start": [x, y], "closed": true, "segments": [
                {"op": "L", "to": [x + w, y]},
                {"op": "L", "to": [x + w, y + h]},
                {"op": "L", "to": [x, y + h]}]}]},
            "color": "#336655"});
    object
}

fn path_mask(id: &str, referenced: &str) -> yanshi_core::Selection {
    yanshi_core::Selection {
        id: id.to_owned(),
        shape: json!({"kind": "path", "object_id": referenced}),
        feather: 0.0,
        mode: "new".to_owned(),
        invert: false,
        linked_layer: None,
        refined_edges: false,
        blobs: Vec::new(),
        patches: Vec::new(),
        created_by: "a1".to_owned(),
        deleted_by: None,
    }
}

/// 场景：`layer_1` 上有 path 对象 `path_src`（(0,0) 起 10×10）；
fn state_with_path_mask() -> DocumentState {
    let mut state = state_with_layers();
    state.objects.insert(
        "path_src".to_owned(),
        path_shape("path_src", "layer_1", 0, 0.0, 0.0, 10.0, 10.0),
    );
    state.objects.insert(
        "host_obj".to_owned(),
        shape("host_obj", "layer_2", 0, 90.0, 90.0, 20.0, 20.0),
    );
    state
        .masks
        .insert("mask_1".to_owned(), path_mask("mask_1", "path_src"));
    state.layers.get_mut("layer_2").unwrap().mask_id = Some("mask_1".to_owned());
    state
}

fn covers(outer: &Bbox, inner: &Bbox) -> bool {
    outer.x <= inner.x
        && outer.y <= inner.y
        && outer.x + outer.w >= inner.x + inner.w
        && outer.y + outer.h >= inner.y + inner.h
}

/// **mask 反向查找**：只有「存活蒙版 × 存活图层 × path 引用」三者齐备
#[test]
fn mask_host_layers_reverse_lookup() {
    let state = state_with_path_mask();
    assert_eq!(
        mask_host_layers_of(&state, "path_src"),
        vec!["layer_2".to_owned()]
    );
    assert!(mask_host_layers_of(&state, "host_obj").is_empty());
    let mut dead_mask = state.clone();
    dead_mask.masks.get_mut("mask_1").unwrap().deleted_by = Some("a9".to_owned());
    assert!(mask_host_layers_of(&dead_mask, "path_src").is_empty());
    let mut rect_mask = state.clone();
    rect_mask.masks.get_mut("mask_1").unwrap().shape =
        json!({"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 5, "h": 5}});
    assert!(mask_host_layers_of(&rect_mask, "path_src").is_empty());
}

/// **改被引用 path ⇒ 宿主图层标脏** ✓（二期遗留限制的正题）。
#[test]
fn moving_a_mask_referenced_path_dirties_the_host_layer() {
    let previous = state_with_path_mask();
    let mut state = previous.clone();
    state.objects.insert(
        "path_src".to_owned(),
        path_shape("path_src", "layer_1", 0, 20.0, 20.0, 10.0, 10.0),
    );
    let atom = stroke_atom(AtomKind::Move, json!({"object_id": "path_src"}));
    let dirty = plan_dirty(&state, Some(&previous), &atom);
    assert_eq!(dirty.kind, DirtyKind::Geometry);
    let bbox = dirty.bbox.expect("几何失效必须给 bbox");
    assert!(
        covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
        "宿主图层区域必须被标脏，实际 {bbox:?}"
    );
    let grid = TileGrid::new(32, 128, 128).unwrap();
    let tiles = invalidated_tiles(&grid, &state, &dirty);
    assert!(
        tiles.contains(&TileKey::new(2, 2)),
        "宿主对象所在 tile (2,2) 必须失效，实际 {tiles:?}"
    );
    let dirty_no_previous = plan_dirty(&state, None, &atom);
    let bbox = dirty_no_previous.bbox.expect("几何失效必须给 bbox");
    assert!(
        covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
        "无 previous 时宿主图层区域也必须被标脏，实际 {bbox:?}"
    );
}

/// **对象已不在现态（删除走的不是 tombstone 原子）时**，`dirty_for_object`
#[test]
fn moving_a_deleted_mask_referenced_path_dirties_the_host_layer() {
    let previous = state_with_path_mask();
    let mut state = previous.clone();
    state.objects.remove("path_src");
    let atom = stroke_atom(AtomKind::Move, json!({"object_id": "path_src"}));
    let dirty = plan_dirty(&state, Some(&previous), &atom);
    assert_eq!(dirty.kind, DirtyKind::Geometry);
    let bbox = dirty.bbox.expect("几何失效必须给 bbox");
    assert!(
        covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
        "已删除分支也必须标脏宿主图层，实际 {bbox:?}"
    );
}

/// **删被引用对象 ⇒ 宿主图层进结构 dirty** ✓：蒙版随之失效（渲染侧
#[test]
fn tombstoning_a_mask_referenced_path_dirties_the_host_layer() {
    let previous = state_with_path_mask();
    let mut state = previous.clone();
    state.objects.get_mut("path_src").unwrap().deleted_by = Some("atom_x".to_owned());
    let atom = stroke_atom(AtomKind::Tombstone, json!({"object_id": "path_src"}));
    let dirty = plan_dirty(&state, Some(&previous), &atom);
    assert_eq!(dirty.kind, DirtyKind::Structure);
    assert!(
        dirty.objects.contains("host_obj"),
        "宿主图层对象必须进 dirty 集，实际 {:?}",
        dirty.objects
    );
    let bbox = dirty.bbox.expect("结构失效必须给 bbox");
    assert!(
        covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
        "宿主图层区域必须被标脏，实际 {bbox:?}"
    );
}

/// **结构属性改到被引用对象 ⇒ 闭包要走到宿主图层** ✓（`visible` 等
#[test]
fn structural_property_on_a_mask_referenced_path_reaches_the_host_layer() {
    let state = state_with_path_mask();
    let atom = stroke_atom(
        AtomKind::SetProperty,
        json!({"object_id": "path_src", "key": "visible", "value": false}),
    );
    let dirty = plan_dirty(&state, None, &atom);
    assert_eq!(dirty.kind, DirtyKind::Structure);
    assert!(
        dirty.objects.contains("host_obj"),
        "闭包必须含宿主图层对象，实际 {:?}",
        dirty.objects
    );
    let bbox = dirty.bbox.expect("结构失效必须给 bbox");
    assert!(
        covers(&bbox, &Bbox::new(90.0, 90.0, 20.0, 20.0)),
        "宿主图层区域必须被标脏，实际 {bbox:?}"
    );
}

/// **回归**：没有蒙版引用时，脏区与本包改动前**逐项一致**——
#[test]
fn unreferenced_path_move_dirties_only_its_own_union() {
    let mut previous = state_with_layers();
    previous.objects.insert(
        "path_src".to_owned(),
        path_shape("path_src", "layer_1", 0, 0.0, 0.0, 10.0, 10.0),
    );
    previous.objects.insert(
        "host_obj".to_owned(),
        shape("host_obj", "layer_2", 0, 90.0, 90.0, 20.0, 20.0),
    );
    let mut state = previous.clone();
    state.objects.insert(
        "path_src".to_owned(),
        path_shape("path_src", "layer_1", 0, 20.0, 20.0, 10.0, 10.0),
    );
    let atom = stroke_atom(AtomKind::Move, json!({"object_id": "path_src"}));
    let dirty = plan_dirty(&state, Some(&previous), &atom);
    assert_eq!(dirty.kind, DirtyKind::Geometry);
    assert!(dirty.objects.is_empty());
    assert_eq!(dirty.bbox, Some(Bbox::new(0.0, 0.0, 30.0, 30.0)));
}

/// `revert` 链是**迭代**解包的 ✓（2026-10-28，审计 Batch 2）：3 层嵌套不递归 ✓，
#[test]
fn a_nested_revert_chain_resolves_iteratively() {
    let mut log = AtomLog::new();
    log.append(
        yanshi_core::Atom::new(
            AtomKind::Comment,
            "human:1",
            "session:t",
            json!({"target_atom": "a_missing", "text": "t"}),
        )
        .with_id("a_comment"),
    )
    .unwrap();
    let mut prev = "a_comment".to_owned();
    for i in 0..3 {
        let id = format!("a_r{i}");
        log.append(
            yanshi_core::Atom::new(
                AtomKind::Revert,
                "human:1",
                "session:t",
                json!({"target": prev}),
            )
            .with_id(&id),
        )
        .unwrap();
        prev = id;
    }
    let state = state_with_layers();
    let plan = plan_dirty_with_log(&state, Some(&state), &log, log.get(&prev).unwrap());
    assert_eq!(plan.kind, DirtyKind::Full, "撤销 Comment 无几何线索 ⇒ 全量");
    assert!(
        plan.reason.contains("撤销目标本身全量失效"),
        "3 层链在第 2 层就被再放大一次，实际 {}",
        plan.reason
    );

    let one = plan_dirty_with_log(&state, Some(&state), &log, log.get("a_r0").unwrap());
    assert!(
        one.reason.contains("无几何线索"),
        "1 层应保留旧文案，实际 {}",
        one.reason
    );
}

/// **超深／成环的 revert 链不许死循环或爆栈** ✓（2026-10-28，审计 Batch 2）：
#[test]
fn a_revert_chain_deeper_than_the_cap_falls_back_to_full() {
    let mut log = AtomLog::new();
    log.append(
        yanshi_core::Atom::new(
            AtomKind::Comment,
            "human:1",
            "session:t",
            json!({"target_atom": "a_missing", "text": "t"}),
        )
        .with_id("a_comment"),
    )
    .unwrap();
    let mut prev = "a_comment".to_owned();
    for i in 0..100 {
        let id = format!("a_deep{i}");
        log.append(
            yanshi_core::Atom::new(
                AtomKind::Revert,
                "human:1",
                "session:t",
                json!({"target": prev}),
            )
            .with_id(&id),
        )
        .unwrap();
        prev = id;
    }
    let state = state_with_layers();
    let plan = plan_dirty_with_log(&state, Some(&state), &log, log.get(&prev).unwrap());
    assert_eq!(plan.kind, DirtyKind::Full);
    assert!(
        plan.reason.contains("超过"),
        "超深链必须说清是上限触发的，实际 {}",
        plan.reason
    );
}

#[test]
fn plan_dirty_with_snapshot_matches_full_clone_across_mutations() {
    let mut log = AtomLog::new();
    let mut state = DocumentState::empty();
    let apply_and_check = |state: &mut DocumentState, log: &mut AtomLog, atom: Atom| {
        let snap = PreviousDirtySnapshot::capture(state, log, &atom);
        let cloned_prev = state.clone();
        let seq = log.append(atom).unwrap().seq();
        let stored = log.by_seq(seq).unwrap().clone();
        *state = yanshi_core::state_at(log, seq, &mut yanshi_core::StateAtCache::with_capacity(4))
            .unwrap()
            .state;
        let expected = plan_dirty_with_log(state, Some(&cloned_prev), log, &stored);
        let actual = plan_dirty_with_snapshot(state, &snap, log, &stored);
        assert_eq!(actual, expected, "mismatch for {:?}", stored.kind);
        stored.id
    };

    apply_and_check(
        &mut state,
        &mut log,
        Atom::new(
            AtomKind::CreateDocument,
            "u",
            "s",
            json!({"doc_id": "d", "width": 512, "height": 512}),
        ),
    );
    let s1 = apply_and_check(
        &mut state,
        &mut log,
        Atom::new(
            AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o1",
                "layer_id": "layer_default",
                "brush": {"size": 8.0},
                "points": [{"x": 20.0, "y": 20.0}, {"x": 80.0, "y": 80.0}]
            }),
        ),
    );
    apply_and_check(
        &mut state,
        &mut log,
        Atom::new(
            AtomKind::Move,
            "u",
            "s",
            json!({"object_id": "o1", "dx": 40.0, "dy": 10.0}),
        ),
    );
    apply_and_check(
        &mut state,
        &mut log,
        Atom::new(
            AtomKind::SetProperty,
            "u",
            "s",
            json!({"object_id": "o1", "key": "opacity", "value": 0.5}),
        ),
    );
    apply_and_check(
        &mut state,
        &mut log,
        Atom::new(
            AtomKind::SetProperty,
            "u",
            "s",
            json!({"object_id": "o1", "key": "visible", "value": false}),
        ),
    );
    apply_and_check(
        &mut state,
        &mut log,
        Atom::new(AtomKind::Tombstone, "u", "s", json!({"object_id": "o1"})),
    );
    apply_and_check(
        &mut state,
        &mut log,
        Atom::new(AtomKind::Revert, "u", "s", json!({"target": s1})),
    );
    apply_and_check(
        &mut state,
        &mut log,
        Atom::new(AtomKind::Reapply, "u", "s", json!({"target": s1})),
    );
}
