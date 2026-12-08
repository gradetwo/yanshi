//! PE-002：`release_document` 不许为回答 `persisted` 而扫描无关的已关闭文档。

mod common;
use common::{registry};
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

fn call(workspace: &mut Workspace, tool: &str, args: serde_json::Value) -> serde_json::Value {
    let mut ctx = ToolContext::new(workspace, "target", "human:1", "session:test");
    registry().call(&mut ctx, tool, &args)
}

fn load_atoms_calls(workspace: &Workspace) -> usize {
    workspace.persist().expect("落盘工作区").load_atoms_calls()
}

/// **跑完即删临时目录**（`/tmp` 是小 tmpfs，夹具留着会写满）。
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn release_document_does_not_scan_unrelated_closed_documents() {
    let root = std::env::temp_dir().join(format!("yanshi-pe002-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _cleanup = Cleanup(root.clone());

    {
        let mut ws = Workspace::with_file_store(root.clone(), DocumentSettings::default()).unwrap();
        for id in ["target", "bystander1", "bystander2", "bystander3"] {
            ws.create_document(NewDocument::new(id, 32, 32), "human:1", "session:test")
                .unwrap();
        }
    }

    let mut ws = Workspace::with_file_store(root.clone(), DocumentSettings::default()).unwrap();
    assert_eq!(load_atoms_calls(&ws), 0, "刚建的工作区不该已经读过日志");

    let got = call(
        &mut ws,
        "release_document",
        json!({ "document_id": "target" }),
    );
    assert_eq!(got["ok"], json!(true), "{got}");
    assert_eq!(
        got["persisted"],
        json!(true),
        "关掉的文档磁盘上应当仍保留：{got}"
    );
    assert_eq!(
        load_atoms_calls(&ws),
        0,
        "release_document 不许为回答 persisted 而读无关已关闭文档的日志（PE-002：旧实现调 list_documents，全量 load_atoms＋fold）"
    );

    let got = call(
        &mut ws,
        "reopen_document",
        json!({ "document_id": "target" }),
    );
    assert_eq!(got["ok"], json!(true), "{got}");
    assert!(
        load_atoms_calls(&ws) >= 1,
        "重开目标文档应当真的读日志，否则上面的 0 是空口的"
    );
}
