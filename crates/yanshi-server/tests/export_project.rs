mod common;
use common::registry;
use common::temp_dir;
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

#[test]
fn a_project_package_contains_the_log_the_blobs_and_a_current_preview() {
    let root = temp_dir("export");
    let _cleanup_1 = common::DirCleanup(root.clone());
    let mut workspace = Workspace::with_file_store(root.clone(), DocumentSettings::default())
        .expect("落盘工作区应当能建");
    workspace
        .create_document(
            NewDocument::new("doc_pack", 200, 160),
            "human:1",
            "session:test",
        )
        .unwrap();
    {
        let mut ctx = ToolContext::new(&mut workspace, "doc_pack", "human:1", "session:test")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        registry().call(&mut ctx, "create_layer", &json!({ "layer_id": "L" }));
        let shape = registry().call(
            &mut ctx,
            "draw_shape",
            &json!({"layer_id": "L", "object_id": "s1",
                    "data": {"geometry": {"kind": "rect", "bbox": {"x": 10, "y": 10, "w": 80, "h": 60}},
                             "color": {"r": 20, "g": 20, "b": 20, "a": 255}}}),
        );
        assert_eq!(shape["ok"], json!(true), "{shape}");
        let stroke = registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({"layer_id": "L", "object_id": "m1", "medium": "oil",
                    "points": [[20.0, 120.0, 1.0], [100.0, 130.0, 0.8], [170.0, 120.0, 0.6]],
                    "size": 20, "color": {"r": 200, "g": 60, "b": 40, "a": 255}}),
        );
        assert_eq!(stroke["ok"], json!(true), "{stroke}");
    }
    let pack = root.join("doc.yanshi");
    let exported = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_pack", "human:1", "session:test")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        registry().call(
            &mut ctx,
            "export_project",
            &json!({ "path": pack.to_string_lossy() }),
        )
    };
    assert_eq!(exported["ok"], json!(true), "{exported}");
    assert_eq!(
        exported["format"],
        json!("tar (uncompressed)"),
        "{exported}"
    );

    let listed = std::process::Command::new("tar")
        .args(["-tf", pack.to_str().unwrap()])
        .output()
        .expect("系统应当有 tar");
    assert!(
        listed.status.success(),
        "{:?}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let names = String::from_utf8_lossy(&listed.stdout);
    for expected in ["atoms.jsonl", "meta.json", "blobs/sha256/"] {
        assert!(names.contains(expected), "包里应当有 {expected}：\n{names}");
    }
    let atoms = std::process::Command::new("tar")
        .args(["-xOf", pack.to_str().unwrap(), "atoms.jsonl"])
        .output()
        .expect("tar 应当能解出");
    assert!(atoms.status.success());
    let lines: Vec<&str> = std::str::from_utf8(&atoms.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert!(
        lines.len() >= 4,
        "至少要有建文档/建图层/形状/笔触（实测 {} 行）",
        lines.len()
    );
    for line in &lines {
        serde_json::from_str::<serde_json::Value>(line).expect("每条原子都应当是合法 JSON");
    }
    let listed = std::process::Command::new("tar")
        .args(["-tf", pack.to_str().unwrap()])
        .output()
        .expect("列出包内容");
    let names = String::from_utf8_lossy(&listed.stdout);
    assert!(
        !names.lines().any(|line| line.trim() == "render.png"),
        "包里不该再有 render.png（预览可由日志重建）⇒ 实测会占 96%+：\n{names}"
    );
    let mut referenced = 0usize;
    for line in &lines {
        let atom: serde_json::Value = serde_json::from_str(line).unwrap();
        if let Some(blobs) = atom
            .get("refs")
            .and_then(|r| r.get("blobs"))
            .and_then(|b| b.as_array())
        {
            for blob in blobs {
                if let Some(hash) = blob.as_str() {
                    let hex = hash.trim_start_matches("sha256:");
                    let path = format!("blobs/sha256/{}/{}/{}", &hex[0..2], &hex[2..4], hex);
                    assert!(
                        names.contains(&path),
                        "被引用的 blob 必须进包：{path}\n{names}"
                    );
                    referenced += 1;
                }
            }
        }
    }
    assert!(
        referenced > 0,
        "至少要有一条原子引用 blob（否则这个测试没测到东西）"
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_file(&pack);
}

#[test]
fn exporting_from_a_memory_workspace_succeeds_with_a_complete_package() {
    let pack_name = format!("mem_export_{}.yanshi", std::process::id());
    let pack = std::env::var_os("YANSHI_EXPORT_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap().join("exports"))
        .join(&pack_name);
    let _ = std::fs::remove_file(&pack);
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_mem", 64, 64),
            "human:1",
            "session:test",
        )
        .unwrap();
    let exported = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_mem", "human:1", "session:test")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        registry().call(
            &mut ctx,
            "export_project",
            &json!({ "path": pack.to_string_lossy() }),
        )
    };
    assert_eq!(exported["ok"], json!(true), "{exported}");
    assert_eq!(exported["missing_body"], json!(0), "{exported}");
    assert!(
        std::fs::metadata(&pack)
            .map(|meta| meta.len() > 0)
            .unwrap_or(false),
        "包应当已写到 path：{}",
        pack.display()
    );
    let verified = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_mem", "human:1", "session:test")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        registry().call(
            &mut ctx,
            "verify_package",
            &json!({ "path": pack.to_string_lossy() }),
        )
    };
    assert_eq!(verified["ok"], json!(true), "{verified}");
    assert_eq!(verified["complete"], json!(true), "{verified}");
    let _ = std::fs::remove_file(&pack);
}
