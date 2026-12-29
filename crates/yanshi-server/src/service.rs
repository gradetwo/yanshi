//! 工作区/服务：多文档注册表与会话编排（设计文档 3 章服务端）。

type DiskSummaryCache = std::collections::HashMap<String, (Option<(u64, u128)>, DocumentSummary)>;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use yanshi_core::blob::{BlobStore, MemoryBlobStore, DELETE_DOCUMENT_BLOB_GRACE_SECONDS};
use yanshi_core::{Atom, Bbox, ChangesetId, Result, Seq};
use yanshi_render::thumb::ThumbKind;

use crate::document::{
    CommitResult, Document, DocumentSettings, NewDocument, RenderStatus, RenderedPreview,
};
use crate::inflight::InflightRegistry;
use crate::persist::{DocumentMeta, FileStore};
use crate::timings::CommitPhases;
use crate::token::{CapabilityToken, Principal, Role, TransportKind};

/// **★ 等待预览的宽限期 ✓ ★**（毫秒 ✓）：**超过它仍未就绪 ⇒ **就地同步生成**✗**
pub const PREVIEW_PENDING_GRACE_MS: i64 = 200;

/// 确保存在文档级缩略图并返回它的地址（6.2「打开即图片」）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewState {
    /// **已就绪 ✓**：**URL 可直接取图 ✓**。
    Ready(String),
    /// **正在生成 ✗**：**调用方应稍后再取 ✓**（**∴ 不许当成"没有图"✗**）。
    Pending,
    /// **明确不提供 ✓**：**如调用方要求 `Skip` ✓**。
    Unavailable,
}

const PACKAGE_BLOB_ENCODING: &str = "zlib";

/// **每原子的内存估算口径**（P-8/X-1：按冷重开实测校准）。
pub const BYTES_PER_ATOM: u64 = 100 * 1_024;

/// 文档缩略图尺寸档位（7.3 分级；`Skip` 表示不生成）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocThumbSize {
    /// 不生成缩略图。
    Skip,
    /// 64px。
    S64,
    /// 128px。
    S128,
    /// 256px（默认）。
    S256,
}

impl DocThumbSize {
    /// 对应的缩略图类型。
    pub const fn kind(self) -> ThumbKind {
        match self {
            Self::S64 => ThumbKind::Doc64,
            Self::S128 => ThumbKind::Doc128,
            Self::Skip | Self::S256 => ThumbKind::Doc256,
        }
    }

    /// 由参数解析（`64` / `128` / `256` / `false`）。
    pub fn parse(value: &serde_json::Value) -> Self {
        match value {
            serde_json::Value::Bool(false) => Self::Skip,
            serde_json::Value::Bool(true) | serde_json::Value::Null => Self::S256,
            serde_json::Value::Number(number) => match number.as_u64() {
                Some(64) | Some(32) => Self::S64,
                Some(128) => Self::S128,
                _ => Self::S256,
            },
            serde_json::Value::String(text) => match text.as_str() {
                "skip" | "none" | "false" => Self::Skip,
                "64" => Self::S64,
                "128" => Self::S128,
                _ => Self::S256,
            },
            _ => Self::S256,
        }
    }
}

/// 文档摘要（文档列表）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentSummary {
    /// 文档 id。
    pub doc_id: String,
    /// 画布宽。
    pub width: u32,
    /// 画布高。
    pub height: u32,
    /// 原子数。
    pub atoms: usize,
    /// head seq。
    pub head_seq: Seq,
    /// 图层数。
    pub layers: usize,
    /// 对象数。
    pub objects: usize,
    /// 创建时间。
    pub created_at: i64,
    /// 是否已持久化到磁盘。
    pub persisted: bool,
}

/// **已载入文档的内存观测**（C2，期 2）：`Workspace::loaded_documents`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoadedDocumentInfo {
    /// 文档 id。
    pub doc_id: String,
    /// 原子数。
    pub atoms: usize,
    /// 估算驻留字节（原子估算 + 渲染侧常驻缓存实测）。
    pub estimated_bytes: u64,
    /// 位图缓存实测字节。
    pub cache_bytes: u64,
    /// 渲染侧常驻缓存实测字节（池保留 + tile + 位图 + 区域块 +
    pub retained_bytes: u64,
    /// 最近使用序号（工作区单调递增；越大越新，LRU 卸载按它升序）。
    pub last_used_seq: u64,
}

/// **单份文档的会话内存量度**（#11 路线 A/B）：`SessionMemoryStatus`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocMemoryStatus {
    /// 文档 id。
    pub doc_id: String,
    /// 磁盘原子日志字节（无持久层时为 0）。
    pub journal_bytes: u64,
    /// 渲染侧常驻缓存实测字节。
    pub retained_bytes: u64,
    /// 本文档量度合计（journal + retained）。
    pub total_bytes: u64,
}

/// **会话内存回执**（#11 路线 A/B）：进程内全部已载入文档量度
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMemoryStatus {
    /// 全部已载入文档量度之和。
    pub total_bytes: u64,
    /// 警告阈值字节（`YANSHI_SESSION_MEMORY_WARN_MB`，缺省 2048 MB）。
    pub warn_bytes: u64,
    /// 硬闸阈值字节（`YANSHI_SESSION_MEMORY_HARD_MB`，缺省 4096 MB）。
    pub hard_bytes: u64,
    /// 距硬闸的余量（`hard_bytes` 饱和减 `total_bytes`）。
    pub headroom_bytes: u64,
    /// 级别：`ok`（总量 < 警告阈值）、`warn`（警告阈值 ≤ 总量 ≤ 硬闸阈值）、
    pub level: &'static str,
    /// 分文档量度（按 doc_id 排序）。
    pub documents: Vec<DocMemoryStatus>,
    /// 进程 RSS 字节（Linux 下读 `/proc/self/statm`；非 Linux 为 `null`，
    pub process_rss_bytes: Option<u64>,
}

impl SessionMemoryStatus {
    /// 按总量与两档阈值定级别。
    pub(crate) fn level_for(total: u64, warn: u64, hard: u64) -> &'static str {
        if total > hard {
            "over"
        } else if total >= warn {
            "warn"
        } else {
            "ok"
        }
    }
}

/// **文档卸载观测**（C2，期 2）：预算卸载不许静默——计数与最近
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocEvictionStats {
    /// 累计卸载次数。
    pub evictions: u64,
    /// 选候选时因 busy（inflight / 打开的 changeset / transaction）
    pub skipped_busy: u64,
    /// 最近一次被卸载的文档。
    pub last_evicted_doc: Option<String>,
    /// 最近一次卸载的原因。
    pub last_reason: Option<String>,
}

/// **悬空变更集（Stash）** ✓ —— 设计 §12.4 ✓。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Stash {
    /// 悬空变更集 id ✓（`stash_<ULID>` ✓）——`list/apply/discard` 都用它 ✓。
    pub id: String,
    /// 它属于哪份文档 ✓（离线编辑是**针对某一份文档**的 ✓，不是全局的 ✓）。
    pub doc_id: String,
    /// 谁在离线期间做的这些改动 ✓（"分支对比"要显示 ✓）。
    pub actor: String,
    /// 当时那个会话 ✓（原子的 `session` 字段要保留 ✓，否则重放后来源就丢了 ✗）。
    pub session: String,
    /// 搁置时刻（毫秒 ✓），用来排序与展示 ✓。
    pub created_at: i64,
    /// 为什么被搁置 ✓（校验器给的原文 ✓）—— "分支对比"要让人看懂发生了什么 ✓。
    pub reason: String,
    /// **搁置的原子** ✓ —— §900：它们**没有 seq**（从未进日志 ✓），重放时才获得新 seq ✓。
    pub atoms: Vec<yanshi_core::Atom>,
    /// 原子引用到的 blob ✓（随原子一起保存 ✓，§897 ✓）。
    pub blob_refs: Vec<String>,
}

/// **Blob 三级生命周期** ✓（设计 §6.3 ✓）。
#[derive(Clone, Debug, Default)]
pub struct BlobLifecycle {
    /// **本次分级考虑了几份文档** ✓ —— 分类是否可信，看这个数一眼就知道 ✓
    pub documents_considered: usize,
    /// 活跃级的 blob 数 ✓（当前 HEAD 折叠状态引用的 ✓）。
    pub active_count: usize,
    /// 活跃级的字节数 ✓。
    pub active_bytes: u64,
    /// 历史级的 blob 数 ✓（被日志引用但不在当前状态 ✓ —— **保留** ✓）。
    pub history_count: usize,
    /// 历史级的字节数 ✓。
    pub history_bytes: u64,
    /// 孤儿级的 blob 数 ✓（上传后从未被任何原子引用 ✓）。
    pub orphan_count: usize,
    /// 孤儿级的字节数 ✓。
    pub orphan_bytes: u64,
    /// 已过 TTL 的孤儿 ✓ —— **只有这些**可以被回收 ✓。
    pub collectible: Vec<String>,
    /// 可回收孤儿的字节数 ✓。
    pub collectible_bytes: u64,
    /// 各级的**哈希清单** ✓ —— 审计需要 ✓，测试也靠它做"针对具体 blob"的断言 ✓
    pub active_hashes: Vec<String>,
    /// 历史级的哈希清单 ✓。
    pub history_hashes: Vec<String>,
    /// 孤儿级的哈希清单 ✓。
    pub orphan_hashes: Vec<String>,
}

#[path = "service_assets.rs"]
mod service_assets;
pub use service_assets::{resolve_assets_dir, PaletteColor, TextureEntry};

/// 多文档工作区。
/// 工作区多文档容器。
pub struct Workspace {
    store: Arc<dyn BlobStore>,
    /// **在飞变更操作登记表** ✓（外部测试报告 P1 ✓）。
    inflight: Arc<InflightRegistry>,
    documents: BTreeMap<String, Document>,
    persist: Option<FileStore>,
    read_only: bool,
    /// **每个文档上次看到的 `atoms.jsonl` 长度** ✓（第 762 轮，性能）
    disk_len_seen: std::collections::HashMap<String, u64>,
    /// 未载入文档的摘要缓存：`doc_id -> ((atoms_len, atoms_mtime_ns), DocumentSummary)`，避免 `list_documents` O(N×M) 全量重放。
    disk_summary_cache: std::sync::Mutex<DiskSummaryCache>,
    /// **工作区级偏好** ✓（收藏的笔刷、最近使用…… ✓）。
    preferences: BTreeMap<String, Value>,
    /// **随发行包一起发布的资产根目录** ✓（仓库里是 `assets/` ✓）。
    assets_dir: Option<std::path::PathBuf>,
    settings: DocumentSettings,
    created: u64,
    /// **已 `begin` 但尚未 `commit`/`abort` 的变更集** ✓（键 = 文档 + 会话 ✓）。
    open_changesets: BTreeMap<(String, String), ChangesetId>,
    /// **"不按时间出 dab"警告已报过的（会话，笔刷）** ✓（P-16）。
    warned_time_insensitive_brushes: std::collections::HashSet<(String, String)>,
    /// **处于事务中的那些"打开的变更集"** ✓（键同上一张表 ✓）。
    transactions: BTreeMap<(String, String), ChangesetId>,
    /// **悬空变更集** ✓（设计 §12.4 ✓）。带 `FileStore` 时会落到 `<root>/stash/<id>.json` ✓ ——
    stashes: BTreeMap<String, Stash>,
    /// **★ 预览"已入队等待"的起始时刻 ✓ ★**（第 594 轮 ✓；**异步预览设计 ④⑤ ✓**）：
    preview_pending_at: std::collections::BTreeMap<String, i64>,
    /// **C2 文档预算（期 2）：每份已载入文档的最近使用序号**。
    doc_last_used: BTreeMap<String, u64>,
    /// 最近使用序号的单调分配器（与 `doc_last_used` 同源）。
    doc_use_seq: u64,
    /// **C2 卸载留痕**：累计卸载数（不许静默卸载，诊断可见）。
    doc_evictions: u64,
    /// **C2 卸载留痕**：选候选时 busy 文档被跳过的累计数。
    doc_evictions_skipped_busy: u64,
    /// **C2 卸载留痕**：最近一次卸载的 (doc_id, 原因)。
    doc_last_eviction: Option<(String, String)>,
    /// **#11 会话内存采样状态**：成功提交的原子计数（每 100 个
    session_commits: u64,
    /// 上次附加回执时的级别（`ok` / `warn` / `over`，初始 `ok`）。
    session_memory_last_level: &'static str,
}

impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workspace")
            .field("documents", &self.documents.keys().collect::<Vec<_>>())
            .field("persisted", &self.persist.is_some())
            .finish()
    }
}

#[path = "service_package.rs"]
mod service_package;
pub use service_package::ExportStats;
#[cfg(test)]
#[allow(unused_imports)]
use service_package::{
    export_proof_cache, export_proof_lookup, export_proof_remember, MAX_EXPORT_PROOF_ENTRIES,
};

impl Workspace {
    /// **开始一个变更集** ✓（设计 793 的 `begin_changeset` ✓）。
    pub fn begin_changeset(&mut self, doc_id: &str, session: &str) -> Option<ChangesetId> {
        let key = (doc_id.to_owned(), session.to_owned());
        if self.open_changesets.contains_key(&key) {
            return None;
        }
        let changeset = ChangesetId::from(yanshi_core::Changeset::new_id());
        self.open_changesets.insert(key, changeset.clone());
        Some(changeset)
    }

    /// 读当前打开的变更集 ✓（`ctx.commit` 用它决定"这一笔该不该并进去" ✓）。
    pub fn open_changeset(&self, doc_id: &str, session: &str) -> Option<ChangesetId> {
        self.open_changesets
            .get(&(doc_id.to_owned(), session.to_owned()))
            .cloned()
    }

    /// **"不按时间出 dab"警告是否已对这个（会话，笔刷）报过** ✓（P-16）。
    pub fn mark_time_warning_shown(&mut self, session: &str, brush: &str) -> bool {
        !self
            .warned_time_insensitive_brushes
            .insert((session.to_owned(), brush.to_owned()))
    }

    /// **统计 blob 的三级生命周期** ✓（设计 §6.3 ✓，只读 ✓）。
    pub fn blob_decodable(&self, hash: &str) -> bool {
        let Ok(parsed) = hash.parse::<yanshi_core::BlobHash>() else {
            return false;
        };
        match self.persist.as_ref().and_then(|p| p.blob_store().ok()) {
            Some(store) => yanshi_core::blob::BlobStore::get(&store, &parsed).is_ok(),
            None => false,
        }
    }

    /// **工作区根目录**（用于把 `put_blob` 的路径限制在工作区内）✓
    pub fn root_path(&self) -> Option<&std::path::Path> {
        self.persist.as_ref().map(|p| p.root())
    }

    /// **把一个字节块放进内容寻址存储，返回 `blob_hash`** ✓（第 1228 轮；外部 §176/177 要的 `put_blob`）
    pub fn put_blob(&mut self, bytes: &[u8]) -> Result<String> {
        let persist = self.persist.as_ref().ok_or_else(|| {
            crate::tools::err_detail!(
                PreconditionFailed,
                "工作区没有持久化存储 ⇒ 不能写 blob（用 --root 启动才有）"
            )
        })?;
        Ok(persist.blob_store()?.put(bytes)?.to_string())
    }

    /// **统计 blob 的三级生命周期** ✓（设计 §6.3 ✓，只读 ✓）。
    pub fn blob_lifecycle(&mut self, ttl_days: i64, now_ms: i64) -> Result<BlobLifecycle> {
        let known: Vec<String> = match &self.persist {
            Some(persist) => persist.list_documents()?,
            None => self.documents.keys().cloned().collect(),
        };
        const GC_MEMORY_BUDGET_DEFAULT_BYTES: u64 = 1_536 * 1_024 * 1_024; // 1.5 GiB
        let budget_bytes: u64 = std::env::var("YANSHI_GC_MEMORY_BUDGET_MB")
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .map(|mb| mb.saturating_mul(1_024 * 1_024))
            .unwrap_or(GC_MEMORY_BUDGET_DEFAULT_BYTES);
        let mut unloaded_atoms = 0u64;
        for doc_id in &known {
            if !self.documents.contains_key(doc_id) {
                if let Some(persist) = &self.persist {
                    if let Ok(count) = persist.count_atoms_fast(doc_id) {
                        unloaded_atoms += count;
                    }
                }
            }
        }
        let loaded_atoms: u64 = self
            .documents
            .values()
            .map(|document| document.log().len() as u64)
            .sum();
        let estimate = (unloaded_atoms + loaded_atoms).saturating_mul(BYTES_PER_ATOM);
        if estimate > budget_bytes {
            return Err(crate::tools::err_detail!(ResourceExhausted, format!("blob_gc 需要把所有文档载入内存来算引用闭包 ⇒ 估算 **{} MB**（{} 个原子 × ≈100 KB/原子）超过本服务的上限 **{} MB** ⇒ **已拒绝，进程不会被 OOM 杀掉**。出路：① 先 `close_document` 掉不用的文档再跑；② 分阶段跑（关掉一批、跑一次）；③ 真的只需要**计划**时，给 `dry_run:true` 也要走同一条闸（本函数就是它）", estimate / (1_024 * 1_024), unloaded_atoms + loaded_atoms, budget_bytes / (1_024 * 1_024), )));
        }
        use std::collections::BTreeSet;
        let mut log = yanshi_core::AtomLog::new();
        let mut active_manifest: BTreeSet<yanshi_core::BlobHash> = BTreeSet::new();
        let mut extra_roots: BTreeSet<yanshi_core::BlobHash> = BTreeSet::new();
        for document in self.documents.values() {
            for atom in document.log().iter() {
                let _ = log.append(atom.clone());
            }
            active_manifest.extend(document.state().active_blob_manifest());
            extra_roots.extend(document.gc_roots(now_ms)?);
        }
        if let Some(persist) = &self.persist {
            for doc_id in &known {
                if self.documents.contains_key(doc_id) {
                    continue;
                }
                for atom in persist.load_atoms(doc_id)? {
                    extra_roots.extend(atom.all_blob_refs());
                    let _ = log.append(atom);
                }
            }
            extra_roots.extend(persisted_stash_roots(persist)?);
        }
        for stash in self.stashes.values() {
            for atom in &stash.atoms {
                extra_roots.extend(atom.all_blob_refs());
                let _ = log.append(atom.clone());
            }
            for text in &stash.blob_refs {
                if let Ok(hash) = text.parse() {
                    extra_roots.insert(hash);
                }
            }
        }
        let plan = yanshi_core::plan_gc(
            &*self.store,
            &log,
            &active_manifest,
            &extra_roots,
            now_ms,
            ttl_days.max(0) * 24 * 60 * 60,
        )?;
        let mut report = BlobLifecycle {
            documents_considered: known.len(),
            ..BlobLifecycle::default()
        };
        report.active_count = plan.active.len();
        report.active_bytes = plan.active_bytes;
        report.history_count = plan.historical.len();
        report.history_bytes = plan.historical_bytes;
        report.orphan_count = plan.orphans.len();
        report.orphan_bytes = plan.orphan_bytes;
        report.active_hashes = plan.active.iter().map(|hash| hash.to_string()).collect();
        report.history_hashes = plan
            .historical
            .iter()
            .map(|entry| entry.blob_hash.to_string())
            .collect();
        report.orphan_hashes = plan
            .orphans
            .iter()
            .map(|entry| entry.blob_hash.to_string())
            .collect();
        report.collectible = plan
            .expiring
            .iter()
            .map(|entry| entry.blob_hash.to_string())
            .collect();
        report.collectible_bytes = report
            .collectible
            .iter()
            .filter_map(|text| {
                plan.expiring
                    .iter()
                    .find(|entry| &entry.blob_hash.to_string() == text)
                    .map(|entry| entry.size)
            })
            .sum();
        report.active_hashes.sort();
        Ok(report)
    }

    /// **回收已过 TTL 的孤儿 blob** ✓（设计 §6.3 ✓）。
    pub fn collect_orphan_blobs(&mut self, hashes: &[String]) -> Result<(usize, u64)> {
        let mut removed = 0usize;
        let mut freed = 0u64;
        for text in hashes {
            let Ok(hash) = text.parse::<yanshi_core::BlobHash>() else {
                continue;
            };
            let bytes = self.store.size(&hash).unwrap_or(0);
            if self.store.remove(&hash)? {
                removed += 1;
                freed += bytes;
            }
        }
        Ok((removed, freed))
    }

    /// **搁置一批原子** ✓（设计 §12.4 的"悬空变更集" ✓）。
    pub fn stash(
        &mut self,
        doc_id: &str,
        actor: &str,
        session: &str,
        reason: &str,
        atoms: Vec<yanshi_core::Atom>,
    ) -> Result<String> {
        let mut blob_refs: Vec<String> = Vec::new();
        for atom in &atoms {
            for hash in atom.all_blob_refs() {
                let text = hash.to_string();
                if !blob_refs.contains(&text) {
                    blob_refs.push(text);
                }
            }
        }
        let id = format!("stash_{}", yanshi_core::Ulid::new().encode());
        let entry = Stash {
            id: id.clone(),
            doc_id: doc_id.to_owned(),
            actor: actor.to_owned(),
            session: session.to_owned(),
            created_at: self.now_millis(),
            reason: reason.to_owned(),
            atoms,
            blob_refs,
        };
        if let Some(persist) = &self.persist {
            persist.write_stash(&entry)?;
        }
        self.stashes.insert(id.clone(), entry);
        Ok(id)
    }

    /// 列出悬空变更集 ✓（UI 的"分支对比" ✓，§898 ✓）。
    pub fn stashes(&self) -> Vec<&Stash> {
        let mut all: Vec<&Stash> = self.stashes.values().collect();
        all.sort_by_key(|stash| stash.created_at);
        all
    }

    /// 取走一个悬空变更集 ✓（重新提交成功、或用户选择"丢弃" ✓）。
    pub fn take_stash(&mut self, stash_id: &str) -> Result<Option<Stash>> {
        let Some(entry) = self.stashes.remove(stash_id) else {
            return Ok(None);
        };
        if let Some(persist) = &self.persist {
            persist.remove_stash(stash_id)?;
        }
        Ok(Some(entry))
    }

    /// 毫秒时间戳 ✓（Stash 的排序与展示用 ✓）。
    fn now_millis(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as i64)
            .unwrap_or(0)
    }

    /// **开始一个事务** ✓（设计 777 只给了名字 ⇒ 语义见 `transactions` 字段的说明 ✓）。
    pub fn begin_transaction(&mut self, doc_id: &str, session: &str) -> Option<ChangesetId> {
        let changeset = self.begin_changeset(doc_id, session)?;
        self.transactions
            .insert((doc_id.to_owned(), session.to_owned()), changeset.clone());
        Some(changeset)
    }

    /// 当前事务 ✓（`ToolRegistry::call` 用它决定"失败时要不要回滚" ✓）。
    pub fn transaction(&self, doc_id: &str, session: &str) -> Option<ChangesetId> {
        self.transactions
            .get(&(doc_id.to_owned(), session.to_owned()))
            .cloned()
    }

    /// 结束当前事务 ✓（收尾或回滚之后都要调它 ✓）。
    pub fn close_transaction(&mut self, doc_id: &str, session: &str) -> Option<ChangesetId> {
        let key = (doc_id.to_owned(), session.to_owned());
        self.transactions.remove(&key);
        self.open_changesets.remove(&key)
    }

    /// 关闭（收尾或放弃）打开的变更集 ✓。
    pub fn close_changeset(&mut self, doc_id: &str, session: &str) -> Option<ChangesetId> {
        self.open_changesets
            .remove(&(doc_id.to_owned(), session.to_owned()))
    }

    /// **这个工作区会不会把偏好落盘** ✓（纯内存模式 ⇒ 否 ✓）。
    pub fn is_file_backed(&self) -> bool {
        self.persist.is_some()
    }

    /// **读偏好** ✓（给了 `keys` 就只回这几个 ✓ —— 调用方不必把整份偏好都拿走 ✓）。
    pub fn preferences(&self, keys: Option<&[String]>) -> Value {
        let picked: serde_json::Map<String, Value> = match keys {
            Some(keys) => keys
                .iter()
                .filter_map(|key| {
                    self.preferences
                        .get(key)
                        .map(|value| (key.clone(), value.clone()))
                })
                .collect(),
            None => self
                .preferences
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        };
        Value::Object(picked)
    }

    /// **合并写入偏好** ✓（`null` 表示**删掉这个键** ✓ —— 否则"清空收藏"只能靠写空数组 ✓，
    pub fn set_preferences(&mut self, values: &serde_json::Map<String, Value>) -> Result<Value> {
        for (key, value) in values {
            if value.is_null() {
                self.preferences.remove(key);
            } else {
                self.preferences.insert(key.clone(), value.clone());
            }
        }
        if let Some(persist) = &self.persist {
            let path = persist.root().join("preferences.json");
            let text = serde_json::to_string_pretty(&self.preferences(None))
                .unwrap_or_else(|_| "{}".to_owned());
            std::fs::write(&path, text).map_err(|error| {
                crate::tools::err_detail!(
                    PreconditionFailed,
                    format!("写不进偏好文件 {}：{error}", path.display())
                )
            })?;
        }
        let mut pinned = std::collections::BTreeSet::new();
        if let Some(text) = self
            .preferences
            .get("reference.blob_hash")
            .and_then(Value::as_str)
        {
            if let Ok(hash) = text.parse::<yanshi_core::BlobHash>() {
                pinned.insert(hash);
            }
        }
        for document in self.documents.values_mut() {
            document.set_pinned_blobs(pinned.clone());
        }
        Ok(self.preferences(None))
    }

    /// 内存工作区（测试与嵌入式使用）。
    pub fn in_memory(settings: DocumentSettings) -> Self {
        Self::with_store(Arc::new(MemoryBlobStore::new()), settings)
    }

    /// 以指定 Blob 存储构造（测试用：注入失败存储，验 bake 失败路径）。
    pub fn with_store(store: Arc<dyn BlobStore>, settings: DocumentSettings) -> Self {
        Self {
            preview_pending_at: std::collections::BTreeMap::new(),
            doc_last_used: BTreeMap::new(),
            doc_use_seq: 0,
            doc_evictions: 0,
            doc_evictions_skipped_busy: 0,
            doc_last_eviction: None,
            store,
            inflight: Arc::new(InflightRegistry::new()),
            documents: BTreeMap::new(),
            persist: None,
            read_only: false,
            disk_len_seen: std::collections::HashMap::new(),
            disk_summary_cache: std::sync::Mutex::new(std::collections::HashMap::new()),
            assets_dir: None,
            preferences: BTreeMap::new(),
            open_changesets: BTreeMap::new(),
            warned_time_insensitive_brushes: std::collections::HashSet::new(),
            transactions: BTreeMap::new(),
            stashes: BTreeMap::new(),
            settings,
            created: 0,
            session_commits: 0,
            session_memory_last_level: "ok",
        }
    }

    fn from_file_store(persist: FileStore, settings: DocumentSettings) -> Result<Self> {
        let fs_store = persist
            .blob_store()?
            .with_codec(Arc::new(crate::blob_codec::RenderCodec));
        if !persist.is_read_only() {
            let _ = fs_store.sweep_tmp_files();
        }
        let store: Arc<dyn BlobStore> = Arc::new(fs_store);
        let stashes = persist.load_all_stashes().unwrap_or_default();
        Ok(Self {
            preview_pending_at: std::collections::BTreeMap::new(),
            doc_last_used: BTreeMap::new(),
            doc_use_seq: 0,
            doc_evictions: 0,
            doc_evictions_skipped_busy: 0,
            doc_last_eviction: None,
            store,
            inflight: Arc::new(InflightRegistry::new()),
            documents: BTreeMap::new(),
            preferences: read_preferences(&persist),
            read_only: persist.is_read_only(),
            persist: Some(persist),
            disk_len_seen: std::collections::HashMap::new(),
            disk_summary_cache: std::sync::Mutex::new(std::collections::HashMap::new()),
            assets_dir: None,
            settings,
            created: 0,
            open_changesets: BTreeMap::new(),
            warned_time_insensitive_brushes: std::collections::HashSet::new(),
            transactions: BTreeMap::new(),
            stashes,
            session_commits: 0,
            session_memory_last_level: "ok",
        })
    }

    /// 以文件存储构造（打开时加载已有文档索引）。
    pub fn with_file_store(
        root: impl Into<std::path::PathBuf>,
        settings: DocumentSettings,
    ) -> Result<Self> {
        Self::from_file_store(FileStore::open(root)?, settings)
    }

    /// 以只读文件存储构造（不抢写锁，可与写进程共享同一 `--root`）。
    pub fn with_read_only_file_store(
        root: impl Into<std::path::PathBuf>,
        settings: DocumentSettings,
    ) -> Result<Self> {
        Self::from_file_store(FileStore::open_read_only(root)?, settings)
    }

    /// 显式标记工作区只读（用于 `--read-only` 且未指定 `--root` 的内存工作区，统一拦截 WS/导出/资产写盘）。
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// 当前工作区是否处于只读模式（持久化只读或显式只读标记）。
    pub fn is_read_only(&self) -> bool {
        self.read_only || self.persist.as_ref().is_some_and(FileStore::is_read_only)
    }

    /// CAS。
    pub fn store(&self) -> Arc<dyn BlobStore> {
        Arc::clone(&self.store)
    }

    /// **在飞操作登记表的共享句柄** ✓（外部测试报告 P1）。
    pub fn inflight(&self) -> &Arc<InflightRegistry> {
        &self.inflight
    }

    /// 持久化层。
    pub const fn persist(&self) -> Option<&FileStore> {
        self.persist.as_ref()
    }

    /// 设置。
    pub const fn settings(&self) -> &DocumentSettings {
        &self.settings
    }

    /// 已打开的文档 id。
    pub fn document_ids(&self) -> Vec<String> {
        self.documents.keys().cloned().collect()
    }

    /// 新建文档（可选持久化）。
    pub fn create_document(
        &mut self,
        spec: NewDocument,
        actor: &str,
        session: &str,
    ) -> Result<&mut Document> {
        let doc_id = spec.doc_id.clone();
        crate::persist::FileStore::validate_doc_id(&doc_id)?;
        const MAX_CANVAS_EDGE: u32 = 16_384;
        const MAX_CANVAS_PIXELS: u64 = 1 << 28;
        if spec.width > MAX_CANVAS_EDGE || spec.height > MAX_CANVAS_EDGE {
            crate::tools::bail_invalid!(
                "画布单边上限 {MAX_CANVAS_EDGE}（请求 {}×{}）⇒ 超过就必然 OOM，所以在这里拒绝",
                spec.width,
                spec.height
            );
        }
        let pixels = u64::from(spec.width).saturating_mul(u64::from(spec.height));
        if pixels > MAX_CANVAS_PIXELS {
            crate::tools::bail_invalid!("画布总像素上限 {MAX_CANVAS_PIXELS}（请求 {}×{} = {pixels}）⇒ 超过就必然 OOM，所以在这里拒绝", spec.width, spec.height );
        }
        if self.documents.contains_key(&doc_id) {
            return Err(crate::tools::err_detail!(
                PreconditionFailed,
                format!("文档 {doc_id} 已打开")
            ));
        }
        if let Some(persist) = &self.persist {
            persist.ensure_writable("新建文档")?;
            if persist.has_atoms(&doc_id)? {
                return Err(crate::tools::err_detail!(
                    PreconditionFailed,
                    format!("文档 {doc_id} 已存在于磁盘")
                ));
            }
        }
        self.enforce_doc_budget_for_open(&doc_id)?;
        let document = Document::create(
            Arc::clone(&self.store),
            spec.clone(),
            actor,
            session,
            self.settings.clone(),
        )?;
        self.documents.insert(doc_id.clone(), document);
        self.touch_doc(&doc_id);
        self.created += 1;
        self.flush_journal(&doc_id)?;
        if let Some(persist) = &self.persist {
            persist.save_meta(&DocumentMeta {
                doc_id: doc_id.clone(),
                width: spec.width,
                height: spec.height,
                created_at: yanshi_core::now_ms(),
                tokens: Vec::new(),
                tokens_hashed: true,
            })?;
            let document = self.documents.get(&doc_id).expect("刚插入");
            if let Some(snapshot) = document.latest_usable_snapshot() {
                if let Err(error) = persist.save_snapshot(&doc_id, snapshot) {
                    eprintln!("快照落盘失败（不影响提交 ✓）：{error}");
                }
            }
        }
        self.document_mut(&doc_id)
    }

    /// 复制一个文档为**新 id 的副本**（"另存为"）。
    pub fn duplicate_document(
        &mut self,
        from: &str,
        to: &str,
        actor: &str,
        session: &str,
    ) -> Result<usize> {
        crate::persist::FileStore::validate_doc_id(to)?;
        let (width, height, background, atoms) = {
            let source = self.open_document(from)?;
            let state = source.state();
            let atoms: Vec<yanshi_core::Atom> = source.log().atoms().to_vec();
            (state.width, state.height, state.background.clone(), atoms)
        };
        let mut spec = NewDocument::new(to, width, height);
        spec.background = background;
        self.create_document(spec, actor, session)?;
        let mut copied = 0usize;
        for atom in atoms {
            if atom.kind == yanshi_core::AtomKind::CreateDocument {
                continue;
            }
            self.commit(to, atom, actor, false)?;
            copied += 1;
        }
        Ok(copied)
    }

    /// **C2 预算读取**（期 2）：`YANSHI_DOC_MEMORY_BUDGET_MB`
    pub(crate) fn memory_budget_bytes() -> u64 {
        std::env::var("YANSHI_DOC_MEMORY_BUDGET_MB")
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .map(|mb| mb.saturating_mul(1_024 * 1_024))
            .unwrap_or(2_048 * 1_024 * 1_024)
    }

    /// **C2 数量护栏读取**（期 2）：`YANSHI_DOC_MAX_LOADED`
    fn doc_max_loaded() -> usize {
        std::env::var("YANSHI_DOC_MAX_LOADED")
            .ok()
            .and_then(|text| text.trim().parse::<usize>().ok())
            .filter(|count| *count >= 1)
            .unwrap_or(64)
    }

    /// **#11 会话内存闸阈值读取**：`YANSHI_SESSION_MEMORY_WARN_MB`
    pub(crate) fn session_memory_warn_bytes() -> u64 {
        std::env::var("YANSHI_SESSION_MEMORY_WARN_MB")
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .map(|mb| mb.saturating_mul(1_024 * 1_024))
            .unwrap_or(2_048 * 1_024 * 1_024)
    }

    /// **#11 会话内存闸硬阈值读取**：见 `session_memory_warn_bytes`。
    pub(crate) fn session_memory_hard_bytes() -> u64 {
        std::env::var("YANSHI_SESSION_MEMORY_HARD_MB")
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .map(|mb| mb.saturating_mul(1_024 * 1_024))
            .unwrap_or(4_096 * 1_024 * 1_024)
    }

    /// **进程 RSS 字节**（#11 回执的参照量，不作判定）：Linux 下读
    fn process_rss_bytes() -> Option<u64> {
        #[cfg(target_os = "linux")]
        {
            let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
            let resident_pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
            Some(resident_pages.saturating_mul(4096))
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    /// 一份已载入文档的估算驻留：原子口径 + 渲染侧常驻缓存**实测**
    fn estimate_loaded_doc_bytes(document: &Document) -> u64 {
        (document.atom_count() as u64)
            .saturating_mul(BYTES_PER_ATOM)
            .saturating_add(document.renderer_retained_bytes() as u64)
    }

    /// **#11 会话内存量度**（路线 A/B 的同一口径）：进程内全部已载入
    pub(crate) fn session_memory_status(&self) -> SessionMemoryStatus {
        let warn = Self::session_memory_warn_bytes();
        let hard = Self::session_memory_hard_bytes();
        let mut documents = Vec::new();
        let mut total = 0u64;
        for (doc_id, document) in &self.documents {
            let journal = self
                .persist
                .as_ref()
                .map(|persist| persist.journal_len(doc_id).unwrap_or(0))
                .unwrap_or(0);
            let retained = document.renderer_retained_bytes() as u64;
            let doc_total = journal.saturating_add(retained);
            total = total.saturating_add(doc_total);
            documents.push(DocMemoryStatus {
                doc_id: doc_id.clone(),
                journal_bytes: journal,
                retained_bytes: retained,
                total_bytes: doc_total,
            });
        }
        SessionMemoryStatus {
            total_bytes: total,
            warn_bytes: warn,
            hard_bytes: hard,
            headroom_bytes: hard.saturating_sub(total),
            level: SessionMemoryStatus::level_for(total, warn, hard),
            documents,
            process_rss_bytes: Self::process_rss_bytes(),
        }
    }

    /// **#11 路线 A 采样**：成功提交后调用。量度每笔都算（成本与
    fn attach_session_memory_sample(&mut self, result: &mut CommitResult) {
        self.session_commits += 1;
        if self.session_commits % 16 != 0 && self.session_memory_last_level == "ok" {
            return;
        }
        let status = self.session_memory_status();
        if self.session_commits % 100 == 0 || status.level != self.session_memory_last_level {
            self.session_memory_last_level = status.level;
            result.memory_status = Some(status);
        }
    }

    /// **#11 路线 C 硬闸（单条）**：提交**之前**算量度，总量超过
    fn check_session_memory_hard_gate(&self) -> Result<()> {
        if self.session_commits % 16 != 0 && self.session_memory_last_level == "ok" {
            return Ok(());
        }
        let status = self.session_memory_status();
        if status.total_bytes > status.hard_bytes {
            let journal: u64 = status.documents.iter().map(|doc| doc.journal_bytes).sum();
            let retained: u64 = status.documents.iter().map(|doc| doc.retained_bytes).sum();
            return Err(crate::tools::err_detail!(ResourceExhausted, format!("会话内存量度 {} MB（磁盘原子日志 {} MB＋渲染保留 {} MB，分 {} 份文档）超过硬闸上限 {} MB（YANSHI_SESSION_MEMORY_HARD_MB）⇒ 本次提交已拒绝，已有工作不受影响。出路：① 先 close_document 掉不用的文档；② 调高 YANSHI_SESSION_MEMORY_HARD_MB；③ 分段后重试", status.total_bytes / (1_024 * 1_024), journal / (1_024 * 1_024), retained / (1_024 * 1_024), status.documents.len(), status.hard_bytes / (1_024 * 1_024), )));
        }
        Ok(())
    }

    /// **#11 路线 C 硬闸（整批）**：整批先估算，超阈值整批拒绝，
    fn check_session_memory_hard_gate_for_batch(
        &self,
        doc_id: &str,
        atom_count: usize,
    ) -> Result<()> {
        let status = self.session_memory_status();
        let journal = self
            .persist
            .as_ref()
            .map(|persist| persist.journal_len(doc_id).unwrap_or(0))
            .unwrap_or(0);
        let atoms = self
            .documents
            .get(doc_id)
            .map(|document| document.atom_count() as u64)
            .unwrap_or(0);
        let avg = journal.checked_div(atoms).unwrap_or(0);
        let projected = status
            .total_bytes
            .saturating_add(avg.saturating_mul(atom_count as u64));
        if projected > status.hard_bytes {
            return Err(crate::tools::err_detail!(ResourceExhausted, format!("整批 {} 条原子预估提交后会话内存将达 {} MB（当前 {} MB＋预估增量 {} MB），超过硬闸上限 {} MB（YANSHI_SESSION_MEMORY_HARD_MB）⇒ 整批已拒绝，一条原子未落盘。出路：① 先 close_document 掉不用的文档；② 调高 YANSHI_SESSION_MEMORY_HARD_MB；③ 拆小批次后重试", atom_count, projected / (1_024 * 1_024), status.total_bytes / (1_024 * 1_024), projected.saturating_sub(status.total_bytes) / (1_024 * 1_024), status.hard_bytes / (1_024 * 1_024), )));
        }
        Ok(())
    }

    /// 文档是否「使用中」：有 inflight 操作、或有打开的
    fn document_is_busy(&self, doc_id: &str) -> bool {
        self.inflight.op(doc_id).is_some()
            || self
                .open_changesets
                .keys()
                .any(|(doc, _session)| doc == doc_id)
            || self
                .transactions
                .keys()
                .any(|(doc, _session)| doc == doc_id)
    }

    /// 刷新某文档的最近使用序号（LRU 的时钟）。
    fn touch_doc(&mut self, doc_id: &str) {
        self.doc_use_seq += 1;
        let seq = self.doc_use_seq;
        self.doc_last_used.insert(doc_id.to_owned(), seq);
    }

    /// 选卸载候选：已载入文档里**最久未用且空闲**的一份（不含
    fn lru_idle_candidate(&mut self, exclude: &str) -> Option<String> {
        let mut by_age: Vec<(u64, String)> = self
            .documents
            .keys()
            .filter(|id| id.as_str() != exclude)
            .map(|id| (self.doc_last_used.get(id).copied().unwrap_or(0), id.clone()))
            .collect();
        by_age.sort();
        for (_seq, id) in by_age {
            if self.document_is_busy(&id) {
                self.doc_evictions_skipped_busy += 1;
                continue;
            }
            return Some(id);
        }
        None
    }

    /// 执行一次预算卸载（纯内存动作：持久化在盘，下次打开从
    fn evict_document_for_budget(&mut self, doc_id: &str, reason: &str) {
        self.documents.remove(doc_id);
        self.doc_last_used.remove(doc_id);
        self.doc_evictions += 1;
        self.doc_last_eviction = Some((doc_id.to_owned(), reason.to_owned()));
        yanshi_heap::release_heap_to_os();
    }

    /// **C2 预算闸**（期 2）：在真正装入一份**尚未载入**的文档
    fn enforce_doc_budget_for_open(&mut self, incoming_doc_id: &str) -> Result<()> {
        let max_loaded = Self::doc_max_loaded();
        let can_evict = self.persist.is_some();
        while self.documents.len() >= max_loaded {
            if !can_evict {
                return Err(crate::tools::err_detail!(
                    ResourceExhausted,
                    format!(
                        "纯内存模式下已载入文档数达到上限 {max_loaded}（YANSHI_DOC_MAX_LOADED），无法安全卸载已有文档以免丢失数据。请先 close_document 或启用 --root 持久化。"
                    )
                ));
            }
            match self.lru_idle_candidate(incoming_doc_id) {
                Some(victim) => self.evict_document_for_budget(
                    &victim,
                    "数量护栏：已载入文档数达到 YANSHI_DOC_MAX_LOADED 上限",
                ),
                None => break,
            }
        }
        let budget_bytes = Self::memory_budget_bytes();
        let incoming_atoms = match &self.persist {
            Some(persist) => persist.count_atoms_fast(incoming_doc_id).unwrap_or(0),
            None => 0,
        };
        let incoming_estimate = incoming_atoms.saturating_mul(BYTES_PER_ATOM);
        loop {
            let loaded_estimate: u64 = self
                .documents
                .values()
                .map(Self::estimate_loaded_doc_bytes)
                .sum();
            if loaded_estimate.saturating_add(incoming_estimate) <= budget_bytes {
                return Ok(());
            }
            if !can_evict {
                return Err(crate::tools::err_detail!(
                    ResourceExhausted,
                    format!(
                        "纯内存模式下打开文档 {incoming_doc_id} 后估算内存将达 {} MB，超过上限 {} MB（YANSHI_DOC_MEMORY_BUDGET_MB），无法卸载未持久化文档以免丢失数据。",
                        (loaded_estimate + incoming_estimate) / (1_024 * 1_024),
                        budget_bytes / (1_024 * 1_024),
                    )
                ));
            }
            match self.lru_idle_candidate(incoming_doc_id) {
                Some(victim) => self.evict_document_for_budget(
                    &victim,
                    "内存预算：估算总量超过 YANSHI_DOC_MEMORY_BUDGET_MB 上限",
                ),
                None => {
                    return Err(crate::tools::err_detail!(ResourceExhausted, format!("打开文档 {incoming_doc_id} 后已载入文档估算内存将达 {} MB（已载入 {} MB + 待载入约 {} MB），超过上限 {} MB（YANSHI_DOC_MEMORY_BUDGET_MB），且其余已载入文档都在使用中（inflight / 打开的 changeset / transaction）无法卸载⇒ 已拒绝，避免进程被 OOM 杀掉。出路：先 close_document 掉不用的文档，或调高预算。", (loaded_estimate + incoming_estimate) / (1_024 * 1_024), loaded_estimate / (1_024 * 1_024), incoming_estimate / (1_024 * 1_024), budget_bytes / (1_024 * 1_024), )));
                }
            }
        }
    }

    /// **已载入文档的内存观测**（C2 只读出口）：每文档的原子数、
    pub fn loaded_documents(&self) -> Vec<LoadedDocumentInfo> {
        self.documents
            .iter()
            .map(|(doc_id, document)| LoadedDocumentInfo {
                doc_id: doc_id.clone(),
                atoms: document.atom_count(),
                estimated_bytes: Self::estimate_loaded_doc_bytes(document),
                cache_bytes: document.bitmap_cache_stats().bytes as u64,
                retained_bytes: document.renderer_retained_bytes() as u64,
                last_used_seq: self.doc_last_used.get(doc_id).copied().unwrap_or(0),
            })
            .collect()
    }

    /// **卸载观测**（C2）：累计卸载数、busy 跳过数、最近一次留痕。
    pub fn doc_eviction_stats(&self) -> DocEvictionStats {
        DocEvictionStats {
            evictions: self.doc_evictions,
            skipped_busy: self.doc_evictions_skipped_busy,
            last_evicted_doc: self
                .doc_last_eviction
                .as_ref()
                .map(|(doc_id, _reason)| doc_id.clone()),
            last_reason: self
                .doc_last_eviction
                .as_ref()
                .map(|(_doc_id, reason)| reason.clone()),
        }
    }

    /// 打开（或返回已打开的）文档：从磁盘加载日志并重建状态。
    pub fn open_document(&mut self, doc_id: &str) -> Result<&mut Document> {
        crate::persist::FileStore::validate_doc_id(doc_id)?;
        let started = std::time::Instant::now();
        self.open_document_inner(doc_id)?;
        self.touch_doc(doc_id);
        let ms = started.elapsed().as_millis() as u64;
        let document = self.open_document_inner(doc_id)?;
        if document.open_ms() == 0 {
            document.set_open_ms(ms);
        }
        Ok(document)
    }

    fn open_document_inner(&mut self, doc_id: &str) -> Result<&mut Document> {
        if !self.documents.contains_key(doc_id) {
            self.enforce_doc_budget_for_open(doc_id)?;
            let timing = std::env::var_os("YANSHI_OPEN_TIMING").is_some();
            let mut marks: Vec<(&str, std::time::Instant)> = Vec::new();
            let mut mark = |name: &'static str| {
                if timing {
                    let now = std::time::Instant::now();
                    let epoch_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    eprintln!("open_mark epoch_ms={epoch_ms} name={name}");
                    marks.push((name, now));
                }
            };
            mark("open");
            let (atoms, base, render, preview) = match &self.persist {
                Some(persist) => {
                    mark("load_atoms");
                    let (atoms, base) = if let Some(snapshot) = persist.load_latest_snapshot(doc_id)
                    {
                        let tail = persist.load_atoms_since(doc_id, snapshot.seq_at)?;
                        (tail, Some((snapshot.seq_at, snapshot.state)))
                    } else {
                        (persist.load_atoms(doc_id)?, None)
                    };
                    mark("load_render");
                    let render = persist.load_render(doc_id)?;
                    mark("load_preview");
                    let preview = persist.load_preview(doc_id)?;
                    mark("loads_done");
                    (atoms, base, render, preview)
                }
                None => (Vec::new(), None, None, None),
            };
            let atoms_len = atoms.len();
            if atoms.is_empty() && base.is_none() {
                return Err(crate::tools::err_detail!(
                    ReferenceNotFound,
                    format!("文档 {doc_id} 不存在")
                ));
            }
            if timing {
                mark("before_doc_open");
            }
            let mut document = Document::open_from_snapshot(
                Arc::clone(&self.store),
                doc_id,
                base,
                atoms,
                self.settings.clone(),
            )?;
            if timing {
                mark("after_doc_open");
            }
            document.set_atoms_read_on_open(atoms_len as u64);
            if let Some((seq, png)) = render {
                let hash = self.store.put_cache(&png)?;
                if timing {
                    mark("after_render_put");
                }
                document.restore_persisted_render(seq, hash, &png);
            }
            if timing {
                mark("after_render_restore");
            }
            if let Some((seq, png)) = preview {
                let hash = self.store.put_cache(&png)?;
                if timing {
                    mark("after_preview_put");
                }
                document.restore_persisted_preview(seq, hash, &png);
            }
            if let Some(persist) = &self.persist {
                if timing {
                    mark("before_meta");
                }
                if let Some(meta) = persist.load_meta(doc_id)? {
                    let hashed = meta.tokens_hashed;
                    for record in meta.tokens {
                        if hashed {
                            document.authority_mut().restore_digest_with_expiry(
                                &record.token,
                                &record.actor,
                                record.role,
                                record.issued_at,
                                record.expires_at,
                            )?;
                        } else {
                            document.authority_mut().restore_with_expiry(
                                &record.token,
                                &record.actor,
                                record.role,
                                record.issued_at,
                                record.expires_at,
                            )?;
                        }
                    }
                }
            }
            if timing {
                mark("after_meta");
            }
            if timing {
                mark("restore_meta");
                mark("done");
                let mut report = format!("open_timing doc={doc_id} atoms={atoms_len}");
                for pair in marks.windows(2) {
                    report.push_str(&format!(
                        " {}={}ms",
                        pair[0].0,
                        pair[1].1.duration_since(pair[0].1).as_millis()
                    ));
                }
                eprintln!("{report}");
            }
            let head = document.log().head_seq();
            document.set_journal_watermark(head);
            self.documents.insert(doc_id.to_owned(), document);
            let (replayed, unreplayable) = self.materialize_pending_replayable_blobs(doc_id)?;
            if replayed > 0 || unreplayable > 0 {
                if let Some(document) = self.documents.get_mut(doc_id) {
                    document.set_replayed_blobs(replayed);
                    document.set_unreplayable_blobs(unreplayable);
                }
            }
        }
        self.document_mut(doc_id)
    }

    /// 打开或创建（工具层 `open_document` 的语义）。
    pub fn open_or_create(
        &mut self,
        spec: NewDocument,
        actor: &str,
        session: &str,
    ) -> Result<&mut Document> {
        let doc_id = spec.doc_id.clone();
        crate::persist::FileStore::validate_doc_id(&doc_id)?;
        if self.documents.contains_key(&doc_id) {
            return self.document_mut(&doc_id);
        }
        let exists = match &self.persist {
            Some(persist) => persist.has_atoms(&doc_id)?,
            None => false,
        };
        if exists {
            self.open_document(&doc_id)
        } else {
            self.create_document(spec, actor, session)
        }
    }

    /// 只读文档引用。
    pub fn document(&self, doc_id: &str) -> Option<&Document> {
        self.documents.get(doc_id)
    }

    /// **只读判断："这份文档已经存在"** ✓ —— **内存里已打开 ✓ 或磁盘上有它的目录 ✓**。
    pub fn document_exists(&self, doc_id: &str) -> bool {
        let in_memory = self.documents.contains_key(doc_id);
        match &self.persist {
            Some(persist) => persist.doc_dir(doc_id).exists() || in_memory,
            None => in_memory,
        }
    }

    /// 可变文档引用。
    fn gc_inputs(
        &self,
        now: i64,
    ) -> Result<(
        std::collections::BTreeSet<yanshi_core::atom::BlobHash>,
        yanshi_core::log::AtomLog,
        std::collections::BTreeSet<yanshi_core::atom::BlobHash>,
    )> {
        let mut extra_roots: std::collections::BTreeSet<yanshi_core::atom::BlobHash> =
            std::collections::BTreeSet::new();
        for document in self.documents.values() {
            extra_roots.extend(document.gc_roots(now)?);
        }
        if let Some(persist) = &self.persist {
            for doc_id in persist.list_documents()? {
                if self.documents.contains_key(&doc_id) {
                    continue;
                }
                for atom in persist.load_atoms(&doc_id)? {
                    extra_roots.extend(atom.all_blob_refs());
                }
            }
            extra_roots.extend(persisted_stash_roots(persist)?);
        }
        for stash in self.stashes.values() {
            for atom in &stash.atoms {
                extra_roots.extend(atom.all_blob_refs());
            }
            for text in &stash.blob_refs {
                if let Ok(hash) = text.parse() {
                    extra_roots.insert(hash);
                }
            }
        }
        match self.documents.values().next() {
            Some(primary) => Ok((
                extra_roots,
                primary.log().clone(),
                primary.state().active_blob_manifest(),
            )),
            None => Ok((
                extra_roots,
                yanshi_core::log::AtomLog::new(),
                std::collections::BTreeSet::new(),
            )),
        }
    }

    /// **工作区级** GC 计划（不删除任何东西）。用于干跑与容量报告。
    pub fn plan_garbage(&self, now: i64) -> Result<yanshi_core::blob::GcPlan> {
        self.plan_garbage_with_ttl(now, self.settings.orphan_ttl_seconds)
    }

    /// 同上，但显式指定 TTL（调用方可能希望更激进地回收刚产生的孤儿）。
    pub fn plan_garbage_with_ttl(
        &self,
        now: i64,
        ttl_seconds: i64,
    ) -> Result<yanshi_core::blob::GcPlan> {
        let (extra_roots, log, manifest) = self.gc_inputs(now)?;
        yanshi_core::blob::plan_gc(
            &*self.store,
            &log,
            &manifest,
            &extra_roots,
            now,
            ttl_seconds,
        )
    }

    /// 内部：旧的 run_gc 计划路径（保留给诊断使用）。
    #[allow(dead_code)]
    fn plan_garbage_via_run_gc(&self, now: i64) -> Result<yanshi_core::blob::GcPlan> {
        let (extra_roots, log, manifest) = self.gc_inputs(now)?;
        let (_, plan) = yanshi_core::blob::run_gc(
            &*self.store,
            &log,
            &manifest,
            &extra_roots,
            now,
            self.settings.orphan_ttl_seconds,
        )?;
        Ok(plan)
    }

    /// **工作区级**孤儿回收（设计 6.3）：根集 = **所有文档**的日志引用闭包 ∪ 各自活跃 Manifest。
    pub fn collect_garbage(
        &self,
        now: i64,
    ) -> Result<(yanshi_core::blob::GcReport, yanshi_core::blob::GcPlan)> {
        self.collect_garbage_with_ttl(now, self.settings.orphan_ttl_seconds)
    }

    /// 同上，但显式指定 TTL。
    pub fn collect_garbage_with_ttl(
        &self,
        now: i64,
        ttl_seconds: i64,
    ) -> Result<(yanshi_core::blob::GcReport, yanshi_core::blob::GcPlan)> {
        let (extra_roots, log, manifest) = self.gc_inputs(now)?;
        yanshi_core::blob::run_gc(
            &*self.store,
            &log,
            &manifest,
            &extra_roots,
            now,
            ttl_seconds,
        )
    }

    /// **取可变文档引用** ✓（**只在内存里找** ✗ —— 不加载 ✓、不创建 ✓）。
    pub fn document_mut(&mut self, doc_id: &str) -> Result<&mut Document> {
        self.documents.get_mut(doc_id).ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, format!("文档 {doc_id} 未打开"))
        })
    }

    /// 关闭文档（释放内存；持久化内容保留）。
    pub fn close_document(&mut self, doc_id: &str) -> bool {
        self.doc_last_used.remove(doc_id);
        let removed = self.documents.remove(doc_id).is_some();
        if removed {
            yanshi_heap::release_heap_to_os();
        }
        removed
    }

    /// **★ 重新从磁盘加载某文档（`--watch` 用 ✓，2026-10-15 ✓）★**
    pub fn reload_document(&mut self, doc_id: &str) -> Result<&mut Document> {
        self.close_document(doc_id);
        self.open_document(doc_id)
    }
    /// **诊断出口**：`disk_len_seen` 里还有多少条 ✓（第 767 轮，给判据用）
    pub fn disk_len_cache_entries(&self) -> usize {
        self.disk_len_seen.len()
    }

    /// **真正删掉一份文档** ✓（原子日志与元数据从磁盘上一并移除 ✓）。
    pub fn delete_document(&mut self, doc_id: &str) -> Result<Value> {
        if doc_id.is_empty()
            || doc_id.contains('/')
            || doc_id.contains('\\')
            || doc_id.contains("..")
        {
            crate::tools::bail_invalid!("文档 id 不合法：{doc_id:?}");
        }
        let subscribers = self
            .documents
            .get(doc_id)
            .map(|document| document.broadcaster().len())
            .unwrap_or(0);
        if subscribers > 0 {
            return Err(crate::tools::err_detail!(Conflict, format!("文档 {doc_id} 正在使用中（{subscribers} 个实时连接）⇒ 先关掉正在打开它的标签页 / 客户端，再删除" )));
        }
        let dir = self.persist.as_ref().map(|persist| persist.doc_dir(doc_id));
        let persisted = dir.as_ref().map(|path| path.exists()).unwrap_or(false);
        let in_memory = self.documents.contains_key(doc_id);
        if !in_memory && !persisted {
            return Err(crate::tools::err_detail!(
                ReferenceNotFound,
                format!("文档 {doc_id} 不存在 ⇒ 没有可删除的东西")
            ));
        }
        let referenced_by_target = self.document_blob_roots(doc_id)?;
        let referenced_elsewhere = self.referenced_blobs_except(Some(doc_id))?;
        let only_here: Vec<String> = referenced_by_target
            .difference(&referenced_elsewhere)
            .map(|hash| hash.to_string())
            .collect();
        let now = yanshi_core::now_ms();
        let ages: std::collections::BTreeMap<String, i64> = self
            .store()
            .list()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| (entry.blob_hash.to_string(), entry.age_seconds(now)))
                    .collect()
            })
            .unwrap_or_default();
        let mut deletable: Vec<String> = Vec::new();
        let mut deferred_fresh = 0usize;
        for hash in &only_here {
            let old_enough = ages
                .get(hash)
                .map(|age| *age >= DELETE_DOCUMENT_BLOB_GRACE_SECONDS)
                .unwrap_or(false);
            if old_enough {
                deletable.push(hash.clone());
            } else {
                deferred_fresh += 1;
            }
        }
        let mut freed_bytes = 0u64;
        if let Some(dir) = &dir {
            if persisted {
                freed_bytes = directory_bytes(dir);
                if let Some(persist) = self.persist.as_ref() {
                    persist.close_journal_handle(doc_id);
                }
                std::fs::remove_dir_all(dir).map_err(|error| {
                    crate::tools::err_detail!(
                        PreconditionFailed,
                        format!(
                            "删不掉文档目录 {}：{error} ⇒ 文档保持原样（没有半删状态）",
                            dir.display()
                        )
                    )
                })?;
            }
        }
        let removed_from_memory = self.documents.remove(doc_id).is_some();
        if removed_from_memory {
            yanshi_heap::release_heap_to_os();
        }
        self.disk_len_seen.remove(doc_id);
        let (blobs_deleted, blob_bytes_freed) = self.collect_orphan_blobs(&deletable)?;
        Ok(json!({
            "ok": true,
            "deleted": true,
            "doc_id": doc_id,
            "freed_bytes": freed_bytes,
            "removed_from_memory": removed_from_memory,
            "blobs_referenced": referenced_by_target.len(),
            "blobs_deleted": blobs_deleted,
            "blob_bytes_freed": blob_bytes_freed,
            "blobs_shared_kept": referenced_by_target
                .intersection(&referenced_elsewhere)
                .count(),
            "blobs_deferred_fresh": deferred_fresh,
            "note": format!("文档目录已删；只删了**只有这份文档引用**的 blob，被别的文档或 Stash 引用的一律保留；**别的来源的孤儿不动**（孤儿回收是 collect_garbage 的事，不是删除的事）；刚写入不久（{} 秒内）的 blob 即使只有这份文档引用也暂不删（别的服务可能正要 import），留给 TTL GC 当孤儿回收，个数见 blobs_deferred_fresh", DELETE_DOCUMENT_BLOB_GRACE_SECONDS),
        }))
    }

    /// **某一份文档引用到的 blob 集合** ✓（日志的引用闭包 ＋ 活跃 Manifest ✓）。
    fn document_blob_roots(
        &self,
        doc_id: &str,
    ) -> Result<std::collections::BTreeSet<yanshi_core::BlobHash>> {
        let mut roots = std::collections::BTreeSet::new();
        if let Some(document) = self.documents.get(doc_id) {
            roots.extend(document.log().blob_roots());
            roots.extend(document.state().active_blob_manifest());
            return Ok(roots);
        }
        if let Some(persist) = &self.persist {
            for atom in persist.load_atoms(doc_id)? {
                roots.extend(atom.all_blob_refs());
            }
        }
        Ok(roots)
    }

    /// **除 `skip` 之外，整个工作区引用到的 blob** ✓
    fn referenced_blobs_except(
        &self,
        skip: Option<&str>,
    ) -> Result<std::collections::BTreeSet<yanshi_core::BlobHash>> {
        let mut roots = std::collections::BTreeSet::new();
        for (doc_id, document) in &self.documents {
            if Some(doc_id.as_str()) == skip {
                continue;
            }
            roots.extend(document.log().blob_roots());
            roots.extend(document.state().active_blob_manifest());
        }
        if let Some(persist) = &self.persist {
            for doc_id in persist.list_documents()? {
                if Some(doc_id.as_str()) == skip || self.documents.contains_key(&doc_id) {
                    continue;
                }
                for atom in persist.load_atoms(&doc_id)? {
                    roots.extend(atom.all_blob_refs());
                }
            }
            roots.extend(persisted_stash_roots(persist)?);
        }
        for stash in self.stashes.values() {
            for atom in &stash.atoms {
                roots.extend(atom.all_blob_refs());
            }
            for text in &stash.blob_refs {
                if let Ok(hash) = text.parse() {
                    roots.insert(hash);
                }
            }
        }
        Ok(roots)
    }

    /// 文档列表（磁盘上的也包含，标记 `persisted`）。
    pub fn list_documents(&self) -> Result<Vec<DocumentSummary>> {
        let mut summaries: BTreeMap<String, DocumentSummary> = BTreeMap::new();
        for (doc_id, document) in &self.documents {
            summaries.insert(
                doc_id.clone(),
                DocumentSummary {
                    doc_id: doc_id.clone(),
                    width: document.state().width,
                    height: document.state().height,
                    atoms: document.atom_count(),
                    head_seq: document.head_seq(),
                    layers: document
                        .state()
                        .layers
                        .values()
                        .filter(|layer| !layer.is_deleted())
                        .count(),
                    objects: document
                        .state()
                        .objects
                        .values()
                        .filter(|object| !object.is_deleted())
                        .count(),
                    created_at: document.created_at(),
                    persisted: self.persist.is_some(),
                },
            );
        }
        if let Some(persist) = &self.persist {
            let mut uncached: Vec<(String, Option<(u64, u128)>)> = Vec::new();
            {
                let cache = self
                    .disk_summary_cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                for doc_id in persist.list_documents()? {
                    if summaries.contains_key(&doc_id) {
                        continue;
                    }
                    let fp = persist.atoms_fingerprint(&doc_id);
                    if let Some((_, summary)) =
                        cache.get(&doc_id).filter(|(cached_fp, _)| *cached_fp == fp)
                    {
                        summaries.insert(doc_id, summary.clone());
                    } else {
                        uncached.push((doc_id, fp));
                    }
                }
            }

            let compute_summary = |doc_id: &str| -> Result<DocumentSummary> {
                let meta = persist.load_meta(doc_id)?;
                if let Some(snap) = persist.load_latest_snapshot(doc_id) {
                    let tail = persist.load_atoms_since(doc_id, snap.seq_at)?;
                    let needs_full = tail.iter().any(|atom| {
                        matches!(
                            atom.kind,
                            yanshi_core::AtomKind::Revert
                                | yanshi_core::AtomKind::Reapply
                                | yanshi_core::AtomKind::DeclareHead
                        )
                    });
                    if !needs_full {
                        let total_atoms = persist.count_atoms_fast(doc_id)? as usize;
                        let head_seq = tail.last().map(|atom| atom.seq).unwrap_or(snap.seq_at);
                        let state = if tail.is_empty() {
                            snap.state
                        } else {
                            yanshi_core::fold::fold_atoms(snap.state, &tail).state
                        };
                        return Ok(DocumentSummary {
                            doc_id: doc_id.to_owned(),
                            width: if state.width > 0 {
                                state.width
                            } else {
                                meta.as_ref().map_or(0, |meta| meta.width)
                            },
                            height: if state.height > 0 {
                                state.height
                            } else {
                                meta.as_ref().map_or(0, |meta| meta.height)
                            },
                            atoms: total_atoms,
                            head_seq,
                            layers: state.alive_layer_count(),
                            objects: state.alive_object_count(),
                            created_at: meta.as_ref().map(|meta| meta.created_at).unwrap_or(0),
                            persisted: true,
                        });
                    }
                }
                let atoms = persist.load_atoms(doc_id)?;
                let folded = yanshi_core::fold::fold_atoms(
                    yanshi_core::state::DocumentState::default(),
                    &atoms,
                );
                Ok(DocumentSummary {
                    doc_id: doc_id.to_owned(),
                    width: if folded.state.width > 0 {
                        folded.state.width
                    } else {
                        meta.as_ref().map_or(0, |meta| meta.width)
                    },
                    height: if folded.state.height > 0 {
                        folded.state.height
                    } else {
                        meta.as_ref().map_or(0, |meta| meta.height)
                    },
                    atoms: atoms.len(),
                    head_seq: atoms.last().map(|atom| atom.seq).unwrap_or(0),
                    layers: folded.state.alive_layer_count(),
                    objects: folded.state.alive_object_count(),
                    created_at: meta.as_ref().map(|meta| meta.created_at).unwrap_or(0),
                    persisted: true,
                })
            };

            let workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .min(uncached.len())
                .min(8);
            let computed: Vec<_> = if workers > 1 {
                let chunk_size = uncached.len().div_ceil(workers);
                let mut results = Vec::with_capacity(uncached.len());
                std::thread::scope(|scope| {
                    let handles: Vec<_> = uncached
                        .chunks(chunk_size)
                        .map(|chunk| {
                            scope.spawn(move || {
                                chunk
                                    .iter()
                                    .map(|(doc_id, fp)| {
                                        let res = compute_summary(doc_id);
                                        (doc_id.clone(), *fp, res)
                                    })
                                    .collect::<Vec<_>>()
                            })
                        })
                        .collect();
                    for h in handles {
                        results.extend(h.join().expect("summary worker panicked"));
                    }
                });
                results
            } else {
                uncached
                    .into_iter()
                    .map(|(doc_id, fp)| {
                        let res = compute_summary(&doc_id);
                        (doc_id, fp, res)
                    })
                    .collect()
            };

            let mut cache = self
                .disk_summary_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for (doc_id, fp, res) in computed {
                let summary = res?;
                cache.insert(doc_id.clone(), (fp, summary.clone()));
                summaries.insert(doc_id, summary);
            }
        }
        Ok(summaries.into_values().collect())
    }

    /// 提交原子并落盘（服务端权威路径）。
    pub fn commit(
        &mut self,
        doc_id: &str,
        atom: Atom,
        actor: &str,
        owner: bool,
    ) -> Result<CommitResult> {
        self.commit_timed(doc_id, atom, actor, owner, &mut CommitPhases::default())
    }

    /// **`commit` 的带计时版本** ✓（外部测试报告 P2）：分项耗时写进 `phases` ✓（微秒 ✓）。
    pub fn commit_timed(
        &mut self,
        doc_id: &str,
        atom: Atom,
        actor: &str,
        owner: bool,
        phases: &mut CommitPhases,
    ) -> Result<CommitResult> {
        if let Some(persist) = &self.persist {
            persist.ensure_writable("提交原子")?;
        }
        self.check_session_memory_hard_gate()?;
        let attempt = {
            let document = self.document_mut(doc_id)?;
            document.commit_as_timed(atom, actor, owner, None, phases)
        };
        let journal_started = std::time::Instant::now();
        self.journal(doc_id)?;
        let mut result = attempt?;
        phases.log_us = phases
            .log_us
            .saturating_add(journal_started.elapsed().as_micros() as u64);
        self.attach_session_memory_sample(&mut result);
        Ok(result)
    }

    /// 以变更集提交多个原子（batch，5.6）。
    pub fn commit_changeset(
        &mut self,
        doc_id: &str,
        atoms: Vec<Atom>,
        actor: &str,
        owner: bool,
        changeset_id: ChangesetId,
    ) -> Result<Vec<CommitResult>> {
        self.commit_changeset_timed(
            doc_id,
            atoms,
            actor,
            owner,
            changeset_id,
            &mut CommitPhases::default(),
        )
    }

    /// **`commit_changeset` 的带计时版本** ✓：各原子分项耗时**累加**进 `phases` ✓。
    pub fn commit_changeset_timed(
        &mut self,
        doc_id: &str,
        atoms: Vec<Atom>,
        actor: &str,
        owner: bool,
        changeset_id: ChangesetId,
        phases: &mut CommitPhases,
    ) -> Result<Vec<CommitResult>> {
        if let Some(persist) = &self.persist {
            persist.ensure_writable("批量提交原子")?;
        }
        self.check_session_memory_hard_gate_for_batch(doc_id, atoms.len())?;
        let mut results = Vec::with_capacity(atoms.len());
        for atom in atoms {
            let attempt = {
                let document = self.document_mut(doc_id)?;
                document.commit_as_timed(atom, actor, owner, Some(changeset_id.clone()), phases)
            };
            let journal_started = std::time::Instant::now();
            self.journal(doc_id)?;
            let mut result = attempt?;
            phases.log_us = phases
                .log_us
                .saturating_add(journal_started.elapsed().as_micros() as u64);
            self.attach_session_memory_sample(&mut result);
            results.push(result);
        }
        Ok(results)
    }
}

#[path = "service_ops.rs"]
mod service_ops;

fn void_seq(slot: &mut Option<(u64, Vec<u8>)>, seq: u64, png: Vec<u8>) {
    match slot.take() {
        Some((existing_seq, existing_png)) => {
            let use_seq = if existing_seq != 0 { existing_seq } else { seq };
            let use_png = if existing_png.is_empty() {
                png
            } else {
                existing_png
            };
            *slot = Some((use_seq, use_png));
        }
        None => *slot = Some((seq, png)),
    }
}

fn read_preferences(persist: &FileStore) -> BTreeMap<String, Value> {
    let path = persist.root().join("preferences.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map.into_iter().collect(),
        _ => BTreeMap::new(),
    }
}

fn directory_bytes(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            total = total.saturating_add(directory_bytes(&entry.path()));
        } else if let Ok(metadata) = entry.metadata() {
            total = total.saturating_add(metadata.len());
        }
    }
    total
}

fn persisted_stash_roots(
    persist: &FileStore,
) -> Result<std::collections::BTreeSet<yanshi_core::BlobHash>> {
    let mut roots = std::collections::BTreeSet::new();
    for stash in persist.load_all_stashes()?.values() {
        for atom in &stash.atoms {
            roots.extend(atom.all_blob_refs());
        }
        for text in &stash.blob_refs {
            if let Ok(hash) = text.parse() {
                roots.insert(hash);
            }
        }
    }
    Ok(roots)
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod service_tests;
