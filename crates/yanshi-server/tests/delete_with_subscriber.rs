//! **有实时连接在用时，删文档必须被拒**（第 770 轮；外部审计 S-05 的**运行时**判据）
use yanshi_server::broadcast::PushChannel;
use yanshi_server::{DocumentSettings, NewDocument, Workspace};

/// **跑完即删临时目录** ✓（第 817 轮；`/tmp` 是 1.9 GB tmpfs ✓，夹具留着会写满 ✓）
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn workspace(root: &std::path::Path) -> Workspace {
    Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default()).expect("落盘工作区")
}

#[test]
fn a_live_subscriber_blocks_deletion_until_it_goes_away() {
    let root = std::env::temp_dir().join(format!("yanshi_delsub_{}", std::process::id()));
    let _cleanup_1 = Cleanup(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建根");
    let mut workspace = workspace(&root);
    workspace
        .create_document(
            NewDocument::new("doc_sub", 32, 32),
            "human:1",
            "session:test",
        )
        .expect("create_document");

    let subscriber = {
        let document = workspace.document_mut("doc_sub").expect("已打开");
        document.subscribe("session:viewer", PushChannel::InProcess)
    };
    let refused = workspace.delete_document("doc_sub");
    assert!(
        refused.is_err(),
        "有人正开着这个文档，删除却成功了 ⇒ 那个标签页会拿着已删除的文档继续写"
    );
    let error = refused.expect_err("上面已断言 Err");
    let text = error.to_string();
    assert!(
        text.contains("正在使用中") || text.contains("1 个实时连接"),
        "拒绝的文案应当说清「有连接在用」，实测：{text}"
    );

    {
        let document = workspace.document_mut("doc_sub").expect("已打开");
        document.broadcaster_mut().unsubscribe(subscriber);
    }
    assert_eq!(
        workspace
            .document("doc_sub")
            .map(|doc| doc.broadcaster().len()),
        Some(0),
        "订阅应当已释放"
    );
    workspace
        .delete_document("doc_sub")
        .expect("没有连接之后必须能删");
    assert!(
        workspace.document("doc_sub").is_none(),
        "删完就不该还在内存里"
    );
}
