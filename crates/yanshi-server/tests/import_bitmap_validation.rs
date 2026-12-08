
mod common;
use common::call_ctx as call;
use serde_json::{json, Value};
use yanshi_server::{DocumentSettings, ToolContext, Workspace};

fn workspace(root: &std::path::Path) -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("工作区")
        .with_assets_dir(Some(assets))
}

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_import_val", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 8_000)
}

fn detail_of(body: &Value) -> String {
    body.get("context")
        .and_then(|context| context.get("detail"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

const PNG_1X1_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn setup_doc(name: &str) -> (common::DirCleanup, Workspace) {
    let root =
        std::env::temp_dir().join(format!("yanshi_import_val_{name}_{}", std::process::id()));
    let cleanup = common::DirCleanup(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建根");
    let mut workspace = workspace(&root);
    {
        let mut ctx = context(&mut workspace);
        call(
            &mut ctx,
            "new_document",
            &json!({"doc_id": "doc_import_val", "width": 200, "height": 200}),
        );
    }
    (cleanup, workspace)
}

#[test]
fn bitmap_with_unknown_key_is_rejected() {
    let (_cleanup, mut workspace) = setup_doc("unknown");
    let mut ctx = context(&mut workspace);
    let got = call(
        &mut ctx,
        "import_image",
        &json!({
            "layer_id": "layer_default",
            "bitmap": {"blob_hash": "abc", "size": 1, "mime_type": "image/png", "path": "/tmp/x.png"},
            "region": {"x": 0, "y": 0, "w": 1, "h": 1}
        }),
    );
    assert_eq!(
        got.get("ok").and_then(Value::as_bool),
        Some(false),
        "未知键必须拒绝：{got}"
    );
    assert_eq!(
        got.get("error_code").and_then(Value::as_str),
        Some("invalid_argument"),
        "未知键必须报 invalid_argument：{got}"
    );
    assert!(
        detail_of(&got).contains("path"),
        "报错必须点名未知键 path：{}",
        detail_of(&got)
    );
}

#[test]
fn bitmap_without_blob_hash_is_rejected() {
    let (_cleanup, mut workspace) = setup_doc("nohash");
    let mut ctx = context(&mut workspace);
    for bitmap in [
        json!({"size": 1, "mime_type": "image/png"}),
        json!({"blob_hash": ""}),
    ] {
        let got = call(
            &mut ctx,
            "import_image",
            &json!({
                "layer_id": "layer_default",
                "bitmap": bitmap,
                "region": {"x": 0, "y": 0, "w": 1, "h": 1}
            }),
        );
        assert_eq!(
            got.get("ok").and_then(Value::as_bool),
            Some(false),
            "缺 blob_hash 必须拒绝：{got}"
        );
        assert_eq!(
            got.get("error_code").and_then(Value::as_str),
            Some("invalid_argument"),
            "缺 blob_hash 必须报 invalid_argument：{got}"
        );
        assert!(
            detail_of(&got).contains("blob_hash"),
            "报错必须点名 blob_hash：{}",
            detail_of(&got)
        );
    }
}

#[test]
fn bitmap_with_valid_put_blob_hash_imports() {
    let (_cleanup, mut workspace) = setup_doc("valid");
    let mut ctx = context(&mut workspace);
    let put = call(
        &mut ctx,
        "put_blob",
        &json!({"data_base64": PNG_1X1_B64, "mime_type": "image/png"}),
    );
    assert_eq!(
        put.get("ok").and_then(Value::as_bool),
        Some(true),
        "put_blob 应成功：{put}"
    );
    let hash = put
        .get("blob_hash")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let size = put.get("size").and_then(Value::as_u64).unwrap_or(0);
    let got = call(
        &mut ctx,
        "import_image",
        &json!({
            "layer_id": "layer_default",
            "bitmap": {"blob_hash": hash, "size": size, "mime_type": "image/png"},
            "region": {"x": 0, "y": 0, "w": 1, "h": 1}
        }),
    );
    assert_eq!(
        got.get("ok").and_then(Value::as_bool),
        Some(true),
        "正确流程必须成功：{got}"
    );
}
