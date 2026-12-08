
mod common;
use serde_json::json;
use std::time::{Duration, SystemTime};
use yanshi_core::{Atom, AtomKind, BlobHash};
use yanshi_server::{DocumentSettings, NewDocument, Workspace};

fn temp_root(name: &str) -> std::path::PathBuf {
    let path =
        std::env::temp_dir().join(format!("yanshi_delgrace_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("建根");
    path
}

fn sampling_atom(blob: &str, layer_id: &str, object_id: &str, session: &str) -> Atom {
    Atom::new(
        AtomKind::CreateObject,
        format!("human:{session}"),
        session,
        json!({
            "object_id": object_id,
            "layer_id": layer_id,
            "type": "raster_patch",
            "sampling": true,
            "bitmap": {"blob_hash": blob, "size": 256, "mime_type": "image/x-yanshi-raw"},
            "region": {"x": 4, "y": 4, "w": 4, "h": 4},
            "width": 4,
            "height": 4,
        }),
    )
}

fn setup_doc_with_blob(root: &std::path::Path, doc_id: &str) -> (Workspace, String) {
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("落盘工作区应能建");
    workspace
        .create_document(NewDocument::new(doc_id, 32, 32), "human:a", "session:a")
        .expect("建文档应成功");
    let bytes: Vec<u8> = (0..16 * 16)
        .flat_map(|index| [index as u8, 40, 90, 255])
        .collect();
    let hash = workspace
        .store()
        .put(&bytes)
        .expect("blob 应能入库")
        .to_string();
    let create_layer = Atom::new(
        AtomKind::CreateLayer,
        "human:a",
        "session:a",
        json!({"layer_id": "L", "name": "L", "type": "raster", "z_index": 1}),
    );
    workspace
        .commit(doc_id, create_layer, "human:a", true)
        .expect("建图层应成功");
    let object = sampling_atom(&hash, "L", "obj", "session:a");
    workspace
        .commit(doc_id, object, "human:a", true)
        .expect("引用 blob 的原子应能提交");
    (workspace, hash)
}

fn blob_file_path(root: &std::path::Path, hash: &str) -> std::path::PathBuf {
    let hex = hash.strip_prefix("sha256:").expect("哈希应带 sha256: 前缀");
    root.join("blobs")
        .join("sha256")
        .join(&hex[0..2])
        .join(&hex[2..4])
        .join(hex)
}

fn backdate(path: &std::path::Path, secs: u64) {
    let old = SystemTime::now() - Duration::from_secs(secs);
    std::fs::File::open(path)
        .expect("blob 文件应在盘上")
        .set_times(std::fs::FileTimes::new().set_modified(old))
        .expect("回拨 mtime 应成功");
}

#[test]
fn fresh_blob_survives_delete_document() {
    let root = temp_root("fresh");
    let _cleanup_1 = common::DirCleanup(root.clone());
    let (mut workspace, hash) = setup_doc_with_blob(&root, "doc_fresh");
    let parsed: BlobHash = hash.parse().expect("哈希应能解析");
    assert!(workspace.store().exists(&parsed), "删前 blob 应在盘上");
    let response = workspace
        .delete_document("doc_fresh")
        .expect("删文档应成功");
    assert_eq!(
        response["blobs_deleted"].as_u64(),
        Some(0),
        "刚 put 的 blob 不得被删，实测回执：{response}"
    );
    assert_eq!(
        response["blobs_deferred_fresh"].as_u64(),
        Some(1),
        "被拦下的新鲜 blob 必须在回执里说清，实测回执：{response}"
    );
    assert!(
        workspace.store().exists(&parsed),
        "删完刚 put 的 blob 必须还在（别的服务正要用它 import）"
    );
}

#[test]
fn old_blob_is_still_deleted() {
    let root = temp_root("old");
    let _cleanup_1 = common::DirCleanup(root.clone());
    let (mut workspace, hash) = setup_doc_with_blob(&root, "doc_old");
    let parsed: BlobHash = hash.parse().expect("哈希应能解析");
    backdate(&blob_file_path(&root, &hash), 3600);
    let response = workspace.delete_document("doc_old").expect("删文档应成功");
    assert_eq!(
        response["blobs_deleted"].as_u64(),
        Some(1),
        "旧 blob 应当随文档删除而删，实测回执：{response}"
    );
    assert_eq!(
        response["blobs_deferred_fresh"].as_u64(),
        Some(0),
        "旧 blob 不应计入 deferred，实测回执：{response}"
    );
    assert!(!workspace.store().exists(&parsed), "旧 blob 删完就不该还在");
}
