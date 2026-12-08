
mod common;
use common::temp_dir;
use common::{registry};
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

fn workspace(root: &std::path::Path) -> Workspace {
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("落盘工作区应当能建");
    workspace
        .create_document(
            NewDocument::new("doc_tex", 64, 64),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

fn png_header(depth: u8, color: u8, interlace: u8) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&8u32.to_be_bytes());
    bytes.extend_from_slice(&8u32.to_be_bytes());
    bytes.push(depth);
    bytes.push(color);
    bytes.push(0);
    bytes.push(0);
    bytes.push(interlace);
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes
}

fn call(workspace: &mut Workspace, args: serde_json::Value) -> serde_json::Value {
    let mut ctx = ToolContext::new(workspace, "doc_tex", "human:1", "session:test");
    registry().call(&mut ctx, "list_textures", &args)
}

#[test]
fn an_empty_cache_is_an_empty_list_with_a_hint_not_an_error() {
    let root = temp_dir("empty");
    let _cleanup_1 = common::DirCleanup(root.clone());
    let mut workspace = workspace(&root);
    let got = call(&mut workspace, json!({}));
    assert_eq!(got["ok"], json!(true), "空缓存不该报错：{got}");
    assert_eq!(got["count"], json!(0), "{got}");
    let hint = got["hint"].as_str().unwrap_or_default();
    assert!(
        hint.contains("fetch-textures"),
        "提示里要写清怎么补：{hint}"
    );
}

#[test]
fn the_list_reports_name_size_and_usability() {
    let root = temp_dir("list");
    let _cleanup_2 = common::DirCleanup(root.clone());
    let cache = root.join("textures");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("paper.png"), png_header(8, 2, 0)).unwrap();
    std::fs::write(cache.join("grey.png"), png_header(8, 0, 0)).unwrap();
    std::fs::write(cache.join("canvas.jpg"), vec![0u8; 99]).unwrap();
    std::fs::write(cache.join("NOTICE.md"), b"source: ambientCG, CC0").unwrap();
    std::fs::write(cache.join(".hidden.png"), vec![0u8; 5]).unwrap();
    std::fs::create_dir_all(cache.join("sub")).unwrap();
    let mut workspace = workspace(&root);

    let got = call(&mut workspace, json!({}));
    assert_eq!(got["ok"], json!(true), "{got}");
    let names: Vec<String> = got["textures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(
        names,
        vec!["grey.png", "paper.png"],
        "排序或过滤不对：{names:?}"
    );
    let by_name = |name: &str| {
        got["textures"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == json!(name))
            .cloned()
            .unwrap_or(json!(null))
    };
    assert_eq!(by_name("paper.png")["bytes"], json!(33), "{got}");
    assert_eq!(
        by_name("paper.png")["usable"],
        json!(true),
        "RGB PNG 应当可用：{got}"
    );
    assert_eq!(
        by_name("grey.png")["usable"],
        json!(false),
        "灰度 PNG 解码器吃不了，必须说清：{got}"
    );
}

#[test]
fn an_in_memory_workspace_lists_bundled_assets_but_says_importing_needs_a_root() {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_tex", 64, 64),
            "human:1",
            "session:test",
        )
        .unwrap();
    let got = {
        let mut ctx = ToolContext::new(&mut workspace, "doc_tex", "human:1", "session:test");
        registry().call(&mut ctx, "list_assets", &json!({ "kind": "texture" }))
    };
    assert_eq!(got["ok"], json!(true), "列举本身应当成功：{got}");
    let assets = got["assets"].as_array().cloned().unwrap_or_default();
    assert!(
        assets.is_empty(),
        "纯内存且未配内置目录 ⇒ 应当是空的：{got}"
    );
    assert_eq!(
        got["can_import"],
        json!(false),
        "要明确说「不能导入」：{got}"
    );
    let hint = got["hint"].as_str().unwrap_or_default();
    assert!(hint.contains("--root"), "提示要说清怎么修：{hint}");

    let mut ctx = ToolContext::new(&mut workspace, "doc_tex", "human:1", "session:test");
    let imported = registry().call(
        &mut ctx,
        "import_asset",
        &json!({ "kind": "texture", "name": "x.png", "path": "/etc/hostname" }),
    );
    assert_eq!(
        imported["ok"],
        json!(false),
        "纯内存模式不该能导入：{imported}"
    );
    assert_eq!(
        imported["error_code"],
        json!("precondition_failed"),
        "{imported}"
    );
}

#[test]
fn a_directory_name_cannot_escape_the_workspace() {
    let root = temp_dir("escape");
    let _cleanup_3 = common::DirCleanup(root.clone());
    let mut workspace = workspace(&root);
    for bad in ["../etc", "/etc", "a/../../b"] {
        let got = call(&mut workspace, json!({ "dir": bad }));
        assert_eq!(got["ok"], json!(false), "{bad} 应当被拒：{got}");
        assert_eq!(got["error_code"], json!("invalid_argument"), "{bad}: {got}");
    }
}

#[test]
fn the_assets_directory_resolves_to_something_real_or_says_what_it_tried() {
    use yanshi_server::service::resolve_assets_dir;

    let repo_assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let (resolved, note) = resolve_assets_dir(Some(repo_assets.clone()), true);
    assert_eq!(
        resolved.as_ref(),
        Some(&repo_assets),
        "给了真实存在的目录就该原样用：{note}"
    );
    assert!(note.contains("资产目录"), "要把用的是哪个说出来：{note}");

    let bogus = std::path::PathBuf::from("/nonexistent/yanshi-assets-does-not-exist");
    let (fallback, note) = resolve_assets_dir(Some(bogus.clone()), true);
    match fallback {
        Some(dir) => assert!(
            dir.is_dir() || note.contains("未找到"),
            "说找到了就得真存在；否则必须说明没找到并列出找过哪些：{}（{note}）",
            dir.display()
        ),
        None => assert!(note.contains("未找到"), "没找到时必须写清找过哪些：{note}"),
    }
    assert!(
        note.contains("找过") || note.contains("资产目录"),
        "说明要能读懂：{note}"
    );
}

#[test]
fn explicit_existing_assets_dir_without_subdirs_fails_loudly() {
    use yanshi_server::service::resolve_assets_dir;
    let root = std::env::temp_dir().join(format!("yanshi_assets_empty_{}", std::process::id()));
    let _cleanup = common::DirCleanup(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建空资产目录");
    let (resolved, note) = resolve_assets_dir(Some(root.clone()), true);
    assert!(
        resolved.is_none(),
        "存在但缺资产子目录的显式路径必须失败，不能回退：{note}"
    );
    assert!(
        note.contains(&root.display().to_string()),
        "错误里必须写明实际路径：{note}"
    );
    assert!(
        note.contains("brushes"),
        "错误里必须写明期望结构（brushes/）：{note}"
    );
}

#[test]
fn default_assets_dir_without_subdirs_falls_back_instead_of_failing_loudly() {
    use yanshi_server::service::resolve_assets_dir;
    let root = std::env::temp_dir().join(format!("yanshi_assets_default_{}", std::process::id()));
    let _cleanup = common::DirCleanup(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建空资产目录");
    let (resolved, note) = resolve_assets_dir(Some(root.clone()), false);
    assert!(
        !note.contains("不再静默回退"),
        "缺省值不得触发 loud 分支：{note}"
    );
    let resolved = resolved.expect("缺省坏目录必须回退到真实资产目录，不能返回 None");
    assert_ne!(
        resolved, root,
        "回退目标不能是那个缺资产子目录的缺省目录本身：{note}"
    );
    assert!(
        resolved.join("textures").is_dir() || resolved.join("brushes").is_dir(),
        "回退目标必须真的有资产子目录：{}（{note}）",
        resolved.display()
    );
}
