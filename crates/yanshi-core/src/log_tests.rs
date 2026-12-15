#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// **`adopt` 的语义**（第 756 轮）：保留外来 `seq` ✓、插到正确位置 ✓、同 `id` 幂等 ✓、
    #[test]
    fn adopt_keeps_foreign_sequences_and_translates_indexes() {
        let mut first = create_doc();
        first.seq = 1;
        let mut far = create_layer();
        far.seq = 5;
        let mut log = AtomLog::with_atoms(vec![first, far]).expect("建日志");
        assert_eq!(log.head_seq(), 5, "两条原子，最大 seq 是 5（中间有空洞）");

        let mut middle_a = create_object().with_id("atom_mid_a");
        middle_a.seq = 3;
        let mut middle_b = create_object().with_id("atom_mid_b");
        middle_b.seq = 4;
        log.adopt(vec![middle_a, middle_b]);

        assert_eq!(log.next_seq(), 6, "最大 seq 5 ⇒ next_seq 必须是 6");
        assert_eq!(log.len(), 4, "四条原子");
        assert_eq!(
            log.by_seq(3).map(|atom| atom.id.as_str()),
            Some("atom_mid_a")
        );
        assert_eq!(
            log.by_seq(4).map(|atom| atom.id.as_str()),
            Some("atom_mid_b")
        );
        assert_eq!(
            log.by_seq(5).map(|atom| atom.id.as_str()),
            Some("atom_layer")
        );
        assert_eq!(
            log.by_id.get("atom_layer").copied(),
            Some(3),
            "`by_id` 下标没平移（实测 {:?}）",
            log.by_id.get("atom_layer")
        );
        assert_eq!(
            log.by_id
                .get("atom_layer")
                .map(|index| log.atoms[*index].id.as_str()),
            Some("atom_layer"),
            "`by_id` 指错了原子"
        );
        let mut again = create_object().with_id("atom_mid_a");
        again.seq = 3;
        log.adopt(vec![again]);
        assert_eq!(log.len(), 4, "同 id 再并入不许变多");
        assert_eq!(log.next_seq(), 6, "幂等之后 next_seq 不变");
    }

    fn create_doc() -> Atom {
        Atom::new(
            AtomKind::CreateDocument,
            "human:1",
            "session:a",
            json!({"doc_id": "doc_1", "width": 64, "height": 64}),
        )
        .with_id("atom_doc")
    }

    fn create_layer() -> Atom {
        Atom::new(
            AtomKind::CreateLayer,
            "human:1",
            "session:a",
            json!({"layer_id": "layer_1", "name": "L1"}),
        )
        .with_id("atom_layer")
    }

    fn create_object() -> Atom {
        Atom::new(
            AtomKind::CreateObject,
            "human:1",
            "session:a",
            json!({"object_id": "obj_1", "layer_id": "layer_1", "type": "stroke"}),
        )
        .with_id("atom_obj")
    }

    fn log_with_head() -> AtomLog {
        let mut log = AtomLog::new();
        log.append(create_doc()).unwrap();
        log.append(create_layer()).unwrap();
        log.append(create_object()).unwrap();
        log
    }

    fn state_at_head(log: &AtomLog) -> DocumentState {
        crate::fold::fold_atoms(DocumentState::empty(), log.atoms()).state
    }

    #[test]
    fn seq_is_assigned_in_receive_order() {
        let mut log = AtomLog::new();
        assert_eq!(log.head_seq(), 0);
        assert_eq!(log.append(create_doc()).unwrap().seq(), 1);
        assert_eq!(log.append(create_layer()).unwrap().seq(), 2);
        assert_eq!(log.head_seq(), 2);
        assert_eq!(log.head_atom().unwrap().id, "atom_layer");
        assert_eq!(log.seq_of("atom_doc"), Some(1));
        assert_eq!(log.by_seq(2).unwrap().id, "atom_layer");
    }

    #[test]
    fn duplicate_id_is_idempotent() {
        let mut log = AtomLog::new();
        let first = log.append(create_doc()).unwrap();
        assert!(first.is_appended());
        let mut replay = create_doc();
        replay.actor = "human:2".to_owned();
        let second = log.append(replay).unwrap();
        assert_eq!(second, AppendOutcome::Duplicate { seq: first.seq() });
        assert_eq!(log.len(), 1);
        assert_eq!(
            log.get("atom_doc").unwrap().actor,
            "human:1",
            "先写入者胜出，重试不覆盖"
        );
    }

    #[test]
    fn range_and_head_queries() {
        let log = log_with_head();
        assert_eq!(log.range_exclusive_inclusive(0, 2).len(), 2);
        assert_eq!(log.range_exclusive_inclusive(1, 3).len(), 2);
        assert_eq!(log.range_exclusive_inclusive(3, 3).len(), 0);
        assert_eq!(log.atoms_upto(1).len(), 1);
        assert!(log.last_declare_head_upto(3).is_none());
        assert_eq!(log.changeset_atoms("cs_x").len(), 0);
    }

    #[test]
    fn commit_validation_rejects_missing_blob() {
        let mut log = log_with_head();
        let state = state_at_head(&log);
        let blob = BlobHash::from_bytes(b"payload");
        let atom = Atom::new(
            AtomKind::CreateObject,
            "human:1",
            "session:a",
            json!({
                "object_id": "obj_blob",
                "layer_id": "layer_1",
                "type": "raster_patch",
                "bitmap": {"blob_hash": blob, "size": 7, "mime_type": "image/webp"},
            }),
        );
        let none = |_: &BlobHash| false;
        let ctx = CommitContext::new(&state, &none, "human:1", "session:a");
        let err = log.append_validated(atom.clone(), &ctx).unwrap_err();
        assert_eq!(err.code, ErrorCode::ReferenceNotFound);
        assert_eq!(err.context.blob_hash.as_deref(), Some(blob.as_str()));
        assert_eq!(log.len(), 3, "校验失败不进日志");

        let yes = |_: &BlobHash| true;
        let ctx = CommitContext::new(&state, &yes, "human:1", "session:a");
        assert!(log.append_validated(atom, &ctx).unwrap().is_appended());
    }

    #[test]
    fn commit_validation_rejects_dangling_and_tombstoned_refs() {
        let mut log = log_with_head();
        let state = state_at_head(&log);
        let none = |_: &BlobHash| false;
        let ctx = CommitContext::new(&state, &none, "human:1", "session:a");

        let dangling = Atom::new(
            AtomKind::SetProperty,
            "human:1",
            "session:a",
            json!({"object_id": "obj_missing", "key": "visible", "value": false}),
        );
        assert_eq!(
            log.append_validated(dangling, &ctx).unwrap_err().code,
            ErrorCode::ReferenceNotFound
        );

        let mut deleted_state = state.clone();
        deleted_state.objects.get_mut("obj_1").unwrap().deleted_by = Some("atom_del".into());
        let ctx = CommitContext::new(&deleted_state, &none, "human:1", "session:a");
        let touch_deleted = Atom::new(
            AtomKind::SetProperty,
            "human:1",
            "session:a",
            json!({"object_id": "obj_1", "key": "visible", "value": false}),
        );
        assert_eq!(
            log.append_validated(touch_deleted, &ctx).unwrap_err().code,
            ErrorCode::PreconditionFailed
        );
    }

    #[test]
    fn commit_validation_rejects_duplicate_creation() {
        let mut log = log_with_head();
        let state = state_at_head(&log);
        let none = |_: &BlobHash| false;
        let ctx = CommitContext::new(&state, &none, "human:1", "session:a");
        let again = Atom::new(
            AtomKind::CreateLayer,
            "human:1",
            "session:a",
            json!({"layer_id": "layer_1"}),
        );
        assert_eq!(
            log.append_validated(again, &ctx).unwrap_err().code,
            ErrorCode::PreconditionFailed
        );
    }

    /// **父链成环必须在提交期被拒** ✓（2026-10-28，审计 Batch 2）。
    #[test]
    fn commit_rejects_a_parent_id_rewrite_that_closes_a_cycle() {
        let mut log = log_with_head();
        let none = |_: &BlobHash| false;
        log.append(
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "g1", "type": "layer_group"}),
            )
            .with_id("atom_g1"),
        )
        .unwrap();
        log.append(
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "g2", "type": "layer_group", "parent_id": "g1"}),
            )
            .with_id("atom_g2"),
        )
        .unwrap();
        let state = state_at_head(&log);
        let ctx = CommitContext::new(&state, &none, "human:1", "session:a");
        let cycle = Atom::new(
            AtomKind::SetProperty,
            "human:1",
            "session:a",
            json!({"layer_id": "g1", "key": "parent_id", "value": "g2"}),
        )
        .with_id("atom_cycle");
        let error = log.append_validated(cycle, &ctx).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{error:?}");
        assert_eq!(log.len(), 5, "校验失败不进日志");
    }

    /// **重建墓碑 id 时也要挡环** ✓（2026-10-28，审计 Batch 2）：`CreateLayer` 的
    #[test]
    fn commit_rejects_recreating_a_layer_under_its_own_descendant() {
        let mut log = log_with_head();
        let none = |_: &BlobHash| false;
        log.append(
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "g1", "type": "layer_group"}),
            )
            .with_id("atom_g1"),
        )
        .unwrap();
        log.append(
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "g2", "type": "layer_group", "parent_id": "g1"}),
            )
            .with_id("atom_g2"),
        )
        .unwrap();
        let mut state = state_at_head(&log);
        state.layers.get_mut("g1").unwrap().deleted_by = Some("atom_del_g1".to_owned());
        let ctx = CommitContext::new(&state, &none, "human:1", "session:a");
        let recreate = Atom::new(
            AtomKind::CreateLayer,
            "human:1",
            "session:a",
            json!({"layer_id": "g1", "type": "layer_group", "parent_id": "g2"}),
        )
        .with_id("atom_recreate");
        let error = log.append_validated(recreate, &ctx).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{error:?}");
    }

    #[test]
    fn revert_target_must_be_state_effect_and_permission_checked() {
        let mut log = log_with_head();
        let state = state_at_head(&log);
        let none = |_: &BlobHash| false;

        let comment = Atom::new(
            AtomKind::Comment,
            "human:1",
            "session:a",
            json!({"target_atom": "atom_obj", "text": "nice"}),
        );
        let comment_id = comment.id.clone();
        log.append(comment).unwrap();
        let ctx = CommitContext::new(&state, &none, "human:1", "session:a");
        let revert_comment = Atom::new(
            AtomKind::Revert,
            "human:1",
            "session:a",
            json!({ "target": comment_id }),
        );
        assert_eq!(
            log.append_validated(revert_comment, &ctx).unwrap_err().code,
            ErrorCode::InvalidArgument
        );

        let cross = Atom::new(
            AtomKind::Revert,
            "human:2",
            "session:b",
            json!({"target": "atom_obj"}),
        );
        let cross_ctx = CommitContext::new(&state, &none, "human:2", "session:b");
        assert_eq!(
            log.append_validated(cross.clone(), &cross_ctx)
                .unwrap_err()
                .code,
            ErrorCode::PermissionDenied
        );
        let owner_ctx = cross_ctx.allow_cross_actor_revert(true);
        assert!(log
            .append_validated(cross, &owner_ctx)
            .unwrap()
            .is_appended());
    }

    #[test]
    fn gc_root_set_is_full_log_reference_closure() {
        let mut log = AtomLog::new();
        let blob_a = BlobHash::from_bytes(b"a");
        let blob_b = BlobHash::from_bytes(b"b");
        log.append(create_doc()).unwrap();
        log.append(
            Atom::new(
                AtomKind::CreateObject,
                "ai:1",
                "session:ai",
                json!({"object_id": "o1", "layer_id": "l1", "bitmap": {"blob_hash": blob_a}}),
            )
            .with_id("atom_blob_a"),
        )
        .unwrap();
        log.append(
            Atom::new(
                AtomKind::Revert,
                "human:1",
                "session:a",
                json!({"target": "atom_blob_a"}),
            )
            .with_id("atom_revert"),
        )
        .unwrap();

        let roots = log.blob_roots();
        assert!(roots.contains(&blob_a));
        assert!(!roots.contains(&blob_b));
        assert_eq!(log.atoms_referencing_blob(&blob_a).len(), 1);
    }

    #[test]
    fn by_seq_handles_gaps_and_misses() {
        let mut log = AtomLog::new();
        log.append(create_doc()).unwrap();
        log.append(create_layer()).unwrap();
        log.append(create_object()).unwrap();
        assert_eq!(log.by_seq(0), None);
        assert_eq!(log.by_seq(1).map(|a| a.id.as_str()), Some("atom_doc"));
        assert_eq!(log.by_seq(3).map(|a| a.id.as_str()), Some("atom_obj"));
        assert_eq!(log.by_seq(4), None);
        assert_eq!(log.by_seq(99), None);

        let mut sparse = log.atoms().to_vec();
        sparse[2].seq = 10;
        let sparse = AtomLog::with_atoms(sparse).unwrap();
        assert_eq!(sparse.by_seq(2).map(|a| a.id.as_str()), Some("atom_layer"));
        assert_eq!(sparse.by_seq(3), None);
        assert_eq!(sparse.by_seq(10).map(|a| a.id.as_str()), Some("atom_obj"));
    }

    #[test]
    fn restore_from_atoms_requires_unique_seq() {
        let log = log_with_head();
        let restored = AtomLog::with_atoms(log.atoms().to_vec()).unwrap();
        assert_eq!(restored.len(), 3);
        assert_eq!(restored.next_seq(), 4);
        assert_eq!(restored.head_seq(), 3);

        let mut duplicated = log.atoms().to_vec();
        duplicated.push(create_doc());
        assert!(AtomLog::with_atoms(duplicated).is_err());
    }

    #[cfg(test)]
    mod collab_ref_tests {
        use super::*;
        use crate::atom::{Atom, AtomKind};
        use serde_json::json;

        /// 协作原子 payload 里嵌套的 patch 步骤引用了尚未存在的实体时，
        #[test]
        fn nested_patch_refs_do_not_invalidate_a_suggestion() {
            let atom = Atom::new(
                AtomKind::Suggest,
                "human:1",
                "session:web",
                json!({
                    "patch": [
                        {"tool": "create_layer", "arguments": {"layer_id": "layer_new"}},
                        {"tool": "draw_shape", "arguments": {
                            "layer_id": "layer_new",
                            "data": {"geometry": {"kind": "rect",
                                    "bbox": {"x": 0, "y": 0, "w": 8, "h": 8}},
                                    "color": {"r": 0, "g": 0, "b": 0, "a": 255}}}}
                    ]
                }),
            );
            assert!(
                atom.refs.layers.iter().any(|id| id == "layer_new"),
                "递归收集应保留嵌套引用：{:?}",
                atom.refs.layers
            );
            let state = DocumentState::empty();
            let log = AtomLog::new();
            assert!(
                log.validate_secondary_refs(&atom, &state).is_ok(),
                "协作原子不应因嵌套引用被拒"
            );
        }
    }
}

#[cfg(test)]
mod audit_lock_tests_1440 {
    use super::*;
    use serde_json::json;

    fn set_prop(object_id: bool, key: &str, value: serde_json::Value) -> Atom {
        let mut payload = json!({"key": key, "value": value});
        if object_id {
            payload["object_id"] = json!("obj_1");
        } else {
            payload["layer_id"] = json!("layer_1");
        }
        Atom::new(AtomKind::SetProperty, "human:1", "session:a", payload).with_id("a_sp")
    }

    /// **提交层必须拒绝会被折叠层静默吞掉的非法值** ✓（第 1440 轮审计）。
    #[test]
    fn set_property_rejects_values_that_were_silently_defaulted() {
        let log = AtomLog::new();
        assert!(
            log.validate_property_values(&set_prop(true, "visible", json!("yes")))
                .is_err(),
            "非布尔的 visible 必须拒绝"
        );
        assert!(
            log.validate_property_values(&set_prop(true, "type", json!("banana")))
                .is_err(),
            "未知对象类型必须拒绝"
        );
        assert!(
            log.validate_property_values(&set_prop(false, "type", json!("banana")))
                .is_err(),
            "未知图层类型必须拒绝"
        );
        assert!(log
            .validate_property_values(&set_prop(true, "visible", json!(false)))
            .is_ok());
        assert!(log
            .validate_property_values(&set_prop(true, "type", json!("path")))
            .is_ok());
        assert!(log
            .validate_property_values(&set_prop(false, "opacity", json!(0.5)))
            .is_ok());
        assert!(log
            .validate_property_values(&set_prop(true, "z_index", json!(3)))
            .is_ok());
        assert!(log
            .validate_property_values(&set_prop(true, "z_index", json!(1.5)))
            .is_err());
    }

    /// **create_document 宽高**：0、负数、小数尺寸、`2^32` 截断形态都要拒绝 ✓，
    #[test]
    fn create_document_rejects_unusable_dimensions() {
        let log = AtomLog::new();
        let doc = |w: serde_json::Value, h: serde_json::Value| {
            Atom::new(
                AtomKind::CreateDocument,
                "human:1",
                "session:a",
                json!({"doc_id": "doc_1", "width": w, "height": h}),
            )
            .with_id("a_doc")
        };
        assert!(log
            .validate_document_size(&doc(json!(0), json!(64)))
            .is_err());
        assert!(log
            .validate_document_size(&doc(json!(-5), json!(64)))
            .is_err());
        assert!(
            log.validate_document_size(&doc(json!(4294967296u64 + 4), json!(64)))
                .is_err(),
            "2^32+4 会被折叠层 as u32 截断成 4 ✗ ⇒ 提交必须拒绝"
        );
        assert!(log
            .validate_document_size(&doc(json!("wide"), json!(64)))
            .is_err());
        assert!(log
            .validate_document_size(&doc(json!(64), json!(64)))
            .is_ok());
        assert!(log
            .validate_document_size(&doc(json!(64.0), json!(64.0)))
            .is_ok());
        assert!(log
            .validate_document_size(&Atom::new(
                AtomKind::CreateDocument,
                "human:1",
                "session:a",
                json!({"doc_id": "doc_1"})
            ))
            .is_ok());
    }
}
