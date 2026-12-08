//! 守卫：**仓库里调用到的工具名必须都真实存在于注册表**。

use std::collections::BTreeSet;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .expect("crates/yanshi-http 应位于仓库内")
        .to_path_buf()
}

/// 从源码文本里提取工具名调用（`callTool("x"` / `yanshiCallTool("x"` / `"tool": "x"`）。
fn tool_names_in(source: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for marker in ["callTool(\"", "yanshiCallTool(\"", "\"tool\": \""] {
        let mut rest = source;
        while let Some(index) = rest.find(marker) {
            let after = &rest[index + marker.len()..];
            let name: String = after
                .chars()
                .take_while(|ch| ch.is_ascii_lowercase() || *ch == '_')
                .collect();
            if !name.is_empty() {
                names.insert(name);
            }
            rest = after;
        }
    }
    names
}

#[test]
fn every_tool_name_used_in_the_repo_exists_in_the_registry() {
    let root = repo_root();
    let registered: BTreeSet<String> = yanshi_server::ToolRegistry::full()
        .tools()
        .iter()
        .map(|tool| tool.name.to_owned())
        .collect();
    assert!(registered.len() > 27, "注册表应包含核心层之外的扩展工具");

    let sources = [
        root.join("crates/yanshi-http/assets/viewer-app.js"),
        root.join("scripts/browser-ui-check.mjs"),
    ];
    let mut checked = 0usize;
    for path in sources {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("读取 {} 失败：{error}", path.display()));
        let names = tool_names_in(&text);
        assert!(!names.is_empty(), "{} 里应至少调用一个工具", path.display());
        for name in names {
            checked += 1;
            assert!(
                registered.contains(&name),
                "{} 调用了未注册的工具 `{name}` —— 工具名必须与注册表一致（凭印象写名字是已犯过四次的错误）",
                path.display()
            );
        }
    }
    assert!(checked >= 10, "应检查到足够多的工具名（实际 {checked}）");
}

/// 反向守卫：查看器里**以字面量出现**的工具名必须仍然存在（避免名字被改乱后测试空转）。
#[test]
fn the_viewer_still_calls_its_literal_tools() {
    let root = repo_root();
    let mut text = std::fs::read_to_string(root.join("crates/yanshi-http/src/viewer.rs"))
        .expect("应能读取查看器骨架");
    text.push_str(
        &std::fs::read_to_string(root.join("crates/yanshi-http/assets/viewer-app.js"))
            .expect("应能读取查看器主脚本资产"),
    );
    let names = tool_names_in(&text);
    for expected in [
        "draw_stroke",
        "create_layer",
        "import_image",
        "list_objects",
        "get_log",
    ] {
        assert!(
            names.contains(expected),
            "查看器应以字面量调用 `{expected}`（实际调用集合：{names:?}）"
        );
    }
}
