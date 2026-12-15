//! Blob 内容寻址存储、提交顺序协议与三级生命周期（设计文档 6.3 / 原则 21）。

use crate::atom::{BlobHash, BlobRef};
use crate::error::{ErrorCode, ErrorContext, Result, YanshiError};
use crate::ids::now_ms;
use crate::log::AtomLog;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// 孤儿 blob 的默认 TTL：7 天（设计文档 6.3）。
pub const DEFAULT_ORPHAN_TTL_SECONDS: i64 = 7 * 24 * 60 * 60;

/// **删除文档时删 blob 的年龄门槛（秒）**：只有比这更老的 blob 才随文档删除而删。
pub const DELETE_DOCUMENT_BLOB_GRACE_SECONDS: i64 = 60;

/// 超过该字节数的 payload 必须走 CAS（设计文档 6.3），定义见 [`crate::atom`]。
pub use crate::atom::CAS_THRESHOLD_BYTES;

/// blob 生命周期级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobTier {
    /// 当前折叠状态引用：热存储。
    Active,
    /// 被日志引用但不在当前折叠状态：冷归档，永不因 GC 删除。
    Historical,
    /// 从未被任何原子引用：TTL 到期后清理。
    Orphan,
}

/// CAS 中的一个条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobEntry {
    /// 内容哈希。
    pub blob_hash: BlobHash,
    /// 字节数。
    pub size: u64,
    /// 写入时间（Unix 毫秒）。
    pub created_at: i64,
}

impl BlobEntry {
    /// 距 `now` 的存活秒数。
    pub fn age_seconds(&self, now: i64) -> i64 {
        ((now - self.created_at) / 1000).max(0)
    }
}

/// **blob 的存储编码** ✓ —— 让存储层能压/解，同时**不破坏内容寻址** ✓。
pub trait BlobCodec: Send + Sync + std::fmt::Debug {
    /// 明文 ⇒ 落盘字节（**必须是** [`BlobCodec::decode`] 能还原的形式 ✓）。
    fn encode(&self, plain: &[u8]) -> Vec<u8>;

    /// 落盘字节 ⇒ 明文；**不是本编码能认的形式就回 `None`** ✓（调用方据此报错，绝不返回垃圾 ✗）。
    fn decode(&self, stored: &[u8]) -> Option<Vec<u8>>;
}

/// **原样**（缺省）✓：内存存储与测试用它 ✓ —— 不压、也不多一次拷贝语义上的歧义 ✓。
#[derive(Debug)]
pub struct PlainCodec;

impl BlobCodec for PlainCodec {
    fn encode(&self, plain: &[u8]) -> Vec<u8> {
        plain.to_vec()
    }

    fn decode(&self, stored: &[u8]) -> Option<Vec<u8>> {
        Some(stored.to_vec())
    }
}

/// 内容寻址存储接口。
pub trait BlobStore: Send + Sync {
    /// **本存储是否遇到过"文件系统不支持 fsync"** ✓（真实用户报的第 2 条 ✓）。
    fn unsupported_sync(&self) -> bool {
        false
    }

    /// 写入内容并返回哈希（同哈希幂等去重）。
    fn put(&self, bytes: &[u8]) -> Result<BlobHash>;

    /// **写入"可重建的缓存"内容** ✓（第 1400 轮 ✓）：**内容寻址与去重语义与 `put` 完全相同** ✗，
    fn put_cache(&self, bytes: &[u8]) -> Result<BlobHash> {
        self.put(bytes)
    }

    /// 读取内容。
    fn get(&self, hash: &BlobHash) -> Result<Vec<u8>>;

    /// 是否存在。
    fn exists(&self, hash: &BlobHash) -> bool;

    /// 字节数（不存在返回 None）。
    fn size(&self, hash: &BlobHash) -> Option<u64>;

    /// 列出全部条目。
    fn list(&self) -> Result<Vec<BlobEntry>>;

    /// 删除（GC 使用；返回是否真的删除了文件）。
    fn remove(&self, hash: &BlobHash) -> Result<bool>;

    /// **降冷：把热区的 blob 移入冷归档** ✓（设计 §6.3 的后台迁移 ✓）。
    fn demote(&self, _hashes: &[BlobHash]) -> Result<(usize, u64)> {
        Ok((0, 0))
    }

    /// **冷层统计** ✓（条数与字节数 ✓，用于可观测性 ✓）。
    fn cold_stats(&self) -> (usize, u64) {
        (0, 0)
    }
}

/// 按设计文档 6.3 的提交顺序协议把内容写入 CAS，并返回可放进原子 payload 的引用。
pub fn stage_blob(store: &dyn BlobStore, bytes: &[u8], mime_type: &str) -> Result<BlobRef> {
    let hash = store.put(bytes)?;
    Ok(BlobRef {
        blob_hash: hash,
        size: bytes.len() as u64,
        mime_type: mime_type.to_owned(),
    })
}

/// GC 计划：把存储中的 blob 分为活跃 / 历史 / 孤儿，并挑出可清理的孤儿。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GcPlan {
    /// GC 根集 = 全日志引用闭包 ∪ 额外根（快照、Stash 等）。
    pub roots: BTreeSet<BlobHash>,
    /// 活跃集（当前折叠状态引用的 blob）。
    pub active: BTreeSet<BlobHash>,
    /// 历史集：被日志引用但不在活跃集。
    pub historical: Vec<BlobEntry>,
    /// 孤儿：未被任何日志原子引用。
    pub orphans: Vec<BlobEntry>,
    /// 孤儿且超过 TTL，本次可清理。
    pub expiring: Vec<BlobEntry>,
    /// 活跃字节数。
    pub active_bytes: u64,
    /// 历史字节数。
    pub historical_bytes: u64,
    /// 孤儿字节数。
    pub orphan_bytes: u64,
}

impl GcPlan {
    /// 生命周期指标（设计文档 14.9 可观测性）。
    pub fn metrics(&self) -> BlobLifecycleMetrics {
        BlobLifecycleMetrics {
            active_count: self.active.len(),
            active_bytes: self.active_bytes,
            historical_count: self.historical.len(),
            historical_bytes: self.historical_bytes,
            orphan_count: self.orphans.len(),
            orphan_bytes: self.orphan_bytes,
            expiring_count: self.expiring.len(),
        }
    }

    /// 活跃→历史的降冷迁移清单（后台任务依据，设计文档 6.3）。
    pub fn to_cool(&self) -> &[BlobEntry] {
        &self.historical
    }
}

/// blob 生命周期指标。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobLifecycleMetrics {
    /// 活跃数量。
    pub active_count: usize,
    /// 活跃字节数。
    pub active_bytes: u64,
    /// 历史数量。
    pub historical_count: usize,
    /// 历史字节数。
    pub historical_bytes: u64,
    /// 孤儿数量。
    pub orphan_count: usize,
    /// 孤儿字节数。
    pub orphan_bytes: u64,
    /// 本次可清理的孤儿数量。
    pub expiring_count: usize,
}

/// GC 执行报告。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GcReport {
    /// 被删除的 blob。
    pub deleted: Vec<BlobHash>,
    /// 回收字节数。
    pub bytes_reclaimed: u64,
    /// 扫描条目数。
    pub scanned: usize,
    /// 保留的历史 blob 数。
    pub retained_historical: usize,
    /// 保留的活跃 blob 数。
    pub retained_active: usize,
}

/// 生成 GC 计划。
pub fn plan_gc(
    store: &dyn BlobStore,
    log: &AtomLog,
    active_manifest: &BTreeSet<BlobHash>,
    extra_roots: &BTreeSet<BlobHash>,
    now: i64,
    ttl_seconds: i64,
) -> Result<GcPlan> {
    let mut roots = log.blob_roots();
    roots.extend(extra_roots.iter().cloned());
    roots.extend(active_manifest.iter().cloned());

    let mut plan = GcPlan {
        roots: roots.clone(),
        active: active_manifest.clone(),
        historical: Vec::new(),
        orphans: Vec::new(),
        expiring: Vec::new(),
        active_bytes: 0,
        historical_bytes: 0,
        orphan_bytes: 0,
    };

    for entry in store.list()? {
        let tier = if active_manifest.contains(&entry.blob_hash) {
            BlobTier::Active
        } else if roots.contains(&entry.blob_hash) {
            BlobTier::Historical
        } else {
            BlobTier::Orphan
        };
        match tier {
            BlobTier::Active => plan.active_bytes += entry.size,
            BlobTier::Historical => {
                plan.historical_bytes += entry.size;
                plan.historical.push(entry);
            }
            BlobTier::Orphan => {
                plan.orphan_bytes += entry.size;
                if entry.age_seconds(now) >= ttl_seconds {
                    plan.expiring.push(entry.clone());
                }
                plan.orphans.push(entry);
            }
        }
    }
    plan.historical
        .sort_by(|a, b| a.blob_hash.cmp(&b.blob_hash));
    plan.orphans.sort_by(|a, b| a.blob_hash.cmp(&b.blob_hash));
    plan.expiring.sort_by(|a, b| a.blob_hash.cmp(&b.blob_hash));

    plan.expiring
        .retain(|entry| !roots.contains(&entry.blob_hash));
    Ok(plan)
}

/// 执行 GC：只删除超 TTL 的孤儿。
pub fn run_gc(
    store: &dyn BlobStore,
    log: &AtomLog,
    active_manifest: &BTreeSet<BlobHash>,
    extra_roots: &BTreeSet<BlobHash>,
    now: i64,
    ttl_seconds: i64,
) -> Result<(GcReport, GcPlan)> {
    let plan = plan_gc(store, log, active_manifest, extra_roots, now, ttl_seconds)?;
    let mut report = GcReport {
        scanned: plan.active.len() + plan.historical.len() + plan.orphans.len(),
        retained_historical: plan.historical.len(),
        retained_active: plan.active.len(),
        ..GcReport::default()
    };
    for entry in &plan.expiring {
        debug_assert!(
            !plan.roots.contains(&entry.blob_hash),
            "GC 永不删除被日志引用的 blob（原则 21）"
        );
        if store.remove(&entry.blob_hash)? {
            report.deleted.push(entry.blob_hash.clone());
            report.bytes_reclaimed += entry.size;
        }
    }
    Ok((report, plan))
}

/// 内存 CAS（测试与短生命周期会话）。
#[derive(Debug, Default)]
pub struct MemoryBlobStore {
    entries: Mutex<std::collections::BTreeMap<BlobHash, (Vec<u8>, i64)>>,
}

impl MemoryBlobStore {
    /// 新建空存储。
    pub fn new() -> Self {
        Self::default()
    }

    /// 以指定写入时间放入内容（TTL 测试用）。
    pub fn put_at(&self, bytes: &[u8], created_at: i64) -> Result<BlobHash> {
        let hash = BlobHash::from_bytes(bytes);
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .entry(hash.clone())
            .or_insert_with(|| (bytes.to_vec(), created_at));
        Ok(hash)
    }

    /// 当前条目数。
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl BlobStore for MemoryBlobStore {
    fn put(&self, bytes: &[u8]) -> Result<BlobHash> {
        self.put_at(bytes, now_ms())
    }

    fn get(&self, hash: &BlobHash) -> Result<Vec<u8>> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(hash)
            .map(|(bytes, _)| bytes.clone())
            .ok_or_else(|| missing_blob(hash))
    }

    fn exists(&self, hash: &BlobHash) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(hash)
    }

    fn size(&self, hash: &BlobHash) -> Option<u64> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(hash)
            .map(|(bytes, _)| bytes.len() as u64)
    }

    fn list(&self) -> Result<Vec<BlobEntry>> {
        Ok(self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(hash, (bytes, created_at))| BlobEntry {
                blob_hash: hash.clone(),
                size: bytes.len() as u64,
                created_at: *created_at,
            })
            .collect())
    }

    fn remove(&self, hash: &BlobHash) -> Result<bool> {
        Ok(self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(hash)
            .is_some())
    }
}

/// 文件系统 CAS：hash 分桶路径 + `.tmp` 后 `rename` 的原子写入。
#[derive(Debug, Clone)]
pub struct FsBlobStore {
    root: PathBuf,
    /// **这台机器上 fsync 是否不被支持** ✓（真实用户报的第 2 条 ✓：9p/NFS 上 `ENOTSUP` ✗）。
    unsupported_sync: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// **冷归档目录** ✓：与热区**同构** ✓（`<root>/cold/sha256/xx/yy/<hex>` ✓）⇒ 迁移就是"改名" ✓。
    cold: PathBuf,
    /// **存储编码** ✓：缺省原样 ✓；`yanshi-server` 会注入"仓库自带 deflate"那一版 ✓
    codec: std::sync::Arc<dyn BlobCodec>,
}

impl FsBlobStore {
    /// **注入存储编码** ✓（builder 风格 ✓：必须在 `Arc` 包装**之前**调用 ✓）。
    pub fn with_codec(mut self, codec: std::sync::Arc<dyn BlobCodec>) -> Self {
        self.codec = codec;
        self
    }

    /// 打开（或创建）根目录。
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("sha256")).map_err(|error| io_error(&root, error))?;
        fs::create_dir_all(root.join("cold").join("sha256"))
            .map_err(|error| io_error(&root, error))?;
        let cold = root.join("cold");
        let unsupported_sync = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        Ok(Self {
            root,
            cold,
            codec: std::sync::Arc::new(PlainCodec),
            unsupported_sync,
        })
    }

    /// 清理崩溃或写失败遗留的 `.tmp` 临时文件，返回清理数量。
    pub fn sweep_tmp_files(&self) -> usize {
        let mut removed = 0usize;
        let Ok(buckets) = fs::read_dir(&self.root) else {
            return 0;
        };
        for bucket in buckets.flatten() {
            let path = bucket.path();
            if !path.is_dir() {
                continue;
            }
            let Ok(entries) = fs::read_dir(&path) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with('.')
                        && name.ends_with(".tmp")
                        && fs::remove_file(&p).is_ok()
                    {
                        removed += 1;
                    }
                }
            }
        }
        removed
    }

    /// 根目录。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// **本存储是否遇到过"文件系统不支持 fsync"** ✓（真实用户报的第 2 条 ✓）。
    pub fn unsupported_sync(&self) -> bool {
        self.unsupported_sync
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// blob 的最终路径：`<root>/sha256/<ab>/<cd>/<hex>`。
    pub fn cold_path_of(&self, hash: &BlobHash) -> PathBuf {
        let hex = hash.hex();
        self.cold
            .join("sha256")
            .join(&hex[0..2])
            .join(&hex[2..4])
            .join(hex)
    }

    /// 走一层（热区或冷层 ✓），按哈希去重 ✓。
    fn collect_tier(
        &self,
        shard_root: &Path,
        entries: &mut Vec<BlobEntry>,
        seen: &mut std::collections::BTreeSet<String>,
    ) {
        let Ok(shards) = fs::read_dir(shard_root) else {
            return;
        };
        for shard in shards.flatten() {
            let Ok(sub_shards) = fs::read_dir(shard.path()) else {
                continue;
            };
            for sub in sub_shards.flatten() {
                let Ok(files) = fs::read_dir(sub.path()) else {
                    continue;
                };
                for file in files.flatten() {
                    let name = file.file_name().to_string_lossy().into_owned();
                    if !is_hex_name(&name) || !seen.insert(name.clone()) {
                        continue;
                    }
                    let Ok(metadata) = file.metadata() else {
                        continue;
                    };
                    let Ok(hash) = format!("sha256:{name}").parse::<BlobHash>() else {
                        continue;
                    };
                    entries.push(BlobEntry {
                        blob_hash: hash,
                        size: metadata.len(),
                        created_at: mtime_ms(&metadata),
                    });
                }
            }
        }
    }

    /// 热区里的路径 ✓（分片目录 ✓，避免单目录几十万文件 ✗）。
    pub fn path_of(&self, hash: &BlobHash) -> PathBuf {
        let hex = hash.hex();
        self.root
            .join("sha256")
            .join(&hex[0..2])
            .join(&hex[2..4])
            .join(hex)
    }
}

fn is_unsupported_sync(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::Unsupported || error.raw_os_error() == Some(95)
}

fn sync_or_degrade(file: &fs::File) -> std::io::Result<bool> {
    match file.sync_all() {
        Ok(()) => Ok(true),
        Err(error) if is_unsupported_sync(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

fn io_error(path: &Path, error: std::io::Error) -> YanshiError {
    YanshiError::new(
        ErrorCode::ResourceExhausted,
        ErrorContext::detail(format!("CAS IO 失败 {:?}: {error}", path)),
    )
}

fn missing_blob(hash: &BlobHash) -> YanshiError {
    YanshiError::new(
        ErrorCode::ReferenceNotFound,
        ErrorContext::detail(format!("blob {hash} 不存在")),
    )
    .with_blob(hash.to_string())
}

fn is_hex_name(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl BlobStore for FsBlobStore {
    fn put(&self, bytes: &[u8]) -> Result<BlobHash> {
        self.put_inner(bytes, true)
    }

    /// **缓存内容：跳过落盘同步** ✓（第 1402 轮 ✓）。内容寻址与去重语义**完全不变** ✓
    fn put_cache(&self, bytes: &[u8]) -> Result<BlobHash> {
        self.put_inner(bytes, false)
    }

    fn get(&self, hash: &BlobHash) -> Result<Vec<u8>> {
        let stored = match fs::read(self.path_of(hash)) {
            Ok(bytes) => bytes,
            Err(_) => fs::read(self.cold_path_of(hash)).map_err(|_| missing_blob(hash))?,
        };
        self.codec.decode(&stored).ok_or_else(|| {
            YanshiError::new(
                ErrorCode::ReferenceNotFound,
                ErrorContext::detail(format!(
                    "blob {hash} 无法按当前存储编码解出（本仓库仍在开发期，旧格式不做兼容）"
                )),
            )
            .with_blob(hash.to_string())
        })
    }

    fn exists(&self, hash: &BlobHash) -> bool {
        self.path_of(hash).is_file() || self.cold_path_of(hash).is_file()
    }

    fn size(&self, hash: &BlobHash) -> Option<u64> {
        fs::metadata(self.path_of(hash))
            .or_else(|_| fs::metadata(self.cold_path_of(hash)))
            .ok()
            .map(|meta| meta.len())
    }

    fn list(&self) -> Result<Vec<BlobEntry>> {
        let mut entries = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        self.collect_tier(&self.root.join("sha256"), &mut entries, &mut seen);
        self.collect_tier(&self.cold.join("sha256"), &mut entries, &mut seen);
        entries.sort_by(|left, right| left.blob_hash.cmp(&right.blob_hash));
        Ok(entries)
    }
    fn remove(&self, hash: &BlobHash) -> Result<bool> {
        for path in [self.path_of(hash), self.cold_path_of(hash)] {
            match fs::remove_file(&path) {
                Ok(()) => return Ok(true),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error(&path, error)),
            }
        }
        Ok(false)
    }

    /// **降冷：热区 ⇒ 冷归档** ✓（设计 §6.3 的后台迁移 ✓）。
    fn demote(&self, hashes: &[BlobHash]) -> Result<(usize, u64)> {
        let mut moved = 0usize;
        let mut bytes = 0u64;
        for hash in hashes {
            let from = self.path_of(hash);
            if !from.is_file() {
                continue;
            }
            let to = self.cold_path_of(hash);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
            }
            let size = fs::metadata(&from).map(|meta| meta.len()).unwrap_or(0);
            fs::rename(&from, &to).map_err(|error| io_error(&from, error))?;
            moved += 1;
            bytes += size;
        }
        Ok((moved, bytes))
    }

    /// **冷层统计** ✓（条数与字节数 ✓）。
    fn cold_stats(&self) -> (usize, u64) {
        let mut entries = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        self.collect_tier(&self.cold.join("sha256"), &mut entries, &mut seen);
        (entries.len(), entries.iter().map(|entry| entry.size).sum())
    }
}

impl FsBlobStore {
    /// **`put` 与 `put_cache` 的共同实现** ✓：`sync` 决定是否调 `sync_or_degrade` ✓。
    fn put_inner(&self, bytes: &[u8], sync: bool) -> Result<BlobHash> {
        let trace = std::env::var_os("YANSHI_OPEN_TIMING").is_some();
        let t = crate::probe::ProbeClock::now();
        let mut last = t;
        let mut step = |name: &str| {
            if trace {
                let now = crate::probe::ProbeClock::now();
                let epoch_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                eprintln!(
                    "put_timing epoch_ms={} bytes={} {}={}ms",
                    epoch_ms,
                    bytes.len(),
                    name,
                    now.duration_since(last).as_millis()
                );
                last = now;
            }
        };
        let hash = BlobHash::from_bytes(bytes);
        step("hash");
        let target = self.path_of(&hash);
        if target.exists() {
            step("exists_hit");
            return Ok(hash);
        }
        step("exists");
        let dir = target.parent().expect("CAS 路径必有父目录");
        fs::create_dir_all(dir).map_err(|error| io_error(dir, error))?;
        step("create_dir");
        static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
        let tmp = dir.join(format!(
            ".{}.{}.{}.tmp",
            hash.hex(),
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        struct TmpCleanup<'a>(&'a std::path::Path, bool);
        impl Drop for TmpCleanup<'_> {
            fn drop(&mut self) {
                if self.1 {
                    let _ = fs::remove_file(self.0);
                }
            }
        }
        let mut cleanup = TmpCleanup(&tmp, true);
        {
            let mut file = fs::File::create(&tmp).map_err(|error| io_error(&tmp, error))?;
            let stored = self.codec.encode(bytes);
            step("encode");
            file.write_all(&stored)
                .map_err(|error| io_error(&tmp, error))?;
            step("write");
            if sync && !sync_or_degrade(&file).map_err(|error| io_error(&tmp, error))? {
                self.unsupported_sync
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        step("sync");
        fs::rename(&tmp, &target).map_err(|error| io_error(&target, error))?;
        cleanup.1 = false;
        if sync {
            #[cfg(unix)]
            if let Ok(dir_file) = fs::File::open(dir) {
                let _ = sync_or_degrade(&dir_file);
            }
        }
        step("rename");
        Ok(hash)
    }
}

fn mtime_ms(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_else(now_ms)
}

#[cfg(test)]
#[path = "blob_tests.rs"]
mod blob_tests;
