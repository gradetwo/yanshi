//! **★ 渲染分配的探针（DEF-03 / 内存账目的**前置条件**）★**（第 254 轮）

use std::sync::atomic::{AtomicU64, Ordering};

/// 分配点（**定长** => 用数组索引，避免任何运行期分配）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocPoint {
    /// `BufferPool::acquire` **命中已有块**（复用 => 不产生新分配）。
    PoolReuse,
    /// `BufferPool::acquire` **未命中 => 真的新分配**。
    PoolFresh,
    /// `Buffer::new`（直接用 `vec![0.0; …]`，绕过池的那些路径）。
    BufferFresh,
    /// 归还给池（`release`）—— 用来对照"借/还"是否配对。
    PoolRelease,

    /// `Buffer` 被丢弃（`Drop`）—— **绕过池那条路的「释放侧」** ✓
    BufferRelease,
    /// 其他显式登记的点（当前未用，留位）。
    Other,
}

const POINTS: usize = 6;

fn slot(point: AllocPoint) -> usize {
    match point {
        AllocPoint::PoolReuse => 0,
        AllocPoint::PoolFresh => 1,
        AllocPoint::BufferFresh => 2,
        AllocPoint::PoolRelease => 3,
        AllocPoint::BufferRelease => 5,
        AllocPoint::Other => 4,
    }
}

static BYTES: [AtomicU64; POINTS] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];
static COUNTS: [AtomicU64; POINTS] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

/// 探针开着吗（**只读一次环境变量** => 生产路径上只是一次 `OnceLock` 读）。
#[must_use]
pub fn alloc_probe_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("YANSHI_ALLOC_PROBE").is_some())
}

/// 记一笔（探针关着时**立即返回**，只多一次 `OnceLock` 读）。
pub fn record(point: AllocPoint, bytes: usize) {
    if !alloc_probe_on() {
        return;
    }
    let index = slot(point);
    BYTES[index].fetch_add(bytes as u64, Ordering::Relaxed);
    COUNTS[index].fetch_add(1, Ordering::Relaxed);
}

/// 快照：`(名字, 字节, 次数)`，按枚举顺序（**顺序稳定** => 判据可直接对账）。
#[must_use]
pub fn snapshot() -> [(&'static str, u64, u64); POINTS] {
    [
        (
            "pool_reuse",
            BYTES[0].load(Ordering::Relaxed),
            COUNTS[0].load(Ordering::Relaxed),
        ),
        (
            "pool_fresh",
            BYTES[1].load(Ordering::Relaxed),
            COUNTS[1].load(Ordering::Relaxed),
        ),
        (
            "buffer_fresh",
            BYTES[2].load(Ordering::Relaxed),
            COUNTS[2].load(Ordering::Relaxed),
        ),
        (
            "pool_release",
            BYTES[3].load(Ordering::Relaxed),
            COUNTS[3].load(Ordering::Relaxed),
        ),
        (
            "other",
            BYTES[4].load(Ordering::Relaxed),
            COUNTS[4].load(Ordering::Relaxed),
        ),
        (
            "buffer_release",
            BYTES[5].load(Ordering::Relaxed),
            COUNTS[5].load(Ordering::Relaxed),
        ),
    ]
}

/// 清零（判据/测量用；**不改变门控状态**）。
pub fn reset() {
    for index in 0..POINTS {
        BYTES[index].store(0, Ordering::Relaxed);
        COUNTS[index].store(0, Ordering::Relaxed);
    }
}

/// 一行可读摘要（给 `/health` 与判据用；**不用 serde** => 内核里不引入依赖）。
#[must_use]
pub fn summary() -> String {
    snapshot()
        .iter()
        .map(|(name, bytes, count)| format!("{name}: {count} 次 / {bytes} B"))
        .collect::<Vec<_>>()
        .join("｜")
}

use std::collections::HashMap;
use std::sync::Mutex;

static SITES: Mutex<Option<HashMap<&'static str, (u64, u64)>>> = Mutex::new(None);

/// 记一笔**带调用点**的分配（`file:line` 由 `#[track_caller]` 提供）。
pub fn record_site(point: AllocPoint, bytes: usize, file: &'static str, line: u32) {
    if !alloc_probe_on() {
        return;
    }
    record(point, bytes);
    let Ok(mut guard) = SITES.lock() else {
        return;
    };
    let table = guard.get_or_insert_with(HashMap::new);
    let entry = table.entry(file).or_insert((0, 0));
    entry.0 += bytes as u64;
    entry.1 += 1;
    let _ = line;
}

/// 按文件聚合的调用点表（`/health` 用；只在开机时有内容）。
#[must_use]
pub fn sites_snapshot() -> Vec<(&'static str, u64, u64)> {
    let Ok(guard) = SITES.lock() else {
        return Vec::new();
    };
    let mut out: Vec<(&'static str, u64, u64)> = guard
        .as_ref()
        .map(|table| {
            table
                .iter()
                .map(|(file, (bytes, count))| (*file, *bytes, *count))
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    out
}

/// 清空调用点表（判据/测量用）。
pub fn sites_reset() {
    if let Ok(mut guard) = SITES.lock() {
        if let Some(table) = guard.as_mut() {
            table.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{record, reset, snapshot, AllocPoint};

    /// **探针的本职**：记账要**分类准确**、**可以清零**、并且**关着的时候不许影响别的东西**。
    #[test]
    fn probe_records_and_resets() {
        reset();
        let before = snapshot();
        record(AllocPoint::Other, 123);
        let after = snapshot();
        if std::env::var_os("YANSHI_ALLOC_PROBE").is_none() {
            assert_eq!(before, after, "探针关着时不许记账");
        } else {
            let (_, bytes, count) = after[4];
            let (_, before_bytes, before_count) = before[4];
            assert_eq!(bytes, before_bytes + 123);
            assert_eq!(count, before_count + 1);
        }
        reset();
        let cleared = snapshot();
        assert!(cleared
            .iter()
            .all(|(_, bytes, count)| *bytes == 0 && *count == 0));
    }
}
