//! **超过画布上限必须在建文档时就被拒**（第 772 轮）
use yanshi_server::{DocumentSettings, NewDocument, Workspace};

fn workspace(root: &std::path::Path) -> Workspace {
    Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default()).expect("落盘工作区")
}

fn root() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("yanshi_canvas_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("建根");
    path
}

#[test]
fn oversized_canvases_are_refused_instead_of_exhausting_memory() {
    let root = root();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup_root = Cleanup(root.clone());
    let mut workspace = workspace(&root);

    let too_wide = workspace.create_document(
        NewDocument::new("doc_wide", 20_000, 64),
        "human:1",
        "session:test",
    );
    let error = too_wide.expect_err("单边超限必须被拒");
    let text = error.to_string();
    assert!(
        text.contains("16384") || text.contains("单边"),
        "拒绝的文案要说清单边上限，实测：{text}"
    );

    workspace
        .create_document(
            NewDocument::new("doc_ok", 4_096, 4_096),
            "human:1",
            "session:test",
        )
        .expect("边界内的画布必须能建");

    assert!(
        !root.join("docs").join("doc_wide").exists(),
        "被拒的文档不许在盘上留下目录"
    );
}
