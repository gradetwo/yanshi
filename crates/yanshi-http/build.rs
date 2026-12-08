//! **把"这一版是哪一版"编进二进制** ✓ —— 用户提的排查建议 ✓。

use std::process::Command;

fn run(command: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(command).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// **算 `assets/` 的内容指纹** ✓（第 408 轮 ✓；**零依赖 ✓，只用 `std` ✓）。
fn assets_fingerprint(dir: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::path::{Path, PathBuf};

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }

    let root = Path::new(dir);
    let mut files = Vec::new();
    walk(root, &mut files);
    files.sort_by_key(|p| p.strip_prefix(root).unwrap_or(p).to_path_buf());

    let mut hasher = DefaultHasher::new();
    for path in &files {
        let rel = path.strip_prefix(root).unwrap_or(path);
        rel.to_string_lossy().hash(&mut hasher);
        if let Ok(bytes) = std::fs::read(path) {
            bytes.len().hash(&mut hasher);
            bytes.hash(&mut hasher);
        }
    }
    format!("{:08x}", hasher.finish() as u32)
}

fn main() {
    let commit = match run("git", &["rev-parse", "--short", "HEAD"]) {
        Some(hash) => {
            let dirty = run("git", &["status", "--porcelain"])
                .map(|text| !text.is_empty())
                .unwrap_or(false);
            if dirty {
                format!("{hash}-dirty")
            } else {
                hash
            }
        }
        None => "unknown".to_owned(),
    };
    let fingerprint = assets_fingerprint("assets");
    let commit = format!("{commit}-{fingerprint}");
    let built = run("date", &["-u", "+%Y-%m-%d %H:%M UTC"]).unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=YANSHI_COMMIT={commit}");
    println!("cargo:rustc-env=YANSHI_BUILD_TIME={built}");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/packed-refs");
    if let Ok(head) = std::fs::read_to_string("../../.git/HEAD") {
        if let Some(reference) = head.trim().strip_prefix("ref: ") {
            println!("cargo:rerun-if-changed=../../.git/{reference}");
        }
    }
    if let Ok(gitfile) = std::fs::read_to_string("../../.git") {
        if let Some(dir) = gitfile.trim().strip_prefix("gitdir: ") {
            println!("cargo:rerun-if-changed=../../.git");
            println!("cargo:rerun-if-changed={dir}/HEAD");
            if let Ok(head) = std::fs::read_to_string(format!("{dir}/HEAD")) {
                if let Some(reference) = head.trim().strip_prefix("ref: ") {
                    println!("cargo:rerun-if-changed={dir}/{reference}");
                    println!("cargo:rerun-if-changed={dir}/packed-refs");
                }
            }
        }
    }
}
