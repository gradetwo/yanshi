//! **★★★ 判据：用 `mkdtempSync` 的脚本必须导入**共享清理模块** ✗ ★★★**（**第 763 轮 ✓）
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/yanshi-http ⇒ 仓库根")
        .to_path_buf()
}

fn collect_mjs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_mjs(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("mjs") {
            out.push(path);
        }
    }
}

#[test]
fn every_script_that_makes_a_temp_dir_imports_the_cleanup_module() {
    let root = repo_root();
    let scripts = root.join("scripts");
    let mut files = Vec::new();
    collect_mjs(&scripts, &mut files);
    assert!(
        files.len() >= 20,
        "只扫到 {} 个 .mjs ⇒ 判据的路径或遍历坏了，不是产品问题",
        files.len()
    );

    let mut offenders = Vec::new();
    let mut checked = 0usize;
    for path in &files {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        if !text.contains("mkdtempSync") {
            continue;
        }
        let name = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        if name.ends_with("scripts/lib/temp-dirs.mjs") {
            continue;
        }
        checked += 1;
        let imports_shared = text.contains("temp-dirs.mjs");
        let inline_cleanup = text.contains("__cleanupTemp") || text.contains("__tempPaths");
        if !imports_shared && !inline_cleanup {
            offenders.push(name);
        }
    }
    assert!(
        checked >= 10,
        "只有 {checked} 个脚本用了 mkdtempSync ⇒ 扫描逻辑可能错了"
    );
    assert!(
        offenders.is_empty(),
        "有 {} 个脚本用 mkdtempSync 却没导入 `scripts/lib/temp-dirs.mjs` ⇒ \
         它们的临时目录**永不清理**（实测曾累积 131 个）：\n  {}",
        offenders.len(),
        offenders.join("\n  ")
    );
}
