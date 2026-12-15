#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atom::{Atom, AtomKind};
    use serde_json::json;
    use std::sync::Arc;

    fn temp_root(tag: &str) -> PathBuf {
        let unique = format!("yanshi-cas-{tag}-{}", std::process::id());
        let mut root = std::env::temp_dir();
        root.push(unique);
        let _ = fs::remove_dir_all(&root);
        root
    }

    fn log_with_blob(hash: &BlobHash, atom_id: &str) -> AtomLog {
        let mut log = AtomLog::new();
        log.append(
            Atom::new(
                AtomKind::CreateDocument,
                "human:1",
                "s",
                json!({"doc_id": "doc_1"}),
            )
            .with_id("a_doc"),
        )
        .unwrap();
        log.append(
            Atom::new(
                AtomKind::CreateObject,
                "ai:1",
                "s",
                json!({
                    "object_id": "obj_1",
                    "layer_id": "layer_1",
                    "type": "raster_patch",
                    "bitmap": {"blob_hash": hash, "size": 4, "mime_type": "image/webp"},
                }),
            )
            .with_id(atom_id),
        )
        .unwrap();
        log
    }

    #[test]
    fn put_is_content_addressed_and_idempotent() {
        let store = MemoryBlobStore::new();
        let a = store.put(b"same").unwrap();
        let b = store.put(b"same").unwrap();
        let c = store.put(b"other").unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(store.len(), 2);
        assert_eq!(store.get(&a).unwrap(), b"same");
        assert_eq!(store.size(&a), Some(4));
        assert!(store.exists(&a));
        assert!(!store.exists(&BlobHash::from_bytes(b"never")));
        assert_eq!(
            store.get(&BlobHash::from_bytes(b"never")).unwrap_err().code,
            ErrorCode::ReferenceNotFound
        );
    }

    /// **`put_cache` 必须与 `put` 有完全相同的语义** ✓（第 60+ 轮 ✓，判据先行 ✓）。
    #[test]
    fn put_cache_has_identical_semantics_to_put() {
        let dir = std::env::temp_dir().join(format!("yanshi-putcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let store = FsBlobStore::open(&dir).expect("打开文件存储");
        let bytes = b"cache me: identical semantics, only durability differs".to_vec();

        let cached = store.put_cache(&bytes).expect("put_cache 必须成功");
        let put_hash = store.put(&bytes).expect("put 必须成功");

        assert_eq!(cached, put_hash, "put_cache 与 put 必须得到同一个哈希");
        assert_eq!(
            store.get(&cached).expect("必须读得回"),
            bytes,
            "读回内容必须逐字节相同"
        );
        assert!(store.exists(&cached), "put_cache 写入后必须 exists");
        assert_eq!(
            store.size(&cached),
            Some(bytes.len() as u64),
            "size 必须正确"
        );
        let again = store.put_cache(&bytes).expect("重复 put_cache 必须幂等");
        assert_eq!(again, cached, "重复写入必须返回同一哈希");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fs_store_roundtrip_and_sharded_paths() {
        let root = temp_root("roundtrip");
        let store = FsBlobStore::open(&root).unwrap();
        let bytes = vec![7u8; 10_000];
        let hash = store.put(&bytes).unwrap();
        assert_eq!(store.get(&hash).unwrap(), bytes);
        let path = store.path_of(&hash);
        assert!(path.is_file());
        assert_eq!(
            &hash.hex()[0..2],
            path.parent()
                .unwrap()
                .parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
        );
        assert_eq!(store.list().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ten_concurrent_writers_of_same_hash_produce_one_file() {
        let root = temp_root("concurrent");
        let store = Arc::new(FsBlobStore::open(&root).unwrap());
        let payload = Arc::new(vec![42u8; 32 * 1024]);
        let mut handles = Vec::new();
        for _ in 0..10 {
            let store = Arc::clone(&store);
            let payload = Arc::clone(&payload);
            handles.push(std::thread::spawn(move || store.put(&payload).unwrap()));
        }
        let hashes: Vec<BlobHash> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(hashes.windows(2).all(|pair| pair[0] == pair[1]));
        let entries = store.list().unwrap();
        assert_eq!(entries.len(), 1, "同哈希并发写入必须去重为一份");
        assert_eq!(store.get(&hashes[0]).unwrap(), *payload);
        let dir = store.path_of(&hashes[0]).parent().unwrap().to_path_buf();
        let leftovers: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "遗留临时文件: {leftovers:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn gc_keeps_reverted_history_blobs_and_removes_orphans_after_ttl() {
        let store = MemoryBlobStore::new();
        let history_blob = store.put_at(b"history", 1_000).unwrap();
        let orphan_old = store.put_at(b"orphan-old", 1_000).unwrap();
        let orphan_fresh = store.put_at(b"orphan-fresh", 999_000_000).unwrap();

        let log = log_with_blob(&history_blob, "a_obj");
        let active_manifest = BTreeSet::new();
        let now = 1_000_000_000;
        let plan = plan_gc(
            &store,
            &log,
            &active_manifest,
            &BTreeSet::new(),
            now,
            DEFAULT_ORPHAN_TTL_SECONDS,
        )
        .unwrap();

        assert!(plan.roots.contains(&history_blob));
        assert!(plan.historical.iter().any(|e| e.blob_hash == history_blob));
        assert_eq!(
            plan.orphans
                .iter()
                .filter(|e| e.blob_hash == orphan_old || e.blob_hash == orphan_fresh)
                .count(),
            2
        );
        assert_eq!(plan.expiring.len(), 1);
        assert_eq!(plan.expiring[0].blob_hash, orphan_old);

        let (report, _) = run_gc(
            &store,
            &log,
            &active_manifest,
            &BTreeSet::new(),
            now,
            DEFAULT_ORPHAN_TTL_SECONDS,
        )
        .unwrap();
        assert_eq!(report.deleted, vec![orphan_old.clone()]);
        assert!(store.exists(&history_blob), "历史 blob 永不删除");
        assert!(store.exists(&orphan_fresh), "未超 TTL 的孤儿保留");
        assert!(!store.exists(&orphan_old));

        let metrics = plan.metrics();
        assert_eq!(metrics.historical_count, 1);
        assert_eq!(metrics.orphan_count, 2);
        assert_eq!(metrics.expiring_count, 1);
    }

    #[test]
    fn gc_root_set_includes_manifest_and_extra_roots() {
        let store = MemoryBlobStore::new();
        let manifest_blob = store.put_at(b"active", 0).unwrap();
        let stash_blob = store.put_at(b"stash", 0).unwrap();
        let orphan = store.put_at(b"orphan", 0).unwrap();
        let log = AtomLog::new();

        let mut manifest = BTreeSet::new();
        manifest.insert(manifest_blob.clone());
        let mut extra = BTreeSet::new();
        extra.insert(stash_blob.clone());

        let plan = plan_gc(
            &store,
            &log,
            &manifest,
            &extra,
            1_000_000_000,
            DEFAULT_ORPHAN_TTL_SECONDS,
        )
        .unwrap();
        assert!(plan.active.contains(&manifest_blob));
        assert!(plan.historical.iter().any(|e| e.blob_hash == stash_blob));
        assert_eq!(plan.expiring.len(), 1);
        assert_eq!(plan.expiring[0].blob_hash, orphan);
    }

    #[test]
    fn stage_blob_matches_commit_order_protocol() {
        let store = MemoryBlobStore::new();
        let blob_ref = stage_blob(&store, b"payload-bytes", "image/webp").unwrap();
        assert_eq!(blob_ref.size, 13);
        assert_eq!(blob_ref.mime_type, "image/webp");
        assert!(store.exists(&blob_ref.blob_hash));
        assert_eq!(
            blob_ref.blob_hash,
            BlobHash::from_bytes(b"payload-bytes"),
            "先 PUT blob，再提交引用该 hash 的原子"
        );
    }

    /// **降冷之后仍能按需取回** ✓（设计 §6.3：历史 blob "保留，可按需取回" ✓）。
    #[test]
    fn demoted_blobs_are_still_readable_and_counted_once() {
        let dir = std::env::temp_dir().join(format!("yanshi-cold-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = FsBlobStore::open(&dir).expect("应能打开存储");
        let first = store.put(b"hot-one").expect("入库应成功");
        let second = store.put(b"hot-two").expect("入库应成功");
        assert_eq!(store.list().expect("应能列出").len(), 2, "两份都在热区 ✓");
        let (moved, bytes) = store
            .demote(std::slice::from_ref(&first))
            .expect("降冷应成功");
        assert_eq!((moved, bytes), (1, 7), "应迁移 1 份、7 字节 ✓");
        assert_eq!(
            store.get(&first).expect("降冷后仍应能取回 ✓"),
            b"hot-one".to_vec()
        );
        assert!(store.exists(&first), "exists 也要覆盖冷层 ✓");
        assert_eq!(store.size(&first), Some(7), "size 也要覆盖冷层 ✓");
        assert_eq!(
            store.list().expect("应能列出").len(),
            2,
            "两层合起来还是两份 ✓"
        );
        let (count, bytes) = store.cold_stats();
        assert_eq!((count, bytes), (1, 7), "冷层应有 1 份、7 字节 ✓");
        assert_eq!(
            store.demote(std::slice::from_ref(&first)).expect("应成功"),
            (0, 0),
            "重复降冷不该重复计数 ✓"
        );
        assert!(
            store.remove(&first).expect("删除应成功"),
            "冷层的也要能删 ✓"
        );
        assert!(!store.exists(&first), "删掉之后不该还在 ✓");
        let (count, _) = store.cold_stats();
        assert_eq!(count, 0, "冷层应已空 ✓");
        assert_eq!(store.get(&second).expect("取回应成功"), b"hot-two".to_vec());
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod sync_policy_tests {
    use super::*;

    /// **降级策略：只放过"不支持"，其余照旧失败** ✓（真实用户报的第 2 条 ✓）。
    #[test]
    fn unsupported_sync_is_degraded_but_other_errors_are_not() {
        let unsupported = std::io::Error::from_raw_os_error(95);
        assert!(
            is_unsupported_sync(&unsupported),
            "ENOTSUP 应当被识别为可降级"
        );
        let kind = std::io::Error::new(std::io::ErrorKind::Unsupported, "no fsync here");
        assert!(is_unsupported_sync(&kind), "Unsupported 应当被识别为可降级");
        for fatal in [
            std::io::Error::from_raw_os_error(28), // ENOSPC
            std::io::Error::from_raw_os_error(13), // EACCES
            std::io::Error::from_raw_os_error(5),  // EIO
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "nope"),
        ] {
            assert!(
                !is_unsupported_sync(&fatal),
                "不该把 {fatal:?} 当成可降级（那会把真实故障吞掉）"
            );
        }
    }

    /// **正常文件系统上不发生降级** ✓（大多数环境的实际路径 ✓）。
    #[test]
    fn a_normal_write_reports_sync_supported() {
        let dir = std::env::temp_dir().join(format!("yanshi_sync_{}", std::process::id()));
        let path = dir.join("probe.bin");
        fs::create_dir_all(&dir).expect("临时目录应可建");
        let file = fs::File::create(&path).expect("临时文件应可建");
        let outcome = sync_or_degrade(&file).expect("正常文件系统上 fsync 应当成功");
        assert!(outcome, "正常文件系统上应当报告同步成功");
        let _ = fs::remove_dir_all(&dir);
    }
}
