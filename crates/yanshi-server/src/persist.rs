//! 文件持久化（设计文档 18 章：本地文件 + Blob CAS）。

use crate::token::{token_digest, CapabilityToken, Role};

/// 返回当前是否启用日志落盘 `fsync`（由环境变量 `YANSHI_FSYNC` 控制）。
pub fn fsync_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("YANSHI_FSYNC")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
    })
}

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use yanshi_core::blob::FsBlobStore;
use yanshi_core::{Atom, Result, Seq, YanshiError};

/// 文件存储布局。
#[derive(Debug, Clone)]
pub struct FileStore {
    root: PathBuf,
    /// `load_atoms` 的调用计数（跨 clone 共享）——供判据断言
    load_atoms_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// 本进程持有的写锁（P-13；同进程的多次 `open` 共享同一把 ✓；只读模式为 `None`）。
    #[allow(dead_code)]
    write_lock: Option<std::sync::Arc<WriteLock>>,
    /// 是否以只读模式打开（不抢写锁，允许与 `yanshi-mcp` 等写进程共享同一 `--root`）。
    read_only: bool,
    /// **按文档缓存的 `atoms.jsonl` 追加句柄** ✓（F1）。
    journal_handles: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, fs::File>>>,
}

struct WriteLock {
    /// 持有 OS 级劝告文件锁的句柄（`File::try_lock`）；进程异常退出时由内核自动释放。
    _file: std::fs::File,
    path: PathBuf,
}

impl std::fmt::Debug for WriteLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteLock")
            .field("path", &self.path)
            .finish()
    }
}

impl Drop for WriteLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

static HELD_WRITE_LOCKS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, std::sync::Weak<WriteLock>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

const WRITE_LOCK_FILE: &str = ".yanshi-write.lock";

fn read_lock_holder(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    text.trim().parse::<u32>().ok()
}

fn process_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        match std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
        {
            Ok(out) => {
                if out.status.success() {
                    true
                } else {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    stderr.contains("Operation not permitted") || stderr.contains("EPERM")
                }
            }
            Err(_) => true,
        }
    }
    #[cfg(windows)]
    {
        match std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
        {
            Ok(out) if out.status.success() => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                stdout.contains(&format!("\"{pid}\""))
            }
            _ => true,
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

fn acquire_write_lock(root: &Path) -> Result<std::sync::Arc<WriteLock>> {
    let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let lock_path = root.join(WRITE_LOCK_FILE);
    let own_pid = std::process::id();
    if let Some(live) = HELD_WRITE_LOCKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&key)
        .and_then(std::sync::Weak::upgrade)
    {
        return Ok(live);
    }
    let mut file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
    {
        Ok(f) => f,
        Err(error) => return Err(io_error(&lock_path, error)),
    };
    #[allow(clippy::incompatible_msrv)]
    match file.try_lock() {
        Ok(()) => {
            // 兼容仅写 PID 文件但未持 flock 的旧进程或测试模拟
            if let Some(pid) = read_lock_holder(&lock_path) {
                if pid != own_pid && process_alive(pid) {
                    return Err(crate::tools::err_detail!(
                        Conflict,
                        format!(
                            "根目录 {} 已被进程 {pid} 占用：同一 root 同一时间只许一个写进程 ⇒ 请先停掉那个进程再开这一个；若只需共看可用 yanshi-serve --read-only --watch",
                            root.display()
                        )
                    ));
                }
            }
            use std::io::{Seek as _, Write as _};
            let _ = file.set_len(0);
            let _ = file.seek(std::io::SeekFrom::Start(0));
            let _ = writeln!(file, "{own_pid}");
            let _ = file.sync_all();
            let guard = std::sync::Arc::new(WriteLock {
                _file: file,
                path: lock_path.clone(),
            });
            HELD_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(key, std::sync::Arc::downgrade(&guard));
            Ok(guard)
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let holder = read_lock_holder(&lock_path)
                .map(|pid| format!("进程 {pid}"))
                .unwrap_or_else(|| "另一进程".to_owned());
            Err(crate::tools::err_detail!(
                Conflict,
                format!(
                    "根目录 {} 已被{holder}占用：同一 root 同一时间只许一个写进程 ⇒ 请先停掉那个进程再开这一个；若只需共看可用 yanshi-serve --read-only --watch",
                    root.display()
                )
            ))
        }
        Err(std::fs::TryLockError::Error(error)) => Err(io_error(&lock_path, error)),
    }
}

/// 文档元数据（meta.json）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentMeta {
    /// 文档 id。
    pub doc_id: String,
    /// 画布宽。
    pub width: u32,
    /// 画布高。
    pub height: u32,
    /// 创建时间（Unix 毫秒）。
    pub created_at: i64,
    /// 已发放的 capability token（12.7）。
    #[serde(default)]
    pub tokens: Vec<TokenRecord>,
    /// **令牌记录是否已存为摘要** ✓（审计 H-2③）。
    #[serde(default)]
    pub tokens_hashed: bool,
}

/// 持久化的令牌记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenRecord {
    /// **令牌原文**（旧版本）**或 SHA-256 摘要**（`tokens_hashed` 为真时 ✓）。
    pub token: String,
    /// 绑定 actor。
    pub actor: String,
    /// 角色。
    pub role: Role,
    /// 签发时间戳（Unix 毫秒，兼容旧 meta.json 缺省为 None）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issued_at: Option<i64>,
    /// 过期时间戳（Unix 毫秒，None 表示永不过期）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

fn hash_legacy_tokens(meta: &mut DocumentMeta) {
    if meta.tokens_hashed {
        return;
    }
    for record in &mut meta.tokens {
        record.token = token_digest(&record.token);
    }
    meta.tokens_hashed = true;
}

fn journal_file_is_current(file: &std::fs::File, path: &std::path::Path) -> bool {
    let Ok(on_disk) = fs::metadata(path) else {
        return false;
    };
    let Ok(handle_meta) = file.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if on_disk.dev() != handle_meta.dev() || on_disk.ino() != handle_meta.ino() {
            return false;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = on_disk;
        let _ = handle_meta;
    }
    true
}

impl FileStore {
    /// 打开（或创建）根目录。
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(root.join("docs")).map_err(|error| io_error(&root, error))?;
        fs::create_dir_all(root.join("blobs")).map_err(|error| io_error(&root, error))?;
        fs::create_dir_all(root.join("stash")).map_err(|error| io_error(&root, error))?;
        let write_lock = acquire_write_lock(&root)?;
        Ok(Self {
            root,
            load_atoms_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            write_lock: Some(write_lock),
            read_only: false,
            journal_handles: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
        })
    }

    /// 以只读模式打开已有（或待同步的）根目录：不抢 `.yanshi-write.lock`，允许与写进程共享同一 `--root`。
    pub fn open_read_only(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        if !root.exists() {
            return Err(io_error(
                &root,
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "只读根目录不存在（请先由写进程初始化，或确认 --root 路径）",
                ),
            ));
        }
        Ok(Self {
            root,
            load_atoms_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            write_lock: None,
            read_only: true,
            journal_handles: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
        })
    }

    /// 是否为只读模式。
    pub const fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub(crate) fn ensure_writable(&self, action: &str) -> Result<()> {
        if self.read_only {
            return Err(crate::tools::err_detail!(
                Conflict,
                format!("工作区处于只读模式（--read-only），拒绝写入操作：{action}")
            ));
        }
        Ok(())
    }

    /// `load_atoms` 累计调用次数（跨 clone 共享）✓——05 复审 NEW-C1 的观测口。
    pub fn load_atoms_calls(&self) -> usize {
        self.load_atoms_calls
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 落盘一个悬空变更集 ✓（`<root>/stash/<id>.json` ✓）。
    pub fn write_stash(&self, stash: &crate::service::Stash) -> Result<()> {
        self.ensure_writable("write_stash")?;
        let path = self.root.join("stash").join(format!("{}.json", stash.id));
        let encoded = serde_json::to_vec_pretty(stash).map_err(|error| {
            io_error(
                &path,
                std::io::Error::new(std::io::ErrorKind::InvalidData, error),
            )
        })?;
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, &encoded).map_err(|error| io_error(&temporary, error))?;
        fs::rename(&temporary, &path).map_err(|error| io_error(&path, error))
    }

    /// 删除一个悬空变更集的文件 ✓（重放成功或用户丢弃 ✓）。
    pub fn remove_stash(&self, stash_id: &str) -> Result<()> {
        self.ensure_writable("remove_stash")?;
        let path = self.root.join("stash").join(format!("{stash_id}.json"));
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error(&path, error)),
        }
    }

    /// 根目录。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// CAS（`<root>/blobs`）。
    pub fn blob_store(&self) -> Result<FsBlobStore> {
        Ok(FsBlobStore::open(self.root.join("blobs"))?
            .with_codec(std::sync::Arc::new(crate::blob_codec::RenderCodec)))
    }

    /// **校验 `doc_id` 是否可以安全当目录名** ✓（2026-10-20 第三轮复审 **C-02**）。
    pub fn validate_doc_id(doc_id: &str) -> Result<()> {
        let bad = |why: &str| {
            Err(crate::tools::err_detail!(
                InvalidArgument,
                format!("doc_id {doc_id:?} 不合法：{why}")
            ))
        };
        if doc_id.is_empty() {
            return bad("不能为空");
        }
        if doc_id.len() > 128 {
            return bad("长度超过 128");
        }
        if doc_id == "." || doc_id == ".." {
            return bad("不能是 . 或 ..");
        }
        if doc_id.starts_with('.') || doc_id.starts_with('-') {
            return bad("不能以 . 或 - 开头");
        }
        if let Some(ch) = doc_id
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || *c == '.' || *c == '_' || *c == '-'))
        {
            return bad(&format!("含非法字符 {ch:?}（只许字母/数字/._-）"));
        }
        Ok(())
    }

    /// 文档目录。
    pub fn doc_dir(&self, doc_id: &str) -> PathBuf {
        let safe = if Self::validate_doc_id(doc_id).is_ok() {
            doc_id
        } else {
            debug_assert!(false, "doc_dir 收到未校验的 doc_id：{doc_id:?}");
            "_invalid"
        };
        self.root.join("docs").join(safe)
    }

    /// 返回文档 `atoms.jsonl` 的 `(字节长度, 修改时间纳秒)` 指纹，供工作区清单缓存失效判定。
    pub fn atoms_fingerprint(&self, doc_id: &str) -> Option<(u64, u128)> {
        let meta = fs::metadata(self.atoms_path(doc_id)).ok()?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        Some((meta.len(), mtime))
    }

    fn atoms_path(&self, doc_id: &str) -> PathBuf {
        self.doc_dir(doc_id).join("atoms.jsonl")
    }

    fn meta_path(&self, doc_id: &str) -> PathBuf {
        self.doc_dir(doc_id).join("meta.json")
    }

    /// **★ 找这份文档"最新可用的快照"（待办 ① ✓，2026-10-15 ✓）★**
    pub fn load_latest_snapshot(&self, doc_id: &str) -> Option<yanshi_core::Snapshot> {
        let dir = self.doc_dir(doc_id);
        let entries = fs::read_dir(&dir).ok()?;
        let mut best: Option<(Seq, std::path::PathBuf)> = None;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_str()?;
            let Some(rest) = name.strip_prefix("snapshot-") else {
                continue;
            };
            let Some(digits) = rest.strip_suffix(".json") else {
                continue;
            };
            let Ok(seq) = digits.parse::<Seq>() else {
                continue;
            };
            if best.as_ref().is_none_or(|(current, _)| seq > *current) {
                best = Some((seq, entry.path()));
            }
        }
        let (_, path) = best?;
        let bytes = fs::read(&path).ok()?;
        let snapshot: yanshi_core::Snapshot = serde_json::from_slice(&bytes).ok()?;
        if !snapshot.verify() {
            return None;
        }
        Some(snapshot)
    }

    /// **★ 快照文件路径（待办 ① ✓）：`docs/<doc>/snapshot-<seq_at>.json` ★**
    fn snapshot_path(&self, doc_id: &str, seq_at: Seq) -> PathBuf {
        self.doc_dir(doc_id).join(format!("snapshot-{seq_at}.json"))
    }

    /// 快照分片目录：`docs/<doc>/snapshot-shards/`。
    fn snapshot_shard_dir(&self, doc_id: &str) -> PathBuf {
        self.doc_dir(doc_id).join("snapshot-shards")
    }

    /// **★ 把一份快照写到盘上（待办 ① ✓）：幂等 ⇒ 已存在就返回 `false` ★**
    pub fn save_snapshot(&self, doc_id: &str, snapshot: &yanshi_core::Snapshot) -> Result<bool> {
        let dir = self.doc_dir(doc_id);
        fs::create_dir_all(&dir).map_err(|error| io_error(&dir, error))?;
        let path = self.snapshot_path(doc_id, snapshot.seq_at);
        if path.exists() {
            return Ok(false); // **幂等** ✓：同一 `seq_at` 只写一次 ✓
        }
        let shard_dir = self.snapshot_shard_dir(doc_id);
        fs::create_dir_all(&shard_dir).map_err(|error| io_error(&shard_dir, error))?;
        let bytes = assemble_snapshot_bytes(&shard_dir, snapshot)?;
        let temporary = path.with_extension("json.tmp");
        {
            let mut f =
                fs::File::create(&temporary).map_err(|error| io_error(&temporary, error))?;
            f.write_all(&bytes)
                .map_err(|error| io_error(&temporary, error))?;
            if fsync_enabled() {
                let _ = f.sync_data();
            }
        }
        fs::rename(&temporary, &path).map_err(|error| io_error(&path, error))?;
        if fsync_enabled() {
            #[cfg(unix)]
            if let Ok(dir_file) = fs::File::open(&dir) {
                let _ = dir_file.sync_all();
            }
        }
        Ok(true)
    }

    /// 追加一个原子（JSONL）。
    pub fn append_atom(&self, doc_id: &str, atom: &Atom) -> Result<()> {
        self.ensure_writable("append_atom")?;
        let path = self.atoms_path(doc_id);
        let mut file = self.journal_handle(doc_id)?;
        let line = serde_json::to_string(atom).map_err(|error| {
            crate::tools::err_detail!(InvalidArgument, format!("原子序列化失败: {error}"))
                .with_atom(atom.id.clone())
        })?;
        writeln!(file, "{line}").map_err(|error| io_error(&path, error))?;
        // 注：std::fs::File::flush 为 no-op；如需强刷盘防 OS 崩溃丢尾原子，请设置 YANSHI_FSYNC=1
        file.flush().map_err(|error| io_error(&path, error))?;
        if fsync_enabled() {
            let _ = file.sync_data();
        }
        Ok(())
    }

    /// 取（必要时建）某文档的追加句柄 ✓（F1）。
    fn journal_handle(&self, doc_id: &str) -> Result<std::fs::File> {
        let mut handles = self
            .journal_handles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(file) = handles.get(doc_id) {
            if journal_file_is_current(file, &self.atoms_path(doc_id)) {
                return file
                    .try_clone()
                    .map_err(|error| io_error(&self.atoms_path(doc_id), error));
            }
            handles.remove(doc_id);
        }
        let dir = self.doc_dir(doc_id);
        fs::create_dir_all(&dir).map_err(|error| io_error(&dir, error))?;
        let path = self.atoms_path(doc_id);
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| io_error(&path, error))?;
        let cloned = file.try_clone().map_err(|error| io_error(&path, error))?;
        handles.insert(doc_id.to_owned(), file);
        Ok(cloned)
    }

    /// 丢掉某文档缓存的追加句柄 ✓（F1：删文档 / 导入改写之前必须调）。
    pub fn close_journal_handle(&self, doc_id: &str) {
        let mut handles = self
            .journal_handles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        handles.remove(doc_id);
    }

    /// 读取全部原子（忽略空行与损坏的尾行）。
    pub(crate) fn journal_len(&self, doc_id: &str) -> Result<u64> {
        let path = self.atoms_path(doc_id);
        match fs::metadata(&path) {
            Ok(meta) => Ok(meta.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(io_error(&path, error)),
        }
    }

    pub(crate) fn last_seq_on_disk(&self, doc_id: &str) -> Result<Option<u64>> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let path = self.atoms_path(doc_id);
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(&path, error)),
        };
        let len = file
            .metadata()
            .map_err(|error| io_error(&path, error))?
            .len();
        if len == 0 {
            return Ok(None);
        }
        let window = len.min(8 * 1024);
        file.seek(SeekFrom::Start(len - window))
            .map_err(|error| io_error(&path, error))?;
        let mut tail = String::new();
        file.read_to_string(&mut tail)
            .map_err(|error| io_error(&path, error))?;
        for line in tail.lines().rev() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(atom) = serde_json::from_str::<Atom>(trimmed) {
                return Ok(Some(atom.seq));
            }
        }
        Ok(None)
    }

    /// 快速判断文档日志中是否至少有一条合法原子（O(1) 读首行，避免整份 JSON 反序列化）。
    pub fn has_atoms(&self, doc_id: &str) -> Result<bool> {
        let path = self.atoms_path(doc_id);
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io_error(&path, error)),
        };
        let mut reader = std::io::BufReader::with_capacity(8 * 1024, file);
        let mut line = String::new();
        let mut index: usize = 0;
        let mut broken: Option<(usize, String)> = None;
        loop {
            line.clear();
            let read = reader
                .read_line(&mut line)
                .map_err(|error| io_error(&path, error))?;
            if read == 0 {
                return Ok(false);
            }
            index += 1;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((broken_index, message)) = &broken {
                crate::tools::bail_invalid!("原子日志第 {broken_index} 行损坏: {message}");
            }
            match serde_json::from_str::<SeqOnly>(trimmed) {
                Ok(_) => return Ok(true),
                Err(error) => {
                    broken = Some((index, error.to_string()));
                }
            }
        }
    }

    /// 快速统计文档日志中的非空原子行数（纯字节流扫描，跳过 JSON 反序列化）。
    pub fn count_atoms_fast(&self, doc_id: &str) -> Result<u64> {
        use std::io::Read as _;
        let path = self.atoms_path(doc_id);
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(io_error(&path, error)),
        };
        let mut buf = [0u8; 64 * 1024];
        let mut count = 0u64;
        let mut line_has_content = false;
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|error| io_error(&path, error))?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    if line_has_content {
                        count += 1;
                        line_has_content = false;
                    }
                } else if !b.is_ascii_whitespace() {
                    line_has_content = true;
                }
            }
        }
        if line_has_content {
            count += 1;
        }
        Ok(count)
    }

    /// **语义逐条保持** ✓（不许悄悄改行为 ✗）：
    pub fn load_atoms(&self, doc_id: &str) -> Result<Vec<Atom>> {
        self.load_atoms_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = self.atoms_path(doc_id);
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_error(&path, error)),
        };
        let mut atoms = Vec::new();
        let mut reader = std::io::BufReader::with_capacity(64 * 1024, file);
        let mut line = String::new();
        let mut index: usize = 0;
        let mut broken: Option<(usize, String)> = None;
        loop {
            line.clear();
            let read = reader
                .read_line(&mut line)
                .map_err(|error| io_error(&path, error))?;
            if read == 0 {
                break;
            }
            index += 1;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((broken_index, message)) = &broken {
                crate::tools::bail_invalid!("原子日志第 {broken_index} 行损坏: {message}");
            }
            match serde_json::from_str::<Atom>(trimmed) {
                Ok(atom) => atoms.push(atom),
                Err(error) => {
                    broken = Some((index, error.to_string()));
                }
            }
        }
        Ok(atoms)
    }

    /// **★ 只读"某一 seq 之后"的原子（待办 ① 的"快照 ＋ 尾巴"要用 ✓，2026-10-15 ✓）★**
    /// 从文件尾部反推一个小窗口读取 `seq > since` 的尾部原子，避免从 0 字节全量扫描历史日志；
    /// 遇任何边界/非单调/损坏情形返回 `None` 交由全量顺序扫描兜底。
    fn try_load_atoms_since_tail(file: &mut fs::File, since: Seq) -> Option<Vec<Atom>> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let len = file.metadata().ok()?.len();
        if since == 0 || len <= 16 * 1024 {
            return None;
        }
        let mut window = 32 * 1024u64;
        while window < len {
            let start = len - window;
            file.seek(SeekFrom::Start(start)).ok()?;
            let mut raw = Vec::with_capacity(window as usize);
            file.read_to_end(&mut raw).ok()?;
            let text = std::str::from_utf8(&raw).ok()?;
            let mut lines = text.lines();
            let _partial = lines.next()?;
            let mut saw_anchor = false;
            let mut last_seq = 0u64;
            let mut broken = false;
            let mut out = Vec::new();
            for line in lines {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if broken {
                    return None;
                }
                match serde_json::from_str::<SeqOnly>(trimmed) {
                    Ok(probe) => {
                        if saw_anchor && probe.seq < last_seq {
                            return None;
                        }
                        last_seq = probe.seq;
                        if probe.seq <= since {
                            saw_anchor = true;
                        } else {
                            if !saw_anchor {
                                break;
                            }
                            match serde_json::from_str::<Atom>(trimmed) {
                                Ok(atom) => out.push(atom),
                                Err(_) => broken = true,
                            }
                        }
                    }
                    Err(_) => broken = true,
                }
            }
            if saw_anchor {
                return Some(out);
            }
            if window >= 512 * 1024 {
                return None;
            }
            window = window.saturating_mul(2);
        }
        None
    }

    /// 只读某一 `since` 之后的原子（优先从文件尾部小窗口反推，失败时回退顺序扫描）。
    pub fn load_atoms_since(&self, doc_id: &str, since: Seq) -> Result<Vec<Atom>> {
        use std::io::{Seek as _, SeekFrom};
        let path = self.atoms_path(doc_id);
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_error(&path, error)),
        };
        if let Some(tail) = Self::try_load_atoms_since_tail(&mut file, since) {
            return Ok(tail);
        }
        file.seek(SeekFrom::Start(0))
            .map_err(|error| io_error(&path, error))?;
        let mut atoms = Vec::new();
        let mut reader = std::io::BufReader::with_capacity(64 * 1024, file);
        let mut line = String::new();
        let mut index: usize = 0;
        let mut broken: Option<(usize, String)> = None;
        loop {
            line.clear();
            let read = reader
                .read_line(&mut line)
                .map_err(|error| io_error(&path, error))?;
            if read == 0 {
                break;
            }
            index += 1;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((broken_index, message)) = &broken {
                crate::tools::bail_invalid!("原子日志第 {broken_index} 行损坏: {message}");
            }
            match serde_json::from_str::<SeqOnly>(trimmed) {
                Ok(probe) if probe.seq <= since => {}
                Ok(_) => match serde_json::from_str::<Atom>(trimmed) {
                    Ok(atom) => {
                        if atom.seq > since {
                            atoms.push(atom);
                        }
                    }
                    Err(error) => broken = Some((index, error.to_string())),
                },
                Err(error) => broken = Some((index, error.to_string())),
            }
        }
        Ok(atoms)
    }

    /// 写入文档元数据。
    pub fn save_meta(&self, meta: &DocumentMeta) -> Result<()> {
        let dir = self.doc_dir(&meta.doc_id);
        fs::create_dir_all(&dir).map_err(|error| io_error(&dir, error))?;
        let path = self.meta_path(&meta.doc_id);
        let text = serde_json::to_string_pretty(meta).map_err(|error| {
            crate::tools::err_detail!(InvalidArgument, format!("元数据序列化失败: {error}"))
        })?;
        fs::write(&path, text).map_err(|error| io_error(&path, error))?;
        Ok(())
    }

    /// 读取文档元数据（不存在返回 `None`）。
    pub fn load_meta(&self, doc_id: &str) -> Result<Option<DocumentMeta>> {
        let path = self.meta_path(doc_id);
        match fs::read_to_string(&path) {
            Ok(text) => {
                let meta = serde_json::from_str(&text).map_err(|error| {
                    crate::tools::err_detail!(InvalidArgument, format!("元数据解析失败: {error}"))
                })?;
                Ok(Some(meta))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error(&path, error)),
        }
    }

    /// 记录一个令牌。
    pub fn record_token(
        &self,
        doc_id: &str,
        width: u32,
        height: u32,
        token: &CapabilityToken,
        actor: &str,
        role: Role,
    ) -> Result<()> {
        let mut meta = self.load_meta(doc_id)?.unwrap_or(DocumentMeta {
            doc_id: doc_id.to_owned(),
            width,
            height,
            created_at: yanshi_core::now_ms(),
            tokens: Vec::new(),
            tokens_hashed: true,
        });
        hash_legacy_tokens(&mut meta);
        let digest = token_digest(token.as_str());
        meta.tokens.retain(|record| record.token != digest);
        let issued_at = yanshi_core::now_ms();
        let expires_at =
            crate::token::default_token_ttl_ms().map(|ttl| issued_at.saturating_add(ttl));
        meta.tokens.push(TokenRecord {
            token: digest,
            actor: actor.to_owned(),
            role,
            issued_at: Some(issued_at),
            expires_at,
        });
        if meta.tokens.len() > crate::token::MAX_TOKENS_PER_DOCUMENT {
            let excess = meta.tokens.len() - crate::token::MAX_TOKENS_PER_DOCUMENT;
            meta.tokens.drain(0..excess);
        }
        self.save_meta(&meta)
    }

    /// 删掉一个已持久化的令牌（审计 H-2：吊销必须能跨重启 ✓）。
    /// 按明文令牌从 `meta.json` 移除对应摘要记录。
    pub fn forget_token(&self, doc_id: &str, token: &str) -> Result<bool> {
        self.forget_token_digest(doc_id, &token_digest(token))
    }

    /// 按 SHA-256 摘要从 `meta.json` 移除对应令牌记录。
    pub fn forget_token_digest(&self, doc_id: &str, digest: &str) -> Result<bool> {
        self.ensure_writable("forget_token_digest")?;
        let Some(mut meta) = self.load_meta(doc_id)? else {
            return Ok(false);
        };
        hash_legacy_tokens(&mut meta);
        let before = meta.tokens.len();
        meta.tokens.retain(|record| record.token != digest);
        if meta.tokens.len() == before {
            return Ok(false);
        }
        self.save_meta(&meta)?;
        Ok(true)
    }

    /// 保存渲染缓存（`render.png` + `render.seq`）。
    pub fn save_render(&self, doc_id: &str, seq: Seq, png: &[u8]) -> Result<PathBuf> {
        self.save_image_cache(doc_id, "render", seq, png)
    }

    /// 读取渲染缓存。
    pub fn load_render(&self, doc_id: &str) -> Result<Option<(Seq, Vec<u8>)>> {
        self.load_image_cache(doc_id, "render")
    }

    /// **保存文档预览缓存**（`preview.png` + `preview.seq`）✓（冷启动复用专题）。
    pub fn save_preview(&self, doc_id: &str, seq: Seq, png: &[u8]) -> Result<PathBuf> {
        self.save_image_cache(doc_id, "preview", seq, png)
    }

    /// 读取文档预览缓存。
    pub fn load_preview(&self, doc_id: &str) -> Result<Option<(Seq, Vec<u8>)>> {
        self.load_image_cache(doc_id, "preview")
    }

    /// 图像缓存写入（`<name>.png` + `<name>.seq`；先写临时文件再改名 ✓）。
    fn save_image_cache(&self, doc_id: &str, name: &str, seq: Seq, png: &[u8]) -> Result<PathBuf> {
        let dir = self.doc_dir(doc_id);
        fs::create_dir_all(&dir).map_err(|error| io_error(&dir, error))?;
        let image_path = dir.join(format!("{name}.png"));
        let seq_path = dir.join(format!("{name}.seq"));
        let tmp = dir.join(format!("{name}.png.tmp"));
        fs::write(&tmp, png).map_err(|error| io_error(&tmp, error))?;
        fs::rename(&tmp, &image_path).map_err(|error| io_error(&image_path, error))?;
        fs::write(&seq_path, seq.to_string()).map_err(|error| io_error(&seq_path, error))?;
        Ok(image_path)
    }

    /// 图像缓存读取。
    fn load_image_cache(&self, doc_id: &str, name: &str) -> Result<Option<(Seq, Vec<u8>)>> {
        let dir = self.doc_dir(doc_id);
        let image_path = dir.join(format!("{name}.png"));
        let seq_path = dir.join(format!("{name}.seq"));
        let png = match fs::read(&image_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(&image_path, error)),
        };
        let seq = fs::read_to_string(&seq_path)
            .ok()
            .and_then(|text| text.trim().parse::<Seq>().ok())
            .unwrap_or(0);
        Ok(Some((seq, png)))
    }

    /// 列出已有文档 id（按字典序）。
    pub fn list_documents(&self) -> Result<Vec<String>> {
        let docs = self.root.join("docs");
        let mut ids = Vec::new();
        let entries = match fs::read_dir(&docs) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(ids),
            Err(error) => return Err(io_error(&docs, error)),
        };
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                if let Some(name) = entry.file_name().to_str() {
                    ids.push(name.to_owned());
                }
            }
        }
        ids.sort();
        Ok(ids)
    }
}

fn push_json_field(out: &mut Vec<u8>, first: &mut bool, name: &str, value_bytes: &[u8]) {
    if !*first {
        out.push(b',');
    }
    *first = false;
    out.push(b'"');
    out.extend_from_slice(name.as_bytes());
    out.push(b'"');
    out.push(b':');
    out.extend_from_slice(value_bytes);
}

fn assemble_snapshot_bytes(shard_dir: &Path, snapshot: &yanshi_core::Snapshot) -> Result<Vec<u8>> {
    fn to_json<T: serde::Serialize>(value: &T) -> Result<Vec<u8>> {
        serde_json::to_vec(value).map_err(|error| {
            crate::tools::err_detail!(InvalidArgument, format!("快照序列化失败: {error}"))
        })
    }
    let state = &snapshot.state;
    let mut state_bytes = Vec::with_capacity(1024 + state.objects.len() * 256);
    state_bytes.push(b'{');
    let mut first = true;
    if let Some(doc_id) = &state.doc_id {
        push_json_field(&mut state_bytes, &mut first, "doc_id", &to_json(doc_id)?);
    }
    push_json_field(
        &mut state_bytes,
        &mut first,
        "width",
        &to_json(&state.width)?,
    );
    push_json_field(
        &mut state_bytes,
        &mut first,
        "height",
        &to_json(&state.height)?,
    );
    push_json_field(
        &mut state_bytes,
        &mut first,
        "color_space",
        &to_json(&state.color_space)?,
    );
    push_json_field(
        &mut state_bytes,
        &mut first,
        "background",
        &to_json(&state.background)?,
    );
    if !state.anchors.is_empty() {
        push_json_field(
            &mut state_bytes,
            &mut first,
            "anchors",
            &to_json(&state.anchors)?,
        );
    }
    if let Some(medium) = &state.medium {
        push_json_field(&mut state_bytes, &mut first, "medium", &to_json(medium)?);
    }
    if let Some(style) = &state.style {
        push_json_field(&mut state_bytes, &mut first, "style", &to_json(style)?);
    }
    if !state.layers.is_empty() {
        push_json_field(
            &mut state_bytes,
            &mut first,
            "layers",
            &to_json(&state.layers)?,
        );
    }
    if !state.objects.is_empty() {
        let mut objects_bytes = Vec::with_capacity(state.objects.len() * 256);
        objects_bytes.push(b'{');
        for (index, (id, object)) in state.objects.iter().enumerate() {
            if index > 0 {
                objects_bytes.push(b',');
            }
            serde_json::to_writer(&mut objects_bytes, id).map_err(|error| {
                crate::tools::err_detail!(InvalidArgument, format!("快照序列化失败: {error}"))
            })?;
            objects_bytes.push(b':');
            let fingerprint = object_shard_fingerprint(object);
            let shard_path = shard_dir.join(format!("{fingerprint}.json"));
            let shard_bytes = match fs::read(&shard_path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let bytes = to_json(object)?;
                    let temporary = shard_path.with_extension("json.tmp");
                    fs::write(&temporary, &bytes).map_err(|error| io_error(&temporary, error))?;
                    fs::rename(&temporary, &shard_path)
                        .map_err(|error| io_error(&shard_path, error))?;
                    bytes
                }
                Err(error) => return Err(io_error(&shard_path, error)),
            };
            objects_bytes.extend_from_slice(&shard_bytes);
        }
        objects_bytes.push(b'}');
        push_json_field(&mut state_bytes, &mut first, "objects", &objects_bytes);
    }
    if !state.selections.is_empty() {
        push_json_field(
            &mut state_bytes,
            &mut first,
            "selections",
            &to_json(&state.selections)?,
        );
    }
    if !state.masks.is_empty() {
        push_json_field(
            &mut state_bytes,
            &mut first,
            "masks",
            &to_json(&state.masks)?,
        );
    }
    if !state.styles.is_empty() {
        push_json_field(
            &mut state_bytes,
            &mut first,
            "styles",
            &to_json(&state.styles)?,
        );
    }
    if !state.checkpoints.is_empty() {
        push_json_field(
            &mut state_bytes,
            &mut first,
            "checkpoints",
            &to_json(&state.checkpoints)?,
        );
    }
    push_json_field(
        &mut state_bytes,
        &mut first,
        "head_seq",
        &to_json(&state.head_seq)?,
    );
    if let Some(head_atom) = &state.head_atom {
        push_json_field(
            &mut state_bytes,
            &mut first,
            "head_atom",
            &to_json(head_atom)?,
        );
    }
    if let Some(declare_head) = &state.declare_head {
        push_json_field(
            &mut state_bytes,
            &mut first,
            "declare_head",
            &to_json(declare_head)?,
        );
    }
    state_bytes.push(b'}');

    let mut out = Vec::new();
    out.extend_from_slice(b"{\"id\":");
    out.extend_from_slice(&to_json(&snapshot.id)?);
    out.extend_from_slice(b",\"base_ref\":");
    out.extend_from_slice(&to_json(&snapshot.base_ref)?);
    out.extend_from_slice(b",\"seq_at\":");
    out.extend_from_slice(snapshot.seq_at.to_string().as_bytes());
    out.extend_from_slice(b",\"state\":");
    out.extend_from_slice(&state_bytes);
    out.extend_from_slice(b",\"manifest\":");
    out.extend_from_slice(&to_json(&snapshot.manifest)?);
    out.extend_from_slice(b",\"crc\":");
    out.extend_from_slice(&to_json(&snapshot.crc)?);
    out.push(b'}');
    Ok(out)
}

fn fingerprint_value(hasher: &mut Sha256, value: &serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::Null => hasher.update([0]),
        Value::Bool(flag) => {
            hasher.update([1]);
            hasher.update([u8::from(*flag)]);
        }
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                hasher.update([2]);
                hasher.update(int.to_le_bytes());
            } else if let Some(uint) = number.as_u64() {
                hasher.update([3]);
                hasher.update(uint.to_le_bytes());
            } else if let Some(float) = number.as_f64() {
                hasher.update([4]);
                hasher.update(float.to_bits().to_le_bytes());
            }
        }
        Value::String(text) => fingerprint_str(hasher, 5, text),
        Value::Array(items) => {
            hasher.update([6]);
            hasher.update((items.len() as u64).to_le_bytes());
            for item in items {
                fingerprint_value(hasher, item);
            }
        }
        Value::Object(map) => {
            hasher.update([7]);
            hasher.update((map.len() as u64).to_le_bytes());
            for (key, item) in map {
                fingerprint_str(hasher, 8, key);
                fingerprint_value(hasher, item);
            }
        }
    }
}

fn fingerprint_str(hasher: &mut Sha256, tag: u8, text: &str) {
    hasher.update([tag]);
    hasher.update((text.len() as u64).to_le_bytes());
    hasher.update(text.as_bytes());
}

fn fingerprint_opt_str(hasher: &mut Sha256, tag: u8, value: &Option<String>) {
    match value {
        None => hasher.update([0]),
        Some(text) => fingerprint_str(hasher, tag, text),
    }
}

fn object_shard_fingerprint(object: &yanshi_core::Object) -> String {
    let mut hasher = Sha256::new();
    fingerprint_str(&mut hasher, b'i', &object.id);
    hasher.update(object.seq.to_le_bytes());
    fingerprint_str(&mut hasher, b'l', &object.layer_id);
    if let Ok(text) = serde_json::to_string(&object.object_type) {
        fingerprint_str(&mut hasher, b't', &text);
    }
    hasher.update(object.z_index.to_le_bytes());
    hasher.update([
        u8::from(object.visible),
        u8::from(object.enabled),
        u8::from(object.locked),
    ]);
    fingerprint_value(&mut hasher, &object.metadata);
    if let Ok(bytes) = serde_json::to_vec(&object.transform) {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    fingerprint_opt_str(&mut hasher, b's', &object.style);
    hasher.update((object.versions.len() as u64).to_le_bytes());
    for version in &object.versions {
        fingerprint_str(&mut hasher, b'v', version);
    }
    fingerprint_opt_str(&mut hasher, b'c', &object.current_version);
    fingerprint_str(&mut hasher, b'r', &object.created_by);
    fingerprint_opt_str(&mut hasher, b'd', &object.deleted_by);
    fingerprint_value(&mut hasher, &object.data);
    hasher.update((object.blobs.len() as u64).to_le_bytes());
    for blob in &object.blobs {
        fingerprint_str(&mut hasher, b'b', blob.as_str());
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[derive(Deserialize)]
struct SeqOnly {
    #[serde(default)]
    seq: Seq,
}

fn io_error(path: &Path, error: std::io::Error) -> YanshiError {
    crate::tools::err_detail!(
        ResourceExhausted,
        format!("持久化 IO 失败 {:?}: {error}", path)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_root(tag: &str) -> PathBuf {
        let mut root = std::env::temp_dir();
        root.push(format!("yanshi-store-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    }

    fn atom(id: &str, seq: Seq) -> Atom {
        let mut atom = Atom::new(
            yanshi_core::AtomKind::CreateLayer,
            "human:1",
            "session:a",
            json!({"layer_id": "layer_1"}),
        )
        .with_id(id);
        atom.seq = seq;
        atom
    }

    #[test]
    fn atoms_round_trip_as_jsonl() {
        let root = temp_root("atoms");
        let store = FileStore::open(&root).unwrap();
        for index in 1..=5 {
            store
                .append_atom("doc_1", &atom(&format!("a{index}"), index))
                .unwrap();
        }
        let atoms = store.load_atoms("doc_1").unwrap();
        assert_eq!(atoms.len(), 5);
        assert_eq!(atoms[4].seq, 5);
        assert_eq!(atoms[0].id, "a1");
        assert!(store.load_atoms("doc_missing").unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn truncated_tail_line_is_tolerated() {
        let root = temp_root("tail");
        let store = FileStore::open(&root).unwrap();
        store.append_atom("doc_1", &atom("a1", 1)).unwrap();
        store.append_atom("doc_1", &atom("a2", 2)).unwrap();
        let path = store.doc_dir("doc_1").join("atoms.jsonl");
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        write!(file, "{{\"id\":\"a3\",\"seq\":3").unwrap();
        drop(file);
        let atoms = store.load_atoms("doc_1").unwrap();
        assert_eq!(atoms.len(), 2, "半行被忽略");
        let _ = fs::remove_dir_all(&root);
    }

    /// **★ 中间损坏 ⇒ 必须报错，并指出行号（2026-10-15 补 ✓）★**
    #[test]
    fn corrupt_middle_line_fails_with_the_line_number() {
        let root = temp_root("mid");
        let store = FileStore::open(&root).unwrap();
        store.append_atom("doc_1", &atom("a1", 1)).unwrap();
        let path = store.doc_dir("doc_1").join("atoms.jsonl");
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "not json").unwrap(); // 第 2 行坏
        drop(file);
        store.append_atom("doc_1", &atom("a2", 2)).unwrap();
        let error = store.load_atoms("doc_1").unwrap_err();
        let text = format!("{error:?} {error}");
        assert!(text.contains("第 2 行"), "报错应当指出行号，实测：{text}");
    }

    /// **★ 末尾**完整的一行**坏（带换行）也被容忍 ✓ —— 流式改写的**等价性边界** ✓**
    #[test]
    fn corrupt_final_line_with_newline_is_tolerated() {
        let root = temp_root("fin");
        let store = FileStore::open(&root).unwrap();
        store.append_atom("doc_1", &atom("a1", 1)).unwrap();
        let path = store.doc_dir("doc_1").join("atoms.jsonl");
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "not json").unwrap(); // 完整一行（带 \n）且是**最后**一行
        drop(file);
        let atoms = store.load_atoms("doc_1").unwrap();
        assert_eq!(atoms.len(), 1, "末尾坏行应当被容忍（与旧实现一致）");
    }

    #[test]
    fn meta_and_tokens_round_trip() {
        let root = temp_root("meta");
        let store = FileStore::open(&root).unwrap();
        assert!(store.load_meta("doc_1").unwrap().is_none());
        store
            .save_meta(&DocumentMeta {
                doc_id: "doc_1".to_owned(),
                width: 64,
                height: 32,
                created_at: 123,
                tokens: Vec::new(),
                tokens_hashed: false,
            })
            .unwrap();
        let token = CapabilityToken::generate();
        store
            .record_token("doc_1", 64, 32, &token, "human:1", Role::Editor)
            .unwrap();
        let meta = store.load_meta("doc_1").unwrap().unwrap();
        assert_eq!((meta.width, meta.height), (64, 32));
        assert_eq!(meta.tokens.len(), 1);
        assert_eq!(meta.tokens[0].actor, "human:1");
        assert_eq!(meta.tokens[0].role, Role::Editor);

        store
            .record_token("doc_1", 64, 32, &token, "human:1", Role::Owner)
            .unwrap();
        let meta = store.load_meta("doc_1").unwrap().unwrap();
        assert_eq!(meta.tokens.len(), 1);
        assert_eq!(meta.tokens[0].role, Role::Owner);
        let root_missing = temp_root("meta-missing");
        let store_missing = FileStore::open(&root_missing).unwrap();
        let token_missing = CapabilityToken::generate();
        store_missing
            .record_token("doc_2", 200, 150, &token_missing, "human:2", Role::Owner)
            .unwrap();
        let meta_missing = store_missing.load_meta("doc_2").unwrap().unwrap();
        assert_eq!(
            (meta_missing.width, meta_missing.height),
            (200, 150),
            "meta 缺失时不许写 0×0（那会让 list_documents 永久报 0×0 ✗）"
        );
        let _ = fs::remove_dir_all(&root_missing);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn meta_json_token_table_stays_bounded() {
        let root = temp_root("meta-cap");
        let store = FileStore::open(&root).unwrap();
        for _ in 0..crate::token::MAX_TOKENS_PER_DOCUMENT + 44 {
            let token = CapabilityToken::generate();
            store
                .record_token("doc_cap", 64, 48, &token, "human:1", Role::Editor)
                .unwrap();
        }
        let meta = store.load_meta("doc_cap").unwrap().unwrap();
        assert_eq!(
            meta.tokens.len(),
            crate::token::MAX_TOKENS_PER_DOCUMENT,
            "盘上的令牌表必须与内存同一上限收敛（只增不减就是这条审计的本体 ✗）"
        );
        assert_eq!(meta.width, 64, "裁剪令牌表不许动尺寸字段");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn forget_token_removes_only_that_token_from_disk() {
        let root = temp_root("forget-token");
        let store = FileStore::open(&root).unwrap();
        let kept = CapabilityToken::generate();
        let revoked = CapabilityToken::generate();
        store
            .record_token("doc_1", 8, 8, &kept, "human:1", Role::Owner)
            .unwrap();
        store
            .record_token("doc_1", 8, 8, &revoked, "human:2", Role::Viewer)
            .unwrap();
        assert!(store.forget_token("doc_1", revoked.as_str()).unwrap());
        let meta = store.load_meta("doc_1").unwrap().unwrap();
        assert_eq!(meta.tokens.len(), 1, "只该删掉被吊销的那一条");
        assert_eq!(
            meta.tokens[0].token,
            token_digest(kept.as_str()),
            "盘上留的是摘要（审计 H-2③），不是原文"
        );
        assert!(!store.forget_token("doc_1", revoked.as_str()).unwrap());
        assert!(!store.forget_token("doc_missing", revoked.as_str()).unwrap());
        assert!(store.load_meta("doc_missing").unwrap().is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tokens_are_persisted_as_digests_not_plaintext() {
        let root = temp_root("token-digest");
        let store = FileStore::open(&root).unwrap();
        let token = CapabilityToken::generate();
        store
            .record_token("doc_1", 8, 8, &token, "human:1", Role::Owner)
            .unwrap();
        let text = fs::read_to_string(store.meta_path("doc_1")).unwrap();
        assert!(
            !text.contains(token.as_str()),
            "meta.json 不许出现令牌原文：{text}"
        );
        assert!(text.contains(&token_digest(token.as_str())));
        let meta = store.load_meta("doc_1").unwrap().unwrap();
        assert!(meta.tokens_hashed);
        assert_eq!(meta.tokens[0].token, token_digest(token.as_str()));

        let dir = store.doc_dir("doc_legacy");
        fs::create_dir_all(&dir).unwrap();
        let legacy = CapabilityToken::generate();
        fs::write(
            dir.join("meta.json"),
            format!(
                r#"{{"doc_id":"doc_legacy","width":8,"height":8,"created_at":1,
                    "tokens":[{{"token":"{}","actor":"human:9","role":"viewer"}}]}}"#,
                legacy.as_str()
            ),
        )
        .unwrap();
        let loaded = store.load_meta("doc_legacy").unwrap().unwrap();
        assert!(!loaded.tokens_hashed, "缺字段就是旧格式");
        assert_eq!(
            loaded.tokens[0].token,
            legacy.as_str(),
            "旧格式读出来是明文"
        );
        let fresh = CapabilityToken::generate();
        store
            .record_token("doc_legacy", 8, 8, &fresh, "human:9", Role::Editor)
            .unwrap();
        let migrated = fs::read_to_string(store.meta_path("doc_legacy")).unwrap();
        assert!(!migrated.contains(legacy.as_str()), "迁移后旧明文必须消失");
        assert!(!migrated.contains(fresh.as_str()), "新令牌也只存摘要");
        assert!(migrated.contains(&token_digest(legacy.as_str())));
        assert!(migrated.contains(&token_digest(fresh.as_str())));
        assert!(
            store
                .load_meta("doc_legacy")
                .unwrap()
                .unwrap()
                .tokens_hashed
        );
        assert!(store.forget_token("doc_legacy", legacy.as_str()).unwrap());
        assert!(!store.forget_token("doc_legacy", legacy.as_str()).unwrap());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn render_cache_round_trip_and_document_listing() {
        let root = temp_root("render");
        let store = FileStore::open(&root).unwrap();
        assert!(store.load_render("doc_1").unwrap().is_none());
        store.save_render("doc_1", 42, b"png-bytes").unwrap();
        let (seq, bytes) = store.load_render("doc_1").unwrap().unwrap();
        assert_eq!(seq, 42);
        assert_eq!(bytes, b"png-bytes");
        assert_eq!(store.list_documents().unwrap(), vec!["doc_1"]);
        store.append_atom("doc_2", &atom("a1", 1)).unwrap();
        assert_eq!(store.list_documents().unwrap(), vec!["doc_1", "doc_2"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn blob_store_is_content_addressed_under_root() {
        use yanshi_core::blob::BlobStore;
        let root = temp_root("blobs");
        let store = FileStore::open(&root).unwrap();
        let blobs = store.blob_store().unwrap();
        let hash = blobs.put(b"bitmap").unwrap();
        assert!(blobs.exists(&hash));
        assert_eq!(blobs.get(&hash).unwrap(), b"bitmap");
        assert!(store.root().join("blobs").join("sha256").is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    /// **P-13：同一 root 同一时间只许一个写进程** ✓（paint-fix 期 7）。
    #[test]
    fn second_open_in_the_same_process_shares_the_write_lock() {
        let root = temp_root("lock-share");
        let first = FileStore::open(&root).unwrap();
        let second = FileStore::open(&root).unwrap();
        first.append_atom("doc_1", &atom("a1", 1)).unwrap();
        second.append_atom("doc_1", &atom("a2", 2)).unwrap();
        assert_eq!(first.load_atoms("doc_1").unwrap().len(), 2);
        assert!(
            root.join(".yanshi-write.lock").exists(),
            "锁文件应在持有期间存在"
        );
        drop(first);
        assert!(
            root.join(".yanshi-write.lock").exists(),
            "还有一把句柄活着时锁文件不该被删"
        );
        drop(second);
        assert!(
            !root.join(".yanshi-write.lock").exists(),
            "最后一把句柄 drop 后锁文件应被删掉"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lock_is_released_after_drop_and_reopen_succeeds() {
        let root = temp_root("lock-drop");
        {
            let store = FileStore::open(&root).unwrap();
            store.append_atom("doc_1", &atom("a1", 1)).unwrap();
        }
        let reopened = FileStore::open(&root).unwrap();
        assert_eq!(reopened.load_atoms("doc_1").unwrap().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_lock_with_a_dead_pid_is_recovered() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead_pid = child.id();
        child.wait().unwrap();
        let root = temp_root("lock-stale");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".yanshi-write.lock"), format!("{dead_pid}\n")).unwrap();
        let store = FileStore::open(&root).unwrap();
        assert_eq!(
            read_lock_holder(&root.join(".yanshi-write.lock")),
            Some(std::process::id()),
            "残留锁被接手后，锁文件里应是本进程的 pid"
        );
        drop(store);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn live_holder_pid_is_refused_with_a_conflict() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let live_pid = child.id();
        let root = temp_root("lock-live");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".yanshi-write.lock"), format!("{live_pid}\n")).unwrap();
        let error = FileStore::open(&root).unwrap_err();
        let text = format!("{error:?} {error}");
        assert!(
            text.contains(&live_pid.to_string()),
            "报错要点名持有者 pid，实测：{text}"
        );
        assert!(
            text.contains("只许一个写进程"),
            "报错要说清是写锁冲突，实测：{text}"
        );
        child.kill().unwrap();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&root);
    }

    /// 反馈 3 期 C 的测试脚手架：一份含两个对象的真实折叠日志。
    fn shard_test_log() -> yanshi_core::AtomLog {
        use yanshi_core::{AtomKind, AtomLog};
        let mut log = AtomLog::new();
        {
            let push = |log: &mut AtomLog, kind: AtomKind, id: &str, payload: serde_json::Value| {
                log.append(
                    yanshi_core::Atom::new(kind, "human:1", "session:a", payload).with_id(id),
                )
                .unwrap();
            };
            push(
                &mut log,
                AtomKind::CreateDocument,
                "a_doc",
                json!({"doc_id": "doc_1", "width": 32, "height": 32}),
            );
            push(
                &mut log,
                AtomKind::CreateLayer,
                "a_layer",
                json!({"layer_id": "layer_1"}),
            );
            push(
                &mut log,
                AtomKind::CreateObject,
                "a_obj1",
                json!({"object_id": "obj_1", "layer_id": "layer_1", "type": "stroke"}),
            );
            push(
                &mut log,
                AtomKind::CreateObject,
                "a_obj2",
                json!({"object_id": "obj_2", "layer_id": "layer_1", "type": "stroke"}),
            );
        }
        log
    }

    fn shard_test_snapshot(log: &yanshi_core::AtomLog, seq: Seq) -> yanshi_core::Snapshot {
        let mut cache = yanshi_core::StateAtCache::new();
        yanshi_core::Snapshot::create(
            log,
            seq,
            yanshi_core::SnapshotBase::DeclareHead("root".into()),
            &mut cache,
        )
        .unwrap()
    }

    fn shard_files(store: &FileStore, doc: &str) -> std::collections::BTreeMap<String, Vec<u8>> {
        let dir = store.snapshot_shard_dir(doc);
        let mut map = std::collections::BTreeMap::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".json") {
                    map.insert(name, fs::read(entry.path()).unwrap());
                }
            }
        }
        map
    }

    /// **期 C 收官：拼出的快照文件与旧全量格式语义等价** ✓。
    #[test]
    fn snapshot_round_trip_keeps_state_equal() {
        let root = temp_root("snap-shard-rt");
        let store = FileStore::open(&root).unwrap();
        let log = shard_test_log();
        let snapshot = shard_test_snapshot(&log, log.head_seq());
        assert!(store.save_snapshot("doc_1", &snapshot).unwrap());
        let path = root
            .join("docs")
            .join("doc_1")
            .join(format!("snapshot-{}.json", snapshot.seq_at));
        assert!(path.exists(), "快照文件必须落盘");
        let bytes = fs::read(&path).unwrap();
        let back: yanshi_core::Snapshot = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.id, snapshot.id, "读回来的 id 必须一致");
        assert!(back.verify(), "读回来的快照必须通过 CRC 校验");
        assert_eq!(
            back, snapshot,
            "拼装的快照必须与原快照完全相等（字段丢失会在这里红）"
        );
        let loaded = store.load_latest_snapshot("doc_1").unwrap();
        assert_eq!(loaded.id, snapshot.id, "加载路径必须读到同一份快照");
        assert!(
            !store.save_snapshot("doc_1", &snapshot).unwrap(),
            "幂等仍成立"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// **期 C 本体：未动过的对象不产生新分片，改动过的对象只增一个新分片** ✓。
    #[test]
    fn snapshot_reuses_shards_for_unchanged_objects_only() {
        let root = temp_root("snap-shard-incr");
        let store = FileStore::open(&root).unwrap();
        let mut log = shard_test_log();
        let first = shard_test_snapshot(&log, log.head_seq());
        assert!(store.save_snapshot("doc_1", &first).unwrap());
        let before = shard_files(&store, "doc_1");
        assert_eq!(
            before.len(),
            2,
            "两个对象 ⇒ 两个分片，实测：{:?}",
            before.keys()
        );

        log.append(
            yanshi_core::Atom::new(
                yanshi_core::AtomKind::Supersede,
                "human:1",
                "session:a",
                json!({"object_id": "obj_2", "data": {"v": 7}}),
            )
            .with_id("a_super_2"),
        )
        .unwrap();
        let second = shard_test_snapshot(&log, log.head_seq());
        assert_ne!(second.seq_at, first.seq_at, "第二份快照的 seq 必须不同");
        assert!(store.save_snapshot("doc_1", &second).unwrap());
        let after = shard_files(&store, "doc_1");
        assert_eq!(
            after.len(),
            3,
            "未动对象复用＋改动对象新增 ⇒ 分片数 2→3，实测：{:?}",
            after.keys()
        );
        for (name, bytes) in &before {
            assert_eq!(
                after.get(name),
                Some(bytes),
                "旧分片 {name} 必须原样保留（未动对象不重写）"
            );
        }
        let back = store.load_latest_snapshot("doc_1").unwrap();
        assert_eq!(back.id, second.id, "最新快照必须是第二份");
        assert_eq!(back, second, "第二份快照读回必须与原快照相等");
        assert!(back.verify());
        let _ = fs::remove_dir_all(&root);
    }

    /// **期 C 指纹：对象任一字段变 ⇒ 指纹必变** ✓（否则会复用错分片 ✓）。
    #[test]
    fn object_shard_fingerprint_covers_every_field() {
        let base: yanshi_core::Object = serde_json::from_value(json!({
            "id": "obj_1",
            "layer_id": "layer_1",
            "type": "stroke",
            "created_by": "a_obj1",
        }))
        .unwrap();
        let fingerprint = object_shard_fingerprint(&base);
        assert_eq!(
            object_shard_fingerprint(&base.clone()),
            fingerprint,
            "同一对象值 ⇒ 同一指纹（否则复用失效）"
        );
        let mut changed = base.clone();
        changed.visible = false;
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "visible 改动必须换指纹（属性改动不推版本，单看版本链会漏）"
        );
        let mut changed = base.clone();
        changed.data = json!({"v": 1});
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "data 改动必须换指纹"
        );
        let mut changed = base.clone();
        changed.metadata = json!({"tag": "x"});
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "metadata 改动必须换指纹"
        );
        let mut changed = base.clone();
        changed.z_index = 5;
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "z_index 改动必须换指纹"
        );
        let mut changed = base.clone();
        changed.layer_id = "layer_2".to_owned();
        assert_ne!(
            object_shard_fingerprint(&changed),
            fingerprint,
            "layer_id 改动必须换指纹"
        );
    }
}

#[cfg(test)]
mod doc_id_validation_tests {
    //! **C-02 判据**（第三轮复审）：`doc_id` 必须不能穿越目录。

    use super::FileStore;

    fn ok(id: &str) -> bool {
        FileStore::validate_doc_id(id).is_ok()
    }

    #[test]
    fn rejects_path_traversal_and_separators() {
        for bad in [
            "../etc",
            "..",
            ".",
            "a/b",
            "/abs",
            "a\\b",
            "..\\win",
            "docs/../../x",
        ] {
            assert!(!ok(bad), "必须拒绝 {bad:?}");
        }
    }

    #[test]
    fn rejects_empty_long_and_hidden() {
        assert!(!ok(""));
        assert!(!ok(&"a".repeat(129)), "129 字符必须拒绝");
        assert!(!ok(".hidden"), "以 . 开头必须拒绝");
        assert!(!ok("-flag"), "以 - 开头必须拒绝");
    }

    #[test]
    fn rejects_non_ascii_and_spaces() {
        for bad in ["文档", "a b", "a:b", "a*b", "a?b", "a\u{0}b"] {
            assert!(!ok(bad), "必须拒绝 {bad:?}");
        }
    }

    #[test]
    fn accepts_normal_ids() {
        for good in [
            "_b",
            "doc1",
            "a.b",
            "a-b",
            "a_b",
            "A1",
            "x".repeat(128).as_str(),
        ] {
            assert!(ok(good), "不该拒绝 {good:?}");
        }
    }
}
