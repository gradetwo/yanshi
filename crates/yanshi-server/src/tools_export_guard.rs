//! 导出路径沙箱、失败清理守卫与多文档导出结果缓存（统一收口）。

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use yanshi_core::Result;

use super::ToolContext;

pub(super) type ExportResultKey = (String, String, u64, bool, String);
pub(super) type ExportResultValue = (Vec<u8>, crate::service::ExportStats);

const EXPORT_RESULT_CACHE_CAP: usize = 16;

struct ExportResultCache {
    map: HashMap<ExportResultKey, ExportResultValue>,
    order: VecDeque<ExportResultKey>,
}

static EXPORT_RESULT_CACHE: OnceLock<Mutex<ExportResultCache>> = OnceLock::new();

fn export_result_cache() -> &'static Mutex<ExportResultCache> {
    EXPORT_RESULT_CACHE.get_or_init(|| {
        Mutex::new(ExportResultCache {
            map: HashMap::new(),
            order: VecDeque::new(),
        })
    })
}

pub(super) fn export_result_lookup(key: &ExportResultKey) -> Option<ExportResultValue> {
    export_result_cache()
        .lock()
        .ok()
        .and_then(|guard| guard.map.get(key).cloned())
}

pub(super) fn export_result_remember(key: ExportResultKey, value: ExportResultValue) {
    if let Ok(mut guard) = export_result_cache().lock() {
        if let Some(existing) = guard.map.get_mut(&key) {
            *existing = value;
            return;
        }
        while guard.map.len() >= EXPORT_RESULT_CACHE_CAP {
            if let Some(oldest) = guard.order.pop_front() {
                guard.map.remove(&oldest);
            } else {
                guard.map.clear();
                break;
            }
        }
        guard.order.push_back(key.clone());
        guard.map.insert(key, value);
    }
}

pub(super) fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(Component::RootDir);
                }
            }
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn export_root_for(workspace_root: Option<&Path>) -> PathBuf {
    std::env::var("YANSHI_EXPORT_DIR")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| match workspace_root {
            Some(root) => root.join("exports"),
            None => PathBuf::from("exports"),
        })
}

/// 解析目标路径的规范化形式：沿父目录上溯到最近已存在的祖先做 `canonicalize`（防符号链接逃逸），
/// 再拼回尚未创建的尾部组件。
fn canonicalize_with_nonexistent_tail(path: &Path) -> Result<PathBuf> {
    let mut cur = path;
    let mut tail: Vec<OsString> = Vec::new();
    while std::fs::symlink_metadata(cur).is_err() {
        let Some(name) = cur.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
    }
    let mut base = std::fs::canonicalize(cur).unwrap_or_else(|_| normalize_lexically(cur));
    for part in tail.into_iter().rev() {
        base.push(part);
    }
    Ok(base)
}

pub(crate) fn guarded_output_path(ctx: &ToolContext<'_>, raw: &str) -> Result<PathBuf> {
    if ctx.workspace.is_read_only() {
        return Err(err_detail!(
            PermissionDenied,
            format!("工作区处于只读模式（--read-only）⇒ 拒绝向磁盘写出导出文件 {raw}")
        ));
    }
    let candidate = Path::new(raw);
    let root = export_root_for(ctx.workspace.root_path());
    let normalized = normalize_lexically(candidate);
    if let Err(error) = std::fs::create_dir_all(&root) {
        return Err(err_detail!(
            PreconditionFailed,
            format!(
                "导出目录 {} 建不出来 ⇒ {error}（可用 YANSHI_EXPORT_DIR 指定一个可写目录）",
                root.display()
            )
        ));
    }
    let canonical_root =
        std::fs::canonicalize(&root).unwrap_or_else(|_| normalize_lexically(&root));
    let canonical_temp = std::fs::canonicalize(std::env::temp_dir())
        .unwrap_or_else(|_| normalize_lexically(&std::env::temp_dir()));
    if normalized.is_absolute() {
        let canonical_target = canonicalize_with_nonexistent_tail(&normalized)?;
        let inside = canonical_target.starts_with(&canonical_root)
            || canonical_target.starts_with(&canonical_temp);
        if !inside {
            return Err(err_detail!(
                PreconditionFailed,
                format!(
                    "拒绝写 {raw}：只能写进导出目录（缺省 <root>/exports 或 ./exports，可用 YANSHI_EXPORT_DIR 改）或系统临时目录；当前导出目录：{}",
                    canonical_root.display()
                )
            ));
        }
        return Ok(canonical_target);
    }
    if candidate
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(err_detail!(
            PreconditionFailed,
            format!("拒绝写 {raw}：路径里不许出现 ..（导出目录内的相对路径才行）")
        ));
    }
    let joined = root.join(candidate.strip_prefix("exports").unwrap_or(candidate));
    let canonical_target = canonicalize_with_nonexistent_tail(&joined)?;
    if !canonical_target.starts_with(&canonical_root) {
        return Err(err_detail!(
            PreconditionFailed,
            format!(
                "拒绝写 {raw}：解析符号链接后超出导出目录 {}",
                canonical_root.display()
            )
        ));
    }
    Ok(canonical_target)
}

pub(crate) struct DeleteTargetOnFailure {
    path: Option<PathBuf>,
    existed_before: bool,
}

impl DeleteTargetOnFailure {
    pub(crate) fn new(path: Option<PathBuf>) -> Self {
        let existed_before = path
            .as_ref()
            .is_some_and(|p| std::fs::symlink_metadata(p).is_ok());
        Self {
            path,
            existed_before,
        }
    }

    /// 成功时调用：此后 `Drop` 不再删文件。
    pub(crate) fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for DeleteTargetOnFailure {
    fn drop(&mut self) {
        if !self.existed_before {
            if let Some(path) = &self.path {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}
