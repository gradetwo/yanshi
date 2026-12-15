#[allow(unused_imports)]
use super::*;

mod tests {
    use super::*;
    use serde_json::json;

    fn temp_root(tag: &str) -> PathBuf {
        let mut root = std::env::temp_dir();
        root.push(format!("yanshi-store-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    }

    fn atom(id: &str, seq: Seq) -> Atom {
        let mut atom = Atom::new(
            yanshi_core::AtomKind::CreateLayer,
            "human:1",
            "session:a",
            json!({"layer_id": "layer_1"}),
        )
        .with_id(id);
        atom.seq = seq;
        atom
    }

    #[test]
    fn atoms_round_trip_as_jsonl() {
        let root = temp_root("atoms");
        let store = FileStore::open(&root).unwrap();
        for index in 1..=5 {
            store
                .append_atom("doc_1", &atom(&format!("a{index}"), index))
                .unwrap();
        }
        let atoms = store.load_atoms("doc_1").unwrap();
        assert_eq!(atoms.len(), 5);
        assert_eq!(atoms[4].seq, 5);
        assert_eq!(atoms[0].id, "a1");
        assert!(store.load_atoms("doc_missing").unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn truncated_tail_line_is_tolerated() {
        let root = temp_root("tail");
        let store = FileStore::open(&root).unwrap();
        store.append_atom("doc_1", &atom("a1", 1)).unwrap();
        store.append_atom("doc_1", &atom("a2", 2)).unwrap();
        let path = store.doc_dir("doc_1").join("atoms.jsonl");
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        write!(file, "{{\"id\":\"a3\",\"seq\":3").unwrap();
        drop(file);
        let atoms = store.load_atoms("doc_1").unwrap();
        assert_eq!(atoms.len(), 2, "半行被忽略");
        let _ = fs::remove_dir_all(&root);
    }

    /// **★ 中间损坏 ⇒ 必须报错，并指出行号（2026-10-15 补 ✓）★**
    #[test]
    fn corrupt_middle_line_fails_with_the_line_number() {
        let root = temp_root("mid");
        let store = FileStore::open(&root).unwrap();
        store.append_atom("doc_1", &atom("a1", 1)).unwrap();
        let path = store.doc_dir("doc_1").join("atoms.jsonl");
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "not json").unwrap(); // 第 2 行坏
        drop(file);
        store.append_atom("doc_1", &atom("a2", 2)).unwrap();
        let error = store.load_atoms("doc_1").unwrap_err();
        let text = format!("{error:?} {error}");
        assert!(text.contains("第 2 行"), "报错应当指出行号，实测：{text}");
    }

    /// **★ 末尾**完整的一行**坏（带换行）也被容忍 ✓ —— 流式改写的**等价性边界** ✓**
    #[test]
    fn corrupt_final_line_with_newline_is_tolerated() {
        let root = temp_root("fin");
        let store = FileStore::open(&root).unwrap();
        store.append_atom("doc_1", &atom("a1", 1)).unwrap();
        let path = store.doc_dir("doc_1").join("atoms.jsonl");
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "not json").unwrap(); // 完整一行（带 \n）且是**最后**一行
        drop(file);
        let atoms = store.load_atoms("doc_1").unwrap();
        assert_eq!(atoms.len(), 1, "末尾坏行应当被容忍（与旧实现一致）");
    }

    #[test]
    fn meta_and_tokens_round_trip() {
        let root = temp_root("meta");
        let store = FileStore::open(&root).unwrap();
        assert!(store.load_meta("doc_1").unwrap().is_none());
        store
            .save_meta(&DocumentMeta {
                doc_id: "doc_1".to_owned(),
                width: 64,
                height: 32,
                created_at: 123,
                tokens: Vec::new(),
                tokens_hashed: false,
            })
            .unwrap();
        let token = CapabilityToken::generate();
        store
            .record_token("doc_1", 64, 32, &token, "human:1", Role::Editor)
            .unwrap();
        let meta = store.load_meta("doc_1").unwrap().unwrap();
        assert_eq!((meta.width, meta.height), (64, 32));
        assert_eq!(meta.tokens.len(), 1);
        assert_eq!(meta.tokens[0].actor, "human:1");
        assert_eq!(meta.tokens[0].role, Role::Editor);

        store
            .record_token("doc_1", 64, 32, &token, "human:1", Role::Owner)
            .unwrap();
        let meta = store.load_meta("doc_1").unwrap().unwrap();
        assert_eq!(meta.tokens.len(), 1);
        assert_eq!(meta.tokens[0].role, Role::Owner);
        let root_missing = temp_root("meta-missing");
        let store_missing = FileStore::open(&root_missing).unwrap();
        let token_missing = CapabilityToken::generate();
        store_missing
            .record_token("doc_2", 200, 150, &token_missing, "human:2", Role::Owner)
            .unwrap();
        let meta_missing = store_missing.load_meta("doc_2").unwrap().unwrap();
        assert_eq!(
            (meta_missing.width, meta_missing.height),
            (200, 150),
            "meta 缺失时不许写 0×0（那会让 list_documents 永久报 0×0 ✗）"
        );
        let _ = fs::remove_dir_all(&root_missing);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn meta_json_token_table_stays_bounded() {
        let root = temp_root("meta-cap");
        let store = FileStore::open(&root).unwrap();
        for _ in 0..crate::token::MAX_TOKENS_PER_DOCUMENT + 44 {
            let token = CapabilityToken::generate();
            store
                .record_token("doc_cap", 64, 48, &token, "human:1", Role::Editor)
                .unwrap();
        }
        let meta = store.load_meta("doc_cap").unwrap().unwrap();
        assert_eq!(
            meta.tokens.len(),
            crate::token::MAX_TOKENS_PER_DOCUMENT,
            "盘上的令牌表必须与内存同一上限收敛（只增不减就是这条审计的本体 ✗）"
        );
        assert_eq!(meta.width, 64, "裁剪令牌表不许动尺寸字段");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn forget_token_removes_only_that_token_from_disk() {
        let root = temp_root("forget-token");
        let store = FileStore::open(&root).unwrap();
        let kept = CapabilityToken::generate();
        let revoked = CapabilityToken::generate();
        store
            .record_token("doc_1", 8, 8, &kept, "human:1", Role::Owner)
            .unwrap();
        store
            .record_token("doc_1", 8, 8, &revoked, "human:2", Role::Viewer)
            .unwrap();
        assert!(store.forget_token("doc_1", revoked.as_str()).unwrap());
        let meta = store.load_meta("doc_1").unwrap().unwrap();
        assert_eq!(meta.tokens.len(), 1, "只该删掉被吊销的那一条");
        assert_eq!(
            meta.tokens[0].token,
            token_digest(kept.as_str()),
            "盘上留的是摘要（审计 H-2③），不是原文"
        );
        assert!(!store.forget_token("doc_1", revoked.as_str()).unwrap());
        assert!(!store.forget_token("doc_missing", revoked.as_str()).unwrap());
        assert!(store.load_meta("doc_missing").unwrap().is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tokens_are_persisted_as_digests_not_plaintext() {
        let root = temp_root("token-digest");
        let store = FileStore::open(&root).unwrap();
        let token = CapabilityToken::generate();
        store
            .record_token("doc_1", 8, 8, &token, "human:1", Role::Owner)
            .unwrap();
        let text = fs::read_to_string(store.meta_path("doc_1")).unwrap();
        assert!(
            !text.contains(token.as_str()),
            "meta.json 不许出现令牌原文：{text}"
        );
        assert!(text.contains(&token_digest(token.as_str())));
        let meta = store.load_meta("doc_1").unwrap().unwrap();
        assert!(meta.tokens_hashed);
        assert_eq!(meta.tokens[0].token, token_digest(token.as_str()));

        let dir = store.doc_dir("doc_legacy");
        fs::create_dir_all(&dir).unwrap();
        let legacy = CapabilityToken::generate();
        fs::write(
            dir.join("meta.json"),
            format!(
                r#"{{"doc_id":"doc_legacy","width":8,"height":8,"created_at":1,
                    "tokens":[{{"token":"{}","actor":"human:9","role":"viewer"}}]}}"#,
                legacy.as_str()
            ),
        )
        .unwrap();
        let loaded = store.load_meta("doc_legacy").unwrap().unwrap();
        assert!(!loaded.tokens_hashed, "缺字段就是旧格式");
        assert_eq!(
            loaded.tokens[0].token,
            legacy.as_str(),
            "旧格式读出来是明文"
        );
        let fresh = CapabilityToken::generate();
        store
            .record_token("doc_legacy", 8, 8, &fresh, "human:9", Role::Editor)
            .unwrap();
        let migrated = fs::read_to_string(store.meta_path("doc_legacy")).unwrap();
        assert!(!migrated.contains(legacy.as_str()), "迁移后旧明文必须消失");
        assert!(!migrated.contains(fresh.as_str()), "新令牌也只存摘要");
        assert!(migrated.contains(&token_digest(legacy.as_str())));
        assert!(migrated.contains(&token_digest(fresh.as_str())));
        assert!(
            store
                .load_meta("doc_legacy")
                .unwrap()
                .unwrap()
                .tokens_hashed
        );
        assert!(store.forget_token("doc_legacy", legacy.as_str()).unwrap());
        assert!(!store.forget_token("doc_legacy", legacy.as_str()).unwrap());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn render_cache_round_trip_and_document_listing() {
        let root = temp_root("render");
        let store = FileStore::open(&root).unwrap();
        assert!(store.load_render("doc_1").unwrap().is_none());
        store.save_render("doc_1", 42, b"png-bytes").unwrap();
        let (seq, bytes) = store.load_render("doc_1").unwrap().unwrap();
        assert_eq!(seq, 42);
        assert_eq!(bytes, b"png-bytes");
        assert_eq!(store.list_documents().unwrap(), vec!["doc_1"]);
        store.append_atom("doc_2", &atom("a1", 1)).unwrap();
        assert_eq!(store.list_documents().unwrap(), vec!["doc_1", "doc_2"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn blob_store_is_content_addressed_under_root() {
        use yanshi_core::blob::BlobStore;
        let root = temp_root("blobs");
        let store = FileStore::open(&root).unwrap();
        let blobs = store.blob_store().unwrap();
        let hash = blobs.put(b"bitmap").unwrap();
        assert!(blobs.exists(&hash));
        assert_eq!(blobs.get(&hash).unwrap(), b"bitmap");
        assert!(store.root().join("blobs").join("sha256").is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    /// **P-13：同一 root 同一时间只许一个写进程** ✓（paint-fix 期 7）。
    #[test]
    fn second_open_in_the_same_process_shares_the_write_lock() {
        let root = temp_root("lock-share");
        let first = FileStore::open(&root).unwrap();
        let second = FileStore::open(&root).unwrap();
        first.append_atom("doc_1", &atom("a1", 1)).unwrap();
        second.append_atom("doc_1", &atom("a2", 2)).unwrap();
        assert_eq!(first.load_atoms("doc_1").unwrap().len(), 2);
        assert!(
            root.join(".yanshi-write.lock").exists(),
            "锁文件应在持有期间存在"
        );
        drop(first);
        assert!(
            root.join(".yanshi-write.lock").exists(),
            "还有一把句柄活着时锁文件不该被删"
        );
        drop(second);
        assert!(
            !root.join(".yanshi-write.lock").exists(),
            "最后一把句柄 drop 后锁文件应被删掉"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lock_is_released_after_drop_and_reopen_succeeds() {
        let root = temp_root("lock-drop");
        {
            let store = FileStore::open(&root).unwrap();
            store.append_atom("doc_1", &atom("a1", 1)).unwrap();
        }
        let reopened = FileStore::open(&root).unwrap();
        assert_eq!(reopened.load_atoms("doc_1").unwrap().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_lock_with_a_dead_pid_is_recovered() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead_pid = child.id();
        child.wait().unwrap();
        let root = temp_root("lock-stale");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".yanshi-write.lock"), format!("{dead_pid}\n")).unwrap();
        let store = FileStore::open(&root).unwrap();
        assert_eq!(
            read_lock_holder(&root.join(".yanshi-write.lock")),
            Some(std::process::id()),
            "残留锁被接手后，锁文件里应是本进程的 pid"
        );
        drop(store);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn live_holder_pid_is_refused_with_a_conflict() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let live_pid = child.id();
        let root = temp_root("lock-live");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".yanshi-write.lock"), format!("{live_pid}\n")).unwrap();
        let error = FileStore::open(&root).unwrap_err();
        let text = format!("{error:?} {error}");
        assert!(
            text.contains(&live_pid.to_string()),
            "报错要点名持有者 pid，实测：{text}"
        );
        assert!(
            text.contains("只许一个写进程"),
            "报错要说清是写锁冲突，实测：{text}"
        );
        child.kill().unwrap();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&root);
    }

    /// 反馈 3 期 C 的测试脚手架：一份含两个对象的真实折叠日志。
    fn shard_test_log() -> yanshi_core::AtomLog {
        use yanshi_core::{AtomKind, AtomLog};
        let mut log = AtomLog::new();
        {
            let push = |log: &mut AtomLog, kind: AtomKind, id: &str, payload: serde_json::Value| {
                log.append(
                    yanshi_core::Atom::new(kind, "human:1", "session:a", payload).with_id(id),
                )
                .unwrap();
            };
            push(
                &mut log,
                AtomKind::CreateDocument,
                "a_doc",
                json!({"doc_id": "doc_1", "width": 32, "height": 32}),
            );
            push(
                &mut log,
                AtomKind::CreateLayer,
                "a_layer",
                json!({"layer_id": "layer_1"}),
            );
            push(
                &mut log,
                AtomKind::CreateObject,
                "a_obj1",
                json!({"object_id": "obj_1", "layer_id": "layer_1", "type": "stroke"}),
            );
            push(
                &mut log,
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "stroke"}),
            );
        }
        log
    }

    fn shard_test_snapshot(log: &yanshi_core::AtomLog, seq: Seq) -> yanshi_core::Snapshot {
        let mut cache = yanshi_core::StateAtCache::new();
        yanshi_core::Snapshot::create(
            log,
            seq,
            yanshi_core::SnapshotBase::DeclareHead("root".into()),
            &mut cache,
        )
        .unwrap()
    }

    fn shard_files(store: &FileStore, doc: &str) -> std::collections::BTreeMap<String, Vec<u8>> {
        let dir = store.snapshot_shard_dir(doc);
        let mut map = std::collections::BTreeMap::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".json") {
                    map.insert(name, fs::read(entry.path()).unwrap());
                }
            }
        }
        map
    }

    /// **期 C 收官：拼出的快照文件与旧全量格式语义等价** ✓。
    #[test]
    fn snapshot_round_trip_keeps_state_equal() {
        let root = temp_root("snap-shard-rt");
        let store = FileStore::open(&root).unwrap();
        let log = shard_test_log();
        let snapshot = shard_test_snapshot(&log, log.head_seq());
        assert!(store.save_snapshot("doc_1", &snapshot).unwrap());
        let path = root
            .join("docs")
            .join("doc_1")
            .join(format!("snapshot-{}.json", snapshot.seq_at));
        assert!(path.exists(), "快照文件必须落盘");
        let bytes = fs::read(&path).unwrap();
        let back: yanshi_core::Snapshot = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.id, snapshot.id, "读回来的 id 必须一致");
        assert!(back.verify(), "读回来的快照必须通过 CRC 校验");
        assert_eq!(
            back, snapshot,
            "拼装的快照必须与原快照完全相等（字段丢失会在这里红）"
        );
        let loaded = store.load_latest_snapshot("doc_1").unwrap();
        assert_eq!(loaded.id, snapshot.id, "加载路径必须读到同一份快照");
        assert!(
            !store.save_snapshot("doc_1", &snapshot).unwrap(),
            "幂等仍成立"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// **期 C 本体：未动过的对象不产生新分片，改动过的对象只增一个新分片** ✓。
    #[test]
    fn snapshot_reuses_shards_for_unchanged_objects_only() {
        let root = temp_root("snap-shard-incr");
        let store = FileStore::open(&root).unwrap();
        let mut log = shard_test_log();
        let first = shard_test_snapshot(&log, log.head_seq());
        assert!(store.save_snapshot("doc_1", &first).unwrap());
        let before = shard_files(&store, "doc_1");
        assert_eq!(
            before.len(),
            2,
            "两个对象 ⇒ 两个分片，实测：{:?}",
            before.keys()
        );

        log.append(
            yanshi_core::Atom::new(
                yanshi_core::AtomKind::Supersede,
                "human:1",
                "session:a",
                json!({"object_id": "obj_2", "data": {"v": 7}}),
            )
            .with_id("a_super_2"),
        )
        .unwrap();
        let second = shard_test_snapshot(&log, log.head_seq());
        assert_ne!(second.seq_at, first.seq_at, "第二份快照的 seq 必须不同");
        assert!(store.save_snapshot("doc_1", &second).unwrap());
        let after = shard_files(&store, "doc_1");
        assert_eq!(
            after.len(),
            3,
            "未动对象复用＋改动对象新增 ⇒ 分片数 2→3，实测：{:?}",
            after.keys()
        );
        for (name, bytes) in &before {
            assert_eq!(
                after.get(name),
                Some(bytes),
                "旧分片 {name} 必须原样保留（未动对象不重写）"
            );
        }
        let back = store.load_latest_snapshot("doc_1").unwrap();
        assert_eq!(back.id, second.id, "最新快照必须是第二份");
        assert_eq!(back, second, "第二份快照读回必须与原快照相等");
        assert!(back.verify());
        let _ = fs::remove_dir_all(&root);
    }

    /// **期 C 指纹：对象任一字段变 ⇒ 指纹必变** ✓（否则会复用错分片 ✓）。
    #[test]
    fn object_shard_fingerprint_covers_every_field() {
        let base: yanshi_core::Object = serde_json::from_value(json!({
            "id": "obj_1",
            "layer_id": "layer_1",
            "type": "stroke",
            "created_by": "a_obj1",
        }))
        .unwrap();
        let fingerprint = object_shard_fingerprint(&base);
        assert_eq!(
            object_shard_fingerprint(&base.clone()),
            fingerprint,
            "同一对象值 ⇒ 同一指纹（否则复用失效）"
        );
        let mut changed = base.clone();
        changed.visible = false;
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "visible 改动必须换指纹（属性改动不推版本，单看版本链会漏）"
        );
        let mut changed = base.clone();
        changed.data = json!({"v": 1});
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "data 改动必须换指纹"
        );
        let mut changed = base.clone();
        changed.metadata = json!({"tag": "x"});
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "metadata 改动必须换指纹"
        );
        let mut changed = base.clone();
        changed.z_index = 5;
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "z_index 改动必须换指纹"
        );
        let mut changed = base.clone();
        changed.layer_id = "layer_2".to_owned();
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "layer_id 改动必须换指纹"
        );
    }
}

#[cfg(test)]
mod doc_id_validation_tests {
    //! **C-02 判据**（第三轮复审）：`doc_id` 必须不能穿越目录。

    use super::FileStore;

    fn ok(id: &str) -> bool {
        FileStore::validate_doc_id(id).is_ok()
    }

    #[test]
    fn rejects_path_traversal_and_separators() {
        for bad in [
            "../etc",
            "..",
            ".",
            "a/b",
            "/abs",
            "a\\b",
            "..\\win",
            "docs/../../x",
        ] {
            assert!(!ok(bad), "必须拒绝 {bad:?}");
        }
    }

    #[test]
    fn rejects_empty_long_and_hidden() {
        assert!(!ok(""));
        assert!(!ok(&"a".repeat(129)), "129 字符必须拒绝");
        assert!(!ok(".hidden"), "以 . 开头必须拒绝");
        assert!(!ok("-flag"), "以 - 开头必须拒绝");
    }

    #[test]
    fn rejects_non_ascii_and_spaces() {
        for bad in ["文档", "a b", "a:b", "a*b", "a?b", "a\u{0}b"] {
            assert!(!ok(bad), "必须拒绝 {bad:?}");
        }
    }

    #[test]
    fn accepts_normal_ids() {
        for good in [
            "_b",
            "doc1",
            "a.b",
            "a-b",
            "a_b",
            "A1",
            "x".repeat(128).as_str(),
        ] {
            assert!(ok(good), "不该拒绝 {good:?}");
        }
    }
}
