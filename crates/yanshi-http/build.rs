//! **把"这一版是哪一版"编进二进制** ✓ —— 用户提的排查建议 ✓。
//!
//! **为什么值得** ✓：拿到一个 release 包或一个正在跑的服务 ✓，第一句话往往是
//! "**这是哪个 commit 的构建**" ✓。把它编进去 ✓，就不用再问、也不用再猜 ✓。
//!
//! **零依赖做法** ✓：`Command::new("git")` 取短 hash ✓（取不到就写 `unknown` ✓，**不失败** ✗）、
//! `date -u` 取 UTC 时间 ✓（同样有退回 ✓）⇒ 没有 git 的环境里照样能编 ✓。
//!
//! **`-dirty` 后缀** ✓：工作区有未提交改动时标出来 ✓ —— 测试时**最怕**"跑的不是那版代码" ✗，
//! 这一后缀把那种情况**摆在明面上** ✓。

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
///
/// **∴ 为什么需要它 ✗**：**SW 的缓存名是** `yanshi-shell-<BUILD_ID>`** ✓
///   ⇒ **∴ 而 `BUILD_ID` **原来只有 commit** ✓
///     ⇒ **∴ 于是**：**同一个 commit 内改资产**（**`viewer-app.js`／`brush-local.js`／
///       `service-worker.js` ✓）**不会换缓存名** ✓
///       ⇒ **∴ 浏览器**继续用**旧外壳**✗ ⇒ **∴ 改了代码却看不出变化** ✓ ★**** ✓✓
///
/// **∴ 做法 ✗**：**递归**列出 `assets/` 下的文件**✗
///   ⇒ **∴ 按**相对路径**排序**（**∴ 保证**顺序稳定 ✓）
///     ⇒ **∴ 把**路径 ＋ 长度 ＋ 内容**喂进 `DefaultHasher`** ✓
///       ⇒ **∴ 输出** 8 位十六进制** ✓ ★**** ✓✓
///   **∴ 任何**内容变化**都会**改变它** ✓ ⇒ **∴ 缓存名**随之改变** ✓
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
    // **commit** ✓：短 hash + 脏标记 ✓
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
    //     而不改 commit**
    //     ```
    //     const CACHE = "yanshi-shell-927f61a9-dirty"   ← 服务端实际送的
    //     ```
    let fingerprint = assets_fingerprint("assets");
    let commit = format!("{commit}-{fingerprint}");
    let built = run("date", &["-u", "+%Y-%m-%d %H:%M UTC"]).unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=YANSHI_COMMIT={commit}");
    println!("cargo:rustc-env=YANSHI_BUILD_TIME={built}");
    //     ⇒ **∴ 但 `build.rs` **不重跑** ⇒ **∴ `YANSHI_COMMIT` **还是旧的****
    println!("cargo:rerun-if-changed=assets");
    // **commit 变了要重编** ✓（否则改了代码却还报旧 hash ✗）。
    //
    // —— **只是分支名，不含 commit 哈希** ✗ ⇒ **每次提交都不会改动这个文件** ✗
    // `YANSHI_COMMIT` **冻在**"最后一次因别的原因重建"时的哈希 ✓。
    //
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
