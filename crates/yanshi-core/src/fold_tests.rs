use super::*;

#[cfg(test)]
mod tests {

    fn bake_atom(id: &str, seq: Seq, payload: serde_json::Value) -> Atom {
        let mut a = Atom::new(
            AtomKind::BakeLayer,
            "actor".to_owned(),
            "session".to_owned(),
            payload,
        );
        a.id = id.to_owned();
        a.seq = seq;
        a
    }

    fn bake_fixture_state() -> DocumentState {
        let mut state = DocumentState::default();
        let mut doc = Atom::new(
            AtomKind::CreateDocument,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"doc_id": "d1", "width": 16, "height": 16}),
        );
        doc.id = "a_doc".to_owned();
        doc.seq = 1;
        apply(&mut state, &doc).unwrap();
        let mut layer = Atom::new(
            AtomKind::CreateLayer,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"layer_id": "L1", "name": "L1"}),
        );
        layer.id = "a_layer".to_owned();
        layer.seq = 2;
        apply(&mut state, &layer).unwrap();
        for (i, seq) in [(1, 3), (2, 4)] {
            let mut stroke = Atom::new(
                AtomKind::DrawStroke,
                "a".to_owned(),
                "s".to_owned(),
                serde_json::json!({"object_id": format!("o{i}"), "layer_id": "L1"}),
            );
            stroke.id = format!("a_stroke{i}");
            stroke.seq = seq;
            apply(&mut state, &stroke).unwrap();
        }
        state
    }

    #[test]
    fn bake_horizon_skips_pre_bake_atoms_and_bake_replaces_objects() {
        let base = bake_fixture_state();
        assert_eq!(base.objects_in_layer("L1").len(), 2);
        let bake = bake_atom(
            "a_bake",
            5,
            serde_json::json!({"layer_id": "L1", "up_to_seq": 4, "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000"}),
        );
        let mut atoms: Vec<Atom> = Vec::new();
        let mut doc = Atom::new(
            AtomKind::CreateDocument,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"doc_id": "d1", "width": 16, "height": 16}),
        );
        doc.id = "a_doc".to_owned();
        doc.seq = 1;
        atoms.push(doc);
        let mut layer = Atom::new(
            AtomKind::CreateLayer,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"layer_id": "L1", "name": "L1"}),
        );
        layer.id = "a_layer".to_owned();
        layer.seq = 2;
        atoms.push(layer);
        for (i, seq) in [(1, 3), (2, 4)] {
            let mut stroke = Atom::new(
                AtomKind::DrawStroke,
                "a".to_owned(),
                "s".to_owned(),
                serde_json::json!({"object_id": format!("o{i}"), "layer_id": "L1"}),
            );
            stroke.id = format!("a_stroke{i}");
            stroke.seq = seq;
            atoms.push(stroke);
        }
        atoms.push(bake);
        let result = fold_atoms(DocumentState::default(), &atoms);
        let objs = result.state.objects_in_layer("L1");
        assert_eq!(objs.len(), 1, "压平后层内只剩单个基底对象");
        assert_eq!(
            objs[0].data.get("baked_base").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert!(!result.applied.contains(&"a_stroke1".to_owned()));
        assert!(result.applied.contains(&"a_bake".to_owned()));
        let mut atoms2 = atoms.clone();
        let mut revert = Atom::new(
            AtomKind::Revert,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"target": "a_bake"}),
        );
        revert.id = "a_revert".to_owned();
        revert.seq = 6;
        atoms2.push(revert);
        let result2 = fold_atoms(DocumentState::default(), &atoms2);
        assert_eq!(result2.state.objects_in_layer("L1").len(), 2);
    }

    #[test]
    fn bake_shell_atoms_are_not_pruned() {
        let mut atoms: Vec<Atom> = Vec::new();
        let mut doc = Atom::new(
            AtomKind::CreateDocument,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"doc_id": "d1", "width": 16, "height": 16}),
        );
        doc.id = "a_doc".to_owned();
        doc.seq = 1;
        atoms.push(doc);
        let mut layer = Atom::new(
            AtomKind::CreateLayer,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"layer_id": "L1", "name": "L1"}),
        );
        layer.id = "a_layer".to_owned();
        layer.seq = 2;
        atoms.push(layer);
        atoms.push(bake_atom("a_bake", 3, serde_json::json!({"layer_id": "L1", "up_to_seq": 2, "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000"})));
        let result = fold_atoms(DocumentState::default(), &atoms);
        assert!(result.state.layer_alive("L1"));
        assert_eq!(result.state.objects_in_layer("L1").len(), 1);
    }

    #[test]
    fn baked_base_gate_rejects_45_degrees_in_precondition() {
        let mut atoms: Vec<Atom> = Vec::new();
        let mut doc = Atom::new(
            AtomKind::CreateDocument,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"doc_id": "d1", "width": 16, "height": 16}),
        );
        doc.id = "a_doc".to_owned();
        doc.seq = 1;
        atoms.push(doc);
        let mut layer = Atom::new(
            AtomKind::CreateLayer,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"layer_id": "L1", "name": "L1"}),
        );
        layer.id = "a_layer".to_owned();
        layer.seq = 2;
        atoms.push(layer);
        atoms.push(bake_atom("a_bake", 3, serde_json::json!({"layer_id": "L1", "up_to_seq": 2, "blob_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000"})));
        let baked = fold_atoms(DocumentState::default(), &atoms).state;
        assert_eq!(baked.objects_in_layer("L1").len(), 1);
        let mut mv45 = Atom::new(
            AtomKind::Move,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"object_id": "baked:L1", "transform": {"matrix": [std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2, -std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2, 0.0, 0.0]}}),
        );
        mv45.id = "a_mv45".to_owned();
        mv45.seq = 4;
        assert!(
            precondition(&baked, &mv45).is_err(),
            "45° 变换必须被门禁拒绝"
        );
        let mut mv90 = Atom::new(
            AtomKind::Move,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"object_id": "baked:L1", "transform": {"matrix": [0.0, 1.0, -1.0, 0.0, 0.0, 0.0]}}),
        );
        mv90.id = "a_mv90".to_owned();
        mv90.seq = 4;
        assert!(precondition(&baked, &mv90).is_ok(), "90° 变换必须通过门禁");
    }
    /// **坏 `patches` 不许被静默丢弃** ✓（第 710 轮；外部审计 R-13）
    #[test]
    fn a_malformed_patches_chain_is_rejected_not_silently_dropped() {
        use super::*;
        let mut state = DocumentState::empty();
        state.doc_id = Some("doc_r13".to_owned());
        let bad = json!({
            "selection_id": "sel_bad",
            "shape": {"kind": "rect", "x": 0.0, "y": 0.0, "w": 8.0, "h": 8.0},
            "patches": "this is not a patch list",
        });
        let error = apply(&mut state, &atom(AtomKind::CreateSelection, "a_bad", bad))
            .expect_err("坏 patches 必须报错（不许静默丢弃整条增量链）");
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{error:?}");
        let ok = json!({
            "selection_id": "sel_ok",
            "shape": {"kind": "rect", "x": 0.0, "y": 0.0, "w": 8.0, "h": 8.0},
        });
        apply(&mut state, &atom(AtomKind::CreateSelection, "a_ok", ok))
            .expect("没有 patches 的老日志必须照常应用");
        assert!(state.selections.contains_key("sel_ok"));
    }

    use super::*;

    fn atom(kind: AtomKind, id: &str, payload: Value) -> Atom {
        Atom::new(kind, "human:1", "session:a", payload).with_id(id)
    }

    /// 追加并分配权威 seq（与 `AtomLog::append` 一致：从 1 开始）。
    fn push(atoms: &mut Vec<Atom>, mut atom: Atom) {
        atom.seq = atoms.len() as Seq + 1;
        atoms.push(atom);
    }

    fn fold(atoms: &[Atom]) -> FoldResult {
        fold_atoms(DocumentState::empty(), atoms)
    }

    /// 选区也能被 tombstone 删除（`apply` 的 Tombstone 分支支持 selection_id ✓）。
    #[test]
    fn tombstone_marks_a_selection_deleted() {
        let mut atoms = Vec::new();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateSelection,
                "a_sel",
                json!({"selection_id": "sel_1",
                       "shape": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 8, "h": 8}}}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::Tombstone,
                "a_sel_del",
                json!({"selection_id": "sel_1"}),
            ),
        );
        let result = fold(&atoms);
        for warning in &result.warnings {
            eprintln!("调试：折叠警告 {:?}", warning);
        }
        let selection = result
            .state
            .selections
            .get("sel_1")
            .expect("选区应存在于状态中");
        assert!(
            selection.deleted_by.is_some(),
            "tombstone 必须把选区标记为已删除（deleted_by）"
        );
    }

    /// **墓碑不该占用 id** ✓（真机复现的 bug ✓）：
    #[test]
    fn a_deleted_selection_or_mask_frees_its_id_for_reuse() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateSelection,
                "a_sel",
                json!({"selection_id": "sel_1",
                       "shape": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 8, "h": 8}}}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::Tombstone,
                "a_sel_del",
                json!({"selection_id": "sel_1"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateMask,
                "a_mask",
                json!({"mask_id": "mask_1",
                       "shape": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 8, "h": 8}}}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::Tombstone,
                "a_mask_del",
                json!({"mask_id": "mask_1"}),
            ),
        );
        let folded = fold(&atoms);
        assert!(folded.is_clean(), "{:?}", folded.warnings);
        let mut state = folded.state;
        assert!(!state.selection_alive("sel_1"), "折叠后该选区应是墓碑");
        assert!(!state.mask_alive("mask_1"), "折叠后该蒙版应是墓碑");

        let again = atom(
            AtomKind::CreateSelection,
            "a_sel_again",
            json!({"selection_id": "sel_1",
                   "shape": {"kind": "rect", "bbox": {"x": 4, "y": 4, "w": 6, "h": 6}}}),
        );
        precondition(&state, &again)
            .expect("已删除的选区 id 必须可以重新创建（与 CreateLayer 同一条规则）");
        apply(&mut state, &again).expect("重建选区应能应用");
        assert!(
            state.selection_alive("sel_1"),
            "重建后必须复活（deleted_by 清掉）"
        );

        let mask_again = atom(
            AtomKind::CreateMask,
            "a_mask_again",
            json!({"mask_id": "mask_1",
                   "shape": {"kind": "rect", "bbox": {"x": 1, "y": 1, "w": 4, "h": 4}}}),
        );
        precondition(&state, &mask_again).expect("已删除的蒙版 id 必须可以重新创建");

        let alive = atom(
            AtomKind::CreateSelection,
            "a_sel_dup",
            json!({"selection_id": "sel_1",
                   "shape": {"kind": "rect", "bbox": {"x": 9, "y": 9, "w": 2, "h": 2}}}),
        );
        let error = precondition(&state, &alive).expect_err("存活的选区必须拒绝同名创建");
        let detail = error.context.detail.clone().unwrap_or_default();
        assert!(
            detail.contains("已存在"),
            "撞的是存活实体 ⇒ 文案应说「已存在」，实得：{detail}"
        );
    }

    /// create_document → create_layer → create_object
    fn chain() -> Vec<Atom> {
        let mut atoms = Vec::new();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateDocument,
                "a_doc",
                json!({"doc_id": "doc_1", "width": 100, "height": 50}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_layer",
                json!({"layer_id": "layer_1", "name": "L1"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                "a_obj",
                json!({"object_id": "obj_1", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        atoms
    }

    #[test]
    fn fold_builds_document_state() {
        let atoms = chain();
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!(result.state.doc_id.as_deref(), Some("doc_1"));
        assert_eq!(result.state.width, 100);
        assert_eq!(result.state.height, 50);
        assert_eq!(result.state.head_seq, 3);
        assert_eq!(result.state.head_atom.as_deref(), Some("a_obj"));
        assert!(result.state.is_consistent());
        assert_eq!(result.applied.len(), 3);
    }

    #[test]
    fn create_object_on_tombstone_error_names_the_way_out() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::Tombstone,
                "a_obj_del",
                json!({"object_id": "obj_1"}),
            ),
        );
        let state = fold(&atoms).state;
        let recreate = atom(
            AtomKind::CreateObject,
            "a_obj_again",
            json!({"object_id": "obj_1", "layer_id": "layer_1", "type": "stroke"}),
        );
        let error = precondition(&state, &recreate)
            .expect_err("墓碑 id 的 CreateObject 必须在 fold 层被拒（复活只走工具层）");
        let detail = error.context.detail.clone().unwrap_or_default();
        assert!(
            detail.contains("已被删除"),
            "文案必须点名墓碑状态，实得：{detail}"
        );
        assert!(
            detail.contains("restore_object"),
            "文案必须给出恢复出路，实得：{detail}"
        );
    }

    #[test]
    fn fold_is_idempotent() {
        let atoms = chain();
        let first = fold(&atoms);
        let second = fold(&atoms);
        assert_eq!(first.state, second.state);
        assert_eq!(first.applied, second.applied);
    }

    #[test]
    fn revert_removes_effect_and_reapply_restores_target_only() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"size": 10}}),
            ),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_revert", json!({"target": "a_super"})),
        );
        let reverted = fold(&atoms);
        assert!(reverted.is_suppressed("a_super"));
        assert_eq!(
            reverted.state.objects["obj_1"].current_version.as_deref(),
            Some("a_obj")
        );
        assert!(reverted.state.is_consistent());

        push(
            &mut atoms,
            atom(AtomKind::Reapply, "a_reapply", json!({"target": "a_super"})),
        );
        let reapplied = fold(&atoms);
        assert!(!reapplied.is_suppressed("a_super"));
        assert_eq!(
            reapplied.state.objects["obj_1"].current_version.as_deref(),
            Some("a_super")
        );
        assert_eq!(reapplied.state.objects["obj_1"].data, json!({"size": 10}));
    }

    #[test]
    fn revert_of_revert_equals_reapply() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_r1", json!({"target": "a_super"})),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_r2", json!({"target": "a_r1"})),
        );

        let result = fold(&atoms);
        assert!(result.is_suppressed("a_r1"), "revert 被 revert 后自身失效");
        assert!(!result.is_suppressed("a_super"), "等价于 reapply(a_super)");
        assert_eq!(
            result.state.objects["obj_1"].current_version.as_deref(),
            Some("a_super")
        );
    }

    /// **revert(reapply(x)) ≡ 维持 x 被抑制** ✓（第 1440 轮审计锁）。
    #[test]
    fn revert_of_reapply_suppresses_target_again() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_r1", json!({"target": "a_super"})),
        );
        push(
            &mut atoms,
            atom(AtomKind::Reapply, "a_ap", json!({"target": "a_super"})),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_r2", json!({"target": "a_ap"})),
        );

        let result = fold(&atoms);
        assert!(
            result.is_suppressed("a_ap"),
            "reapply 自己被 revert ⇒ 它应当失效"
        );
        assert!(
            result.is_suppressed("a_super"),
            "更早的 revert(a_r1) 重新胜出 ⇒ a_super 必须回到被抑制"
        );
        assert_ne!(
            result.state.objects["obj_1"].data,
            json!({"v": 2}),
            "a_super 被抑制 ⇒ data 不许是它的版本"
        );
    }

    /// G-03 bypass：`SetProperty` 能开关 `enabled`；缺省启用；非法值保持旧值。
    #[test]
    fn set_property_enabled_toggles_bypass() {
        let mut atoms = chain();
        let result = fold(&atoms);
        assert!(
            result.state.objects["obj_1"].enabled,
            "新建对象缺省启用（enabled=true）"
        );
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_disable",
                json!({"object_id": "obj_1", "key": "enabled", "value": false}),
            ),
        );
        let result = fold(&atoms);
        assert!(
            !result.state.objects["obj_1"].enabled,
            "enabled=false 必须落到对象上"
        );
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_junk",
                json!({"object_id": "obj_1", "key": "enabled", "value": "yes"}),
            ),
        );
        let result = fold(&atoms);
        assert!(
            !result.state.objects["obj_1"].enabled,
            "非法值必须保持旧值（停用），不许猜默认 ✗"
        );
    }

    /// **非布尔的属性值不许翻转状态** ✓（第 1440 轮审计锁）。
    #[test]
    fn set_property_invalid_bool_keeps_old_value() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_hide",
                json!({"object_id": "obj_1", "key": "visible", "value": false}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_junk",
                json!({"object_id": "obj_1", "key": "visible", "value": "yes"}),
            ),
        );
        let result = fold(&atoms);
        assert!(
            !result.state.objects["obj_1"].visible,
            "非法值必须保持旧值（隐藏），不许猜默认 ✗"
        );
    }

    /// 增量维护的有效动作表必须与整表重算**逐位一致**。
    #[test]
    fn effective_actions_extend_matches_full_scan() {
        let mut full = chain();
        push(
            &mut full,
            atom(
                AtomKind::Supersede,
                "a_super1",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        push(
            &mut full,
            atom(
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut full,
            atom(AtomKind::Revert, "a_r1", json!({"target": "a_super1"})),
        );
        push(
            &mut full,
            atom(AtomKind::Reapply, "a_re1", json!({"target": "a_obj2"})),
        );
        push(
            &mut full,
            atom(AtomKind::Revert, "a_r2", json!({"target": "a_r1"})),
        );
        push(
            &mut full,
            atom(AtomKind::Revert, "a_r3", json!({"target": "a_obj2"})),
        );
        push(
            &mut full,
            atom(AtomKind::Reapply, "a_re2", json!({"target": "a_super1"})),
        );
        push(
            &mut full,
            atom(AtomKind::Revert, "a_r4", json!({"target": "a_doc"})),
        );
        let log = crate::log::AtomLog::with_atoms(full.clone()).unwrap();

        let mut incremental = EffectiveActions::default();
        for chunk in full.chunks(2) {
            if incremental.extend(chunk, &log, 0).is_none() {
                let upto = chunk.last().unwrap().seq;
                incremental = EffectiveActions::from_atoms(log.atoms_upto(upto));
            }
            let upto = chunk.last().unwrap().seq;
            let reference = EffectiveActions::from_atoms(log.atoms_upto(upto));
            assert_eq!(
                incremental.suppressed(),
                reference.suppressed(),
                "seq {upto} 处的撤销集合必须一致"
            );
        }
        assert_eq!(
            incremental.suppressed(),
            &compute_suppressed(full.as_slice()),
            "整条日志上也要与 compute_suppressed 一致"
        );
    }

    /// 未生效（被撤销）的 revert 不登记自己的动作 —— `revert(revert(x)) ≡ reapply(x)`。
    #[test]
    fn effective_actions_track_revert_of_revert() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_r1", json!({"target": "a_super"})),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_r2", json!({"target": "a_r1"})),
        );

        let actions = EffectiveActions::from_atoms(&atoms);
        assert_eq!(actions.action_of("a_r1"), Some(RevertAction::Revert));
        assert_eq!(
            actions.action_of("a_super"),
            None,
            "r1 失效后不再登记它对 a_super 的动作"
        );
        assert!(actions.suppressed().contains("a_r1"));
        assert!(!actions.suppressed().contains("a_super"));
        assert_eq!(actions.suppressed(), &compute_suppressed(&atoms));
    }

    /// `fold_atoms_skipping` 在传入"由外面算出的有效集"时必须与 `fold_atoms` 等价。
    #[test]
    fn fold_atoms_skipping_matches_fold_atoms() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_r1", json!({"target": "a_super"})),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );

        let direct = fold_atoms(DocumentState::empty(), &atoms);
        let skipped =
            fold_atoms_skipping(DocumentState::empty(), &atoms, &compute_suppressed(&atoms));
        assert_eq!(direct.state, skipped.state);
        assert_eq!(direct.suppressed, skipped.suppressed);
        assert_eq!(direct.warnings, skipped.warnings);
        assert_eq!(direct.applied, skipped.applied);

        let mut state = DocumentState::empty();
        let mut warnings = Vec::new();
        for a in &atoms {
            let one = fold_atoms_skipping(state, std::slice::from_ref(a), &direct.suppressed);
            state = one.state;
            warnings.extend(one.warnings);
        }
        assert_eq!(state, direct.state, "逐原子前推必须与一次折完一致");
        assert_eq!(warnings, direct.warnings);
    }

    #[test]
    fn later_revert_wins_over_earlier_reapply() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        push(
            &mut atoms,
            atom(AtomKind::Reapply, "a_re", json!({"target": "a_super"})),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_rev", json!({"target": "a_super"})),
        );
        let result = fold(&atoms);
        assert!(result.is_suppressed("a_super"), "seq 更大的 revert 胜出");
    }

    #[test]
    fn cascade_invalidation_is_recorded_not_applied() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(AtomKind::Tombstone, "a_del", json!({"object_id": "obj_1"})),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::Revert,
                "a_revert_create",
                json!({"target": "a_obj"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_prop",
                json!({"object_id": "obj_1", "key": "visible", "value": false}),
            ),
        );

        let result = fold(&atoms);
        assert!(result.is_suppressed("a_obj"));
        assert!(
            !result.is_suppressed("a_del"),
            "tombstone 本身没有被 revert"
        );
        assert_eq!(result.warning_count(WarningKind::CascadeInvalidation), 2);
        let warned: Vec<&str> = result.warnings.iter().map(|w| w.atom_id.as_str()).collect();
        assert!(warned.contains(&"a_prop"));
        assert!(warned.contains(&"a_del"));
        assert!(!result.state.objects.contains_key("obj_1"));
        assert!(result.state.is_consistent());
    }

    #[test]
    fn extreme_phase0_sequence_has_no_orphans() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_r_super", json!({"target": "a_super"})),
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_r_create", json!({"target": "a_obj"})),
        );
        push(
            &mut atoms,
            atom(AtomKind::Reapply, "a_re_create", json!({"target": "a_obj"})),
        );

        let result = fold(&atoms);
        assert!(!result.is_suppressed("a_obj"), "reapply 恢复创建原子");
        assert!(
            result.is_suppressed("a_super"),
            "revert(supersede) 之后 supersede 失效"
        );
        assert!(
            !result.is_suppressed("a_r_create"),
            "revert 自身没有被 revert"
        );
        assert!(
            result.state.is_consistent(),
            "{:?}",
            result.state.violations()
        );
        assert!(result.state.objects.contains_key("obj_1"));
        assert_eq!(
            result.state.objects["obj_1"].current_version.as_deref(),
            Some("a_obj"),
            "supersede 仍处于撤销状态，当前版本回到创建原子"
        );
        assert_eq!(result.state.objects["obj_1"].versions, vec!["a_obj"]);
    }

    #[test]
    fn tombstone_keeps_history_but_hides_object() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(AtomKind::Tombstone, "a_del", json!({"object_id": "obj_1"})),
        );
        let result = fold(&atoms);
        let object = &result.state.objects["obj_1"];
        assert!(object.is_deleted());
        assert_eq!(object.deleted_by.as_deref(), Some("a_del"));
        assert!(result.state.alive_objects().is_empty());
        assert!(result.state.is_consistent());
    }

    #[test]
    fn layer_tombstone_cascades_to_children_and_objects() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_group",
                json!({"layer_id": "group_1", "type": "layer_group"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_child",
                json!({"layer_id": "layer_child", "parent_id": "group_1"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                "a_child_obj",
                json!({"object_id": "obj_child", "layer_id": "layer_child", "type": "shape"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::Tombstone,
                "a_del_group",
                json!({"layer_id": "group_1"}),
            ),
        );

        let result = fold(&atoms);
        assert!(!result.state.layer_alive("group_1"));
        assert!(!result.state.layer_alive("layer_child"));
        assert!(!result.state.object_alive("obj_child"));
        assert!(result.state.is_consistent());
    }

    /// **父链成环的改写必须在折叠期被跳过** ✓（2026-10-28，审计 Batch 2）。
    #[test]
    fn a_parent_id_rewrite_that_closes_a_cycle_is_skipped_by_the_fold() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_g1",
                json!({"layer_id": "g1", "type": "layer_group"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_g2",
                json!({"layer_id": "g2", "parent_id": "g1"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_cycle",
                json!({"layer_id": "g1", "key": "parent_id", "value": "g2"}),
            ),
        );
        let folded = fold(&atoms);
        assert_eq!(
            folded.state.layers["g1"].parent_id, None,
            "成环的改写不许生效"
        );
        assert!(
            folded.state.is_consistent(),
            "{:?}",
            folded.state.violations()
        );
        assert!(
            folded
                .warnings
                .iter()
                .any(|w| w.atom_id == "a_cycle" && w.detail.contains("成环")),
            "{:?}",
            folded.warnings
        );
    }

    /// **旧数据里的环不许把删除拖死** ✓（2026-10-28，审计 Batch 2）。
    #[test]
    fn tombstoning_over_a_preexisting_parent_cycle_terminates() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_g1",
                json!({"layer_id": "g1", "type": "layer_group"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_g2",
                json!({"layer_id": "g2", "parent_id": "g1"}),
            ),
        );
        let folded = fold(&atoms);
        let mut state = folded.state;
        state.layers.get_mut("g1").unwrap().parent_id = Some("g2".to_owned());
        let result = fold_atoms(
            state,
            &[atom(
                AtomKind::Tombstone,
                "a_del_g1",
                json!({"layer_id": "g1"}),
            )],
        );
        assert!(result.state.layers["g1"].is_deleted());
        assert!(
            result.state.layers["g2"].is_deleted(),
            "环上的另一个节点也必须被级联删除"
        );
    }

    /// **成环检查自己的四条出口** ✓（2026-10-28，审计 Batch 2）：
    #[test]
    fn check_layer_parent_cycle_rejects_cycles_and_depth_bombs() {
        let mut atoms = chain();
        for i in 0..65 {
            let payload = if i == 0 {
                json!({"layer_id": "l0", "type": "layer_group"})
            } else {
                json!({"layer_id": format!("l{i}"), "type": "layer_group", "parent_id": format!("l{}", i - 1)})
            };
            push(
                &mut atoms,
                atom(AtomKind::CreateLayer, &format!("a_l{i}"), payload),
            );
        }
        let state = fold(&atoms).state;

        let error = check_layer_parent_cycle(&state, "l0", "l64").unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{error:?}");
        let detail = error.context.detail.clone().unwrap_or_default();
        assert!(detail.contains("回到自己"), "{detail}");

        let mut cyclic = state.clone();
        cyclic.layers.get_mut("l0").unwrap().parent_id = Some("l2".to_owned());
        cyclic.layers.get_mut("l2").unwrap().parent_id = Some("l0".to_owned());
        let error = check_layer_parent_cycle(&cyclic, "new_layer", "l1").unwrap_err();
        let detail = error.context.detail.clone().unwrap_or_default();
        assert!(detail.contains("已经成环"), "{detail}");

        let error = check_layer_parent_cycle(&state, "new_layer", "l64").unwrap_err();
        let detail = error.context.detail.clone().unwrap_or_default();
        assert!(detail.contains("过深"), "{detail}");

        assert!(check_layer_parent_cycle(&state, "new_layer", "l63").is_ok());
    }

    #[test]
    fn reorder_layers_is_absolute_and_last_writer_wins() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_layer2",
                json!({"layer_id": "layer_2"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::ReorderLayers,
                "a_order1",
                json!({"order": ["layer_2", "layer_1"]}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::ReorderLayers,
                "a_order2",
                json!({"order": ["layer_1", "layer_2"]}),
            ),
        );
        let result = fold(&atoms);
        assert_eq!(result.state.layers["layer_1"].z_index, 0);
        assert_eq!(result.state.layers["layer_2"].z_index, 1);
        let order: Vec<&str> = result
            .state
            .alive_layers()
            .iter()
            .map(|l| l.id.as_str())
            .collect();
        assert_eq!(order, vec!["layer_default", "layer_1", "layer_2"]);

        push(
            &mut atoms,
            atom(
                AtomKind::ReorderLayers,
                "a_order_bad",
                json!({"order": ["layer_1"]}),
            ),
        );
        let result = fold(&atoms);
        assert_eq!(result.warning_count(WarningKind::CascadeInvalidation), 3);
    }

    /// Y-08 期 4：重排测试的底链——`layer_1` 内 3 对象（obj_1/obj_b/obj_c，
    fn chain_objects() -> Vec<Atom> {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                "a_obj_b",
                json!({"object_id": "obj_b", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                "a_obj_c",
                json!({"object_id": "obj_c", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_layer2",
                json!({"layer_id": "layer_2"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                "a_obj_x",
                json!({"object_id": "obj_x", "layer_id": "layer_2", "type": "stroke"}),
            ),
        );
        atoms
    }

    /// 某图层内存活对象的 id 序列（自底向上）。
    fn layer_order(state: &DocumentState, layer_id: &str) -> Vec<String> {
        state
            .objects_in_layer(layer_id)
            .iter()
            .map(|object| object.id.clone())
            .collect()
    }

    fn reorder_objects(id: &str, layer_id: &str, order: Value) -> Atom {
        atom(
            AtomKind::ReorderObjects,
            id,
            json!({"layer_id": layer_id, "order": order}),
        )
    }

    #[test]
    fn reorder_objects_changes_render_order() {
        let mut atoms = chain_objects();
        push(
            &mut atoms,
            reorder_objects("a_reorder", "layer_1", json!(["obj_c", "obj_1", "obj_b"])),
        );
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!(
            layer_order(&result.state, "layer_1"),
            vec!["obj_c", "obj_1", "obj_b"],
            "重排后对象顺序必须等于提交的 order"
        );
        let zs: Vec<i64> = result
            .state
            .objects_in_layer("layer_1")
            .iter()
            .map(|object| object.z_index)
            .collect();
        assert_eq!(zs, vec![0, 1, 2], "重排后 z_index 必须稠密 0..n-1");
        assert!(result.state.is_consistent());
    }

    #[test]
    fn reorder_objects_rejects_partial_order() {
        let atoms = chain_objects();
        let state = fold(&atoms).state;
        let bad = reorder_objects("a_bad", "layer_1", json!(["obj_1", "obj_b"]));
        let error = precondition(&state, &bad).expect_err("缺一个存活对象必须被拒");
        let detail = error.context.detail.clone().unwrap_or_default();
        assert!(
            detail.contains("obj_c"),
            "报错必须列出缺失的 id，实得：{detail}"
        );
        let mut atoms = atoms;
        push(&mut atoms, bad);
        let result = fold(&atoms);
        assert_eq!(
            result.warning_count(WarningKind::CascadeInvalidation),
            1,
            "坏原子应恰好产生一条级联失效警告，实得：{:?}",
            result.warnings
        );
        assert_eq!(
            layer_order(&result.state, "layer_1"),
            vec!["obj_1", "obj_b", "obj_c"],
            "坏重排不得改动顺序"
        );
    }

    #[test]
    fn reorder_objects_rejects_unknown_and_tombstoned() {
        let atoms = chain_objects();
        let state = fold(&atoms).state;
        let unknown = reorder_objects(
            "a_unknown",
            "layer_1",
            json!(["obj_1", "obj_b", "no_such_obj"]),
        );
        let error = precondition(&state, &unknown).expect_err("未知 id 必须被拒");
        assert!(
            error
                .context
                .detail
                .clone()
                .unwrap_or_default()
                .contains("no_such_obj"),
            "未知 id 的报错须点名该 id，实得：{error}"
        );
        let mut atoms = chain_objects();
        push(
            &mut atoms,
            atom(
                AtomKind::Tombstone,
                "a_del_b",
                json!({"object_id": "obj_b"}),
            ),
        );
        let state = fold(&atoms).state;
        let tombstoned = reorder_objects("a_tomb", "layer_1", json!(["obj_1", "obj_b", "obj_c"]));
        let error = precondition(&state, &tombstoned).expect_err("已删对象必须被拒");
        assert!(
            error
                .context
                .detail
                .clone()
                .unwrap_or_default()
                .contains("已被 tombstone"),
            "已删对象的报错须点名墓碑状态，实得：{error}"
        );
        let state = fold(&chain_objects()).state;
        let cross = reorder_objects("a_cross", "layer_1", json!(["obj_1", "obj_b", "obj_x"]));
        let error = precondition(&state, &cross).expect_err("跨层 id 必须被拒");
        let detail = error.context.detail.clone().unwrap_or_default();
        assert!(
            detail.contains("obj_x") && detail.contains("layer_2"),
            "跨层 id 的报错须点名所属图层，实得：{detail}"
        );
    }

    #[test]
    fn reorder_objects_rejects_duplicate() {
        let state = fold(&chain_objects()).state;
        let bad = reorder_objects("a_dup", "layer_1", json!(["obj_1", "obj_1", "obj_c"]));
        let error = precondition(&state, &bad).expect_err("重复 id 必须被拒");
        assert!(
            error
                .context
                .detail
                .clone()
                .unwrap_or_default()
                .contains("重复"),
            "重复 id 的报错须点名重复，实得：{error}"
        );
    }

    #[test]
    fn reorder_objects_revert_restores_order() {
        let mut atoms = chain_objects();
        push(
            &mut atoms,
            reorder_objects("a_reorder", "layer_1", json!(["obj_c", "obj_1", "obj_b"])),
        );
        let reordered = fold(&atoms);
        assert_eq!(
            layer_order(&reordered.state, "layer_1"),
            vec!["obj_c", "obj_1", "obj_b"]
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_revert", json!({"target": "a_reorder"})),
        );
        let reverted = fold(&atoms);
        assert!(reverted.is_suppressed("a_reorder"));
        assert_eq!(
            layer_order(&reverted.state, "layer_1"),
            vec!["obj_1", "obj_b", "obj_c"],
            "revert 重排后顺序须回到排前"
        );
        assert!(reverted.state.is_consistent());
    }

    #[test]
    fn reorder_objects_overwrites_single_z_edits() {
        let mut atoms = chain_objects();
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_single",
                json!({"object_id": "obj_1", "key": "z_index", "value": 99}),
            ),
        );
        let edited = fold(&atoms);
        assert_eq!(
            layer_order(&edited.state, "layer_1"),
            vec!["obj_b", "obj_c", "obj_1"],
            "前置：单改 z_index=99 应把 obj_1 顶到栈顶"
        );
        push(
            &mut atoms,
            reorder_objects("a_reorder", "layer_1", json!(["obj_c", "obj_1", "obj_b"])),
        );
        let result = fold(&atoms);
        assert_eq!(
            layer_order(&result.state, "layer_1"),
            vec!["obj_c", "obj_1", "obj_b"],
            "重排须覆盖先前的单改 z_index"
        );
        assert_eq!(
            result.state.objects["obj_1"].z_index, 1,
            "单改值须被重排覆盖"
        );
    }

    #[test]
    fn reorder_objects_revert_keeps_later_single_edits() {
        let mut atoms = chain_objects();
        push(
            &mut atoms,
            reorder_objects("a_reorder", "layer_1", json!(["obj_c", "obj_1", "obj_b"])),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_single",
                json!({"object_id": "obj_c", "key": "z_index", "value": 99}),
            ),
        );
        let edited = fold(&atoms);
        assert_eq!(
            layer_order(&edited.state, "layer_1"),
            vec!["obj_1", "obj_b", "obj_c"],
            "前置：排后单改应把 obj_c 顶到栈顶"
        );
        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_revert", json!({"target": "a_reorder"})),
        );
        let result = fold(&atoms);
        assert!(result.is_suppressed("a_reorder"));
        assert_eq!(
            result.state.objects["obj_c"].z_index, 99,
            "revert 重排不得抹掉排后的单改 z_index"
        );
        assert_eq!(result.state.objects["obj_1"].z_index, 0);
        assert_eq!(result.state.objects["obj_b"].z_index, 0);
        assert_eq!(
            layer_order(&result.state, "layer_1"),
            vec!["obj_1", "obj_b", "obj_c"]
        );
    }

    #[test]
    fn reorder_objects_new_object_without_z_index_defaults_to_zero_at_fold_level() {
        let mut atoms = chain_objects();
        push(
            &mut atoms,
            reorder_objects("a_reorder", "layer_1", json!(["obj_c", "obj_1", "obj_b"])),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                "a_obj_d",
                json!({"object_id": "obj_d", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        let result = fold(&atoms);
        assert_eq!(
            result.state.objects["obj_d"].z_index, 0,
            "fold 层新建对象无 z_index 时缺省为 0（不是 max+1）"
        );
        assert_eq!(
            layer_order(&result.state, "layer_1"),
            vec!["obj_c", "obj_d", "obj_1", "obj_b"],
            "z=0 的新对象按 (z_index, seq) 排在同 z 的 obj_c 之后、obj_1 之前"
        );
    }

    #[test]
    fn reorder_objects_empty_layer_empty_order_is_accepted_by_fold() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateLayer,
                "a_empty",
                json!({"layer_id": "layer_empty"}),
            ),
        );
        let state = fold(&atoms).state;
        let empty = reorder_objects("a_empty_reorder", "layer_empty", json!([]));
        precondition(&state, &empty).expect("空图层 + 空 order 在 fold 层应接受");
        push(&mut atoms, empty);
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
    }

    #[test]
    fn set_property_updates_layer_and_object() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_layer_prop",
                json!({"layer_id": "layer_1", "key": "opacity", "value": 0.5}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_obj_prop",
                json!({"object_id": "obj_1", "key": "visible", "value": false}),
            ),
        );
        let result = fold(&atoms);
        assert_eq!(result.state.layers["layer_1"].opacity, 0.5);
        assert!(!result.state.objects["obj_1"].visible);
        assert_eq!(result.state.objects["obj_1"].versions.len(), 2);
        assert!(result.state.is_consistent());
    }

    #[test]
    fn declare_head_in_slice_is_flagged_for_formula_handling() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::DeclareHead,
                "a_head",
                json!({"base": {"type": "atom", "id": "a_layer"}}),
            ),
        );
        let result = fold(&atoms);
        assert_eq!(
            result.warning_count(WarningKind::DeclareHeadOutsideFormula),
            1
        );
    }

    #[test]
    fn reverting_mask_creation_cascades_to_dependent_layer_property() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateMask,
                "a_mask",
                json!({"mask_id": "mask_1", "shape": {"kind": "rect"}}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::SetProperty,
                "a_bind_mask",
                json!({"layer_id": "layer_1", "key": "mask_id", "value": "mask_1"}),
            ),
        );
        let bound = fold(&atoms);
        assert_eq!(
            bound.state.layers["layer_1"].mask_id.as_deref(),
            Some("mask_1")
        );
        assert!(bound.state.is_consistent());

        push(
            &mut atoms,
            atom(AtomKind::Revert, "a_del_mask", json!({"target": "a_mask"})),
        );
        let result = fold(&atoms);
        assert!(result.is_suppressed("a_mask"));
        assert_eq!(result.warning_count(WarningKind::CascadeInvalidation), 1);
        assert!(result.state.layers["layer_1"].mask_id.is_none());
        assert!(
            result.state.is_consistent(),
            "{:?}",
            result.state.violations()
        );
    }

    #[test]
    fn object_with_style_reference_keeps_no_orphans() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateStyle,
                "a_style",
                json!({"style_id": "style_1", "name": "ink"}),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::DrawStroke,
                "a_stroke",
                json!({
                    "object_id": "obj_styled",
                    "layer_id": "layer_1",
                    "style_id": "style_1",
                    "data": {"points": [[0, 0], [1, 1]]},
                }),
            ),
        );
        let styled = fold(&atoms);
        assert_eq!(
            styled.state.objects["obj_styled"].style.as_deref(),
            Some("style_1")
        );
        assert!(styled.state.is_consistent());

        push(
            &mut atoms,
            atom(
                AtomKind::Revert,
                "a_del_style",
                json!({"target": "a_style"}),
            ),
        );
        let result = fold(&atoms);
        assert!(result.is_suppressed("a_style"));
        assert_eq!(
            result.warning_count(WarningKind::CascadeInvalidation),
            1,
            "依赖失效风格的笔触级联失效（跳过而非产生孤儿引用）"
        );
        assert!(!result.state.objects.contains_key("obj_styled"));
        assert!(
            result.state.is_consistent(),
            "{:?}",
            result.state.violations()
        );
    }

    #[test]
    fn base_state_is_preserved_and_warnings_are_empty_for_empty_slice() {
        let base = fold(&chain()).state;
        let result = fold_atoms(base.clone(), &[]);
        assert_eq!(result.state, base);
        assert!(result.warnings.is_empty());
        assert!(result.applied.is_empty());
    }

    #[test]
    fn bake_document_replaces_each_layer_and_revert_restores() {
        let h1 = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
        let h2 = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
        let mut atoms: Vec<Atom> = Vec::new();
        let mut doc = Atom::new(
            AtomKind::CreateDocument,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"doc_id": "d1", "width": 16, "height": 16}),
        );
        doc.id = "a_doc".to_owned();
        doc.seq = 1;
        atoms.push(doc);
        for (lid, seq) in [("L1", 2), ("L2", 3)] {
            let mut layer = Atom::new(
                AtomKind::CreateLayer,
                "a".to_owned(),
                "s".to_owned(),
                serde_json::json!({"layer_id": lid, "name": lid}),
            );
            layer.id = format!("a_layer_{lid}");
            layer.seq = seq;
            atoms.push(layer);
        }
        for (oid, lid, seq) in [("o1", "L1", 4), ("o2", "L1", 5), ("o3", "L2", 6)] {
            let mut stroke = Atom::new(
                AtomKind::DrawStroke,
                "a".to_owned(),
                "s".to_owned(),
                serde_json::json!({"object_id": oid, "layer_id": lid}),
            );
            stroke.id = format!("a_{oid}");
            stroke.seq = seq;
            atoms.push(stroke);
        }
        let mut doc_atom = Atom::new(
            AtomKind::BakeDocument,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"document_up_to_seq": 6, "layers": [
                {"layer_id": "L1", "up_to_seq": 6, "blob_hash": h1, "flatten_mask": false},
                {"layer_id": "L2", "up_to_seq": 6, "blob_hash": h2, "flatten_mask": false},
            ]}),
        );
        doc_atom.id = "a_docbake".to_owned();
        doc_atom.seq = 7;
        atoms.push(doc_atom);
        let result = fold_atoms(DocumentState::default(), &atoms);
        for (lid, h) in [("L1", h1), ("L2", h2)] {
            let objs = result.state.objects_in_layer(lid);
            assert_eq!(objs.len(), 1, "压平后 {lid} 层内只剩单个基底对象");
            assert_eq!(objs[0].id, format!("baked:{lid}"));
            assert_eq!(
                objs[0].data.get("blob_hash").and_then(|v| v.as_str()),
                Some(h)
            );
            assert_eq!(
                objs[0]
                    .data
                    .get("source_up_to_seq")
                    .and_then(|v| v.as_u64()),
                Some(6)
            );
        }
        assert!(!result.applied.contains(&"a_o1".to_owned()));
        assert!(result.applied.contains(&"a_docbake".to_owned()));
        let mut atoms2 = atoms.clone();
        let mut revert = Atom::new(
            AtomKind::Revert,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"target": "a_docbake"}),
        );
        revert.id = "a_revert".to_owned();
        revert.seq = 8;
        atoms2.push(revert);
        let result2 = fold_atoms(DocumentState::default(), &atoms2);
        assert_eq!(result2.state.objects_in_layer("L1").len(), 2);
        assert_eq!(result2.state.objects_in_layer("L2").len(), 1);
    }

    #[test]
    fn bake_document_flatten_mask_consumes_mask_id() {
        let mut state = bake_fixture_state();
        state.layers.get_mut("L1").expect("夹具层 L1 存在").mask_id = Some("m1".to_owned());
        let mut flat = Atom::new(
            AtomKind::BakeDocument,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"document_up_to_seq": 4, "layers": [
                {"layer_id": "L1", "up_to_seq": 4, "blob_hash": "sha256:3333333333333333333333333333333333333333333333333333333333333333", "flatten_mask": true},
            ]}),
        );
        flat.id = "a_flat".to_owned();
        flat.seq = 5;
        apply(&mut state, &flat).unwrap();
        assert_eq!(
            state.layers.get("L1").and_then(|l| l.mask_id.clone()),
            None,
            "flatten_mask=true 时折叠期消费掩膜（清 mask_id），否则合成再乘一次"
        );
        assert_eq!(state.objects_in_layer("L1").len(), 1);
        let mut state2 = bake_fixture_state();
        state2.layers.get_mut("L1").expect("夹具层 L1 存在").mask_id = Some("m1".to_owned());
        let mut noflat = Atom::new(
            AtomKind::BakeDocument,
            "a".to_owned(),
            "s".to_owned(),
            serde_json::json!({"document_up_to_seq": 4, "layers": [
                {"layer_id": "L1", "up_to_seq": 4, "blob_hash": "sha256:3333333333333333333333333333333333333333333333333333333333333333", "flatten_mask": false},
            ]}),
        );
        noflat.id = "a_noflat".to_owned();
        noflat.seq = 5;
        apply(&mut state2, &noflat).unwrap();
        assert_eq!(
            state2.layers.get("L1").and_then(|l| l.mask_id.clone()),
            Some("m1".to_owned())
        );
    }

    /// 几何原子载荷：`affine: {matrix, pivot}` + 新尺寸。
    fn geometry_atom(
        kind: AtomKind,
        id: &str,
        matrix: [f64; 6],
        pivot: [f64; 2],
        w: u32,
        h: u32,
    ) -> Atom {
        atom(
            kind,
            id,
            json!({
                "affine": { "matrix": matrix, "pivot": pivot },
                "new_width": w,
                "new_height": h,
            }),
        )
    }

    /// 撤销往返的比较口径：只比内容字段（head_seq/head_atom 本来就会变）。
    fn content_of(state: &DocumentState) -> Value {
        let objects: Vec<Value> = state
            .objects
            .values()
            .map(|object| {
                json!({
                    "id": object.id,
                    "deleted": object.is_deleted(),
                    "matrix": object.transform.matrix,
                    "pivot": object.transform.pivot,
                })
            })
            .collect();
        let selections: Vec<Value> = state
            .selections
            .values()
            .map(|selection| {
                json!({
                    "id": selection.id,
                    "shape": selection.shape,
                    "patches": selection.patches.iter().map(|patch| patch.bbox).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({
            "width": state.width,
            "height": state.height,
            "anchors": state.anchors,
            "objects": objects,
            "selections": selections,
        })
    }

    #[test]
    fn geometry_scale_composes_object_transform_about_anchor() {
        let mut atoms = chain();
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::ScaleCanvas,
                "a_scale",
                [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                [50.0, 25.0],
                200,
                100,
            ),
        );
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!(result.state.width, 200);
        assert_eq!(result.state.height, 100);
        let object = &result.state.objects["obj_1"];
        assert_eq!(object.transform.matrix, [2.0, 0.0, 0.0, 2.0, -50.0, -25.0]);
        assert_eq!(object.transform.pivot, [0.0, 0.0]);
    }

    #[test]
    fn geometry_crop_translates_content_and_selection_and_patches() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateSelection,
                "a_sel",
                json!({
                    "selection_id": "sel_1",
                    "shape": { "kind": "rect", "x": 20, "y": 30, "w": 10, "h": 10 },
                    "patches": [{
                        "bbox": [15, 25, 5, 5],
                        "target_u8": 255,
                        "op": "replace_all",
                        "blob": "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                    }],
                }),
            ),
        );
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::CropCanvas,
                "a_crop",
                [1.0, 0.0, 0.0, 1.0, -10.0, -20.0],
                [0.0, 0.0],
                80,
                30,
            ),
        );
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!((result.state.width, result.state.height), (80, 30));
        assert_eq!(
            result.state.objects["obj_1"].transform.matrix,
            [1.0, 0.0, 0.0, 1.0, -10.0, -20.0]
        );
        assert_eq!(
            result.state.selections["sel_1"].shape,
            json!({ "kind": "rect", "x": 10.0, "y": 10.0, "w": 10.0, "h": 10.0 })
        );
        assert_eq!(
            result.state.selections["sel_1"].patches[0].bbox,
            [5, 5, 5, 5]
        );
    }

    #[test]
    fn geometry_rotate_90_swaps_canvas_and_composes_rotation() {
        let mut atoms = chain();
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::RotateCanvas,
                "a_rot",
                [0.0, 1.0, -1.0, 0.0, 0.0, 0.0],
                [50.0, 25.0],
                50,
                100,
            ),
        );
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!((result.state.width, result.state.height), (50, 100));
        assert_eq!(
            result.state.objects["obj_1"].transform.matrix,
            [0.0, 1.0, -1.0, 0.0, 75.0, -25.0]
        );
    }

    #[test]
    fn geometry_flip_mirrors_about_anchor() {
        let mut atoms = chain();
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::FlipCanvas,
                "a_flip",
                [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                [50.0, 25.0],
                100,
                50,
            ),
        );
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!((result.state.width, result.state.height), (100, 50));
        assert_eq!(
            result.state.objects["obj_1"].transform.matrix,
            [-1.0, 0.0, 0.0, 1.0, 100.0, 0.0]
        );
    }

    #[test]
    fn geometry_resize_bounds_changes_size_only() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateSelection,
                "a_sel",
                json!({
                    "selection_id": "sel_1",
                    "shape": { "kind": "rect", "x": 20, "y": 30, "w": 10, "h": 10 },
                }),
            ),
        );
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::ResizeCanvasBounds,
                "a_resize",
                [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0],
                300,
                200,
            ),
        );
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!((result.state.width, result.state.height), (300, 200));
        assert_eq!(
            result.state.objects["obj_1"].transform.matrix,
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
        );
        assert_eq!(
            result.state.selections["sel_1"].shape,
            json!({ "kind": "rect", "x": 20, "y": 30, "w": 10, "h": 10 })
        );
    }

    /// **几何原子的新尺寸不许按 `u32` 回绕**（第 1440 轮 `create_document` 同类缺陷的几何版）。
    #[test]
    fn geometry_new_size_beyond_u32_is_rejected_not_wrapped() {
        let mut atoms = chain();
        let bad = atom(
            AtomKind::ResizeCanvasBounds,
            "a_resize_wrap",
            json!({
                "affine": {"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "pivot": [0.0, 0.0]},
                "new_width": 4294967297u64,
                "new_height": 4294967297u64,
            }),
        );
        let before = fold(&atoms);
        assert!(before.is_clean(), "{:?}", before.warnings);
        assert_eq!((before.state.width, before.state.height), (100, 50));
        assert!(
            precondition(&before.state, &bad).is_err(),
            "2^32+1 必须在门禁阶段被拒绝（否则会被截断成 1×1）"
        );
        push(&mut atoms, bad);
        let after = fold(&atoms);
        assert_eq!(
            (after.state.width, after.state.height),
            (100, 50),
            "溢出的尺寸原子不许把画布悄悄改成 1×1"
        );
        assert!(
            !after.warnings.is_empty(),
            "被拒绝的原子必须留下警告，而不是静默改状态"
        );
    }

    #[test]
    fn geometry_anchors_move_with_content_and_pivot_anchor_stays() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::SetAnchor,
                "a_anchor",
                json!({ "name": "a1", "x": 20, "y": 30 }),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::SetAnchor,
                "a_anchor_pivot",
                json!({ "name": "pivot", "x": 50, "y": 25 }),
            ),
        );
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::ScaleCanvas,
                "a_scale",
                [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                [50.0, 25.0],
                200,
                100,
            ),
        );
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!(result.state.anchors["pivot"].x, 50.0);
        assert_eq!(result.state.anchors["pivot"].y, 25.0);
        assert_eq!(result.state.anchors["a1"].x, -10.0);
        assert_eq!(result.state.anchors["a1"].y, 35.0);
    }

    #[test]
    fn geometry_skips_deleted_instance_and_group_objects() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                "a_inst",
                json!({
                    "object_id": "inst_1",
                    "layer_id": "layer_1",
                    "type": "instance",
                    "data": { "master_ref": { "object_id": "obj_1" } },
                }),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateObject,
                "a_group",
                json!({ "object_id": "grp_1", "layer_id": "layer_1", "type": "group" }),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::Tombstone,
                "a_del",
                json!({ "object_id": "obj_1" }),
            ),
        );
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::ScaleCanvas,
                "a_scale",
                [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                [50.0, 25.0],
                200,
                100,
            ),
        );
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!(
            result.state.objects["inst_1"].transform.matrix,
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
        );
        assert_eq!(
            result.state.objects["grp_1"].transform.matrix,
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
        );
        assert!(result.state.objects["obj_1"].is_deleted());
        assert_eq!(
            result.state.objects["obj_1"].transform.matrix,
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
        );
    }

    #[test]
    fn geometry_missing_mask_patches_is_an_observable_error_not_silent() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateSelection,
                "a_sel",
                json!({
                    "selection_id": "sel_1",
                    "shape": { "kind": "rect", "x": 0, "y": 0, "w": 10, "h": 10 },
                    "patches": [{
                        "bbox": [0, 0, 10, 10],
                        "target_u8": 255,
                        "op": "replace_all",
                        "blob": "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                    }],
                }),
            ),
        );
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::ScaleCanvas,
                "a_scale",
                [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                [50.0, 25.0],
                200,
                100,
            ),
        );
        let result = fold(&atoms);
        assert!(
            !result.warnings.is_empty(),
            "必须留可观测信号，不能静默接受"
        );
        assert_eq!((result.state.width, result.state.height), (100, 50));
        assert_eq!(
            result.state.objects["obj_1"].transform.matrix,
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
        );
    }

    #[test]
    fn geometry_mask_patches_payload_replaces_patches() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateSelection,
                "a_sel",
                json!({
                    "selection_id": "sel_1",
                    "shape": { "kind": "rect", "x": 0, "y": 0, "w": 10, "h": 10 },
                    "patches": [{
                        "bbox": [0, 0, 10, 10],
                        "target_u8": 255,
                        "op": "replace_all",
                        "blob": "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                    }],
                }),
            ),
        );
        let mut scale = geometry_atom(
            AtomKind::ScaleCanvas,
            "a_scale",
            [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            [50.0, 25.0],
            200,
            100,
        );
        scale.payload["mask_patches"] = json!({
            "sel_1": [{
                "bbox": [0, 0, 20, 20],
                "target_u8": 255,
                "op": "replace_all",
                "blob": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
            }],
        });
        push(&mut atoms, scale);
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!(result.state.selections["sel_1"].patches.len(), 1);
        assert_eq!(
            result.state.selections["sel_1"].patches[0].bbox,
            [0, 0, 20, 20]
        );
    }

    #[test]
    fn geometry_unknown_selection_shape_is_left_unchanged() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::CreateSelection,
                "a_sel",
                json!({
                    "selection_id": "sel_1",
                    "shape": { "kind": "weird", "data": [1, 2, 3] },
                }),
            ),
        );
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::ScaleCanvas,
                "a_scale",
                [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                [50.0, 25.0],
                200,
                100,
            ),
        );
        let result = fold(&atoms);
        assert!(result.is_clean(), "{:?}", result.warnings);
        assert_eq!(
            result.state.selections["sel_1"].shape,
            json!({ "kind": "weird", "data": [1, 2, 3] })
        );
    }

    #[test]
    fn geometry_undo_by_exclusion_restores_content() {
        let mut atoms = chain();
        push(
            &mut atoms,
            atom(
                AtomKind::SetAnchor,
                "a_anchor",
                json!({ "name": "a1", "x": 20, "y": 30 }),
            ),
        );
        push(
            &mut atoms,
            atom(
                AtomKind::CreateSelection,
                "a_sel",
                json!({
                    "selection_id": "sel_1",
                    "shape": { "kind": "rect", "x": 20, "y": 30, "w": 10, "h": 10 },
                }),
            ),
        );
        let base = fold(&atoms).state;
        push(
            &mut atoms,
            geometry_atom(
                AtomKind::ScaleCanvas,
                "a_scale",
                [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                [50.0, 25.0],
                200,
                100,
            ),
        );
        let moved = fold(&atoms).state;
        assert_eq!((moved.width, moved.height), (200, 100));
        atoms.pop();
        let restored = fold(&atoms).state;
        assert_eq!(content_of(&restored), content_of(&base));
    }

    #[test]
    fn geometry_old_log_serializes_without_new_keys() {
        let state = fold(&chain()).state;
        let value = serde_json::to_value(&state).expect("状态可序列化");
        assert!(
            value.get("anchors").is_none(),
            "空 anchors 表不应写出键：{}",
            value
        );
        let object = &value["objects"]["obj_1"];
        assert_eq!(
            object["transform"]["matrix"],
            json!([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
        );
    }
}
