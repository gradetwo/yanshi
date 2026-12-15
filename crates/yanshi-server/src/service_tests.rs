use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use yanshi_core::ErrorCode;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let mut root = std::env::temp_dir();
        root.push(format!("yanshi-ws-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn in_memory_workspace_creates_and_commits() {
        let mut workspace = Workspace::in_memory(DocumentSettings::default());
        assert!(workspace.is_empty());
        {
            let document = workspace
                .create_document(NewDocument::new("doc_1", 32, 32), "human:1", "session:a")
                .unwrap();
            assert_eq!(document.head_seq(), 1);
        }
        let result = workspace
            .commit(
                "doc_1",
                Atom::new(
                    yanshi_core::AtomKind::CreateLayer,
                    "human:1",
                    "session:a",
                    json!({"layer_id": "layer_1"}),
                ),
                "human:1",
                false,
            )
            .unwrap();
        assert_eq!(result.seq, 2);
        assert_eq!(workspace.created(), 1);
        assert_eq!(workspace.document_ids(), vec!["doc_1"]);

        let summary = workspace.summary_json("doc_1").unwrap();
        assert_eq!(summary["width"], json!(32));
        assert_eq!(summary["head_seq"], json!(2));

        assert_eq!(
            workspace
                .create_document(NewDocument::new("doc_1", 32, 32), "human:1", "session:a")
                .unwrap_err()
                .code,
            ErrorCode::PreconditionFailed
        );
        assert!(workspace.close_document("doc_1"));
        assert!(workspace.document("doc_1").is_none());
    }

    #[test]
    fn file_workspace_survives_restart_with_tokens_and_render_cache() {
        let root = temp_root("restart");
        let settings = DocumentSettings::default();
        let token;
        {
            let mut workspace = Workspace::with_file_store(&root, settings.clone()).unwrap();
            workspace
                .create_document(NewDocument::new("doc_1", 64, 48), "human:1", "session:a")
                .unwrap();
            for atom in [
                Atom::new(
                    yanshi_core::AtomKind::CreateLayer,
                    "human:1",
                    "session:a",
                    json!({"layer_id": "layer_1"}),
                ),
                Atom::new(
                    yanshi_core::AtomKind::DrawStroke,
                    "human:1",
                    "session:a",
                    json!({
                        "object_id": "obj_1",
                        "layer_id": "layer_1",
                        "data": {"points": [[4.0, 4.0], [40.0, 20.0]], "size": 4.0},
                    }),
                ),
            ] {
                workspace.commit("doc_1", atom, "human:1", false).unwrap();
            }
            token = workspace
                .issue_token("doc_1", "human:2", Role::Editor)
                .unwrap()
                .0;
            let preview = workspace
                .render_region("doc_1", Bbox::new(0.0, 0.0, 64.0, 48.0))
                .unwrap();
            assert_eq!(preview.mime_type, "image/png");
            assert!(workspace.capability_url("doc_1", &token).contains("token="));
        }

        let mut workspace = Workspace::with_file_store(&root, settings).unwrap();
        assert!(workspace.is_empty(), "打开时按需加载");
        let summaries = workspace.list_documents().unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].doc_id, "doc_1");
        assert_eq!(summaries[0].width, 64);

        let document = workspace.open_document("doc_1").unwrap();
        assert_eq!(document.head_seq(), 3);
        assert_eq!(
            document.render_watermark(),
            3,
            "打开即图片：渲染缓存直接可用（14.5）"
        );
        assert!(document.latest_preview_url().is_some());
        let principal = workspace
            .authorize("doc_1", Some(&token), TransportKind::Http, "x")
            .unwrap();
        assert_eq!(principal.actor, "human:2");
        assert!(principal.role.can_edit());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn revoked_tokens_stop_authorizing_and_do_not_resurrect_after_restart() {
        let root = temp_root("revoke");
        let settings = DocumentSettings::default();
        let token;
        {
            let mut workspace = Workspace::with_file_store(&root, settings.clone()).unwrap();
            workspace
                .create_document(NewDocument::new("doc_r", 16, 16), "human:1", "s")
                .unwrap();
            token = workspace
                .issue_token("doc_r", "human:2", Role::Editor)
                .unwrap()
                .0;
            let (removed, remaining) = workspace.revoke_token("doc_r", &token).unwrap();
            assert!(removed, "第一次吊销必须真的删掉");
            assert_eq!(remaining, 0);
            assert!(
                workspace
                    .authorize("doc_r", Some(&token), TransportKind::Http, "x")
                    .is_err(),
                "吊销后同一进程内必须立刻失效"
            );
            let (removed_again, _) = workspace.revoke_token("doc_r", &token).unwrap();
            assert!(!removed_again, "重复吊销如实报 false，不假装成功");
        }
        let mut workspace = Workspace::with_file_store(&root, settings).unwrap();
        assert!(
            workspace
                .authorize("doc_r", Some(&token), TransportKind::Http, "x")
                .is_err(),
            "吊销必须跨重启生效（否则泄露的令牌永久有效 ✗）"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn changeset_commit_shares_one_id() {
        let mut workspace = Workspace::in_memory(DocumentSettings::default());
        workspace
            .create_document(NewDocument::new("doc_1", 16, 16), "human:1", "s")
            .unwrap();
        let atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "human:1",
                "s",
                json!({"layer_id": "layer_1"}),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "human:1",
                "s",
                json!({"object_id": "obj_1", "layer_id": "layer_1", "data": {"points": [[1.0, 1.0]]}}),
            ),
        ];
        let changeset_id = yanshi_core::Changeset::new_id();
        let results = workspace
            .commit_changeset("doc_1", atoms, "human:1", false, changeset_id.clone())
            .unwrap();
        assert_eq!(results.len(), 2);
        assert!(results
            .iter()
            .all(|result| result.changeset_id.as_deref() == Some(changeset_id.as_str())));
        let document = workspace.document("doc_1").unwrap();
        assert_eq!(document.log().changeset_atoms(&changeset_id).len(), 2);
    }

    #[test]
    fn permission_denied_for_unknown_documents() {
        let mut workspace = Workspace::in_memory(DocumentSettings::default());
        assert_eq!(
            workspace
                .commit(
                    "doc_missing",
                    Atom::new(yanshi_core::AtomKind::Comment, "human:1", "s", json!({})),
                    "human:1",
                    false
                )
                .unwrap_err()
                .code,
            ErrorCode::ReferenceNotFound
        );
        assert!(workspace.open_document("doc_missing").is_err());
    }

    #[test]
    fn export_proof_cache_is_bounded() {
        for n in 0..MAX_EXPORT_PROOF_ENTRIES + 10 {
            export_proof_remember(&(
                "crate".to_owned(),
                format!("recipe-{n}"),
                "brush".to_owned(),
                "target".to_owned(),
            ));
        }
        let len = export_proof_cache().lock().unwrap().len();
        assert!(
            len <= MAX_EXPORT_PROOF_ENTRIES,
            "证明缓存必须有界：实际 {len} 条，上限 {MAX_EXPORT_PROOF_ENTRIES}"
        );
    }

    /// #11 回执阈值测试共用锁：环境变量是进程全局的，并行测试
    static SESSION_MEMORY_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn session_memory_env_lock() -> std::sync::MutexGuard<'static, ()> {
        SESSION_MEMORY_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 持锁后先清两档阈值变量：防前一个测试失败泄漏的变量干扰后一个测试。
    fn session_memory_clear_threshold_vars() {
        std::env::remove_var("YANSHI_SESSION_MEMORY_WARN_MB");
        std::env::remove_var("YANSHI_SESSION_MEMORY_HARD_MB");
    }

    fn session_memory_layer_atom(layer_id: &str) -> Atom {
        Atom::new(
            yanshi_core::AtomKind::CreateLayer,
            "human:1",
            "session:a",
            json!({"layer_id": layer_id}),
        )
    }

    /// #11 路线 B：量度口径与缺省阈值——总量等于分文档之和，
    #[test]
    fn session_memory_status_shape_and_defaults() {
        let _guard = session_memory_env_lock();
        session_memory_clear_threshold_vars();
        let mut workspace = Workspace::in_memory(DocumentSettings::default());
        workspace
            .create_document(NewDocument::new("mem_doc", 32, 32), "human:1", "session:a")
            .unwrap();
        workspace
            .commit(
                "mem_doc",
                session_memory_layer_atom("layer_1"),
                "human:1",
                false,
            )
            .unwrap();
        let status = workspace.session_memory_status();
        assert_eq!(status.warn_bytes, 2_048 * 1_024 * 1_024, "警告缺省 2048 MB");
        assert_eq!(status.hard_bytes, 4_096 * 1_024 * 1_024, "硬闸缺省 4096 MB");
        assert_eq!(status.level, "ok", "小文档应在 ok 级");
        assert_eq!(status.documents.len(), 1, "只载入一份文档");
        let doc = &status.documents[0];
        assert_eq!(doc.doc_id, "mem_doc");
        assert_eq!(doc.journal_bytes, 0, "纯内存工作区无 atoms.jsonl");
        assert_eq!(
            doc.total_bytes, doc.retained_bytes,
            "总量 = 磁盘 0 + 渲染保留"
        );
        assert_eq!(status.total_bytes, doc.total_bytes, "总量等于分文档之和");
        assert_eq!(
            status.headroom_bytes,
            status.hard_bytes - status.total_bytes,
            "余量等于硬闸减总量"
        );
        assert!(
            status.process_rss_bytes.is_some() || cfg!(not(target_os = "linux")),
            "Linux 下 RSS 参照必须有值"
        );
    }

    /// #11 路线 A：每 100 次成功提交采样——前 99 笔回执不带字段，
    #[test]
    fn session_memory_sampling_every_100_commits() {
        let _guard = session_memory_env_lock();
        session_memory_clear_threshold_vars();
        let mut workspace = Workspace::in_memory(DocumentSettings::default());
        workspace
            .create_document(
                NewDocument::new("mem_sample", 32, 32),
                "human:1",
                "session:a",
            )
            .unwrap();
        for index in 1..=99 {
            let result = workspace
                .commit(
                    "mem_sample",
                    session_memory_layer_atom(&format!("layer_{index}")),
                    "human:1",
                    false,
                )
                .unwrap();
            assert!(
                result.memory_status.is_none(),
                "第 {index} 笔不该带 memory_status（采样点是每 100 笔）"
            );
        }
        let hundredth = workspace
            .commit(
                "mem_sample",
                session_memory_layer_atom("layer_100"),
                "human:1",
                false,
            )
            .unwrap();
        let status = hundredth
            .memory_status
            .as_ref()
            .expect("第 100 笔必须带回执");
        assert_eq!(status.level, "ok", "小文档采样级别应为 ok");
        let next = workspace
            .commit(
                "mem_sample",
                session_memory_layer_atom("layer_101"),
                "human:1",
                false,
            )
            .unwrap();
        assert!(
            next.memory_status.is_none(),
            "第 101 笔不该带回执（下个采样点是第 200 笔）"
        );
    }

    /// #11 路线 A：级别变化即时附加——警告阈值调到 0 MB 时首笔
    #[test]
    fn session_memory_level_change_attaches() {
        let _guard = session_memory_env_lock();
        session_memory_clear_threshold_vars();
        let mut workspace = Workspace::in_memory(DocumentSettings::default());
        workspace
            .create_document(
                NewDocument::new("mem_level", 32, 32),
                "human:1",
                "session:a",
            )
            .unwrap();
        std::env::set_var("YANSHI_SESSION_MEMORY_WARN_MB", "0");
        let first = workspace
            .commit(
                "mem_level",
                session_memory_layer_atom("layer_1"),
                "human:1",
                false,
            )
            .unwrap();
        let status = first
            .memory_status
            .as_ref()
            .expect("阈值 0 MB 时首笔即跨进 warn 级，必须附加");
        assert_eq!(status.level, "warn");
        assert_eq!(status.warn_bytes, 0);
        std::env::remove_var("YANSHI_SESSION_MEMORY_WARN_MB");
        let second = workspace
            .commit(
                "mem_level",
                session_memory_layer_atom("layer_2"),
                "human:1",
                false,
            )
            .unwrap();
        let status = second
            .memory_status
            .as_ref()
            .expect("阈值恢复后跨回 ok 级，必须再附加");
        assert_eq!(status.level, "ok");
        assert_eq!(status.warn_bytes, 2_048 * 1_024 * 1_024);
        let third = workspace
            .commit(
                "mem_level",
                session_memory_layer_atom("layer_3"),
                "human:1",
                false,
            )
            .unwrap();
        assert!(
            third.memory_status.is_none(),
            "级别不变且未到采样点时不附加"
        );
        session_memory_clear_threshold_vars();
    }

    /// #11 路线 C：超硬闸的单条提交被拒绝（ResourceExhausted），
    #[test]
    fn session_memory_hard_gate_rejects_and_preserves_work() {
        let _guard = session_memory_env_lock();
        session_memory_clear_threshold_vars();
        let root = temp_root("memgate");
        let mut workspace = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        workspace
            .create_document(NewDocument::new("gate_doc", 32, 32), "human:1", "session:a")
            .unwrap();
        workspace
            .commit(
                "gate_doc",
                session_memory_layer_atom("layer_1"),
                "human:1",
                false,
            )
            .unwrap();
        let head_before = workspace.document("gate_doc").unwrap().head_seq();
        let status = workspace.session_memory_status();
        assert!(
            status.total_bytes > 0,
            "落盘后总量必须 >0，否则硬闸测不到：{status:?}"
        );
        std::env::set_var("YANSHI_SESSION_MEMORY_HARD_MB", "0");
        let error = workspace
            .commit(
                "gate_doc",
                session_memory_layer_atom("layer_2"),
                "human:1",
                false,
            )
            .unwrap_err();
        assert_eq!(
            error.code,
            ErrorCode::ResourceExhausted,
            "超硬闸须报 ResourceExhausted"
        );
        assert_eq!(
            workspace.document("gate_doc").unwrap().head_seq(),
            head_before,
            "被拒提交不得推进 head"
        );
        assert!(workspace.document("gate_doc").is_some(), "被拒后文档仍在");
        session_memory_clear_threshold_vars();
        workspace
            .commit(
                "gate_doc",
                session_memory_layer_atom("layer_2"),
                "human:1",
                false,
            )
            .unwrap();
        assert_eq!(
            workspace.document("gate_doc").unwrap().head_seq(),
            head_before + 1,
            "阈值恢复后同一笔可续"
        );
    }

    /// #11 路线 C：超硬闸的整批提交整批拒绝（一条原子也不进），
    #[test]
    fn session_memory_hard_gate_batch_rejects_atomically() {
        let _guard = session_memory_env_lock();
        session_memory_clear_threshold_vars();
        let root = temp_root("memgate_batch");
        let mut workspace = Workspace::with_file_store(&root, DocumentSettings::default()).unwrap();
        workspace
            .create_document(
                NewDocument::new("gate_batch", 32, 32),
                "human:1",
                "session:a",
            )
            .unwrap();
        workspace
            .commit(
                "gate_batch",
                session_memory_layer_atom("layer_1"),
                "human:1",
                false,
            )
            .unwrap();
        let head_before = workspace.document("gate_batch").unwrap().head_seq();
        std::env::set_var("YANSHI_SESSION_MEMORY_HARD_MB", "0");
        let atoms = vec![
            session_memory_layer_atom("layer_2"),
            session_memory_layer_atom("layer_3"),
        ];
        let error = workspace
            .commit_changeset(
                "gate_batch",
                atoms,
                "human:1",
                false,
                yanshi_core::Changeset::new_id(),
            )
            .unwrap_err();
        assert_eq!(
            error.code,
            ErrorCode::ResourceExhausted,
            "整批超硬闸须报 ResourceExhausted"
        );
        assert_eq!(
            workspace.document("gate_batch").unwrap().head_seq(),
            head_before,
            "整批被拒时一条原子也不得进"
        );
        session_memory_clear_threshold_vars();
        let atoms = vec![
            session_memory_layer_atom("layer_2"),
            session_memory_layer_atom("layer_3"),
        ];
        let results = workspace
            .commit_changeset(
                "gate_batch",
                atoms,
                "human:1",
                false,
                yanshi_core::Changeset::new_id(),
            )
            .unwrap();
        assert_eq!(results.len(), 2, "阈值恢复后整批两笔全进");
        assert_eq!(
            workspace.document("gate_batch").unwrap().head_seq(),
            head_before + 2
        );
    }

    /// #11 软硬分离：警告级（warn）只报不拒——警告阈值调到 0 MB
    #[test]
    fn session_memory_hard_gate_warn_level_still_passes() {
        let _guard = session_memory_env_lock();
        session_memory_clear_threshold_vars();
        let mut workspace = Workspace::in_memory(DocumentSettings::default());
        workspace
            .create_document(
                NewDocument::new("gate_warn", 32, 32),
                "human:1",
                "session:a",
            )
            .unwrap();
        std::env::set_var("YANSHI_SESSION_MEMORY_WARN_MB", "0");
        let result = workspace
            .commit(
                "gate_warn",
                session_memory_layer_atom("layer_1"),
                "human:1",
                false,
            )
            .unwrap();
        let status = result
            .memory_status
            .as_ref()
            .expect("跨进 warn 级须附加回执");
        assert_eq!(status.level, "warn", "警告级只报不拒");
        session_memory_clear_threshold_vars();
    }
}
