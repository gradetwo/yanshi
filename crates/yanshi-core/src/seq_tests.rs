use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{generate, ScenarioConfig};
    use serde_json::Value;

    fn atom(kind: AtomKind, id: &str, payload: Value) -> Atom {
        Atom::new(kind, "human:1", "session:a", payload).with_id(id)
    }

    fn push(log: &mut AtomLog, atom: Atom) -> Seq {
        log.append(atom).unwrap().seq()
    }

    fn chain() -> AtomLog {
        let mut log = AtomLog::new();
        push(
            &mut log,
            atom(
                AtomKind::CreateDocument,
                "a_doc",
                json!({"doc_id": "doc_1", "width": 100, "height": 50}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateLayer,
                "a_layer",
                json!({"layer_id": "layer_1"}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj",
                json!({"object_id": "obj_1", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        log
    }

    #[test]
    fn state_at_cache_discard_from_drops_stale_resume_points() {
        let log = chain();
        let mut cache = StateAtCache::new();
        for n in 1..=3 {
            state_at(&log, n, &mut cache).unwrap();
        }
        assert_eq!(cache.get(2).map(|state| state.seq), Some(2));
        cache.discard_from(2);
        assert!(cache.get(1).is_some(), "seq < from 的条目必须保留");
        assert!(cache.get(2).is_none(), "seq ≥ from 的条目必须作废");
        assert!(cache.get(3).is_none());
        state_at(&log, 3, &mut cache).unwrap();
        assert_eq!(cache.get(3).map(|state| state.seq), Some(3));
        assert!(cache.newest_before(3, 0).is_some());
        assert!(cache.newest_before(1, 0).is_none());
    }

    /// `fold_append` 与通用折叠等价；`Revert` 回落且基座原样奉还；追加超前后的通用折叠
    #[test]
    fn fold_append_matches_fold_and_revert_falls_back() {
        let mut log = AtomLog::new();
        push(
            &mut log,
            atom(
                AtomKind::CreateDocument,
                "a_doc",
                json!({"doc_id": "doc_1", "width": 100, "height": 50}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateLayer,
                "a_layer",
                json!({"layer_id": "layer_1"}),
            ),
        );
        for i in 0..8 {
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_obj_{i}"),
                    json!({"object_id": format!("obj_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
        }
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super_3",
                json!({"object_id": "obj_3", "data": {"v": 2}}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::Tombstone,
                "a_tomb_5",
                json!({"object_id": "obj_5"}),
            ),
        );
        let mut folder = IncrementalFolder::new();
        let mut state = DocumentState::empty();
        let mut appended: Option<StateAt> = None;
        for atom_in_log in log.atoms() {
            let next = match folder.fold_append(state, atom_in_log) {
                FoldAppend::Applied(next) => next,
                FoldAppend::NotApplicable(_) => panic!(
                    "plain 原子必须走追加路径：kind={:?} seq={}",
                    atom_in_log.kind, atom_in_log.seq
                ),
            };
            state = next.state.clone();
            appended = Some(next);
        }
        let reference = FoldEngine::new().fold(&log).unwrap();
        assert_eq!(
            appended.unwrap(),
            reference,
            "追加路径终态须与完整求值逐字段一致"
        );
        let revert = atom(AtomKind::Revert, "a_rev_1", json!({"target": "a_obj_1"}));
        let before = state.clone();
        match folder.fold_append(state, &revert) {
            FoldAppend::NotApplicable(back) => {
                assert_eq!(back, before, "回落时基座必须原样奉还")
            }
            FoldAppend::Applied(_) => panic!("Revert 必须回落通用折叠"),
        }
        let mut folder2 = IncrementalFolder::new();
        let head_before = folder2.fold_head(&log).unwrap();
        assert_eq!(head_before.state, reference.state);
        let full_before = folder2.full_steps();
        let mut state2 = head_before.state.clone();
        for i in 8..10 {
            let seq = push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_obj_{i}"),
                    json!({"object_id": format!("obj_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
            let added = log.by_seq(seq).unwrap().clone();
            state2 = match folder2.fold_append(state2, &added) {
                FoldAppend::Applied(next) => next.state,
                FoldAppend::NotApplicable(_) => panic!("plain 原子必须走追加路径"),
            };
        }
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_2", json!({"target": "a_obj_1"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj_10",
                json!({"object_id": "obj_10", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        let via_folder = folder2.fold_head(&log).unwrap();
        let via_engine = FoldEngine::new().fold(&log).unwrap();
        assert_eq!(
            via_folder.state, via_engine.state,
            "追加超前后的通用折叠终态须与完整求值一致"
        );
        assert_eq!(via_folder.seq, via_engine.seq);
        assert!(
            folder2.full_steps() > full_before,
            "守卫必须回落完整求值，不得从陈旧 last 快推"
        );
    }

    /// `state@seq` 的结果**不得依赖缓存里恰好有什么**（缓存是旁路，不是语义）。
    #[test]
    fn state_at_is_independent_of_cache_contents() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj3",
                json!({"object_id": "obj_3", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_early", json!({"target": "a_obj2"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj4",
                json!({"object_id": "obj_4", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        let engine = FoldEngine::new();
        push(
            &mut log,
            engine
                .revert_to_atom("human:1", "session:a", "a_obj4")
                .with_id("a_head1"),
        );
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super4",
                json!({"object_id": "obj_4", "data": {"v": 2}}),
            ),
        );
        push(
            &mut log,
            engine
                .revert_to_atom("human:1", "session:a", "a_super4")
                .with_id("a_head2"),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj5",
                json!({"object_id": "obj_5", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_outer", json!({"target": "a_obj5"})),
        );
        let head = log.head_seq();
        assert!(head > 10);

        let fresh = state_at(&log, head, &mut StateAtCache::new()).unwrap();
        assert!(fresh.origin_seq > 0, "这条日志应当有 declare_head 跳变");
        assert_eq!(fresh.suppressed.len(), 2, "尾巴一条 + 最外层一条");

        let mut primed = StateAtCache::new();
        let _ = state_at(&log, head - 1, &mut primed).unwrap();
        let after_prime = state_at(&log, head, &mut primed).unwrap();
        assert!(
            after_prime == fresh,
            "缓存内容改变了 state@seq 的结果：origin {} vs {}，suppressed {} vs {}",
            after_prime.origin_seq,
            fresh.origin_seq,
            after_prime.suppressed.len(),
            fresh.suppressed.len()
        );

        for order in [false, true] {
            let mut cache = StateAtCache::new();
            let ns: Vec<Seq> = if order {
                (1..head).rev().collect()
            } else {
                (1..head).collect()
            };
            for n in ns {
                let _ = state_at(&log, n, &mut cache).unwrap();
            }
            assert!(
                state_at(&log, head, &mut cache).unwrap() == fresh,
                "按 {} 序预热后结果变了",
                if order { "反" } else { "正" }
            );
        }
    }

    #[test]
    fn state_at_head_equals_full_fold() {
        let log = chain();
        let mut cache = StateAtCache::new();
        let at_head = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(at_head.origin_seq, 0);
        assert_eq!(at_head.state.head_seq, 3);
        assert_eq!(at_head.state.doc_id.as_deref(), Some("doc_1"));
        assert!(at_head.state.is_consistent());
    }

    #[test]
    fn state_at_is_stable_and_cached() {
        let log = chain();
        let mut cache = StateAtCache::new();
        let first = state_at(&log, 2, &mut cache).unwrap();
        assert_eq!(first.state.objects.len(), 0);
        assert_eq!(first.state.layers.len(), 2);
        let second = state_at(&log, 2, &mut cache).unwrap();
        assert_eq!(first, second);
        assert_eq!(cache.hits(), 1);
        assert_eq!(cache.misses(), 1);
    }

    #[test]
    fn time_travel_before_and_after_an_edit() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        let mut cache = StateAtCache::new();
        let at_3 = state_at(&log, 3, &mut cache).unwrap();
        let at_4 = state_at(&log, 4, &mut cache).unwrap();
        assert_eq!(at_3.state.objects["obj_1"].versions, vec!["a_obj"]);
        assert_eq!(
            at_4.state.objects["obj_1"].versions,
            vec!["a_obj", "a_super"]
        );
        assert_eq!(at_4.state.head_seq, 4);
    }

    #[test]
    fn declare_head_jumps_the_evaluation_origin() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        let head_atom = Atom::new(
            AtomKind::DeclareHead,
            "human:1",
            "session:a",
            json!({"base": {"type": "atom", "id": "a_layer"}, "reason": "revert_to"}),
        )
        .with_id("a_head");
        push(&mut log, head_atom);
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "shape"}),
            ),
        );

        let mut cache = StateAtCache::new();
        let head = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(head.origin_seq, 5, "declare_head 原子自身位于 seq 5");
        assert_eq!(
            head.state.declare_head.as_ref().map(|h| h.seq),
            Some(5),
            "求值起点跳到 declare_head"
        );
        assert!(head.state.objects.contains_key("obj_2"));
        assert!(
            !head.state.objects.contains_key("obj_1"),
            "declare_head 之前的对象不在跳变后的状态里"
        );
        assert!(head.state.is_consistent());

        let before = state_at(&log, 3, &mut cache).unwrap();
        assert!(before.state.objects.contains_key("obj_1"));
        assert_eq!(before.origin_seq, 0);
    }

    #[test]
    fn checkpoint_restore_jumps_to_anchor_seq() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::CreateCheckpoint,
                "a_ckpt",
                json!({"checkpoint_id": "ckpt_1", "name": "v1", "anchor_seq": 3}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Tombstone, "a_del", json!({"object_id": "obj_1"})),
        );
        assert_eq!(checkpoint_anchor_seq(&log, "ckpt_1", 5), Some(3));

        let engine = FoldEngine::new();
        let restore = engine
            .restore_checkpoint_atom("human:1", "session:a", "ckpt_1")
            .with_id("a_restore");
        push(&mut log, restore);

        let mut cache = StateAtCache::new();
        let head = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(head.origin_seq, 6);
        assert!(
            head.state.objects["obj_1"].is_alive(),
            "恢复到检查点锚定时刻，删除不再生效"
        );
        assert!(head.state.checkpoints.is_empty());
        assert_eq!(checkpoint_anchor_seq(&log, "ckpt_1", head.seq), Some(3));
    }

    #[test]
    fn incremental_fold_converges_with_full_fold() {
        let mut log = chain();
        let mut folder = IncrementalFolder::new();
        let step1 = folder.fold_head(&log).unwrap();
        assert_eq!(folder.incremental_steps(), 0);
        assert_eq!(folder.full_steps(), 1);

        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        let step2 = folder.fold_head(&log).unwrap();
        push(
            &mut log,
            atom(AtomKind::Tombstone, "a_del", json!({"object_id": "obj_1"})),
        );
        let step3 = folder.fold_head(&log).unwrap();
        assert!(folder.incremental_steps() >= 2, "新增原子走增量前推");

        let mut cache = StateAtCache::new();
        let full = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(step1.state.head_seq, 3);
        assert_eq!(step2.state.head_seq, 4);
        assert_eq!(step3.state, full.state, "增量折叠必须与完整折叠收敛");
        assert!(full.state.is_consistent());
    }

    #[test]
    fn incremental_fold_falls_back_on_declare_head() {
        let mut log = chain();
        let mut folder = IncrementalFolder::new();
        folder.fold_head(&log).unwrap();
        let engine = FoldEngine::new();
        let head = engine
            .revert_to_atom("human:1", "session:a", "a_layer")
            .with_id("a_head");
        push(&mut log, head);
        let after = folder.fold_head(&log).unwrap();
        let mut cache = StateAtCache::new();
        let full = state_at(&log, log.head_seq(), &mut cache).unwrap();
        assert_eq!(after.state, full.state);
        assert_eq!(after.origin_seq, 4);
        assert!(folder.full_steps() >= 2, "declare_head 触发完整求值");
    }

    #[test]
    fn cross_origin_revert_is_rejected_at_commit() {
        let mut log = chain();
        let engine = FoldEngine::new();
        let head = engine
            .revert_to_atom("human:1", "session:a", "a_layer")
            .with_id("a_head");
        push(&mut log, head);
        let mut cache = StateAtCache::new();
        let state = state_at(&log, log.head_seq(), &mut cache).unwrap().state;
        assert_eq!(state.eval_origin_seq(), 4);

        let none = |_: &crate::atom::BlobHash| false;
        let ctx = crate::log::CommitContext::new(&state, &none, "human:1", "session:a");
        let revert_old = atom(AtomKind::Revert, "a_rev_old", json!({"target": "a_obj"}));
        let error = log.append_validated(revert_old, &ctx).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);

        let revert_new = atom(AtomKind::Revert, "a_rev_new", json!({"target": "a_head"}));
        assert_eq!(
            log.append_validated(revert_new, &ctx).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    /// 一段"真实形状"的历史：`objects` 个对象，外加若干指向旧原子的撤销。
    fn history_with_reverts(objects: usize) -> AtomLog {
        let mut log = chain();
        let mut created: Vec<String> = Vec::new();
        for i in 0..objects {
            let id = format!("a_obj_{i}");
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &id,
                    json!({"object_id": format!("obj_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
            created.push(id);
            if i >= 8 && i % 8 == 0 {
                let target = created[created.len() - 3].clone();
                push(
                    &mut log,
                    atom(
                        AtomKind::Revert,
                        &format!("a_rev_{i}"),
                        json!({ "target": target }),
                    ),
                );
            }
        }
        log
    }

    /// **折叠警告滚动上限**（P-8）：警告向量只保留最近 [`MAX_FOLD_WARNINGS`] 条。
    #[test]
    fn fold_warnings_are_capped_to_the_most_recent() {
        let mut log = chain();
        let mut dup_seqs = Vec::new();
        for i in 0..200 {
            let seq = push(
                &mut log,
                atom(
                    AtomKind::CreateLayer,
                    &format!("a_dup_layer_{i}"),
                    json!({"layer_id": "layer_1"}),
                ),
            );
            dup_seqs.push(seq);
        }
        let engine = FoldEngine::new();
        let cold = engine.fold(&log).unwrap();
        assert_eq!(
            cold.warnings.len(),
            MAX_FOLD_WARNINGS,
            "200 条警告应截到上限 {} 条，实际 {} 条",
            MAX_FOLD_WARNINGS,
            cold.warnings.len()
        );
        assert_eq!(
            cold.warnings.first().map(|w| w.seq),
            Some(dup_seqs[72]),
            "上限应丢最旧的警告、留最近的"
        );
        assert_eq!(
            cold.warnings.last().map(|w| w.seq),
            Some(dup_seqs[199]),
            "上限应留住最新一条警告"
        );
        let mut folder = IncrementalFolder::new();
        let incremental = folder.fold_head(&log).unwrap();
        assert_eq!(
            incremental, cold,
            "增量折叠与完整求值在截断后仍须逐字段一致（state/suppressed/warnings）"
        );
        let seq201 = push(
            &mut log,
            atom(
                AtomKind::CreateLayer,
                "a_dup_layer_200",
                json!({"layer_id": "layer_1"}),
            ),
        );
        let cold2 = engine.fold(&log).unwrap();
        assert_eq!(cold2.warnings.len(), MAX_FOLD_WARNINGS);
        assert_eq!(
            cold2.warnings.first().map(|w| w.seq),
            Some(dup_seqs[73]),
            "追加一笔后窗口应向前滚一格"
        );
        assert_eq!(
            cold2.warnings.last().map(|w| w.seq),
            Some(seq201),
            "追加一笔后最新警告应是新原子那条"
        );
        let incremental2 = folder.fold_head(&log).unwrap();
        assert_eq!(incremental2, cold2, "滚动后两边仍须逐字段一致");
    }

    /// **判据（可红 ✓）**：日志里含 `revert`，在它上面继续追加提交（尤其是继续撤销旧原子）
    #[test]
    fn appending_reverts_never_falls_back_to_a_full_replay() {
        let mut log = history_with_reverts(120);
        let mut folder = IncrementalFolder::new();
        folder.fold_head(&log).unwrap();
        assert_eq!(folder.full_steps(), 1, "打开只应完整求值一次");
        let base_incremental = folder.incremental_steps();
        let suppressed = EffectiveActions::from_atoms(log.atoms())
            .suppressed()
            .clone();
        let targets: Vec<String> = log
            .iter()
            .rev()
            .filter(|a| a.kind == AtomKind::CreateObject && !suppressed.contains(&a.id))
            .take(9)
            .map(|a| a.id.clone())
            .collect();
        assert_eq!(targets.len(), 9);

        let mut reverts = 0usize;
        for (i, target) in targets.iter().enumerate() {
            push(
                &mut log,
                atom(
                    AtomKind::Revert,
                    &format!("a_late_revert_{i}"),
                    json!({ "target": target }),
                ),
            );
            reverts += 1;
            let incremental = folder.fold_head(&log).unwrap();
            let full = state_at(&log, log.head_seq(), &mut StateAtCache::new()).unwrap();
            assert!(
                incremental == full,
                "第 {i} 次撤销后必须与完整求值逐字段一致（state/suppressed/warnings）"
            );
        }

        assert_eq!(
            folder.full_steps(),
            1,
            "撤销旧原子不得退回完整求值（判定条件被改回去这里就会变红）"
        );
        assert_eq!(folder.incremental_steps(), base_incremental + reverts);
        assert_eq!(
            folder.rebase_steps(),
            reverts,
            "撤销旧原子走的是『从还原点续折』这一支"
        );
    }

    /// 等效性：交错的 `revert` / `reapply` / 撤销-撤销 下，**每一个前缀**的增量结果都必须
    #[test]
    fn incremental_fold_equals_full_replay_across_reverts() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj_a",
                json!({"object_id": "obj_a", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_a1", json!({"target": "a_obj_a"})),
        );
        push(
            &mut log,
            atom(AtomKind::Reapply, "a_re_a1", json!({"target": "a_obj_a"})),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_a2", json!({"target": "a_obj_a"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj_b",
                json!({"object_id": "obj_b", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super_b",
                json!({"object_id": "obj_b", "data": {"v": 2}}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_b", json!({"target": "a_super_b"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::Revert,
                "a_rev_a1_again",
                json!({"target": "a_rev_a1"}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj_c",
                json!({"object_id": "obj_c", "layer_id": "layer_1", "type": "shape"}),
            ),
        );
        push(
            &mut log,
            atom(AtomKind::Reapply, "a_re_c", json!({"target": "a_obj_c"})),
        );
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super_a",
                json!({"object_id": "obj_a", "data": {"v": 3}}),
            ),
        );
        push(
            &mut log,
            atom(
                AtomKind::Revert,
                "a_rev_super_a",
                json!({"target": "a_super_a"}),
            ),
        );

        let mut folder = IncrementalFolder::new();
        let mut chunks = 0usize;
        for upto in 1..=log.head_seq() {
            let incremental = folder.fold(&log, upto).unwrap();
            let full = state_at(&log, upto, &mut StateAtCache::new()).unwrap();
            assert!(
                incremental == full,
                "seq {upto} 处增量折叠与完整求值分歧（state/suppressed/warnings）"
            );
            chunks += 1;
        }
        assert_eq!(chunks as u64, log.head_seq());
        let head = folder.fold_head(&log).unwrap();
        assert_eq!(
            head,
            state_at(&log, log.head_seq(), &mut StateAtCache::new()).unwrap()
        );
    }

    /// 还原点在"撤销状态变化"之后必须作废：否则会拿一份**陈旧**的完整状态当续折起点。
    #[test]
    fn stale_resume_points_are_dropped_when_a_revert_lands() {
        let mut log = chain();
        let mut folder = IncrementalFolder::new();
        folder.fold_head(&log).unwrap();
        for i in 0..80 {
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_fill_{i}"),
                    json!({"object_id": format!("obj_fill_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
            folder.fold_head(&log).unwrap();
        }
        let doc_id = log.by_seq(1).unwrap().id.clone();
        push(
            &mut log,
            atom(AtomKind::Revert, "a_rev_doc", json!({ "target": doc_id })),
        );
        let after_first = folder.fold_head(&log).unwrap();
        assert!(
            after_first == state_at(&log, log.head_seq(), &mut StateAtCache::new()).unwrap(),
            "① 之后就必须与完整求值一致"
        );

        let middle = log
            .iter()
            .find(|a| a.kind == AtomKind::CreateObject && a.seq > 40)
            .expect("中间应有一个建对象原子")
            .id
            .clone();
        push(
            &mut log,
            atom(
                AtomKind::Revert,
                "a_rev_middle",
                json!({ "target": middle }),
            ),
        );
        let incremental = folder.fold_head(&log).unwrap();
        let full = state_at(&log, log.head_seq(), &mut StateAtCache::new()).unwrap();
        assert!(
            incremental == full,
            "陈旧还原点会让状态悄悄偏离完整求值：doc_id={:?}（应已被撤销）",
            incremental.state.doc_id
        );
        assert_eq!(
            incremental.state.doc_id, None,
            "① 撤销的 create_document 不能复活"
        );
    }

    /// **P0「状态丢失」判据**：在"检查点与撤销高度交错"的长日志上，**每一个前缀**的
    #[test]
    fn incremental_and_cold_replay_agree_at_every_seq_on_a_checkpoint_heavy_log() {
        let scenario = generate(&ScenarioConfig {
            seed: 0x9E37_79B9_7F4A_7C15,
            steps: 1200,
            blob_bytes: 0,
            snapshot_window: 0,
            revert_permille: 300,
            sampling_permille: 20,
            max_entities: 8,
        });
        let log = &scenario.log;
        let head = log.head_seq();

        let checkpoint_seqs: Vec<Seq> = log
            .iter()
            .filter(|a| a.kind == AtomKind::CreateCheckpoint)
            .map(|a| a.seq)
            .collect();
        let reverts: Vec<&Atom> = log.iter().filter(|a| a.kind == AtomKind::Revert).collect();
        let crossing = reverts
            .iter()
            .filter(|revert| {
                let Some(target_seq) = revert
                    .payload
                    .get("target")
                    .and_then(Value::as_str)
                    .and_then(|target| log.get(target))
                    .map(|target| target.seq)
                else {
                    return false;
                };
                checkpoint_seqs
                    .iter()
                    .any(|ckpt| *ckpt > target_seq && *ckpt < revert.seq)
            })
            .count();
        assert!(
            checkpoint_seqs.len() >= 5,
            "样例日志的检查点太少（{}）⇒ 覆盖不到交错",
            checkpoint_seqs.len()
        );
        assert!(
            reverts.len() >= 40,
            "样例日志的撤销太少（{}）⇒ 覆盖不到交错",
            reverts.len()
        );
        assert!(
            crossing >= 10,
            "跨检查点的撤销太少（{crossing}）⇒ 覆盖不到事故日志的结构"
        );
        eprintln!(
            "结构：atoms={head} checkpoints={} reverts={} crossing={}",
            checkpoint_seqs.len(),
            reverts.len(),
            crossing
        );

        let mut folder = IncrementalFolder::new();
        for n in 1..=head {
            let incremental = folder.fold(log, n).unwrap();
            let cold = state_at(log, n, &mut StateAtCache::new()).unwrap();
            assert!(
                incremental == cold,
                "seq {n} 处增量折叠与冷重放分歧：state={} suppressed={} warnings={}",
                incremental.state == cold.state,
                incremental.suppressed == cold.suppressed,
                incremental.warnings == cold.warnings
            );
        }

        let cold_head = state_at(log, head, &mut StateAtCache::new()).unwrap();
        assert_eq!(
            cold_head.state, scenario.final_state,
            "日志冷重放与提交路径的状态不一致 ⇒ 写下的东西重放不出来"
        );
        assert_eq!(
            folder.fold_head(log).unwrap(),
            cold_head,
            "head 处增量结果必须与冷重放逐字段一致"
        );
    }

    /// **期 B 判据 1**：`fold_from()`（调用方持有状态本体）逐条前推，
    #[test]
    fn fold_from_matches_full_replay_stepwise_with_reverts() {
        let log = history_with_reverts(120);
        let head = log.head_seq();
        let mut folder = IncrementalFolder::new();
        let mut doc_state = DocumentState::empty();
        let mut rebased = false;
        for n in 1..=head {
            let incremental = folder.fold_from(&log, &mut doc_state, n).unwrap();
            let cold = state_at(&log, n, &mut StateAtCache::new()).unwrap();
            assert!(
                incremental == cold,
                "seq {n} 处 fold_from 与冷重放分歧（state/suppressed/warnings）"
            );
            if folder.rebase_steps() > 0 {
                rebased = true;
            }
            doc_state = incremental.state;
        }
        assert!(
            rebased,
            "撤销旧原子应至少走一次续折，否则没测到 stride 还原点"
        );
        let cold_head = state_at(&log, head, &mut StateAtCache::new()).unwrap();
        assert_eq!(
            serde_json::to_vec(&doc_state).unwrap(),
            serde_json::to_vec(&cold_head.state).unwrap(),
            "终态序列化必须逐字节相同"
        );
    }

    /// **期 B 判据 2**：`fold_from()` 步只在步长点留状态本体。
    #[test]
    fn fold_from_retains_state_only_at_stride_points() {
        let mut log = chain();
        for i in 0..80 {
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_s_{i}"),
                    json!({"object_id": format!("obj_s_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
        }
        let head = log.head_seq();
        assert!(head >= 64, "日志要盖过两个步长点");
        let mut folder = IncrementalFolder::new();
        let mut doc_state = DocumentState::empty();
        for n in 1..=head {
            let incremental = folder.fold_from(&log, &mut doc_state, n).unwrap();
            let cold = state_at(&log, n, &mut StateAtCache::new()).unwrap();
            assert_eq!(incremental, cold, "seq {n} 处 fold_from 必须与冷重放一致");
            let tracked = folder.last.as_ref().expect("每步后跟踪头必须存在");
            assert!(
                tracked.state.is_none(),
                "seq {n} 处跟踪头不得保留状态本体（应由调用方持有）"
            );
            doc_state = incremental.state;
        }
        let stride_seqs: Vec<Seq> = folder.stride.iter().map(|(seq, _)| *seq).collect();
        assert!(
            stride_seqs.contains(&32),
            "步长点 32 必须有还原点，实际 stride={stride_seqs:?}"
        );
        assert!(
            stride_seqs.contains(&64),
            "步长点 64 必须有还原点，实际 stride={stride_seqs:?}"
        );
        assert!(
            !stride_seqs.contains(&33),
            "非步长点 33 不得有还原点，实际 stride={stride_seqs:?}"
        );
    }

    /// **期 B 判据 3**：交回的状态与跟踪头对不上时必须回完整求值、结果仍正确。
    #[test]
    fn fold_from_falls_back_when_base_seq_mismatches() {
        let mut log = chain();
        for i in 0..10 {
            push(
                &mut log,
                atom(
                    AtomKind::CreateObject,
                    &format!("a_m_{i}"),
                    json!({"object_id": format!("obj_m_{i}"), "layer_id": "layer_1", "type": "stroke"}),
                ),
            );
        }
        let mut folder = IncrementalFolder::new();
        let mut doc_state = DocumentState::empty();
        for n in 1..=log.head_seq() {
            let step = folder.fold_from(&log, &mut doc_state, n).unwrap();
            doc_state = step.state;
        }
        assert_eq!(folder.last.as_ref().unwrap().seq, 13);
        let mut early = IncrementalFolder::new();
        let mut early_state = DocumentState::empty();
        for n in 1..=5 {
            let step = early.fold_from(&log, &mut early_state, n).unwrap();
            early_state = step.state;
        }
        assert_eq!(early_state.head_seq, 5);
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_m_new",
                json!({"object_id": "obj_m_new", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        let head = log.head_seq();
        assert_eq!(head, 14);
        let mut wrong_base = early_state;
        let recovered = folder.fold_from(&log, &mut wrong_base, head).unwrap();
        let cold = state_at(&log, head, &mut StateAtCache::new()).unwrap();
        assert_eq!(
            recovered, cold,
            "守卫回退后的结果必须与冷重放一致（旧状态不得被当成 current）"
        );
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_m_new2",
                json!({"object_id": "obj_m_new2", "layer_id": "layer_1", "type": "stroke"}),
            ),
        );
        let head2 = log.head_seq();
        let mut doc_state2 = recovered.state;
        let next = folder.fold_from(&log, &mut doc_state2, head2).unwrap();
        assert_eq!(
            next,
            state_at(&log, head2, &mut StateAtCache::new()).unwrap(),
            "回退后下一笔必须能正常前推"
        );
    }

    /// **期 B 判据 4**：`fold_from()` 跨 `declare_head` 跳变仍与冷重放一致。
    #[test]
    fn fold_from_survives_declare_head_jump() {
        let mut log = chain();
        push(
            &mut log,
            atom(
                AtomKind::Supersede,
                "a_super",
                json!({"object_id": "obj_1", "data": {"v": 2}}),
            ),
        );
        let engine = FoldEngine::new();
        let head_atom = engine
            .revert_to_atom("human:1", "session:a", "a_layer")
            .with_id("a_head");
        push(&mut log, head_atom);
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "shape"}),
            ),
        );
        let head = log.head_seq();
        let mut folder = IncrementalFolder::new();
        let mut doc_state = DocumentState::empty();
        for n in 1..=head {
            let step = folder.fold_from(&log, &mut doc_state, n).unwrap();
            assert_eq!(
                step,
                state_at(&log, n, &mut StateAtCache::new()).unwrap(),
                "seq {n} 处 fold_from（含跳变）必须与冷重放一致"
            );
            doc_state = step.state;
        }
        let full_after_jump = folder.full_steps();
        push(
            &mut log,
            atom(
                AtomKind::CreateObject,
                "a_obj3",
                json!({"object_id": "obj_3", "layer_id": "layer_1", "type": "shape"}),
            ),
        );
        let head2 = log.head_seq();
        let step = folder.fold_from(&log, &mut doc_state, head2).unwrap();
        assert_eq!(
            step,
            state_at(&log, head2, &mut StateAtCache::new()).unwrap(),
            "跳变后一笔必须与冷重放一致"
        );
        assert_eq!(
            folder.full_steps(),
            full_after_jump,
            "跳变后一笔应当前推，不应再完整求值"
        );
    }

    #[test]
    fn fold_append_with_log_revert_reapply_matches_full_fold() {
        let mut log = AtomLog::new();
        let mut folder = IncrementalFolder::new();
        let mut state = DocumentState::empty();

        let doc = Atom::new(
            AtomKind::CreateDocument,
            "u",
            "s",
            json!({"doc_id": "d1", "width": 512, "height": 512}),
        );
        let s1 = Atom::new(
            AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o1",
                "layer_id": "layer_default",
                "points": [{"x": 10.0, "y": 10.0}, {"x": 20.0, "y": 20.0}]
            }),
        );
        let s1_id = s1.id.clone();
        let s2 = Atom::new(
            AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o2",
                "layer_id": "layer_default",
                "points": [{"x": 30.0, "y": 30.0}, {"x": 40.0, "y": 40.0}]
            }),
        );
        let s2_id = s2.id.clone();

        for atom in [doc, s1, s2] {
            let seq = log.append(atom).unwrap().seq();
            let stored = log.by_seq(seq).unwrap().clone();
            let base = std::mem::take(&mut state);
            match folder.fold_append_with_log(&log, base, &stored) {
                FoldAppend::Applied(at) => state = at.state,
                FoldAppend::NotApplicable(_) => panic!("expected fast append"),
            }
        }

        // Revert s2 (fast O(1) inverse-fold)
        let rev = Atom::new(AtomKind::Revert, "u", "s", json!({"target": s2_id}));
        let seq = log.append(rev).unwrap().seq();
        let stored = log.by_seq(seq).unwrap().clone();
        let base = std::mem::take(&mut state);
        match folder.fold_append_with_log(&log, base, &stored) {
            FoldAppend::Applied(at) => state = at.state,
            FoldAppend::NotApplicable(_) => panic!("expected O(1) revert"),
        }
        assert!(!state.objects.contains_key("o2"));
        assert_eq!(
            state,
            state_at(&log, log.head_seq(), &mut StateAtCache::with_capacity(4))
                .unwrap()
                .state
        );

        // Reapply s2 (fast O(1) reapply)
        let reapp = Atom::new(AtomKind::Reapply, "u", "s", json!({"target": s2_id}));
        let seq = log.append(reapp).unwrap().seq();
        let stored = log.by_seq(seq).unwrap().clone();
        let base = std::mem::take(&mut state);
        match folder.fold_append_with_log(&log, base, &stored) {
            FoldAppend::Applied(at) => state = at.state,
            FoldAppend::NotApplicable(_) => panic!("expected O(1) reapply"),
        }
        assert!(state.objects.contains_key("o2"));
        assert_eq!(
            state,
            state_at(&log, log.head_seq(), &mut StateAtCache::with_capacity(4))
                .unwrap()
                .state
        );

        // Move o1 then revert s1: must fall back cleanly (NotApplicable) because Move depends on o1
        let mv = Atom::new(
            AtomKind::Move,
            "u",
            "s",
            json!({"object_id": "o1", "dx": 5.0, "dy": 5.0}),
        );
        let seq = log.append(mv).unwrap().seq();
        let stored = log.by_seq(seq).unwrap().clone();
        let base = std::mem::take(&mut state);
        match folder.fold_append_with_log(&log, base, &stored) {
            FoldAppend::Applied(at) => state = at.state,
            FoldAppend::NotApplicable(_) => panic!("expected fast append for Move"),
        }
        let rev_s1 = Atom::new(AtomKind::Revert, "u", "s", json!({"target": s1_id}));
        let seq = log.append(rev_s1).unwrap().seq();
        let stored = log.by_seq(seq).unwrap().clone();
        let base = std::mem::take(&mut state);
        match folder.fold_append_with_log(&log, base, &stored) {
            FoldAppend::NotApplicable(mut base) => {
                state = folder
                    .fold_from(&log, &mut base, log.head_seq())
                    .unwrap()
                    .state;
            }
            FoldAppend::Applied(_) => panic!("must not O(1) revert when later Move touched o1"),
        }
        assert_eq!(
            state,
            state_at(&log, log.head_seq(), &mut StateAtCache::with_capacity(4))
                .unwrap()
                .state
        );
    }
}
