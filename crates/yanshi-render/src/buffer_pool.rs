//! **图层缓冲池**：让全幅渲染的图层缓冲**复用底层分配**，而不是每层重新分配 + 清零。

use crate::buffer::Buffer;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

/// 池最多保留的缓冲**个数**（也是并发数的硬上限）。
pub const MAX_POOLED_BUFFERS: usize = 4;

/// 池保留字节预算的**下界（floor）**——不是硬上限。
pub const MIN_POOLED_BYTES: usize = 192 * 1024 * 1024;

/// **★ 单个缓冲的保留上限 —— 按**尺寸**分级（2026-10-15 加 ✓）★**
pub const MAX_RETAINED_PER_BUFFER_BYTES: usize = 64 * 1024 * 1024;

/// **★ 大缓冲最多保留几张（RSS 修复 paint-rss，2026-10-26）★**
pub const MAX_RETAINED_LARGE_BUFFERS: usize = 1;

#[derive(Debug, Clone, Copy)]
struct Limits {
    max_buffers: usize,
    min_bytes: usize,
}

#[derive(Debug, Default, Clone, Copy)]
struct Counters {
    allocated: usize,
    reused: usize,
    released: usize,
    max_in_use: usize,
    alias_violations: usize,
}

/// 池的只读快照（判据与测量用；全部是**语义计数**，不是墙钟）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BufferPoolStats {
    /// **实际新建（堆分配）**的缓冲个数。
    pub allocated: usize,
    /// 从空闲表**复用**（未新建分配）的取用次数。
    pub reused: usize,
    /// 归还次数。
    pub released: usize,
    /// **同时借出的峰值个数**——"实际并发需要多大"的直接证据。
    pub max_in_use: usize,
    /// 借出/归还时发现 id 冲突的次数（正常恒为 0）。
    pub alias_violations: usize,
    /// 当前空闲表里保留的缓冲个数。
    pub retained_buffers: usize,
    /// 当前空闲表里保留的字节数（按容量计）。
    pub retained_bytes: usize,
    /// 当前空闲表里保留的**大**缓冲个数（容量超过
    pub retained_large_buffers: usize,
}

#[derive(Debug)]
struct PoolInner {
    /// 空闲表：`(id, buffer)`。借出即移出，归还才放回。
    free: Vec<(u64, Buffer)>,
    /// 当前在借的 id 集合（别名检测用）。
    in_use: BTreeSet<u64>,
    next_id: u64,
    counters: Counters,
    retained_bytes: usize,
    /// **本轮渲染**（自上次 [`BufferPool::begin_render`] 起）见过的**最大单次取用**
    max_request_bytes: usize,
}

/// 图形缓冲池（见模块说明）。
#[derive(Debug)]
pub struct BufferPool {
    inner: Mutex<PoolInner>,
    limits: Limits,
    /// **本轮渲染的并发 worker（分块）数**，由 [`Self::begin_render`] 设置，恒在
    concurrency: AtomicUsize,
    /// **★ 每个并发 worker 同时在借几块 ✗ ★**（第 22 轮 ✓；**修预算少算的因子 ✓）。
    buffers_per_worker: AtomicUsize,
    /// `false` ⇒ 每次取用都新建、归还即丢弃（**等价于改造前的行为**）。
    enabled: AtomicBool,
}

impl Default for BufferPool {
    fn default() -> Self {
        Self::new()
    }
}

impl BufferPool {
    /// **★ 运行时旋钮：池的"最多缓存几块"（2026-10-15 ✓）★**
    fn max_pooled_buffers() -> usize {
        static ON: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *ON.get_or_init(|| {
            std::env::var("YANSHI_MAX_POOLED_BUFFERS")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(MAX_POOLED_BUFFERS)
        })
    }

    /// 默认上限（[`MAX_POOLED_BUFFERS`] + [`MIN_POOLED_BYTES`] 下界），池化开启。
    pub fn new() -> Self {
        Self::with_limits(Self::max_pooled_buffers(), MIN_POOLED_BYTES)
    }

    /// 自定义保留上限（测试用小上限来证明"有界"）。
    pub fn with_limits(max_buffers: usize, min_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(PoolInner {
                free: Vec::new(),
                in_use: BTreeSet::new(),
                next_id: 0,
                counters: Counters::default(),
                retained_bytes: 0,
                max_request_bytes: 0,
            }),
            limits: Limits {
                max_buffers,
                min_bytes,
            },
            concurrency: AtomicUsize::new(1),
            buffers_per_worker: AtomicUsize::new(1),
            enabled: AtomicBool::new(true),
        }
    }

    /// 开关池化。关闭后 [`Self::acquire`] 总是新建缓冲、归还即丢弃（改造前的行为）。
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    /// 当前是否池化。
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// **本轮渲染开工**：告诉池本轮有多少个**并发** worker（分块），并把
    pub fn begin_render(&self, workers: usize) {
        self.begin_render_with(workers, 1);
    }

    /// **★ 显式告诉池：**每并发同时在借几块** ✗ ★**（第 22 轮 ✓）。
    pub fn begin_render_with(&self, workers: usize, buffers_per_worker: usize) {
        let clamped = workers.clamp(1, self.limits.max_buffers.max(1));
        self.concurrency.store(clamped, Ordering::SeqCst);
        self.buffers_per_worker
            .store(buffers_per_worker.max(1), Ordering::SeqCst);
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.max_request_bytes = 0;
    }

    /// **当前生效的保留字节预算**（归还时据此决定留还是丢）：
    pub fn retained_byte_budget(&self) -> usize {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.byte_budget(&inner)
    }

    /// 预算公式（调用方已持有锁）。
    fn byte_budget(&self, inner: &PoolInner) -> usize {
        let concurrency = self.concurrency.load(Ordering::SeqCst).max(1);
        let per_worker = self.buffers_per_worker.load(Ordering::SeqCst).max(1);
        self.limits.min_bytes.max(
            inner
                .max_request_bytes
                .saturating_mul(concurrency)
                .saturating_mul(per_worker),
        )
    }

    /// 取得一块 `width × height`、原点为 `(origin_x, origin_y)` 的**全零**缓冲。
    pub fn acquire(
        &self,
        origin_x: i64,
        origin_y: i64,
        width: u32,
        height: u32,
    ) -> BufferLease<'_> {
        self.acquire_stepped(origin_x, origin_y, width, height, 1)
    }

    /// 与 [`BufferPool::acquire`] 相同，但取样步长为 `step`（期 4 `lod` 用）：
    pub fn acquire_stepped(
        &self,
        origin_x: i64,
        origin_y: i64,
        width: u32,
        height: u32,
        step: u32,
    ) -> BufferLease<'_> {
        let needed = (width as usize).saturating_mul(height as usize);
        let enabled = self.enabled.load(Ordering::Relaxed);
        let (id, reused_buf) = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let id = inner.next_id;
            inner.next_id += 1;
            inner.max_request_bytes = inner
                .max_request_bytes
                .max(needed.saturating_mul(4 * std::mem::size_of::<f32>()));

            let picked = if enabled {
                let best = inner
                    .free
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, buffer))| buffer.capacity_pixels() >= needed)
                    .min_by_key(|(_, (_, buffer))| buffer.capacity_pixels())
                    .map(|(index, _)| index);
                best.map(|index| {
                    let (pooled_id, buffer) = inner.free.swap_remove(index);
                    if inner.in_use.contains(&pooled_id) {
                        inner.counters.alias_violations += 1;
                    }
                    inner.retained_bytes =
                        inner.retained_bytes.saturating_sub(buffer.capacity_bytes());
                    inner.counters.reused += 1;
                    buffer
                })
            } else {
                None
            };
            if picked.is_none() {
                inner.counters.allocated += 1;
            }
            inner.in_use.insert(id);
            inner.counters.max_in_use = inner.counters.max_in_use.max(inner.in_use.len());
            (id, picked)
        };

        if let Some(mut buffer) = reused_buf {
            buffer.reset(origin_x, origin_y, width, height, step);
            crate::alloc_probe::record(
                crate::alloc_probe::AllocPoint::PoolReuse,
                buffer.capacity_bytes(),
            );
            return BufferLease {
                pool: self,
                id,
                reused: true,
                buffer: Some(buffer),
            };
        }

        let buffer = Buffer::new_stepped(origin_x, origin_y, width, height, step);
        crate::alloc_probe::record(
            crate::alloc_probe::AllocPoint::PoolFresh,
            buffer.capacity_bytes(),
        );
        BufferLease {
            pool: self,
            id,
            reused: false,
            buffer: Some(buffer),
        }
    }

    /// 归还一块缓冲（由 [`BufferLease`] 的 `Drop` 调用）。
    fn release(&self, id: u64, buffer: Buffer) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !inner.in_use.remove(&id) {
            inner.counters.alias_violations += 1;
        }
        inner.counters.released += 1;
        let bytes = buffer.capacity_bytes();
        crate::alloc_probe::record(crate::alloc_probe::AllocPoint::PoolRelease, bytes);
        let budget = self.byte_budget(&inner);
        let count_ok = inner.free.len() < self.limits.max_buffers.max(1);
        let bytes_ok =
            inner.free.is_empty() || inner.retained_bytes.saturating_add(bytes) <= budget;
        let large_ok = bytes <= MAX_RETAINED_PER_BUFFER_BYTES
            || inner
                .free
                .iter()
                .filter(|(_, buffer)| buffer.capacity_bytes() > MAX_RETAINED_PER_BUFFER_BYTES)
                .count()
                < MAX_RETAINED_LARGE_BUFFERS;
        let retain = self.enabled.load(Ordering::Relaxed) && count_ok && bytes_ok && large_ok;
        let dropped = if retain {
            inner.retained_bytes += bytes;
            inner.free.push((id, buffer));
            None
        } else {
            Some(buffer)
        };
        drop(inner);
        drop(dropped);
    }

    /// 只读计数快照。
    pub fn stats(&self) -> BufferPoolStats {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        BufferPoolStats {
            allocated: inner.counters.allocated,
            reused: inner.counters.reused,
            released: inner.counters.released,
            max_in_use: inner.counters.max_in_use,
            alias_violations: inner.counters.alias_violations,
            retained_buffers: inner.free.len(),
            retained_bytes: inner.retained_bytes,
            retained_large_buffers: inner
                .free
                .iter()
                .filter(|(_, buffer)| buffer.capacity_bytes() > MAX_RETAINED_PER_BUFFER_BYTES)
                .count(),
        }
    }
}

/// 池借出的一块缓冲：`Deref` 到 [`Buffer`]，`Drop` 时自动归还。
#[derive(Debug)]
pub struct BufferLease<'a> {
    pool: &'a BufferPool,
    id: u64,
    reused: bool,
    buffer: Option<Buffer>,
}

impl BufferLease<'_> {
    /// 本次取用是**复用**（`true`）还是**新建分配**（`false`）——资源类判据的观测点。
    pub const fn was_reused(&self) -> bool {
        self.reused
    }
}

impl std::ops::Deref for BufferLease<'_> {
    type Target = Buffer;

    fn deref(&self) -> &Buffer {
        self.buffer
            .as_ref()
            .expect("缓冲租约在 Drop 之前始终持有缓冲区")
    }
}

impl std::ops::DerefMut for BufferLease<'_> {
    fn deref_mut(&mut self) -> &mut Buffer {
        self.buffer
            .as_mut()
            .expect("缓冲租约在 Drop 之前始终持有缓冲区")
    }
}

impl Drop for BufferLease<'_> {
    fn drop(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            self.pool.release(self.id, buffer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_reuses_and_zeroes_the_leased_buffer() {
        let pool = BufferPool::new();
        {
            let mut first = pool.acquire(0, 0, 8, 8);
            assert!(!first.was_reused(), "空池的第一次取用必然是新建");
            first.set_pixel(1, 1, [1.0, 1.0, 1.0, 1.0]);
        }
        let lease = pool.acquire(0, 0, 8, 8);
        assert!(lease.was_reused(), "归还后同尺寸取用必须复用");
        assert_eq!(lease.pixel(1, 1), [0.0; 4], "复用的缓冲必须以全零开始");
        let stats = pool.stats();
        assert_eq!(stats.allocated, 1);
        assert_eq!(stats.reused, 1);
        assert_eq!(stats.released, 1);
        assert_eq!(stats.alias_violations, 0);
    }

    #[test]
    fn disabled_pool_allocates_fresh_and_retains_nothing() {
        let pool = BufferPool::new();
        pool.set_enabled(false);
        for _ in 0..4 {
            let lease = pool.acquire(0, 0, 8, 8);
            assert!(!lease.was_reused());
        }
        let stats = pool.stats();
        assert_eq!(stats.allocated, 4);
        assert_eq!(stats.reused, 0);
        assert_eq!(stats.retained_buffers, 0);
    }

    /// **预算规则的单元判据**：`begin_render(N)` 之后，预算必须容下"N 个并发取用"的
    #[test]
    fn byte_budget_covers_every_concurrent_worker() {
        let pool = BufferPool::with_limits(MAX_POOLED_BUFFERS, 0);
        let per_buffer = 64 * 64 * 16;
        pool.begin_render(4);
        {
            let leases: Vec<_> = (0..4).map(|_| pool.acquire(0, 0, 64, 64)).collect();
            assert!(
                !leases.iter().any(|lease| lease.was_reused()),
                "空池首轮必然全新建"
            );
            assert_eq!(pool.stats().max_in_use, 4, "4 块必须同时在借");
        }
        assert_eq!(
            pool.retained_byte_budget(),
            4 * per_buffer,
            "预算 = 并发数 × 单块工作集"
        );
        let stats = pool.stats();
        assert_eq!(
            stats.retained_buffers, 4,
            "4 个并发 worker 的工作集必须全部留住"
        );
        assert_eq!(stats.retained_bytes, 4 * per_buffer);

        let allocated_before = stats.allocated;
        let leases: Vec<_> = (0..4).map(|_| pool.acquire(0, 0, 64, 64)).collect();
        assert!(
            leases.iter().all(|lease| lease.was_reused()),
            "第二轮 4 个并发取用必须全部复用。实测 {:?}",
            leases.iter().map(|l| l.was_reused()).collect::<Vec<_>>()
        );
        assert_eq!(pool.stats().allocated, allocated_before, "第二轮不得新建");
    }

    /// **预算不会无界增长**：并发只有 4，却归还了 8 块 ⇒ 只留 4 块（`并发数 × 工作集`
    #[test]
    fn byte_budget_stops_at_the_concurrency_not_at_the_return_count() {
        let pool = BufferPool::with_limits(MAX_POOLED_BUFFERS, 0);
        let per_buffer = 64 * 64 * 16;
        pool.begin_render(4);
        let leases: Vec<_> = (0..8).map(|_| pool.acquire(0, 0, 64, 64)).collect();
        assert_eq!(pool.stats().max_in_use, 8);
        drop(leases);
        let stats = pool.stats();
        assert_eq!(
            stats.retained_buffers, 4,
            "并发只有 4 ⇒ 第 5 张起不得撑大池"
        );
        assert_eq!(stats.retained_bytes, 4 * per_buffer);
        assert_eq!(pool.retained_byte_budget(), 4 * per_buffer);

        let clamped = BufferPool::with_limits(2, 0);
        clamped.begin_render(100);
        let lease = clamped.acquire(0, 0, 64, 64); // 记下本轮工作集
        assert_eq!(clamped.retained_byte_budget(), 2 * per_buffer);
        drop(lease);
    }

    /// **RSS 修复 paint-rss：大缓冲最多保留一张，但留下的那张必须复用**。
    #[test]
    fn large_buffers_retain_at_most_one_but_still_reuse() {
        let pool = BufferPool::with_limits(MAX_POOLED_BUFFERS, usize::MAX);
        let large_w = 2050u32;
        let large_h = 2048u32;
        let large_bytes = (large_w as usize) * (large_h as usize) * 16;
        assert!(
            large_bytes > MAX_RETAINED_PER_BUFFER_BYTES,
            "测试前设：{large_bytes} 必须超过大缓冲线"
        );
        let leases: Vec<_> = (0..3)
            .map(|_| pool.acquire(0, 0, large_w, large_h))
            .collect();
        assert_eq!(pool.stats().allocated, 3, "三张同时在借应全是新建");
        drop(leases);
        let stats = pool.stats();
        assert_eq!(
            stats.retained_large_buffers, MAX_RETAINED_LARGE_BUFFERS,
            "3 张大缓冲归还后只能留 {MAX_RETAINED_LARGE_BUFFERS} 张：{stats:?}"
        );
        assert_eq!(
            stats.retained_buffers, MAX_RETAINED_LARGE_BUFFERS,
            "本轮只有大缓冲归还，留下的张数应与大缓冲张数一致：{stats:?}"
        );
        assert_eq!(stats.retained_bytes, large_bytes);

        let allocated_before = pool.stats().allocated;
        let lease = pool.acquire(0, 0, large_w, large_h);
        assert!(
            lease.was_reused(),
            "保留的那张大缓冲必须被复用，否则 4K 一笔要重分配 {large_bytes} 字节"
        );
        assert_eq!(pool.stats().allocated, allocated_before, "复用轮不得新建");
        drop(lease);

        let small_pool = BufferPool::with_limits(MAX_POOLED_BUFFERS, usize::MAX);
        let edge_bytes = 2048usize * 2048 * 16;
        assert_eq!(edge_bytes, MAX_RETAINED_PER_BUFFER_BYTES);
        let edge_leases: Vec<_> = (0..2)
            .map(|_| small_pool.acquire(0, 0, 2048, 2048))
            .collect();
        assert_eq!(small_pool.stats().allocated, 2, "两张同时在借应全是新建");
        drop(edge_leases);
        let edge_stats = small_pool.stats();
        assert_eq!(
            edge_stats.retained_large_buffers, 0,
            "恰为 64 MiB 不算大：{edge_stats:?}"
        );
        assert_eq!(edge_stats.retained_buffers, 2, "两张 64 MiB 都应留下");
    }
}
