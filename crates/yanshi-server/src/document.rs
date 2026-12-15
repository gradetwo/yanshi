//! 文档服务（设计文档 3 章服务端、6.2、12.1）。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use yanshi_core::blob::{plan_gc, run_gc, BlobStore, GcPlan, GcReport};
use yanshi_core::{
    fold::{
        fold_atoms, segment_needs_atomic_path, FoldResult, FoldWarning, WarningKind,
        MAX_FOLD_WARNINGS,
    },
    Atom, AtomId, AtomKind, AtomLog, Bbox, BlobHash, ChangesetId, CommitContext, DocumentState,
    ErrorCode, FoldEngine, HeadBase, IncrementalFolder, Result, Seq, Snapshot, SnapshotBase,
    SnapshotDecision, SnapshotStore, StateAt, YanshiError,
};
use yanshi_render::dirty::{
    plan_dirty_with_log, plan_dirty_with_snapshot, DirtyKind, DirtySet, PreviousDirtySnapshot,
};
use yanshi_render::png::encode_png;
use yanshi_render::render::{RegionRender, RenderStats, Renderer};
use yanshi_render::thumb::{render_thumbnail, thumb_source_lod, Thumb, ThumbKind};
use yanshi_render::tile::{TileGrid, TileKey};
#[cfg(test)]
use yanshi_render::Buffer;

use crate::annotations::AnnotationStore;
use crate::broadcast::{Broadcaster, PushChannel, SubscriberId};
use crate::job::{JobId, JobManager, JobStatus};
use crate::timings::CommitPhases;
use crate::token::{CapabilityToken, Principal, Role, TransportKind};

/// 新建文档的规格。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewDocument {
    /// 文档 id。
    pub doc_id: String,
    /// 画布宽。
    pub width: u32,
    /// 画布高。
    pub height: u32,
    /// 背景色（`{"r": 0-255, ...}`；`null` 表示透明）。
    pub background: Value,
}

impl NewDocument {
    /// 以 id 与尺寸构造（白色背景）。
    pub fn new(doc_id: impl Into<String>, width: u32, height: u32) -> Self {
        Self {
            doc_id: doc_id.into(),
            width,
            height,
            background: json!({"r": 255, "g": 255, "b": 255, "a": 255}),
        }
    }

    /// 指定背景。
    pub fn with_background(mut self, background: Value) -> Self {
        self.background = background;
        self
    }
}

/// 文档级设置。
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentSettings {
    /// tile 边长（必须是 32/64/128/256/512）。
    pub tile_size: u32,
    /// 渲染器字节预算（L3 tile 缓存）。
    pub render_cache_bytes: usize,
    /// 重型原子的渲染等待预算（毫秒）——`wait_for_render` 的超时（6.7）。
    pub wait_for_render_ms: u64,
    /// 快照落后阈值（原子数，默认 1000）。
    pub snapshot_lag_atoms: Seq,
    /// 孤儿 blob TTL（秒，默认 7 天）。
    pub orphan_ttl_seconds: i64,
}

impl Default for DocumentSettings {
    fn default() -> Self {
        Self {
            tile_size: 256,
            render_cache_bytes: 64 * 1024 * 1024,
            wait_for_render_ms: 500,
            snapshot_lag_atoms: yanshi_core::snapshot::SNAPSHOT_LAG_ATOMS,
            orphan_ttl_seconds: yanshi_core::blob::DEFAULT_ORPHAN_TTL_SECONDS,
        }
    }
}

/// 提交结果（工具层据此构造 10.1 响应）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommitResult {
    /// 原子 id。
    pub atom_id: AtomId,
    /// 权威序号。
    pub seq: Seq,
    /// 是否幂等命中（重复提交）。
    pub duplicate: bool,
    /// 所属变更集。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changeset_id: Option<ChangesetId>,
    /// 提交后的 head seq。
    pub head_seq: Seq,
    /// dirty 类型与原因。
    pub dirty_kind: &'static str,
    /// 受影响区域 `[x, y, w, h]`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirty_bbox: Option<[f64; 4]>,
    /// 失效的 tile。
    pub dirty_tiles: Vec<TileKey>,
    /// 折叠警告（级联失效等），形如 `{"kind": ..., "detail": ...}`。
    pub warnings: Vec<Value>,
    /// 重型原子对应的 job。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<JobId>,
    /// 是否触发了快照。
    pub snapshotted: bool,
    /// 会话内存观测（#11 路线 A 采样）：只在工作区采样点上带值，
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_status: Option<crate::service::SessionMemoryStatus>,
}

/// **E2**：一段提交里单个原子的结果（`replay_frames` 按段消费，与
#[derive(Debug, Clone)]
pub struct SegmentAtomOutcome {
    /// 原子 id。
    pub atom_id: AtomId,
    /// 权威序号（被拒的原子为 0，占位）。
    pub seq: Seq,
    /// 是否幂等命中（重复提交）。
    pub duplicate: bool,
    /// 受影响区域 `[x, y, w, h]`（被拒／重复时为 `None`）。
    pub dirty_bbox: Option<[f64; 4]>,
    /// 被拒的原因（`None` 表示已提交）。
    pub error: Option<YanshiError>,
}

/// **E2**：一段提交的汇总（[`Document::commit_segment_as`] 的返回）。
#[derive(Debug, Clone)]
pub struct SegmentCommitResult {
    /// 段内每个原子的结果（与输入顺序一一对应）。
    pub atoms: Vec<SegmentAtomOutcome>,
    /// 整段折叠的警告（与 [`CommitResult::warnings`] 同一映射）。
    pub warnings: Vec<Value>,
    /// 提交后的 head seq。
    pub head_seq: Seq,
}

/// 渲染预览结果（7.5：默认返回 URL，不返回 base64）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderedPreview {
    /// 文档区域 `[x, y, w, h]`。
    pub bbox: [f64; 4],
    /// 宽。
    pub width: u32,
    /// 高。
    pub height: u32,
    /// PNG 在 CAS 中的哈希。
    pub blob_hash: BlobHash,
    /// 取回地址（HTTP 层会替换为真实 URL）。
    pub url: String,
    /// MIME。
    pub mime_type: String,
    /// 字节数。
    pub bytes: usize,
    /// 涉及的 tile 数。
    pub tiles: usize,
    /// **★ 显示空间 u8 RGBA（**行主序 ✓）✗ ★**（**第 528 轮 ✓；目标第 11 条 ✓）
    #[serde(skip)]
    pub rgba8: Option<Vec<u8>>,
    /// 缩略图类型（缩略图预览时填写）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_kind: Option<ThumbKind>,
    /// 本次为滤镜扩展的 padding。
    pub filter_padding: u32,
    /// 未实现类型/格式的告警。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PreviewDirty {
    /// 冷启动/求值起点跳变 ⇒ 不知道哪里变过 ⇒ 只能整幅渲染。
    Unknown,
    /// 确定没有变化 ⇒ 不需要渲染。
    Clean,
    /// 只有这一块变过 ⇒ 只渲染这一块。
    Region(Bbox),
}

impl PreviewDirty {
    /// **累积**（提交路径与冷启动基座共用同一套语义 ✓）。
    fn merged(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Clean, other) => other,
            (other, Self::Clean) => other,
            (Self::Region(a), Self::Region(b)) => Self::Region(union_bounds(a, b)),
        }
    }
}

pub(crate) const DIRTY_SCAN_LIMIT: u64 = 64;

#[cfg(test)]
pub(crate) static DIRTY_SCAN_STEPS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
pub(crate) fn dirty_scan_steps_reset() {
    DIRTY_SCAN_STEPS.store(0, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) fn dirty_scan_steps() -> usize {
    DIRTY_SCAN_STEPS.load(std::sync::atomic::Ordering::Relaxed)
}

fn atom_cannot_change_pixels(kind: yanshi_core::atom::AtomKind) -> bool {
    use yanshi_core::atom::AtomKind;
    matches!(
        kind,
        AtomKind::CreateLayer | AtomKind::CreateCheckpoint | AtomKind::Comment | AtomKind::Suggest
    )
}

pub(crate) fn preview_lod_for(bbox: Bbox) -> u32 {
    thumb_source_lod(bbox)
}

fn planned_preview_dirty(dirty: &DirtySet) -> PreviewDirty {
    if dirty.kind == DirtyKind::Full || (dirty.kind == DirtyKind::Structure && dirty.bbox.is_none())
    {
        return PreviewDirty::Unknown;
    }
    match dirty.bbox {
        Some(bbox) if bbox.w > 0.0 && bbox.h > 0.0 => PreviewDirty::Region(bbox),
        _ => PreviewDirty::Clean,
    }
}

/// 渲染状态（6.7 `get_render_status`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderStatus {
    /// 该原子是否已渲染（其 seq 不超过渲染水位）。
    pub rendered: bool,
    /// 当前 head seq。
    pub head_seq: Seq,
    /// 渲染水位。
    pub rendered_seq: Seq,
    /// 对应的原子 seq。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub atom_seq: Option<Seq>,
    /// 可用的缩略图地址。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
}

/// 单层 auto-bake 运行时态（bake 二期 item 2）。
#[derive(Debug, Default, Clone)]
pub struct AutoBakeLayerRuntime {
    /// 软线警告已对当前这次越线发过（跌回软线下清零，可再发）。
    pub soft_fired: bool,
    /// bake 失败后的受阻原因（Some = 不再自动重试，等手动 bake／recover／改设置清除）。
    pub blocked: Option<String>,
    /// 门禁跳过的原因（同原因不再重复报告；原因变化或计数归零后可再报）。
    pub skip_reason: Option<String>,
}

/// 每层 auto-bake 运行时态表（键 = 图层 id）。
#[derive(Debug, Default, Clone)]
pub struct AutoBakeRuntime {
    /// 按图层 id 索引的运行时态（不存在的层按 Default 计：未发软线、未受阻、无跳过原因）。
    pub layers: std::collections::BTreeMap<String, AutoBakeLayerRuntime>,
}

/// 单个文档的服务端状态。
pub struct Document {
    id: String,
    settings: DocumentSettings,
    authority: crate::token::TokenAuthority,
    log: AtomLog,
    store: Arc<dyn BlobStore>,
    state: DocumentState,
    folder: IncrementalFolder,
    snapshots: SnapshotStore,
    renderer: Renderer,
    jobs: JobManager,
    broadcaster: Broadcaster,
    annotations: AnnotationStore,
    render_watermark: Seq,
    /// 最近一次任意渲染结果（可能只是 dirty 区域，10.1 `preview` 用它）。
    last_render_blob: Option<BlobHash>,
    /// **★ 整幅缓存命中次数 ✗ ★**（第 796 轮 ✓；**目标第 4 条 ✓**）：
    full_frame_hits: u64,
    /// **★ 打开时从磁盘**读入**的原子数（2026-10-15 ✓；待办 ① 的判据要它 ✓）★**
    atoms_read_on_open: u64,
    /// 文档级缩略图（覆盖整幅画布），6.2/7.3「打开即图片」用它。
    document_thumbnail: Option<BlobHash>,
    /// 上述缩略图对应的 seq（用于判定是否已落后于 HEAD）。
    document_thumbnail_seq: Seq,
    /// **★★★ 第 247 轮：**这份文档的预览是否**已经推迟过一次**✗ ★★★**
    preview_deferred: bool,
    /// **缓存文档级缩略图的像素** ✓（性能专题，第 1040 轮）。
    document_thumb: Option<Thumb>,
    /// **自"已知基座"以来累积的文档脏区** ✓（`Unknown` ＝ 需要整幅重算 ✓）。
    preview_dirty: PreviewDirty,
    /// **持久化的整幅渲染** ✓（磁盘 `render.png` 且尺寸 == 画布 ✓）—— 它可以在
    full_frame_render: Option<BlobHash>,
    /// 上述整幅渲染对应的 seq（**与 HEAD 比对**，落后就不许当缓存用 ✗）。
    full_frame_render_seq: Seq,
    /// **真正整幅渲染画布的次数** ✓（判据用语义计数 ✓，不看墙钟 ✗）。
    full_canvas_renders: usize,
    /// **钉住的 blob** ✓（第 301 轮 ✓，A① 的收尾 ✓）：任何自动回收路径都**不许删**这些 ✓。
    pinned_blobs: std::collections::BTreeSet<yanshi_core::BlobHash>,
    /// **文档级预览渲染**（`render_document_preview` 真正渲染了像素）的次数 ✓（判据用语义计数 ✓）。
    document_preview_renders: usize,
    /// **缩略图**渲染次数 ✓（第 66 轮 ✓，**纯观测** ✓）。
    document_thumbnail_renders: usize,
    /// **本次打开花了多少毫秒** ✓（第 71 轮 ✓）—— **回应真实用户报的"可观测性缺口"** ✗：
    open_ms: u64,
    /// **最近一份缩略图缓存槽** ✓（不管哪一级 ✓）—— 每次写缩略图都要淘汰它替换掉的那份 ✓。
    last_thumb_blob: Option<BlobHash>,
    /// **区域字节缓存** ✓（设计 §8.4 的 RegionBlock ✓）—— 命中时直接给已量化的 u8 ✓。
    region_cache: yanshi_render::region_block::RegionBlockCache,
    /// 单调递增的状态版本号（供渲染器增量瓦片资格缓存与场景缓存复用）。
    state_version: u64,
    /// `self.renderer.cache` 中已完整且无告警渲染的全文档瓦片集合（用于 O(1) 零重绘区域拼装）。
    complete_tiles: std::collections::BTreeSet<TileKey>,
    /// **最近一次渲染里"被跳过的东西"** ✓（工程包体积专题 ✓）。
    last_render_warnings: Vec<String>,
    /// **最近一次渲染里缺失的本体 blob 哈希**（期 2 块 3，P2-11）。
    last_missing_blobs: Vec<String>,
    /// **★ 最近一次渲染的 below tile 账目 ✗ ★**（第 2 轮 ✓；**纯观测 ✓）：
    last_below_tiles: (usize, usize, usize, usize),
    /// **打开这一份文档时重放回来的位图数** ✓（`export_project` 省掉的那些 ✓）。
    replayed_blobs: usize,
    /// **打开这一份文档时"**补不回来**"的位图数 ✗**（第 942 轮 ✓；**修静默丢弃 ✓）：
    unreplayable_blobs: usize,
    created_at: i64,
    last_snapshot_seq: Seq,
    last_snapshot_at: i64,
    commits: u64,
    /// **已落盘的日志前缀水位** ✓（第 1440 轮审计 ✓）：`atoms.jsonl` 里**已有**的最大 `seq` ✓，
    journal_watermark: Seq,
    /// auto-bake 运行时态（bake 二期 item 2）：只在内存，见 `AutoBakeRuntime`。
    auto_bake_runtime: AutoBakeRuntime,
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("id", &self.id)
            .field("atoms", &self.log.len())
            .field("head_seq", &self.log.head_seq())
            .field("layers", &self.state.layers.len())
            .field("objects", &self.state.objects.len())
            .finish()
    }
}

type CachedRegionBlit = (Bbox, u32, u32, Vec<u8>, Vec<TileKey>);

impl Document {
    /// 新建文档并提交 `create_document` 原子。
    pub fn create(
        store: Arc<dyn BlobStore>,
        spec: NewDocument,
        actor: &str,
        session: &str,
        settings: DocumentSettings,
    ) -> Result<Self> {
        let mut document = Self::empty(store, spec.doc_id.clone(), settings, yanshi_core::now_ms());
        let atom = Atom::new(
            AtomKind::CreateDocument,
            actor.to_owned(),
            session.to_owned(),
            json!({
                "doc_id": spec.doc_id,
                "width": spec.width,
                "height": spec.height,
                "color_space": "srgb",
                "background": spec.background,
            }),
        );
        document.commit(atom)?;
        Ok(document)
    }

    /// 由已有日志打开文档（服务端重启恢复）。
    pub fn open(
        store: Arc<dyn BlobStore>,
        doc_id: impl Into<String>,
        atoms: Vec<Atom>,
        settings: DocumentSettings,
    ) -> Result<Self> {
        let id = doc_id.into();
        let atoms = repair_duplicate_seqs(atoms);
        let log = AtomLog::with_atoms(atoms)?;
        let mut document = Self::empty(store, id, settings, yanshi_core::now_ms());
        document.log = log;
        document.rebuild()?;
        Ok(document)
    }

    /// **★ 从"快照 ＋ 尾巴"打开文档（待办 ① ✓，2026-10-15 ✓）★**
    pub fn open_from_snapshot(
        store: Arc<dyn BlobStore>,
        doc_id: impl Into<String>,
        base: Option<(Seq, DocumentState)>,
        tail: Vec<Atom>,
        settings: DocumentSettings,
    ) -> Result<Self> {
        let id = doc_id.into();
        let mut document = Self::empty(store, id, settings, yanshi_core::now_ms());
        match base {
            None => {
                let tail = repair_duplicate_seqs(tail);
                document.log = AtomLog::with_atoms(tail)?;
                document.rebuild()?;
            }
            Some((_seq_at, state)) => {
                let folded = yanshi_core::fold_atoms(state, &tail);
                let tail = repair_duplicate_seqs(tail);
                let tail: Vec<Atom> = tail
                    .into_iter()
                    .map(|mut a| {
                        if a.seq <= _seq_at {
                            let old = a.seq;
                            a.seq = _seq_at + 1;
                            eprintln!(
                                "⚠ 文档修复：原子 {} 的 seq {old} 落在快照范围（≤{_seq_at}）内 ⇒ 已重编号为 {}",
                                a.id, a.seq
                            );
                        }
                        a
                    })
                    .collect();
                let tail = repair_duplicate_seqs(tail);
                document.log = AtomLog::with_base_seq(_seq_at, tail)?;
                document.state = folded.state;
                document.render_watermark = document.state.head_seq;
                let grid = document.grid_for_state()?;
                let cache_bytes = document.settings.render_cache_bytes;
                document.renderer = Renderer::with_budget(grid, cache_bytes);
            }
        }
        Ok(document)
    }

    fn empty(
        store: Arc<dyn BlobStore>,
        id: String,
        settings: DocumentSettings,
        created_at: i64,
    ) -> Self {
        let grid = TileGrid::new(settings.tile_size, 1, 1)
            .unwrap_or_else(|| TileGrid::new(256, 1, 1).expect("256 是允许的 tile 边长"));
        Self {
            id,
            authority: crate::token::TokenAuthority::new(),
            log: AtomLog::new(),
            store,
            state: DocumentState::empty(),
            folder: IncrementalFolder::new(),
            snapshots: SnapshotStore::new(8),
            renderer: Renderer::with_budget(grid, settings.render_cache_bytes),
            jobs: JobManager::new(crate::job::DEFAULT_JOB_TTL_SECONDS),
            broadcaster: Broadcaster::new(),
            annotations: AnnotationStore::new(),
            render_watermark: 0,
            last_render_blob: None,
            full_frame_hits: 0,
            atoms_read_on_open: 0,
            document_thumbnail: None,
            document_thumbnail_seq: 0,
            preview_deferred: false,
            document_thumb: None,
            preview_dirty: PreviewDirty::Unknown,
            full_frame_render: None,
            full_frame_render_seq: 0,
            full_canvas_renders: 0,
            pinned_blobs: std::collections::BTreeSet::new(),
            document_preview_renders: 0,
            document_thumbnail_renders: 0,
            open_ms: 0,
            last_thumb_blob: None,
            region_cache: yanshi_render::region_block::RegionBlockCache::new(16),
            state_version: 1,
            complete_tiles: std::collections::BTreeSet::new(),
            last_render_warnings: Vec::new(),
            last_missing_blobs: Vec::new(),
            last_below_tiles: (0, 0, 0, 0),
            replayed_blobs: 0,
            unreplayable_blobs: 0,
            created_at,
            last_snapshot_seq: 0,
            last_snapshot_at: 0,
            commits: 0,
            journal_watermark: 0,
            auto_bake_runtime: AutoBakeRuntime::default(),
            settings,
        }
    }

    /// 文档 id。
    pub fn id(&self) -> &str {
        &self.id
    }

    /// 设置。
    pub const fn settings(&self) -> &DocumentSettings {
        &self.settings
    }

    /// 权威日志。
    pub const fn log(&self) -> &AtomLog {
        &self.log
    }

    /// 当前 HEAD 折叠状态。
    pub const fn state(&self) -> &DocumentState {
        &self.state
    }

    /// head seq。
    pub fn head_seq(&self) -> Seq {
        self.log.head_seq()
    }

    /// auto-bake 运行时态（只读）。
    pub fn auto_bake_runtime(&self) -> &AutoBakeRuntime {
        &self.auto_bake_runtime
    }

    /// auto-bake 运行时态（可写）。
    pub fn auto_bake_runtime_mut(&mut self) -> &mut AutoBakeRuntime {
        &mut self.auto_bake_runtime
    }

    /// 原子数。
    pub fn atom_count(&self) -> usize {
        self.log.len()
    }

    /// 累计提交次数（含幂等命中）。
    pub const fn commits(&self) -> u64 {
        self.commits
    }

    /// 创建时间。
    pub const fn created_at(&self) -> i64 {
        self.created_at
    }

    /// Blob CAS。
    pub fn store(&self) -> &dyn BlobStore {
        &*self.store
    }

    /// 渲染水位。
    pub const fn render_watermark(&self) -> Seq {
        self.render_watermark
    }

    /// **已落盘的日志前缀水位** ✓（见字段说明 ✓）：`Workspace::flush_journal` 专用 ✓。
    pub const fn journal_watermark(&self) -> Seq {
        self.journal_watermark
    }

    /// 设落盘水位 ✓（`flush_journal` 每写完一条前进一步 ✓ ⇒ 中途失败可续写 ✗ 不重复 ✓；
    pub(crate) fn set_journal_watermark(&mut self, seq: Seq) {
        self.journal_watermark = seq;
    }

    /// **★ 整幅缓存命中次数 ✗ ★**（第 796 轮 ✓）：**∴ 它是**用户实际走的快路径**的指标 ✓**
    pub const fn full_frame_hits(&self) -> u64 {
        self.full_frame_hits
    }

    /// Job 管理器（只读）。
    pub const fn jobs(&self) -> &JobManager {
        &self.jobs
    }

    /// Job 管理器（可变）。
    pub fn jobs_mut(&mut self) -> &mut JobManager {
        &mut self.jobs
    }

    /// 广播器（只读）。
    pub const fn broadcaster(&self) -> &Broadcaster {
        &self.broadcaster
    }

    /// 广播器（可变）。
    pub fn broadcaster_mut(&mut self) -> &mut Broadcaster {
        &mut self.broadcaster
    }

    /// 标注通道（只读）。
    pub const fn annotations(&self) -> &AnnotationStore {
        &self.annotations
    }

    /// 标注通道（可变）。
    pub fn annotations_mut(&mut self) -> &mut AnnotationStore {
        &mut self.annotations
    }

    /// 令牌管理（只读）。
    pub fn authority(&self) -> &crate::token::TokenAuthority {
        &self.authority
    }

    /// 令牌管理（可变）。
    pub fn authority_mut(&mut self) -> &mut crate::token::TokenAuthority {
        &mut self.authority
    }

    /// 发放令牌（12.7）；返回 `(令牌, 被淘汰的旧令牌数)` ✓（审计 P2-1：表有上限，超限丢最旧）。
    pub fn issue_token(&mut self, actor: &str, role: Role) -> (CapabilityToken, usize) {
        self.authority.issue(actor, role)
    }

    /// 鉴权。
    pub fn authorize(
        &self,
        token: Option<&CapabilityToken>,
        transport: TransportKind,
        fallback_actor: &str,
    ) -> Result<Principal> {
        self.authority.authorize(token, transport, fallback_actor)
    }

    /// 订阅推送（6.8）。
    pub fn subscribe(&mut self, session: &str, channel: PushChannel) -> SubscriberId {
        self.broadcaster.subscribe(session, channel)
    }

    /// 重新折叠整篇日志（打开文档、恢复、调试用）。
    pub fn rebuild(&mut self) -> Result<()> {
        self.folder = IncrementalFolder::new();
        let head = self.log.head_seq();
        let mut empty = DocumentState::empty();
        self.state = self.folder.fold_from(&self.log, &mut empty, head)?.state;
        self.bump_state_version();
        self.complete_tiles.clear();
        self.render_watermark = self.state.head_seq;
        let grid = self.grid_for_state()?;
        let cache_bytes = self.settings.render_cache_bytes;
        self.renderer = Renderer::with_budget(grid, cache_bytes);
        Ok(())
    }

    fn grid_for_state(&self) -> Result<TileGrid> {
        let width = self.state.width.max(1);
        let height = self.state.height.max(1);
        TileGrid::new(self.settings.tile_size, width, height).ok_or_else(|| {
            crate::tools::err_detail!(
                InvalidArgument,
                format!("非法 tile 边长 {}", self.settings.tile_size)
            )
        })
    }

    /// 提交原子（服务端权威路径）。
    pub fn bump_next_seq_at_least(&mut self, seq: u64) {
        self.log.bump_next_seq_at_least(seq);
    }

    /// **并入落盘上"别的写者"的原子**（第 754 轮）：见 `AtomLog::adopt` 的注释。
    pub fn adopt_atoms(&mut self, extra: Vec<yanshi_core::Atom>) {
        self.log.adopt(extra);
    }

    /// 提交一个原子（actor 记作 `system`）。
    pub fn commit(&mut self, atom: Atom) -> Result<CommitResult> {
        self.commit_as(atom, "system", false, None)
    }

    /// 以指定 actor 提交，可选 owner 权限（跨 actor revert，12.5）。
    pub fn preview_render_counts(&self) -> (usize, usize) {
        (self.document_preview_renders, self.full_canvas_renders)
    }

    /// **★ 标记「预览已推迟过一次」✗ 并返回**之前**是否已推迟**✗ ★**（**第 247 轮 ✓）
    pub fn mark_preview_deferred(&mut self) -> bool {
        let already = self.preview_deferred;
        self.preview_deferred = true;
        already
    }

    /// 渲染缓存统计（可观测性：设计 1319 行要求包含缓存/生命周期指标）。
    pub fn cache_stats(&self) -> yanshi_render::TileCacheStats {
        self.renderer.cache().stats()
    }

    /// 文档占用的像素缓冲字节数（图层 + 对象的近似占用，用于观测）。
    pub fn pixel_bytes(&self) -> usize {
        let state = self.state();
        let layers = state.alive_layer_count();
        (state.width as usize) * (state.height as usize) * 4 * layers
    }

    /// 提交一个原子（可指定 changeset 归属与跨 actor 权限）。
    pub fn validate_batch(&self, atoms: &[Atom], actor: &str, owner: bool) -> Result<()> {
        let mut state = self.state.clone();
        for atom in atoms {
            let validation = {
                let exists = |hash: &BlobHash| self.store.exists(hash);
                let mut context = CommitContext::new(&state, &exists, actor, &atom.session);
                if owner {
                    context = context.allow_cross_actor_revert(true);
                }
                self.log.validate_commit(atom, &context)
            };
            validation?;
            let folded = yanshi_core::fold::fold_atoms(state, std::slice::from_ref(atom));
            state = folded.state;
        }
        Ok(())
    }

    /// 以指定 actor 提交一条原子 ✓（`commit` 是它的简写 ✓）。
    pub fn commit_as(
        &mut self,
        atom: Atom,
        actor: &str,
        owner: bool,
        changeset_id: Option<ChangesetId>,
    ) -> Result<CommitResult> {
        self.commit_as_timed(
            atom,
            actor,
            owner,
            changeset_id,
            &mut CommitPhases::default(),
        )
    }

    /// **`commit_as` 的带计时版本** ✓（外部测试报告 P2）：把折叠 ✓ / 脏区 ✓ / 日志 ✓
    pub fn commit_as_timed(
        &mut self,
        mut atom: Atom,
        actor: &str,
        owner: bool,
        changeset_id: Option<ChangesetId>,
        phases: &mut CommitPhases,
    ) -> Result<CommitResult> {
        if atom.changeset_id.is_none() {
            if let Some(id) = &changeset_id {
                atom.changeset_id = Some(id.clone());
            }
        }
        let previous = if needs_previous_state(atom.kind) {
            PreviousDirtySnapshot::capture(&self.state, &self.log, &atom)
        } else {
            PreviousDirtySnapshot::None
        };
        let atom_session = atom.session.clone();
        let atom_id = atom.id.clone();

        let log_started = std::time::Instant::now();
        let validation = {
            let exists = |hash: &BlobHash| self.store.exists(hash);
            let mut context = CommitContext::new(&self.state, &exists, actor, &atom_session);
            if owner {
                context = context.allow_cross_actor_revert(true);
            }
            self.log.append_validated(atom, &context)
        };
        phases.log_us = phases
            .log_us
            .saturating_add(log_started.elapsed().as_micros() as u64);
        let outcome = match validation {
            Ok(outcome) => outcome,
            Err(error) if error.code == ErrorCode::Conflict => {
                return Err(self.ensure_conflict_layer(error)?)
            }
            Err(error) => return Err(error),
        };
        self.commits += 1;
        let seq = outcome.seq();
        let duplicate = !outcome.is_appended();

        if duplicate {
            return Ok(CommitResult {
                atom_id,
                seq,
                duplicate: true,
                changeset_id: changeset_id.clone(),
                head_seq: self.log.head_seq(),
                dirty_kind: "none",
                dirty_bbox: None,
                dirty_tiles: Vec::new(),
                warnings: Vec::new(),
                job_id: None,
                snapshotted: false,
                memory_status: None,
            });
        }

        let fold_started = std::time::Instant::now();
        let base = std::mem::replace(&mut self.state, DocumentState::empty());
        let folded: StateAt = {
            let appended = self
                .log
                .by_seq(seq)
                .ok_or_else(|| internal("刚追加的原子不在日志中"))?;
            match self.folder.fold_append_with_log(&self.log, base, appended) {
                yanshi_core::FoldAppend::Applied(folded) => folded,
                yanshi_core::FoldAppend::NotApplicable(mut base) => {
                    self.folder
                        .fold_from(&self.log, &mut base, self.log.head_seq())?
                }
            }
        };
        let prev_version = self.state_version;
        self.state = folded.state;
        self.bump_state_version();
        if self.state.width > 1 {
            if let Ok(grid) = self.grid_for_state() {
                if grid.width() != self.renderer.grid().width()
                    || grid.height() != self.renderer.grid().height()
                    || grid.tile_size() != self.renderer.grid().tile_size()
                {
                    let cache_bytes = self.settings.render_cache_bytes;
                    self.renderer = Renderer::with_budget(grid, cache_bytes);
                    self.complete_tiles.clear();
                    self.render_watermark = 0;
                }
            }
        }
        phases.fold_us = phases
            .fold_us
            .saturating_add(fold_started.elapsed().as_micros() as u64);

        let dirty_started = std::time::Instant::now();
        let (dirty, atom_kind) = {
            let appended = self
                .log
                .by_seq(seq)
                .ok_or_else(|| internal("刚追加的原子不在日志中"))?;
            (
                plan_dirty_with_snapshot(&self.state, &previous, &self.log, appended),
                appended.kind,
            )
        };
        let dirty_tiles = self.apply_dirty_or_incremental(seq, &dirty, prev_version)?;
        let preview_dirty = if dirty_tiles.is_empty() && atom_cannot_change_pixels(atom_kind) {
            PreviewDirty::Clean
        } else {
            planned_preview_dirty(&dirty)
        };
        self.preview_dirty = self.preview_dirty.merged(preview_dirty);
        phases.dirty_us = phases
            .dirty_us
            .saturating_add(dirty_started.elapsed().as_micros() as u64);

        let (job_session, atom_changeset_id) = {
            let appended = self
                .log
                .by_seq(seq)
                .ok_or_else(|| internal("刚追加的原子不在日志中"))?;
            self.broadcaster.publish_atom(appended);
            let session = if appended.is_heavy() {
                Some(appended.session.clone())
            } else {
                None
            };
            let cs = if changeset_id.is_none() {
                appended.changeset_id.clone()
            } else {
                None
            };
            (session, cs)
        };
        if !dirty_tiles.is_empty() {
            self.broadcaster
                .publish_tiles(self.renderer.grid().tile_size(), &dirty_tiles);
        }

        let job_id = job_session.map(|session| {
            self.jobs
                .submit(atom_kind.as_str(), session, yanshi_core::now_ms())
        });

        let mut snapshotted = false;
        if self.log.head_seq().saturating_sub(self.last_snapshot_seq)
            >= self.settings.snapshot_lag_atoms
        {
            let now = yanshi_core::now_ms();
            let decision: SnapshotDecision = yanshi_core::snapshot::snapshot_decision(
                &self.log,
                self.last_snapshot_seq,
                self.last_snapshot_at,
                now,
            );
            if decision.needed && decision.lag_atoms >= self.settings.snapshot_lag_atoms {
                if let Ok(id) = self.snapshot_now(now) {
                    let _ = id;
                    snapshotted = true;
                }
            }
        }

        let warnings = warnings_to_json(&folded.warnings);

        Ok(CommitResult {
            atom_id,
            seq,
            duplicate: false,
            changeset_id: changeset_id.or(atom_changeset_id),
            head_seq: self.log.head_seq(),
            dirty_kind: dirty_kind_str(&dirty),
            dirty_bbox: dirty.bbox.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
            dirty_tiles,
            warnings,
            job_id,
            snapshotted,
            memory_status: None,
        })
    }

    /// **E2：一段原子一次折叠**（`export_timelapse` 的 `replay_frames` 用；
    pub fn commit_segment_as(
        &mut self,
        atoms: Vec<Atom>,
        owner: bool,
        phases: &mut CommitPhases,
    ) -> Result<SegmentCommitResult> {
        if atoms.is_empty() {
            return Ok(SegmentCommitResult {
                atoms: Vec::new(),
                warnings: Vec::new(),
                head_seq: self.log.head_seq(),
            });
        }
        if segment_needs_atomic_path(&atoms) {
            let mut outcomes = Vec::with_capacity(atoms.len());
            for atom in atoms {
                let atom_id = atom.id.clone();
                let actor = atom.actor.clone();
                match self.commit_as_timed(atom, &actor, owner, None, phases) {
                    Ok(result) => outcomes.push(SegmentAtomOutcome {
                        atom_id,
                        seq: result.seq,
                        duplicate: result.duplicate,
                        dirty_bbox: result.dirty_bbox,
                        error: None,
                    }),
                    Err(error) => outcomes.push(SegmentAtomOutcome {
                        atom_id,
                        seq: 0,
                        duplicate: false,
                        dirty_bbox: None,
                        error: Some(error),
                    }),
                }
            }
            return Ok(SegmentCommitResult {
                atoms: outcomes,
                warnings: Vec::new(),
                head_seq: self.log.head_seq(),
            });
        }
        let base_seq = self.state.head_seq;
        let mut work_state = std::mem::replace(&mut self.state, DocumentState::empty());
        let mut outcomes: Vec<SegmentAtomOutcome> = Vec::with_capacity(atoms.len());
        let mut committed: Vec<Atom> = Vec::new();
        let mut committed_previous: Vec<PreviousDirtySnapshot> = Vec::new();
        let mut committed_outcome_idx: Vec<usize> = Vec::new();
        let mut segment_warnings: Vec<FoldWarning> = Vec::new();
        let log_started = std::time::Instant::now();
        for atom in atoms {
            let atom_session = atom.session.clone();
            let atom_id = atom.id.clone();
            let actor = atom.actor.clone();
            let validation = {
                let exists = |hash: &BlobHash| self.store.exists(hash);
                let mut context = CommitContext::new(&work_state, &exists, &actor, &atom_session);
                if owner {
                    context = context.allow_cross_actor_revert(true);
                }
                self.log.append_validated(atom, &context)
            };
            let outcome = match validation {
                Ok(outcome) => outcome,
                Err(error) => {
                    outcomes.push(SegmentAtomOutcome {
                        atom_id,
                        seq: 0,
                        duplicate: false,
                        dirty_bbox: None,
                        error: Some(error),
                    });
                    continue;
                }
            };
            self.commits += 1;
            let seq = outcome.seq();
            let duplicate = !outcome.is_appended();
            if duplicate {
                outcomes.push(SegmentAtomOutcome {
                    atom_id,
                    seq,
                    duplicate: true,
                    dirty_bbox: None,
                    error: None,
                });
                continue;
            }
            let appended = self
                .log
                .by_seq(seq)
                .cloned()
                .ok_or_else(|| internal("刚追加的原子不在日志中"))?;
            let prev_snapshot = if needs_previous_state(appended.kind) {
                PreviousDirtySnapshot::capture(&work_state, &self.log, &appended)
            } else {
                PreviousDirtySnapshot::None
            };
            let step = fold_atoms(work_state, std::slice::from_ref(&appended));
            work_state = step.state;
            segment_warnings.extend(step.warnings);
            committed_previous.push(prev_snapshot);
            committed.push(appended);
            committed_outcome_idx.push(outcomes.len());
            outcomes.push(SegmentAtomOutcome {
                atom_id,
                seq,
                duplicate: false,
                dirty_bbox: None,
                error: None,
            });
        }
        phases.log_us = phases
            .log_us
            .saturating_add(log_started.elapsed().as_micros() as u64);
        if committed.is_empty() {
            self.state = work_state;
            return Ok(SegmentCommitResult {
                atoms: outcomes,
                warnings: Vec::new(),
                head_seq: self.log.head_seq(),
            });
        }
        let fold_started = std::time::Instant::now();
        let folded = self.folder.commit_preapplied(
            &self.log,
            base_seq,
            work_state,
            segment_warnings,
            self.log.head_seq(),
        )?;
        self.state = folded.state;
        self.bump_state_version();
        if self.state.width > 1 {
            if let Ok(grid) = self.grid_for_state() {
                if grid.width() != self.renderer.grid().width()
                    || grid.height() != self.renderer.grid().height()
                    || grid.tile_size() != self.renderer.grid().tile_size()
                {
                    let cache_bytes = self.settings.render_cache_bytes;
                    self.renderer = Renderer::with_budget(grid, cache_bytes);
                    self.complete_tiles.clear();
                    self.render_watermark = 0;
                }
            }
        }
        phases.fold_us = phases
            .fold_us
            .saturating_add(fold_started.elapsed().as_micros() as u64);

        let dirty_started = std::time::Instant::now();
        let mut tile_set: std::collections::BTreeSet<TileKey> = std::collections::BTreeSet::new();
        for (committed_index, appended) in committed.iter().enumerate() {
            let dirty = plan_dirty_with_snapshot(
                &self.state,
                &committed_previous[committed_index],
                &self.log,
                appended,
            );
            let tiles = self.renderer.apply_dirty(&self.state, &dirty);
            self.invalidate_complete_tiles(&dirty, &tiles);
            let preview_dirty = if tiles.is_empty() && atom_cannot_change_pixels(appended.kind) {
                PreviewDirty::Clean
            } else {
                planned_preview_dirty(&dirty)
            };
            self.preview_dirty = self.preview_dirty.merged(preview_dirty);
            if let Some(outcome) = committed_outcome_idx
                .get(committed_index)
                .and_then(|index| outcomes.get_mut(*index))
            {
                outcome.dirty_bbox = dirty.bbox.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]);
            }
            for tile in tiles {
                tile_set.insert(tile);
            }
        }
        let dirty_tiles: Vec<TileKey> = tile_set.into_iter().collect();
        for appended in &committed {
            self.broadcaster.publish_atom(appended);
        }
        if !dirty_tiles.is_empty() {
            self.broadcaster
                .publish_tiles(self.renderer.grid().tile_size(), &dirty_tiles);
        }
        for appended in &committed {
            if appended.is_heavy() {
                let _ = self.jobs.submit(
                    appended.kind.as_str(),
                    appended.session.clone(),
                    yanshi_core::now_ms(),
                );
            }
        }
        phases.dirty_us = phases
            .dirty_us
            .saturating_add(dirty_started.elapsed().as_micros() as u64);

        if self.log.head_seq().saturating_sub(self.last_snapshot_seq)
            >= self.settings.snapshot_lag_atoms
        {
            let now = yanshi_core::now_ms();
            let decision: SnapshotDecision = yanshi_core::snapshot::snapshot_decision(
                &self.log,
                self.last_snapshot_seq,
                self.last_snapshot_at,
                now,
            );
            if decision.needed && decision.lag_atoms >= self.settings.snapshot_lag_atoms {
                let _ = self.snapshot_now(now);
            }
        }

        Ok(SegmentCommitResult {
            atoms: outcomes,
            warnings: warnings_to_json(&folded.warnings),
            head_seq: self.log.head_seq(),
        })
    }

    /// **E2 仪器**：折叠器计数（增量／续折／全量／重放原子数），见
    pub fn fold_counters(&self) -> (usize, usize, usize, usize) {
        (
            self.folder.incremental_steps(),
            self.folder.rebase_steps(),
            self.folder.full_steps(),
            self.folder.replayed_atoms(),
        )
    }

    /// 确保冲突图层存在（12.3）：不存在则以系统 actor（`system:conflict`）追加 `create_layer`。
    fn ensure_conflict_layer(&mut self, mut error: YanshiError) -> Result<YanshiError> {
        let existing = self
            .state
            .layers
            .values()
            .find(|layer| {
                !layer.is_deleted()
                    && layer
                        .metadata
                        .get("conflict")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
            })
            .map(|layer| layer.id.clone());
        let layer_id = match existing {
            Some(layer_id) => layer_id,
            None => {
                let layer_id = format!("layer_conflict_{}", yanshi_core::Ulid::new().encode());
                let z_index = self
                    .state
                    .alive_layers()
                    .iter()
                    .map(|layer| layer.z_index + 1)
                    .max()
                    .unwrap_or(1);
                let atom = yanshi_core::conflict::conflict_layer_atom(
                    layer_id.clone(),
                    Some(&self.id),
                    z_index,
                );
                self.append_system_atom(atom)?;
                layer_id
            }
        };
        error
            .context
            .extra
            .insert("conflict_layer_id".to_owned(), json!(layer_id));
        Ok(error)
    }

    /// 追加服务端系统原子（不经客户端校验路径），并完成折叠、dirty 与广播。
    fn append_system_atom(&mut self, atom: Atom) -> Result<Seq> {
        let previous = if needs_previous_state(atom.kind) {
            PreviousDirtySnapshot::capture(&self.state, &self.log, &atom)
        } else {
            PreviousDirtySnapshot::None
        };
        let outcome = self.log.append(atom)?;
        let seq = outcome.seq();
        let base = std::mem::replace(&mut self.state, DocumentState::empty());
        let folded: StateAt = {
            let appended = self
                .log
                .by_seq(seq)
                .ok_or_else(|| internal("系统原子未进入日志"))?;
            match self.folder.fold_append_with_log(&self.log, base, appended) {
                yanshi_core::FoldAppend::Applied(folded) => folded,
                yanshi_core::FoldAppend::NotApplicable(mut base) => {
                    self.folder
                        .fold_from(&self.log, &mut base, self.log.head_seq())?
                }
            }
        };
        self.state = folded.state;
        self.bump_state_version();
        let dirty = {
            let appended = self
                .log
                .by_seq(seq)
                .ok_or_else(|| internal("系统原子未进入日志"))?;
            plan_dirty_with_snapshot(&self.state, &previous, &self.log, appended)
        };
        let tiles = self.renderer.apply_dirty(&self.state, &dirty);
        self.invalidate_complete_tiles(&dirty, &tiles);
        if let Some(appended) = self.log.by_seq(seq) {
            self.broadcaster.publish_atom(appended);
        }
        if !tiles.is_empty() {
            self.broadcaster
                .publish_tiles(self.renderer.grid().tile_size(), &tiles);
        }
        Ok(seq)
    }

    /// `state@seq_n`（5.5 时间旅行）。
    pub fn state_at(&mut self, seq: Seq) -> Result<StateAt> {
        let mut cache = yanshi_core::StateAtCache::new();
        yanshi_core::seq::state_at(&self.log, seq, &mut cache)
    }

    /// `seq > since` 的原子元数据（MCP 轮询 `get_log`，6.7）。
    pub fn log_since(&self, since: Seq) -> Vec<&Atom> {
        self.log
            .range_exclusive_inclusive(since, self.log.head_seq())
            .iter()
            .collect()
    }

    fn bump_state_version(&mut self) {
        self.state_version = self.state_version.wrapping_add(1).max(1);
    }

    fn invalidate_complete_tiles(&mut self, dirty: &DirtySet, tiles: &[TileKey]) {
        if dirty.kind == DirtyKind::Full {
            self.complete_tiles.clear();
        } else {
            for tile in tiles {
                self.complete_tiles.remove(tile);
            }
        }
    }

    fn record_complete_tiles(&mut self, rendered: &RegionRender) {
        if !rendered.stats.unsupported.is_empty()
            || !rendered.stats.missing_blobs.is_empty()
            || rendered.stats.filter_padding != 0
        {
            return;
        }
        let bb = rendered.bbox;
        for &key in &rendered.tiles {
            let tb = self.renderer.grid().bounds(key);
            let fully_covered = bb.x <= tb.x
                && bb.y <= tb.y
                && bb.x + bb.w >= tb.x + tb.w
                && bb.y + bb.h >= tb.y + tb.h;
            if fully_covered && self.renderer.is_tile_cached(key) {
                self.complete_tiles.insert(key);
            }
        }
    }

    fn apply_dirty_or_incremental(
        &mut self,
        seq: Seq,
        dirty: &DirtySet,
        prev_version: u64,
    ) -> Result<Vec<TileKey>> {
        if !self.complete_tiles.is_empty() {
            let appended = self
                .log
                .by_seq(seq)
                .ok_or_else(|| internal("刚追加的原子不在日志中"))?;
            if dirty.kind == DirtyKind::Geometry && appended.kind == AtomKind::DrawStroke {
                if let Some(oid) = appended.object_id() {
                    if let Some(obj) = self.state.objects.get(oid) {
                        if obj.visible
                            && obj.enabled
                            && obj.deleted_by.is_none()
                            && obj.style.is_none()
                            && obj.object_type == yanshi_core::ObjectType::Stroke
                            && obj.transform == yanshi_core::Transform::IDENTITY
                        {
                            if let Some(geom) =
                                yanshi_render::brush::StrokeGeometry::from_value(&obj.data)
                            {
                                let brush = yanshi_render::brush::BrushSpec::from_value(&obj.data);
                                let appearance =
                                    yanshi_render::brush::StrokeAppearance::from_data_if_active(
                                        &obj.data,
                                    );
                                let can_top_direct = brush.blend_mode
                                    == yanshi_render::blend::BlendMode::Normal
                                    && !appearance.as_ref().is_some_and(|a| a.paint.mixing > 0.0);
                                let layer_id = obj.layer_id.clone();
                                let z_index = obj.z_index;
                                let mode = self.renderer.incremental_stamp_mode_for_brush(
                                    &self.state,
                                    &layer_id,
                                    z_index,
                                    prev_version,
                                    can_top_direct,
                                );
                                match mode {
                                    yanshi_render::render::IncrementalStampMode::TopDirect => {
                                        let _ =
                                            self.renderer.stamp_stroke_into_cached_tiles_subrect(
                                                &layer_id,
                                                &brush,
                                                &geom,
                                                appearance.as_ref(),
                                            );
                                        self.renderer.advance_incremental_eligibility(
                                            prev_version,
                                            self.state_version,
                                            &layer_id,
                                            z_index,
                                        );
                                        return Ok(yanshi_render::dirty::invalidated_tiles(
                                            self.renderer.grid(),
                                            &self.state,
                                            dirty,
                                        ));
                                    }
                                    yanshi_render::render::IncrementalStampMode::LayerSplit => {
                                        let _ = self
                                            .renderer
                                            .stamp_stroke_into_cached_tiles_split_subrect(
                                                &self.state,
                                                &*self.store,
                                                &layer_id,
                                                oid,
                                                &brush,
                                                &geom,
                                                appearance.as_ref(),
                                                self.state_version,
                                            )?;
                                        self.renderer.advance_incremental_eligibility(
                                            prev_version,
                                            self.state_version,
                                            &layer_id,
                                            z_index,
                                        );
                                        return Ok(yanshi_render::dirty::invalidated_tiles(
                                            self.renderer.grid(),
                                            &self.state,
                                            dirty,
                                        ));
                                    }
                                    yanshi_render::render::IncrementalStampMode::None => {}
                                }
                            }
                        }
                    }
                }
            } else if dirty.kind == DirtyKind::Geometry
                && matches!(
                    appended.kind,
                    AtomKind::Move | AtomKind::Transform | AtomKind::Supersede
                )
            {
                if let (Some(oid), Some(bbox)) = (appended.object_id(), dirty.bbox) {
                    if let Some(layer_id) = self.state.objects.get(oid).map(|o| o.layer_id.clone())
                    {
                        let padded = Bbox::new(
                            (bbox.x - 1.0).max(0.0),
                            (bbox.y - 1.0).max(0.0),
                            bbox.w + 2.0,
                            bbox.h + 2.0,
                        );
                        if self.renderer.recomposite_cached_tiles_for_object_drag(
                            &self.state,
                            &*self.store,
                            &layer_id,
                            oid,
                            padded,
                            prev_version,
                            self.state_version,
                        )? {
                            return Ok(yanshi_render::dirty::invalidated_tiles(
                                self.renderer.grid(),
                                &self.state,
                                dirty,
                            ));
                        }
                    }
                }
            } else if appended.kind == AtomKind::SetProperty
                && appended.payload.get("object_id").is_none()
            {
                if let (Some(lid), Some(key)) = (
                    appended.payload.get("layer_id").and_then(Value::as_str),
                    appended.payload.get("key").and_then(Value::as_str),
                ) {
                    if matches!(key, "visible" | "opacity" | "blend_mode" | "clipping_mask")
                        && self.renderer.recomposite_cached_tiles_for_layer_property(
                            &self.state,
                            &*self.store,
                            lid,
                            prev_version,
                            self.state_version,
                        )?
                    {
                        return Ok(yanshi_render::dirty::invalidated_tiles(
                            self.renderer.grid(),
                            &self.state,
                            dirty,
                        ));
                    }
                }
            }
        }
        let dirty_tiles = self.renderer.apply_dirty(&self.state, dirty);
        self.invalidate_complete_tiles(dirty, &dirty_tiles);
        Ok(dirty_tiles)
    }

    fn try_render_region_from_tile_cache(&mut self, bbox: Bbox) -> Option<CachedRegionBlit> {
        if self.complete_tiles.is_empty()
            || self.state.width == 0
            || self.state.height == 0
            || std::env::var_os("YANSHI_RENDER_PROBE").is_some()
            || std::env::var_os("YANSHI_BELOW_PROBE").is_some()
        {
            return None;
        }
        if self
            .renderer
            .cached_filter_padding(&self.state, self.state_version)
            > 0
        {
            return None;
        }
        let w = self.state.width as f64;
        let h = self.state.height as f64;
        let x0 = bbox.x.max(0.0).min(w);
        let y0 = bbox.y.max(0.0).min(h);
        let x1 = (bbox.x + bbox.w).max(0.0).min(w);
        let y1 = (bbox.y + bbox.h).max(0.0).min(h);
        let ox = x0.floor() as i64;
        let oy = y0.floor() as i64;
        let rw = (x1.ceil() as i64 - ox).max(0) as u32;
        let rh = (y1.ceil() as i64 - oy).max(0) as u32;
        if rw == 0 || rh == 0 {
            return None;
        }
        let clamped = Bbox::new(ox as f64, oy as f64, rw as f64, rh as f64);
        let keys = self.renderer.grid().keys_for_bbox(&clamped);
        if keys.is_empty() {
            return None;
        }
        for key in &keys {
            if !self.complete_tiles.contains(key) || !self.renderer.is_tile_cached(*key) {
                return None;
            }
        }
        let background = yanshi_render::render::parse_background(&self.state.background);
        let mut out = vec![0u8; (rw as usize) * (rh as usize) * 4];
        let ox_end = ox + i64::from(rw);
        let oy_end = oy + i64::from(rh);
        for &key in &keys {
            let tile = self
                .renderer
                .render_tile_ref_with_scene(&self.state, &*self.store, key, None)
                .ok()?;
            let tile_rgba = tile.get_or_init_rgba8(background)?;
            let ts = i64::from(tile.size());
            let tx0 = i64::from(key.x) * ts;
            let ty0 = i64::from(key.y) * ts;
            let ix0 = ox.max(tx0);
            let iy0 = oy.max(ty0);
            let ix1 = ox_end.min(tx0 + ts);
            let iy1 = oy_end.min(ty0 + ts);
            if ix1 <= ix0 || iy1 <= iy0 {
                continue;
            }
            let copy_px = (ix1 - ix0) as usize;
            let row_bytes = copy_px * 4;
            let src_x = (ix0 - tx0) as usize;
            let dst_x = (ix0 - ox) as usize;
            let tile_stride = (ts as usize) * 4;
            let dst_stride = (rw as usize) * 4;
            for y in iy0..iy1 {
                let src_y = (y - ty0) as usize;
                let dst_y = (y - oy) as usize;
                let src_off = src_y * tile_stride + src_x * 4;
                let dst_off = dst_y * dst_stride + dst_x * 4;
                out[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&tile_rgba[src_off..src_off + row_bytes]);
            }
        }
        self.last_render_warnings.clear();
        self.last_missing_blobs.clear();
        Some((clamped, rw, rh, out, keys))
    }

    /// 渲染区域并输出 PNG 到 CAS（7.5：返回 URL 而非 base64）。
    fn region_block_get(
        &mut self,
        key: yanshi_render::region_block::BlockKey,
        version: u64,
    ) -> Option<(u32, u32, Vec<u8>)> {
        if std::env::var("YANSHI_SKIP_REGION_CACHE").is_ok() {
            return None;
        }
        let found = self
            .region_cache
            .get(key, version)
            .map(|block| (block.key.w, block.key.h, block.data.clone()));
        if found.is_some() {
            self.last_render_warnings.clear();
            self.last_missing_blobs.clear();
        }
        found
    }

    /// **★ 区域字节缓存的**存**✗ ★**（**第 247 轮 ✓）
    fn region_block_put(
        &mut self,
        key: yanshi_render::region_block::BlockKey,
        version: u64,
        stats: &yanshi_render::RenderStats,
        data: Vec<u8>,
    ) {
        if std::env::var("YANSHI_SKIP_REGION_CACHE").is_ok() {
            return;
        }
        if !stats.unsupported.is_empty() {
            return;
        }
        let hash = String::new();
        self.region_cache
            .put(yanshi_render::region_block::RegionBlock {
                key,
                hash,
                data,
                version_atom: version,
                layers: self.state.alive_layer_count() as u32,
                objects: self.state.alive_object_count() as u32,
            });
    }

    /// 渲染区域并返回**原始 RGBA8**（sRGB 直通字节），供 `patch` 抓取源像素。
    pub fn render_region_raw(&mut self, bbox: Bbox) -> Result<(u32, u32, Vec<u8>)> {
        self.render_region_raw_with_lod(bbox, 0)
    }

    /// 与 [`Self::render_region_raw`] 相同，但取样步长为 `1 << lod`（期 4 `export_png`
    pub fn render_region_raw_with_lod(
        &mut self,
        bbox: Bbox,
        lod: u32,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.render_region_raw_with_lod_inner(bbox, lod, true)
    }

    fn render_region_raw_with_lod_inner(
        &mut self,
        bbox: Bbox,
        lod: u32,
        allow_tile_cache: bool,
    ) -> Result<(u32, u32, Vec<u8>)> {
        if let Ok(path) = std::env::var("YANSHI_REGION_PROBE") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(
                    f,
                    "DOC.render_region_raw bbox=({},{},{},{})",
                    bbox.x, bbox.y, bbox.w, bbox.h
                );
            }
        }
        let version = self.state_version;
        let key = yanshi_render::region_block::BlockKey::from_bbox_lod(
            bbox.x, bbox.y, bbox.w, bbox.h, lod,
        );
        if let Ok(path) = std::env::var("YANSHI_REGION_PROBE") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let line = format!(
                    "REGION key=({},{},{},{}) version={} hit={}\n",
                    key.x,
                    key.y,
                    key.w,
                    key.h,
                    version,
                    self.region_cache.get(key, version).is_some()
                );
                let _ = f.write_all(line.as_bytes());
            }
        }
        if let Some((cached_w, cached_h, cached_data)) = self.region_block_get(key, version) {
            return Ok((cached_w, cached_h, cached_data));
        }
        if allow_tile_cache && lod == 0 {
            if let Some((_clamped, w, h, rgba8, _tiles)) =
                self.try_render_region_from_tile_cache(bbox)
            {
                let empty_stats = RenderStats::default();
                self.region_block_put(key, version, &empty_stats, rgba8.clone());
                return Ok((w, h, rgba8));
            }
        }
        let rendered =
            self.renderer
                .render_region_with_lod(&self.state, &*self.store, bbox, lod)?;
        self.note_render_stats(&rendered.stats);
        if allow_tile_cache && lod == 0 {
            self.record_complete_tiles(&rendered);
        }
        let data = rendered.rgba8.clone();
        self.region_block_put(key, version, &rendered.stats, data);
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// **只渲染某一层** ✓（单图层导出 ✓）—— **刻意绕过区域字节缓存** ✗。
    pub fn render_region_raw_active(
        &mut self,
        bbox: Bbox,
        active_layer: Option<&str>,
    ) -> Result<(u32, u32, Vec<u8>)> {
        if let Ok(probe) = std::env::var("YANSHI_BELOW_PROBE") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&probe)
            {
                let _ = writeln!(f, "active_layer_received={:?}", active_layer);
            }
        }
        let previous = self
            .renderer
            .set_active_layer(active_layer.map(|id| id.to_owned()));
        self.complete_tiles.clear();
        let rendered = self.render_region_raw_with_lod_inner(bbox, 0, false);
        self.renderer.set_active_layer(previous);
        rendered
    }

    /// **只渲染某一层 ✓**（**单图层导出 ✓**）：**临时把渲染器切成"只画一层"✓，
    pub fn render_region_raw_layer(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.render_region_raw_layer_with_lod(bbox, layer_id, 0)
    }

    /// 与 [`Self::render_region_raw_layer`] 相同，但取样步长为 `1 << lod`
    pub fn render_region_raw_layer_with_lod(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
        lod: u32,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let version = self.state_version;
        let key = yanshi_render::region_block::BlockKey::from_bbox_lod(
            bbox.x, bbox.y, bbox.w, bbox.h, lod,
        )
        .with_scope(yanshi_render::region_block::BlockKey::layer_scope(layer_id));
        if let Some((w, h, data)) = self.region_block_get(key, version) {
            return Ok((w, h, data));
        }
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        self.complete_tiles.clear();
        let rendered = self
            .renderer
            .render_region_with_lod(&self.state, &*self.store, bbox, lod);
        self.renderer.set_only_layer(previous);
        let rendered = rendered?;
        if rendered.rgba8.is_empty() {
            return Err(crate::tools::err_detail!(
                ReferenceNotFound,
                format!("图层 {layer_id} 渲染出来是空的 ⇒ 它可能不存在，或它里面什么都没有")
            ));
        }
        self.note_render_stats(&rendered.stats);
        self.region_block_put(key, version, &rendered.stats, rendered.rgba8.clone());
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// **压平渲染（bake_layer 专用）**：只渲染目标层，返回画布 1:1 的
    pub fn render_layer_bake_base(
        &mut self,
        layer_id: &str,
        flatten_mask: bool,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let mut filtered = self.state.clone();
        filtered.background = serde_json::Value::Null;
        if let Some(layer) = filtered.layers.get_mut(layer_id) {
            layer.opacity = 1.0;
            layer.blend_mode = "normal".to_owned();
            layer.clipping_mask = false;
            if !flatten_mask {
                layer.mask_id = None;
            }
        }
        let bbox = yanshi_core::Bbox::new(0.0, 0.0, filtered.width as f64, filtered.height as f64);
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        self.complete_tiles.clear();
        let rendered = self.renderer.render_region(&filtered, &*self.store, bbox);
        self.renderer.set_only_layer(previous);
        let rendered = rendered?;
        self.note_render_stats(&rendered.stats);
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// **只渲染某一层里的一个对象子集** ✓（SVG 导出的位图回退段用 ✓）。
    pub fn render_layer_objects_subset(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
        keep: &std::collections::BTreeSet<yanshi_core::ObjectId>,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let rendered = self.render_layer_objects_subset_rendered(bbox, layer_id, keep)?;
        self.note_render_stats(&rendered.stats);
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// 子集渲染的共用实现（`render_layer_objects_subset` 与下方 alpha 探针共用）。
    fn render_layer_objects_subset_rendered(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
        keep: &std::collections::BTreeSet<yanshi_core::ObjectId>,
    ) -> Result<RegionRender> {
        let mut filtered = self.state.clone();
        filtered.background = serde_json::Value::Null;
        for (id, object) in filtered.objects.iter_mut() {
            if object.layer_id == layer_id && !keep.contains(id) {
                object.visible = false;
            }
        }
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        self.complete_tiles.clear();
        let rendered = self.renderer.render_region(&filtered, &*self.store, bbox);
        self.renderer.set_only_layer(previous);
        rendered
    }

    /// **目标层里一个对象子集合成后的 alpha 是否恒定**（impasto/relief 警告探针用）。
    pub fn below_objects_alpha_constant(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
        keep: &std::collections::BTreeSet<yanshi_core::ObjectId>,
    ) -> Result<Option<f32>> {
        let rendered = self.render_layer_objects_subset_rendered(bbox, layer_id, keep)?;
        if let Some(buffer) = rendered.buffer.as_ref() {
            let mut min: Option<f32> = None;
            let mut max: Option<f32> = None;
            for pixel in buffer.pixels().chunks_exact(4) {
                let alpha = pixel[3].clamp(0.0, 1.0);
                if alpha > 0.0 {
                    min = Some(min.map_or(alpha, |m: f32| m.min(alpha)));
                    max = Some(max.map_or(alpha, |m: f32| m.max(alpha)));
                }
            }
            return Ok(match (min, max) {
                (Some(lo), Some(hi)) if lo == hi => Some(lo),
                _ => None,
            });
        }
        let mut min: Option<u8> = None;
        let mut max: Option<u8> = None;
        for pixel in rendered.rgba8.chunks_exact(4) {
            let alpha = pixel[3];
            if alpha > 0 {
                min = Some(min.map_or(alpha, |m: u8| m.min(alpha)));
                max = Some(max.map_or(alpha, |m: u8| m.max(alpha)));
            }
        }
        Ok(match (min, max) {
            (Some(lo), Some(hi)) if lo == hi => Some(lo as f32 / 255.0),
            _ => None,
        })
    }

    /// **最近一次渲染里被跳过的东西** ✓（裸像素出口的告警通道 ✓，见字段说明 ✓）。
    fn note_render_stats(&mut self, stats: &RenderStats) {
        self.last_render_warnings = stats.unsupported.clone();
        self.last_missing_blobs = stats.missing_blobs.clone();
        if stats.below_tiles_measured {
            self.last_below_tiles = (
                stats.below_tiles_wanted,
                stats.below_tiles_available,
                stats.below_tiles_reused,
                stats.below_tiles_missing,
            );
        }
    }

    /// **★ 最近一次渲染的 below tile 账目 ✗ ★**：`(想要, 已有, 用上)` ✓。
    pub fn below_tiles(&self) -> (usize, usize, usize, usize) {
        self.last_below_tiles
    }

    /// **最近一次渲染里被跳过的东西** ✓（**裸像素出口的告警通道 ✓，见字段说明 ✓**）。
    pub fn last_render_warnings(&self) -> &[String] {
        &self.last_render_warnings
    }

    /// 最近一次渲染里缺失的本体 blob 哈希（期 2 块 3，P2-11；与告警同一 funnel）。
    pub fn last_missing_blobs(&self) -> &[String] {
        &self.last_missing_blobs
    }

    /// **打开时重放回来的位图数** ✓（0 ＝ 包里本来就都带着 ✓，或没有可重放的配方 ✓）。
    pub const fn replayed_blobs(&self) -> usize {
        self.replayed_blobs
    }

    /// 记下"打开时重放回来几条" ✓（由 `Workspace::open_document` 在补完之后写一次 ✓）。
    pub(crate) fn set_replayed_blobs(&mut self, count: usize) {
        self.replayed_blobs = count;
    }

    /// **"**补不回来**"的位图数 ✓**（第 942 轮 ✓）—— **∴ 必须**如实报出 ✗**
    pub const fn unreplayable_blobs(&self) -> usize {
        self.unreplayable_blobs
    }

    pub(crate) fn set_unreplayable_blobs(&mut self, count: usize) {
        self.unreplayable_blobs = count;
    }

    /// 区域字节缓存的统计 ✓（设计要求可观测 ✓）。
    pub fn region_cache_stats(&self) -> yanshi_render::region_block::RegionBlockStats {
        self.region_cache.stats()
    }

    /// 区域字节缓存当前占的字节 ✓（RSS 修复 paint-rss 的观测口）。
    pub fn region_cache_bytes(&self) -> usize {
        self.region_cache.bytes()
    }

    /// 图层缓冲池的计数快照 ✓（RSS 修复 paint-rss 的观测口：`retained_bytes` /
    pub fn buffer_pool_stats(&self) -> yanshi_render::buffer_pool::BufferPoolStats {
        self.renderer.buffer_pool().stats()
    }

    /// below/above/蒙版/矢量四项缓存各占的字节 ✓（RSS 修复 paint-rss 的
    pub fn cache_breakdown_bytes(&self) -> (usize, usize, usize, usize) {
        (
            self.renderer.below_cache_bytes(),
            self.renderer.above_cache_bytes(),
            self.renderer.mask_cache_bytes(),
            self.renderer.vector_raster_cache_bytes(),
        )
    }

    /// **解码位图缓存的统计** ✓（判据据此断言"同一块补丁没有被重复解码" ✓）。
    pub fn bitmap_cache_stats(&self) -> yanshi_render::render::BitmapCacheStats {
        self.renderer.bitmap_cache_stats()
    }

    /// **本份文档渲染侧常驻缓存保留字节（RSS 修复 paint-rss）**：
    pub fn renderer_retained_bytes(&self) -> usize {
        self.renderer
            .retained_bytes()
            .saturating_add(self.region_cache.bytes())
    }

    /// **收集当前仍被缓存指针引用的 blob** ✓（淘汰时的"保留名单" ✓）。
    fn cached_preview_hashes(&self) -> std::collections::BTreeSet<BlobHash> {
        let mut keep = std::collections::BTreeSet::new();
        for slot in [
            self.last_render_blob.as_ref(),
            self.document_thumbnail.as_ref(),
            self.last_thumb_blob.as_ref(),
            self.full_frame_render.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            keep.insert(slot.clone());
        }
        keep
    }

    /// **淘汰被替换掉的预览 blob** ✓（缓存语义 ✓，设计 §6.4"分层缓存" ✓）。
    fn evict_replaced_previews(&self, previous: &std::collections::BTreeSet<BlobHash>) {
        let keep = self.cached_preview_hashes();
        for old in previous {
            if keep.contains(old) {
                continue;
            }
            if self.pinned_blobs.contains(old) {
                continue;
            }
            let _ = self.store.remove(old);
        }
    }

    /// **变更后预览：降采样渲染** ✓（P-01 M1 ✓）—— `finish_mutation` 要图的那条路。
    pub fn render_region_preview(&mut self, bbox: Bbox) -> Result<RenderedPreview> {
        yanshi_render::begin_render();
        let region = bbox;
        let lod = preview_lod_for(region);
        let rendered =
            self.renderer
                .render_region_with_lod(&self.state, &*self.store, region, lod)?;
        self.document_preview_renders += 1;
        self.note_render_stats(&rendered.stats);
        let previous = self.cached_preview_hashes();
        let png = encode_png(rendered.width, rendered.height, &rendered.rgba8)
            .ok_or_else(|| internal("PNG 编码失败（尺寸与像素数不匹配）"))?;
        let blob_hash = self.store.put(&png)?;
        self.last_render_blob = Some(blob_hash.clone());
        self.render_watermark = self.log.head_seq();
        self.complete_render_jobs()?;
        self.evict_replaced_previews(&previous);
        Ok(RenderedPreview {
            rgba8: Some(rendered.rgba8),
            bbox: [
                rendered.bbox.x,
                rendered.bbox.y,
                rendered.bbox.w,
                rendered.bbox.h,
            ],
            width: rendered.width,
            height: rendered.height,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: rendered.tiles.len(),
            thumb_kind: None,
            filter_padding: rendered.stats.filter_padding,
            warnings: rendered.stats.unsupported,
        })
    }

    /// 渲染区域并编码为 PNG 写入 CAS（7.2）；整幅覆盖时同时更新文档级缩略图。
    pub fn render_region_complete_jobs(&mut self, bbox: Bbox) -> Result<()> {
        let region = bbox;
        if covers_canvas(region, self.state.width, self.state.height)
            && self.current_full_frame_preview()?.is_some()
        {
            self.complete_render_jobs()?;
            return Ok(());
        }
        let full_canvas = covers_canvas(region, self.state.width, self.state.height);
        let rendered = self
            .renderer
            .render_region(&self.state, &*self.store, region)?;
        if full_canvas {
            self.full_canvas_renders += 1;
        }
        self.note_render_stats(&rendered.stats);
        self.render_watermark = self.log.head_seq();
        self.complete_render_jobs()?;
        Ok(())
    }

    /// 渲染区域、写入渲染缓存并返回可展示的预览（含 PNG blob 与取回地址）。
    pub fn render_region(&mut self, bbox: Bbox) -> Result<RenderedPreview> {
        yanshi_render::begin_render();
        let region = bbox;
        if covers_canvas(region, self.state.width, self.state.height) {
            if let Some(preview) = self.current_full_frame_preview()? {
                self.complete_render_jobs()?;
                return Ok(preview);
            }
        }
        let full_canvas = covers_canvas(region, self.state.width, self.state.height);
        let rendered = if let Some((clamped, width, height, rgba8, tiles)) =
            self.try_render_region_from_tile_cache(region)
        {
            RegionRender {
                bbox: clamped,
                width,
                height,
                rgba8,
                buffer: None,
                tiles,
                stats: RenderStats::default(),
            }
        } else {
            let rendered = self
                .renderer
                .render_region(&self.state, &*self.store, region)?;
            self.record_complete_tiles(&rendered);
            rendered
        };
        if full_canvas {
            self.full_canvas_renders += 1;
        }
        let probe_on = std::env::var_os("YANSHI_RENDER_PROBE").is_some();
        let t_png = std::time::Instant::now();
        let png = encode_png(rendered.width, rendered.height, &rendered.rgba8)
            .ok_or_else(|| internal("PNG 编码失败（尺寸与像素数不匹配）"))?;
        self.note_render_stats(&rendered.stats);
        let t_stats = std::time::Instant::now();
        let previous = self.cached_preview_hashes();
        let t_hashes = std::time::Instant::now();
        let t_put = std::time::Instant::now();
        let blob_hash = self.store.put(&png)?;
        if probe_on {
            eprintln!(
                "PROBE 输出组装 区域={}x{} 编码+统计={:?} 缓存哈希={:?} store.put={:?} 总={:?} 字节={}",
                rendered.width,
                rendered.height,
                t_stats.duration_since(t_png),
                t_hashes.duration_since(t_stats),
                t_put.elapsed(),
                t_png.elapsed(),
                png.len()
            )
        }
        self.render_watermark = self.log.head_seq();
        self.last_render_blob = Some(blob_hash.clone());
        if covers_canvas(region, self.state.width, self.state.height) {
            self.document_thumbnail = Some(blob_hash.clone());
            self.document_thumbnail_seq = self.render_watermark;
            self.full_frame_render = Some(blob_hash.clone());
            self.full_frame_render_seq = self.render_watermark;
        }
        self.complete_render_jobs()?;
        self.evict_replaced_previews(&previous);
        Ok(RenderedPreview {
            rgba8: Some(rendered.rgba8),
            bbox: [
                rendered.bbox.x,
                rendered.bbox.y,
                rendered.bbox.w,
                rendered.bbox.h,
            ],
            width: rendered.width,
            height: rendered.height,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: rendered.tiles.len(),
            thumb_kind: None,
            filter_padding: rendered.stats.filter_padding,
            warnings: rendered.stats.unsupported,
        })
    }

    /// **★ 只渲染**某一层**，返回**裸 RGBA** ✗ ★**（**第 253 轮 ✓；**PSD 分层导出用 ✓）
    pub fn render_region_layer_rgba(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let previous_bg = self.renderer.set_background(Some([0, 0, 0, 0]));
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        let rendered = self.renderer.render_region(&self.state, &*self.store, bbox);
        self.renderer.set_only_layer(previous);
        self.renderer.set_background(previous_bg);
        let rendered = rendered?;
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// **★ 单层缩略图预览 ✗ ★**（第 185 轮 ✓；**PWA 实测 P1-2 的后端一半 ✓**）。
    pub fn render_region_layer_preview(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
    ) -> Result<RenderedPreview> {
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        let rendered = self.renderer.render_region(&self.state, &*self.store, bbox);
        self.renderer.set_only_layer(previous);
        let rendered = rendered?;
        let png = encode_png(rendered.width, rendered.height, &rendered.rgba8)
            .ok_or_else(|| internal("PNG 编码失败（尺寸与像素数不匹配）"))?;
        let blob_hash = self.store.put(&png)?;
        Ok(RenderedPreview {
            rgba8: None,
            bbox: [
                rendered.bbox.x,
                rendered.bbox.y,
                rendered.bbox.w,
                rendered.bbox.h,
            ],
            width: rendered.width,
            height: rendered.height,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: rendered.tiles.len(),
            thumb_kind: None,
            filter_padding: rendered.stats.filter_padding,
            warnings: rendered.stats.unsupported,
        })
    }

    /// **P2-7**：按缩略图块行分带刷新缩略图 —— 首层峰值的修法 ✓。
    fn refresh_thumb_banded(
        thumb: &mut Thumb,
        render: &RegionRender,
        region: Bbox,
        doc_size: Bbox,
        blocks: &std::collections::BTreeSet<(u32, u32)>,
    ) -> Result<()> {
        if blocks.is_empty() {
            let content = thumb.content_box(doc_size);
            thumb.stats.blocks_rendered = 0;
            if content.w > 0.0 && content.h > 0.0 {
                thumb.stats.source_pixels = (render.width * render.height) as usize;
            }
            return Ok(());
        }
        let expected = (render.width as usize)
            .saturating_mul(render.height as usize)
            .saturating_mul(4);
        if render.rgba8.len() < expected {
            return Err(internal("预览缓冲区尺寸与像素数不匹配"));
        }
        thumb.update_blocks_from_region_rgba8(
            &render.rgba8,
            render.width,
            render.height,
            region,
            doc_size,
            blocks,
        );
        Ok(())
    }

    /// 从一次区域渲染刷新 256² 文档缩略图并更新文档级预览指针（P-01 M1 抽出）。
    fn refresh_thumb_from_render(
        &mut self,
        region: Option<Bbox>,
        render: Option<&RegionRender>,
        doc_size: Bbox,
    ) -> Result<(BlobHash, u32, usize)> {
        let (thumb_size, thumb_rgba) = {
            let thumb = self
                .document_thumb
                .get_or_insert_with(|| Thumb::new(ThumbKind::Doc256));
            if let (Some(region), Some(render)) = (region, render) {
                let blocks = thumb.dirty_blocks_for(&region, doc_size);
                Self::refresh_thumb_banded(thumb, render, region, doc_size, &blocks)?;
            }
            (thumb.size, thumb.rgba8.clone())
        };
        let png = encode_png(thumb_size, thumb_size, &thumb_rgba)
            .ok_or_else(|| internal("PNG 编码失败（缩略图尺寸不匹配）"))?;
        let blob_hash = self.store.put_cache(&png)?;
        self.last_thumb_blob = Some(blob_hash.clone());
        self.broadcaster.publish_thumbnail(ThumbKind::Doc256);
        Ok((blob_hash, thumb_size, png.len()))
    }

    /// 提交收尾用的**文档级预览**：生成 256² 缩略图（小 PNG），并推进渲染水位。
    pub fn render_document_preview(&mut self) -> Result<RenderedPreview> {
        let doc_size = Bbox::new(0.0, 0.0, self.state.width as f64, self.state.height as f64);
        let dirty = self.preview_dirty;
        let region = match (self.document_thumb.is_some(), dirty) {
            (true, PreviewDirty::Clean) => None,
            (true, PreviewDirty::Region(bbox)) => {
                let dirty = clamp_to_document(bbox, doc_size);
                Some(expand_to_thumb_blocks(
                    self.document_thumb.as_ref().expect("上面判过 Some"),
                    dirty,
                    doc_size,
                ))
            }
            _ => Some(doc_size),
        };
        let render = match region {
            Some(region) => {
                let blank_fill = if self.state.objects.is_empty() {
                    yanshi_render::render::parse_background(&self.state.background)
                        .filter(|rgba| rgba[3] == 255)
                } else {
                    None
                };
                match blank_fill {
                    Some(rgba) => {
                        let width = region.w.max(0.0).ceil() as u32;
                        let height = region.h.max(0.0).ceil() as u32;
                        let mut rgba8: Vec<u8> = Vec::with_capacity((width * height) as usize * 4);
                        for _ in 0..(width * height) as usize {
                            rgba8.extend_from_slice(&rgba);
                        }
                        self.last_render_warnings.clear();
                        self.last_missing_blobs.clear();
                        Some(RegionRender {
                            bbox: region,
                            width,
                            height,
                            rgba8,
                            buffer: None,
                            tiles: Vec::new(),
                            stats: RenderStats::default(),
                        })
                    }
                    None => {
                        // LOD 按整幅文档选、不用脏区尺寸：源像素尺度必须与
                        // 整幅缩略图一致，脏区平均才与整幅重算逐字节相同。
                        let rendered = self.renderer.render_region_with_lod(
                            &self.state,
                            &*self.store,
                            region,
                            preview_lod_for(doc_size),
                        )?;
                        self.document_preview_renders += 1;
                        if covers_canvas(region, self.state.width, self.state.height) {
                            self.full_canvas_renders += 1;
                        }
                        self.note_render_stats(&rendered.stats);
                        Some(rendered)
                    }
                }
            }
            None => None,
        };
        self.preview_dirty = PreviewDirty::Clean;
        let previous = self.cached_preview_hashes();
        let (blob_hash, thumb_size, thumb_bytes) =
            self.refresh_thumb_from_render(region, render.as_ref(), doc_size)?;
        self.document_thumbnail = Some(blob_hash.clone());
        self.render_watermark = self.log.head_seq();
        self.document_thumbnail_seq = self.render_watermark;
        self.last_render_blob = Some(blob_hash.clone());
        self.evict_replaced_previews(&previous);
        self.complete_render_jobs()?;
        let render_warnings = render
            .as_ref()
            .map(|rendered| rendered.stats.unsupported.clone())
            .unwrap_or_default();
        Ok(RenderedPreview {
            rgba8: None,
            bbox: [0.0, 0.0, self.state.width as f64, self.state.height as f64],
            width: thumb_size,
            height: thumb_size,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: thumb_bytes,
            tiles: 0,
            thumb_kind: Some(ThumbKind::Doc256),
            filter_padding: 0,
            warnings: render_warnings,
        })
    }

    /// **与 HEAD 一致的持久化整幅渲染** ✓（若存在）—— 可直接当成一次整幅区域渲染的结果 ✓。
    fn current_full_frame_preview(&mut self) -> Result<Option<RenderedPreview>> {
        let head = self.log.head_seq();
        let Some(blob) = self.full_frame_render.clone() else {
            return Ok(None);
        };
        if self.full_frame_render_seq != head {
            return Ok(None);
        }
        let Ok(png) = self.store.get(&blob) else {
            return Ok(None);
        };
        self.render_watermark = head;
        self.last_render_blob = Some(blob.clone());
        self.full_frame_hits += 1;
        self.document_thumbnail = Some(blob.clone());
        self.document_thumbnail_seq = head;
        Ok(Some(RenderedPreview {
            rgba8: None,
            bbox: [0.0, 0.0, self.state.width as f64, self.state.height as f64],
            width: self.state.width,
            height: self.state.height,
            blob_hash: blob.clone(),
            url: preview_url(&blob),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: 0,
            thumb_kind: None,
            filter_padding: 0,
            warnings: Vec::new(),
        }))
    }

    /// **恢复"持久化的整幅渲染"** ✓（服务端打开文档时调用；14.5「打开即图片」✓）。
    pub fn restore_persisted_render(&mut self, seq: Seq, blob: BlobHash, png: &[u8]) -> bool {
        let seq = seq.min(self.log.head_seq());
        self.render_watermark = seq;
        self.document_thumbnail = Some(blob.clone());
        self.last_render_blob = Some(blob.clone());
        self.document_thumbnail_seq = seq;
        self.full_frame_render = None;
        self.full_frame_render_seq = 0;
        let Some((width, height)) = png_dimensions(png) else {
            return false;
        };
        if (width, height) != (self.state.width, self.state.height) {
            return false;
        }
        self.full_frame_render = Some(blob);
        self.full_frame_render_seq = seq;
        true
    }

    /// **恢复"持久化的文档预览"** ✓（小的 256² 图；预览像素基座的**唯一**来源 ✓）。
    pub fn restore_persisted_preview(&mut self, seq: Seq, blob: BlobHash, png: &[u8]) -> bool {
        let seq = seq.min(self.log.head_seq());
        let Some((width, height)) = png_dimensions(png) else {
            return false;
        };
        if width != height || width != ThumbKind::Doc256.size() {
            return false;
        }
        let Some((_, _, rgba8)) = yanshi_render::png::decode_png(png) else {
            return false;
        };
        if rgba8.len() != (width * width * 4) as usize {
            return false;
        }
        let mut thumb = Thumb::new(ThumbKind::Doc256);
        thumb.rgba8.copy_from_slice(&rgba8);
        self.document_thumb = Some(thumb);
        if seq >= self.document_thumbnail_seq {
            self.document_thumbnail = Some(blob.clone());
            self.last_render_blob = Some(blob);
            self.document_thumbnail_seq = seq;
            self.render_watermark = seq;
        }
        self.preview_dirty = self.dirty_since(seq);
        true
    }

    /// `(from, HEAD]` 的累积脏区 ✓（冷启动复用：持久化基座 seq → HEAD ✓）。
    fn dirty_since(&self, from: Seq) -> PreviewDirty {
        let head = self.log.head_seq();
        if from >= head {
            return PreviewDirty::Clean;
        }
        if head.saturating_sub(from) > DIRTY_SCAN_LIMIT {
            return PreviewDirty::Unknown;
        }
        let mut folder = IncrementalFolder::new();
        let Ok(mut previous) = folder.fold(&self.log, from) else {
            return PreviewDirty::Unknown;
        };
        let mut dirty = PreviewDirty::Clean;
        let trace = std::env::var_os("YANSHI_OPEN_TIMING").is_some();
        let total = head.saturating_sub(from) as usize;
        let mut seen = 0usize;
        for atom in self.log.range_exclusive_inclusive(from, head) {
            #[cfg(test)]
            DIRTY_SCAN_STEPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if trace {
                if total > 0
                    && (seen == 0
                        || seen == total / 4
                        || seen == total / 2
                        || seen == (total * 3) / 4
                        || seen + 1 == total)
                {
                    let epoch_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    eprintln!("dirty_since epoch_ms={epoch_ms} i={seen} of={total}");
                }
                seen += 1;
            }
            let Ok(current) = folder.fold(&self.log, atom.seq) else {
                return PreviewDirty::Unknown;
            };
            dirty = dirty.merged(planned_preview_dirty(&plan_dirty_with_log(
                &current.state,
                Some(&previous.state),
                &self.log,
                atom,
            )));
            previous = current;
        }
        dirty
    }

    /// 真正**整幅**渲染画布的次数 ✓（判据用语义计数 ✓；复用持久化像素就该让它保持 0 ✓）。
    pub const fn full_canvas_render_count(&self) -> usize {
        self.full_canvas_renders
    }

    /// **缩略图渲染**的次数 ✓（第 69 轮 ✓）—— 结构性证据 ✓，与墙钟无关 ✓。
    pub fn thumbnail_render_count(&self) -> usize {
        self.document_thumbnail_renders
    }

    /// **本次打开耗时（毫秒 ✓）** —— 见 `open_ms` 字段的说明 ✓。
    pub const fn open_ms(&self) -> u64 {
        self.open_ms
    }

    /// 由 `Workspace::open_document` 写入 ✓（**唯一写入点** ✓）。
    pub(crate) fn set_open_ms(&mut self, ms: u64) {
        self.open_ms = ms;
    }

    /// **打开时从磁盘读入的原子数** ✓（纯观测 ✓；待办 ① 的判据用它 ✓）。
    pub const fn atoms_read_on_open(&self) -> u64 {
        self.atoms_read_on_open
    }

    /// 由 `Workspace::open_document_inner` 写入 ✓（**唯一写入点** ✓）。
    pub(crate) fn set_atoms_read_on_open(&mut self, atoms: u64) {
        self.atoms_read_on_open = atoms;
    }

    /// **文档级缩略图是否已经是最新** ✓（第 75 轮 ✓）—— 保存点据此**跳过**重复生成 ✓。
    pub fn bitmap_cache_hits_misses(&self) -> (usize, usize) {
        let stats = self.renderer.bitmap_cache_stats();
        (stats.hits, stats.misses)
    }

    /// **位图缓存未命中时解出的明文字节之和** ✓（第 133 轮 ✓，**纯观测** ✓）。
    pub fn bitmap_cache_missed_bytes(&self) -> u64 {
        self.renderer.bitmap_cache_stats().missed_bytes
    }

    /// **仅供探针** ✓（第 86 轮 ✓）：读出当前 `document_thumbnail` 的哈希 ⇒ 量它到底是整幅还是 256² ✓。
    pub fn below_reuse_count(&self) -> usize {
        self.renderer.below_reuse_count()
    }

    /// **below 缓存累计缺了几格**（第 342 轮，纯观测）：只读转发。
    pub fn below_missing_count(&self) -> usize {
        self.renderer.below_missing_count()
    }

    /// **below 缓存累计想要几格**（第 342 轮，纯观测）：只读转发。
    pub fn below_wanted_count(&self) -> usize {
        self.renderer.below_wanted_count()
    }

    /// **★ `above` 复用次数 ✓ ★**（第 702 轮 ✓，**纯观测 ✓**）：**∴ 与 `below` 同一条链 ✓**
    pub fn above_reuse_count(&self) -> usize {
        self.renderer.above_reuse_count()
    }

    /// **（第 95 轮补）** 本项在插入 below 计数时被"抢走"了注释 ✗ ⇒ 按其作用补回 ✓。
    pub fn doc_thumbnail_hash_for_probe(&self) -> Option<yanshi_core::BlobHash> {
        self.document_thumbnail.clone()
    }

    /// **文档级缩略图是否已经是最新** ✓（保存点据此**跳过**重复生成 ✓）。
    pub fn doc_thumbnail_is_current(&self) -> bool {
        self.document_thumbnail.is_some() && self.document_thumbnail_seq == self.render_watermark
    }

    /// **文档级预览渲染**的次数 ✓（`render_document_preview` 真正渲染像素的次数 ✓；
    pub const fn document_preview_render_count(&self) -> usize {
        self.document_preview_renders
    }

    /// 日志被**全量重放**的次数 ✓（打开一次 + 每次"增量前推被拒"的提交 ✓）。
    pub fn full_fold_count(&self) -> usize {
        self.folder.full_steps()
    }

    /// 持久化整幅渲染是否与 HEAD 一致 ✓（判据用）。
    pub fn full_frame_render_is_current(&self) -> bool {
        self.full_frame_render.is_some() && self.full_frame_render_seq == self.log.head_seq()
    }

    /// 生成缩略图并输出 PNG 到 CAS（7 章）。
    fn fast_document_thumb(&self, kind: ThumbKind, target: Option<Bbox>) -> Option<Thumb> {
        if target.is_some() || !kind.is_document_level() {
            return None;
        }
        let _ft0 = std::time::Instant::now();
        let _ftmark = |tag: &str| {
            if std::env::var_os("YANSHI_TRACE_FASTTHUMB").is_some() {
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("/tmp/yanshi-fastthumb-trace.log")
                    .and_then(|mut f| {
                        use std::io::Write;
                        writeln!(f, "FASTTHUMB {tag} {} ms", _ft0.elapsed().as_millis())
                    });
            }
        };
        let hash = self.document_thumbnail.clone()?;
        let bytes = self.store.get(&hash).ok()?;
        _ftmark("store_get");
        let (w, h, rgba8) = yanshi_render::png::decode_png(&bytes)?;
        _ftmark("decode_png");
        let side = kind.size();
        if w <= side * 2 || h <= side * 2 {
            return None;
        }
        let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        if rgba8.len() < expected {
            return None;
        }
        let mut thumb = Thumb::new(kind);
        thumb.update_full_rgba8(&rgba8, w, h, Bbox::new(0.0, 0.0, w as f64, h as f64));
        _ftmark("update_full");
        Some(thumb)
    }

    /// **生成（或刷新）指定种类的缩略图** ✓，并把结果登记进文档 ✓。
    pub fn thumbnail(&mut self, kind: ThumbKind, target: Option<Bbox>) -> Result<RenderedPreview> {
        self.document_thumbnail_renders += 1;
        let thumb: Thumb = match self.fast_document_thumb(kind, target) {
            Some(thumb) => thumb,
            None => render_thumbnail(&mut self.renderer, &self.state, &*self.store, kind, target)?,
        };
        if target.is_none() && kind.is_document_level() {
            self.document_thumb = None;
        }
        let png = encode_png(thumb.size, thumb.size, &thumb.rgba8)
            .ok_or_else(|| internal("PNG 编码失败（缩略图尺寸不匹配）"))?;
        let previous = self.cached_preview_hashes();
        let blob_hash = self.store.put(&png)?;
        self.last_thumb_blob = Some(blob_hash.clone());
        if target.is_none() && kind.is_document_level() {
            self.document_thumbnail = Some(blob_hash.clone());
            self.document_thumbnail_seq = self.render_watermark;
        }
        self.evict_replaced_previews(&previous);
        self.broadcaster.publish_thumbnail(kind);
        Ok(RenderedPreview {
            rgba8: None,
            bbox: target
                .map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h])
                .unwrap_or([0.0, 0.0, self.state.width as f64, self.state.height as f64]),
            width: thumb.size,
            height: thumb.size,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: 0,
            thumb_kind: Some(kind),
            filter_padding: 0,
            warnings: Vec::new(),
        })
    }

    /// 渲染状态查询（6.7 `get_render_status`）。
    pub fn render_status(&self, atom_id: &str) -> Result<RenderStatus> {
        let atom = self.log.get(atom_id).ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, format!("原子 {atom_id} 不在日志中"))
                .with_atom(atom_id.to_owned())
        })?;
        Ok(RenderStatus {
            rendered: atom.seq <= self.render_watermark,
            head_seq: self.log.head_seq(),
            rendered_seq: self.render_watermark,
            atom_seq: Some(atom.seq),
            thumb_url: self.document_thumbnail_url(),
        })
    }

    /// 最近一次渲染结果的地址（可能是局部 dirty 区域）。
    pub fn latest_preview_url(&self) -> Option<String> {
        self.last_render_blob.as_ref().map(preview_url)
    }

    /// 文档级缩略图地址（覆盖整幅画布，6.2「打开即图片」）。
    pub fn document_thumbnail_url(&self) -> Option<String> {
        self.document_thumbnail.as_ref().map(preview_url)
    }

    /// 文档级缩略图对应的 blob ✓（落盘预览缓存时用 ✓）。
    pub fn document_thumbnail_blob(&self) -> Option<&BlobHash> {
        self.document_thumbnail.as_ref()
    }

    /// 文档级缩略图是否与当前 HEAD 一致（落后就需要重新生成）。
    pub fn document_thumbnail_is_current(&self) -> bool {
        self.document_thumbnail.is_some() && self.document_thumbnail_seq == self.log.head_seq()
    }

    /// 文档级缩略图对应的 seq。
    pub const fn document_thumbnail_seq(&self) -> Seq {
        self.document_thumbnail_seq
    }

    /// 记录文档级缩略图（服务端从持久化渲染缓存恢复时使用）。
    pub fn set_document_thumbnail(&mut self, blob: BlobHash, seq: Seq) {
        self.document_thumbnail = Some(blob.clone());
        self.last_render_blob = Some(blob);
        self.document_thumbnail_seq = seq.min(self.log.head_seq());
    }

    /// **★ 标记「该文档需要生成预览」 ✓ ★**（第 586 轮 ✓；**异步预览设计第 ② 步 ✓**）。
    pub fn mark_preview_pending(&mut self, session: yanshi_core::ids::SessionId) -> bool {
        if self.jobs.pending().iter().any(|job| job.kind == "preview") {
            return false;
        }
        self.jobs.submit("preview", session, yanshi_core::now_ms());
        true
    }

    /// 执行待处理的重型渲染 job，返回完成的 job。
    pub fn run_pending_jobs(&mut self) -> Result<Vec<JobId>> {
        let pending = self.jobs.pending();
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let _ = self.render_document_preview()?;
        let now = yanshi_core::now_ms();
        let mut completed = Vec::new();
        for job in pending {
            if let Ok(current) = self.jobs.get(&job.id, now) {
                if current.status == JobStatus::Committed {
                    completed.push(job.id.clone());
                }
            }
        }
        Ok(completed)
    }

    /// 标记「已渲染到某个 seq」（服务端重启后从持久化渲染缓存恢复时使用，14.5）。
    pub fn mark_rendered(&mut self, seq: Seq, preview_blob: Option<BlobHash>) {
        self.render_watermark = seq.min(self.log.head_seq());
        if let Some(blob) = preview_blob {
            self.document_thumbnail = Some(blob.clone());
            self.last_render_blob = Some(blob);
            self.document_thumbnail_seq = self.render_watermark;
        }
    }

    fn complete_render_jobs(&mut self) -> Result<()> {
        let pending = self.jobs.pending();
        for job in pending {
            let now = yanshi_core::now_ms();
            if let Ok(status) = self.jobs.complete(&job.id, "render", now) {
                self.broadcaster
                    .publish_job_finished(job.id.clone(), status.as_str());
            }
        }
        Ok(())
    }

    /// 立即生成快照（6.5）。
    pub fn snapshot_now(&mut self, now: i64) -> Result<String> {
        let head = self.log.head_seq();
        let base_ref = match self.log.last_declare_head_upto(head) {
            Some(declare_head) => SnapshotBase::DeclareHead(declare_head.id.clone()),
            None => SnapshotBase::Snapshot("root".to_owned()),
        };
        let mut cache = yanshi_core::StateAtCache::new();
        let snapshot: Snapshot = Snapshot::create(&self.log, head, base_ref, &mut cache)?;
        let id = snapshot.id.clone();
        self.snapshots.insert(snapshot);
        self.snapshots.pin_recent_declare_head_bases(&self.log, 2);
        self.last_snapshot_seq = head;
        self.last_snapshot_at = now;
        Ok(id)
    }

    /// 最近一次快照结论（可观测性 / 测试）。
    pub fn evict_cache_outside(&mut self, viewport: &Bbox) -> usize {
        self.renderer.cache_mut().evict_outside_viewport(viewport)
    }

    /// **★ 取"最新可用的快照"（待办 ① 的加载路径要用 ✓，2026-10-15 ✓）★**
    pub fn latest_usable_snapshot(&self) -> Option<&yanshi_core::Snapshot> {
        self.snapshots.latest_usable()
    }

    /// **按 `now` 决定要不要打快照** ✓（只转发引擎的 `snapshot_decision` ✓）。
    pub fn snapshot_decision(&self, now: i64) -> SnapshotDecision {
        yanshi_core::snapshot::snapshot_decision(
            &self.log,
            self.last_snapshot_seq,
            self.last_snapshot_at,
            now,
        )
    }

    /// 快照数量。
    pub fn snapshot_count(&self) -> usize {
        self.snapshots.len()
    }

    /// 发起 `declare_head`（时间旅行 / revert_to / restore_checkpoint，5.5）。
    pub fn declare_head_atom(
        &self,
        actor: &str,
        session: &str,
        base: HeadBase,
        reason: Option<&str>,
    ) -> Atom {
        FoldEngine::new().declare_head_atom(actor, session, base, reason)
    }

    /// 该文档的 GC 根集：**全日志引用闭包 ∪ 活跃 Manifest**（设计 6.3）。
    pub fn gc_roots(
        &self,
        now: i64,
    ) -> Result<std::collections::BTreeSet<yanshi_core::atom::BlobHash>> {
        Ok(self.plan_garbage(now)?.roots)
    }

    /// Blob GC 的**计划**（不删除任何东西）：用于干跑与容量报告。
    pub fn plan_garbage(&self, now: i64) -> Result<GcPlan> {
        let manifest = self.state.active_blob_manifest();
        plan_gc(
            &*self.store,
            &self.log,
            &manifest,
            &self.pinned_blobs,
            now,
            self.settings.orphan_ttl_seconds,
        )
    }

    /// Blob GC（6.3）：根集 = 全日志引用闭包 ∪ 活跃 Manifest。
    pub fn collect_garbage(&self, now: i64) -> Result<(GcReport, GcPlan)> {
        let manifest = self.state.active_blob_manifest();
        let (report, plan) = run_gc(
            &*self.store,
            &self.log,
            &manifest,
            &self.pinned_blobs,
            now,
            self.settings.orphan_ttl_seconds,
        )?;
        Ok((report, plan))
    }

    /// **设置钉住的 blob** ✓（第 301 轮 ✓）：服务端在偏好变化时调用 ✓。
    pub fn set_pinned_blobs(&mut self, pinned: std::collections::BTreeSet<yanshi_core::BlobHash>) {
        self.pinned_blobs = pinned;
    }

    /// 提交时的 dirty 规划（供测试与工具层查询）。
    pub fn plan_dirty_for(&self, previous: Option<&DocumentState>, atom: &Atom) -> DirtySet {
        plan_dirty_with_log(&self.state, previous, &self.log, atom)
    }

    /// 折叠结果（HEAD）。
    pub fn fold_head(&self) -> Result<FoldResult> {
        FoldEngine::new()
            .fold(&self.log)
            .map(|state_at| FoldResult {
                state: state_at.state,
                warnings: state_at.warnings,
                suppressed: state_at.suppressed,
                applied: Vec::new(),
            })
    }
}

fn covers_canvas(region: Bbox, width: u32, height: u32) -> bool {
    region.x <= 0.0 && region.y <= 0.0 && region.w >= width as f64 && region.h >= height as f64
}

fn needs_previous_state(kind: AtomKind) -> bool {
    yanshi_core::fold::atom_needs_previous_state(kind)
}

fn dirty_kind_str(dirty: &DirtySet) -> &'static str {
    dirty.kind.as_str()
}

fn warnings_to_json(warnings: &[FoldWarning]) -> Vec<Value> {
    let warnings = if warnings.len() > MAX_FOLD_WARNINGS {
        &warnings[warnings.len() - MAX_FOLD_WARNINGS..]
    } else {
        warnings
    };
    warnings
        .iter()
        .map(|warning| {
            let label = match warning.kind {
                WarningKind::CascadeInvalidation => "cascade_invalidation",
                WarningKind::PreconditionFailed => "precondition_failed",
                WarningKind::DeclareHeadOutsideFormula => "declare_head_outside_formula",
            };
            json!({"atom_id": warning.atom_id, "seq": warning.seq, "kind": label, "detail": warning.detail})
        })
        .collect()
}

fn union_bounds(a: Bbox, b: Bbox) -> Bbox {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.w).max(b.x + b.w);
    let y1 = (a.y + a.h).max(b.y + b.h);
    Bbox::new(x0, y0, x1 - x0, y1 - y0)
}

fn clamp_to_document(bbox: Bbox, doc: Bbox) -> Bbox {
    let x0 = bbox.x.max(doc.x);
    let y0 = bbox.y.max(doc.y);
    let x1 = (bbox.x + bbox.w).min(doc.x + doc.w);
    let y1 = (bbox.y + bbox.h).min(doc.y + doc.h);
    if x1 <= x0 || y1 <= y0 {
        doc
    } else {
        Bbox::new(x0, y0, x1 - x0, y1 - y0)
    }
}

fn expand_to_thumb_blocks(thumb: &Thumb, dirty: Bbox, doc: Bbox) -> Bbox {
    let content = thumb.content_box(doc);
    if content.w <= 0.0 || content.h <= 0.0 {
        return doc;
    }
    let blocks = thumb.dirty_blocks_for(&dirty, doc);
    let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
    let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (block_x, block_y) in blocks {
        let bounds = thumb.block_bounds(block_x, block_y);
        let u0 = (bounds.x - content.x) / content.w;
        let u1 = (bounds.x + bounds.w - content.x) / content.w;
        let v0 = (bounds.y - content.y) / content.h;
        let v1 = (bounds.y + bounds.h - content.y) / content.h;
        x0 = x0.min(doc.x + u0 * doc.w);
        y0 = y0.min(doc.y + v0 * doc.h);
        x1 = x1.max(doc.x + u1 * doc.w);
        y1 = y1.max(doc.y + v1 * doc.h);
    }
    if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
        return doc;
    }
    let (x0, y0) = (x0.floor(), y0.floor());
    let expanded = Bbox::new(x0, y0, (x1.ceil() - x0).max(1.0), (y1.ceil() - y0).max(1.0));
    clamp_to_document(expanded, doc)
}

#[cfg(test)]
fn linear_premul_from_u8x4(rgba8: &[u8]) -> Vec<f32> {
    let mut pixels = Vec::with_capacity(rgba8.len());
    for pixel in rgba8.chunks_exact(4) {
        pixels.extend_from_slice(&yanshi_render::color::u8x4_to_linear_premul([
            pixel[0], pixel[1], pixel[2], pixel[3],
        ]));
    }
    pixels
}

pub(crate) fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != SIGNATURE || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

fn preview_url(hash: &BlobHash) -> String {
    format!("yanshi://blob/{}", hash.as_str())
}

fn internal(detail: &str) -> YanshiError {
    crate::tools::err_detail!(ResourceExhausted, detail)
}

fn repair_duplicate_seqs(mut atoms: Vec<yanshi_core::Atom>) -> Vec<yanshi_core::Atom> {
    use std::collections::HashSet;
    let mut seen: HashSet<yanshi_core::Seq> = HashSet::new();
    let mut next = atoms.iter().map(|a| a.seq).max().unwrap_or(0) + 1;
    let mut fixed = 0usize;
    for atom in atoms.iter_mut() {
        while !seen.insert(atom.seq) {
            let old = atom.seq;
            atom.seq = next;
            next += 1;
            fixed += 1;
            eprintln!(
                "⚠ 文档修复：原子 {} 的 seq {old} 重复 ⇒ 已重编号为 {}（保留全部原子；顺序在该点按到达顺序取）",
                atom.id, atom.seq
            );
        }
    }
    if fixed > 0 {
        eprintln!(
            "⚠ 本次打开共修复 {fixed} 处重复 seq —— 建议尽快用 `export_png` 另存一份健康副本"
        );
    }
    atoms
}

#[cfg(test)]
mod tests {
    use super::*;
    use yanshi_core::blob::MemoryBlobStore;

    fn document() -> Document {
        let store = Arc::new(MemoryBlobStore::new());
        Document::create(
            store,
            NewDocument::new("doc_1", 64, 64),
            "human:1",
            "session:a",
            DocumentSettings::default(),
        )
        .unwrap()
    }

    /// **重复 `seq` 必须能修**（第 1505 轮；外部 `§238` 的数据丢失事故）
    #[test]
    fn repair_duplicate_seqs_keeps_every_atom_and_only_renumbers() {
        let mut atoms = drawing_atoms();
        let first_seq = atoms[0].seq;
        atoms[1].seq = first_seq;
        let before_ids: Vec<String> = atoms.iter().map(|a| a.id.to_string()).collect();
        let before_len = atoms.len();
        let max_seq = atoms.iter().map(|a| a.seq).max().unwrap();

        let repaired = repair_duplicate_seqs(atoms);

        assert_eq!(repaired.len(), before_len, "修复不许丢原子");
        let after_ids: Vec<String> = repaired.iter().map(|a| a.id.to_string()).collect();
        assert_eq!(after_ids, before_ids, "修复不许改原子顺序或 id");
        let mut seqs: Vec<_> = repaired.iter().map(|a| a.seq).collect();
        let n = seqs.len();
        seqs.sort_unstable();
        seqs.dedup();
        assert_eq!(seqs.len(), n, "修复后不许有重复 seq");
        let pushed = repaired.iter().filter(|a| a.seq > max_seq).count();
        assert_eq!(
            pushed, 1,
            "应当**恰好一个**原子被推到 max 之后，实测 {pushed}"
        );
        assert_eq!(repaired[0].seq, first_seq, "第一个原子不该被动");
    }

    fn drawing_atoms() -> Vec<Atom> {
        vec![
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "session:a",
                json!({"layer_id": "layer_1"}),
            ),
            Atom::new(
                AtomKind::DrawStroke,
                "human:1",
                "session:a",
                json!({
                    "object_id": "obj_1",
                    "layer_id": "layer_1",
                    "data": {"points": [[8.0, 8.0], [40.0, 24.0]], "size": 5.0, "color": [0.0, 0.0, 0.0, 1.0]},
                }),
            ),
        ]
    }

    /// 预览降采样档位表（P-01 M1）：档位由长边决定，与短边无关。
    #[test]
    fn preview_lod_for_caps_long_edge_at_1600() {
        assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 6064.0, 4040.0)), 2);
        assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 1600.0, 900.0)), 0);
        assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 1601.0, 900.0)), 1);
        assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 800.0, 600.0)), 0);
        assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 8192.0, 8192.0)), 3);
        assert_eq!(preview_lod_for(Bbox::new(0.0, 0.0, 100.0, 5000.0)), 2);
    }

    /// 预览落后超过上限 ⇒ `dirty_since` 必须直接返回 `Unknown`（第 191 轮）。
    #[test]
    fn dirty_since_returns_unknown_when_preview_is_far_behind() {
        let mut document = document();
        for atom in drawing_atoms() {
            document.commit(atom).expect("建图层与首笔应当成功");
        }
        for i in 0..(DIRTY_SCAN_LIMIT + 8) {
            let atom = Atom::new(
                AtomKind::DrawStroke,
                "human:1",
                "session:a",
                json!({
                    "object_id": format!("obj_extra_{i}"),
                    "layer_id": "layer_1",
                    "data": {"points": [[8.0, 8.0], [40.0, 24.0]], "size": 5.0,
                             "color": [0.0, 0.0, 0.0, 1.0]}
                }),
            );
            document.commit(atom).expect("后续笔画应当成功");
        }
        let head = document.log.head_seq();
        assert!(head > DIRTY_SCAN_LIMIT, "样本要够大：head={head}");

        dirty_scan_steps_reset();
        let far = document.dirty_since(0);
        let far_steps = dirty_scan_steps();
        assert_eq!(
            far_steps, 0,
            "落后 {head} 步（上限 {DIRTY_SCAN_LIMIT}）⇒ 不许扫描任何一步"
        );
        assert!(
            matches!(far, PreviewDirty::Unknown),
            "早退必须给出 Unknown（整幅）"
        );

        dirty_scan_steps_reset();
        let near_from = head - (DIRTY_SCAN_LIMIT - 1);
        let _ = document.dirty_since(near_from);
        let near_steps = dirty_scan_steps();
        assert!(
            near_steps > 0 && near_steps <= DIRTY_SCAN_LIMIT as usize,
            "落后 {} 步（上限 {DIRTY_SCAN_LIMIT}）⇒ 应当扫 {near_steps} 步，且不超过上限",
            head - near_from
        );

        dirty_scan_steps_reset();
        assert!(
            matches!(document.dirty_since(head), PreviewDirty::Clean),
            "落后 0 ⇒ Clean"
        );
        assert_eq!(dirty_scan_steps(), 0, "落后 0 ⇒ 不扫");
    }

    #[test]
    fn create_commits_document_atom_and_sets_state() {
        let document = document();
        assert_eq!(document.head_seq(), 1);
        assert_eq!(document.state().width, 64);
        assert_eq!(document.atom_count(), 1);
        assert_eq!(document.render_watermark(), 0);
    }

    #[test]
    fn commit_reports_dirty_tiles_and_attributes() {
        let mut document = document();
        for atom in drawing_atoms() {
            let result = document.commit(atom).unwrap();
            assert!(!result.duplicate);
            assert!(result.head_seq >= 2);
        }
        let result = document
            .commit(Atom::new(
                AtomKind::Supersede,
                "human:1",
                "session:a",
                json!({"object_id": "obj_1", "data": {"points": [[8.0, 8.0]], "size": 3.0}}),
            ))
            .unwrap();
        assert_eq!(result.dirty_kind, "geometry");
        assert!(result.dirty_bbox.is_some());
        assert!(!result.dirty_tiles.is_empty(), "修改必须失效 tile");
        assert!(result.job_id.is_none(), "普通原子不产生 job");
    }

    #[test]
    fn duplicate_atom_is_idempotent_and_not_rebroadcast() {
        let mut document = document();
        let atom = drawing_atoms().remove(0);
        let first = document.commit(atom.clone()).unwrap();
        let web = document.subscribe("session:web", PushChannel::WebSocket);
        let second = document.commit(atom).unwrap();
        assert!(second.duplicate);
        assert_eq!(second.seq, first.seq);
        assert_eq!(document.broadcaster().queued(web), 0, "重复提交不广播");
    }

    #[test]
    fn heavy_atoms_create_jobs_and_render_completes_them() {
        let mut document = document();
        for atom in drawing_atoms() {
            document.commit(atom).unwrap();
        }
        let result = document
            .commit(Atom::new(
                AtomKind::Liquify,
                "human:1",
                "session:a",
                json!({"object_id": "obj_1", "region": {"x": 0, "y": 0, "w": 8, "h": 8}}),
            ))
            .unwrap();
        let job_id = result.job_id.expect("重型原子应产生 job");
        let job = document
            .jobs_mut()
            .get(&job_id, yanshi_core::now_ms())
            .unwrap();
        assert_eq!(job.status, JobStatus::Submitted);
        assert_eq!(job.kind, "liquify");

        let completed = document.run_pending_jobs().unwrap();
        assert_eq!(completed, vec![job_id.clone()]);
        let job = document
            .jobs_mut()
            .get(&job_id, yanshi_core::now_ms())
            .unwrap();
        assert_eq!(job.status, JobStatus::Committed);
    }

    #[test]
    fn render_region_stages_png_into_cas_and_updates_watermark() {
        let mut document = document();
        for atom in drawing_atoms() {
            document.commit(atom).unwrap();
        }
        let preview = document
            .render_region(Bbox::new(0.0, 0.0, 16.0, 16.0))
            .unwrap();
        assert_eq!((preview.width, preview.height), (16, 16));
        assert_eq!(preview.mime_type, "image/png");
        assert!(preview.bytes > 0);
        assert!(preview.url.starts_with("yanshi://blob/sha256:"));
        assert!(document.store().exists(&preview.blob_hash));
        let png = document.store().get(&preview.blob_hash).unwrap();
        assert_eq!(
            &png[0..8],
            &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
        );
        assert_eq!(document.render_watermark(), document.head_seq());

        let status = document
            .render_status(&preview_status_atom(&document))
            .unwrap();
        assert!(status.rendered);
    }

    fn preview_status_atom(document: &Document) -> String {
        document.log().head_atom().unwrap().id.clone()
    }

    #[test]
    fn render_status_reports_unrendered_atoms() {
        let mut document = document();
        for atom in drawing_atoms() {
            document.commit(atom).unwrap();
        }
        let head = document.log().head_atom().unwrap().id.clone();
        let status = document.render_status(&head).unwrap();
        assert!(!status.rendered, "提交后未渲染，水位落后");
        assert_eq!(status.rendered_seq, 0);

        document
            .render_region(Bbox::new(0.0, 0.0, 8.0, 8.0))
            .unwrap();
        let status = document.render_status(&head).unwrap();
        assert!(status.rendered);
        assert_eq!(status.rendered_seq, document.head_seq());
        assert!(document.render_status("atom_missing").is_err());
    }

    #[test]
    fn thumbnails_are_staged_and_broadcast() {
        let mut document = document();
        for atom in drawing_atoms() {
            document.commit(atom).unwrap();
        }
        let web = document.subscribe("session:web", PushChannel::WebSocket);
        let thumb = document.thumbnail(ThumbKind::Doc64, None).unwrap();
        assert_eq!((thumb.width, thumb.height), (64, 64));
        assert_eq!(thumb.thumb_kind, Some(ThumbKind::Doc64));
        assert!(document.store().exists(&thumb.blob_hash));
        assert_eq!(
            document.broadcaster().queued(web),
            1,
            "缩略图更新是数据流事件"
        );
    }

    #[test]
    fn declare_head_jumps_evaluation_origin_and_full_invalidates() {
        let mut document = document();
        for atom in drawing_atoms() {
            document.commit(atom).unwrap();
        }
        let layer_atom = document
            .log()
            .atoms()
            .iter()
            .find(|atom| atom.kind == AtomKind::CreateLayer)
            .unwrap()
            .id
            .clone();
        let declare = document.declare_head_atom(
            "human:1",
            "session:a",
            HeadBase::Atom(layer_atom),
            Some("revert_to"),
        );
        let result = document.commit(declare).unwrap();
        assert_eq!(result.dirty_kind, "full");
        assert_eq!(result.dirty_tiles.len(), 1, "64×64 文档只有一个 tile");
        assert_eq!(document.state().eval_origin_seq(), result.seq);
    }

    #[test]
    fn reopen_from_log_reproduces_state() {
        let store = Arc::new(MemoryBlobStore::new());
        let mut document = Document::create(
            store.clone(),
            NewDocument::new("doc_1", 32, 32)
                .with_background(json!({"r": 0, "g": 0, "b": 0, "a": 255})),
            "human:1",
            "session:a",
            DocumentSettings::default(),
        )
        .unwrap();
        for atom in drawing_atoms() {
            document.commit(atom).unwrap();
        }
        let atoms = document.log().atoms().to_vec();
        let mut reopened =
            Document::open(store, "doc_1", atoms, DocumentSettings::default()).unwrap();
        assert_eq!(reopened.head_seq(), document.head_seq());
        assert_eq!(reopened.state(), document.state());
        assert_eq!(reopened.render_watermark(), reopened.head_seq());
        reopened.mark_rendered(reopened.head_seq(), None);
        assert_eq!(reopened.render_watermark(), reopened.head_seq());
    }

    #[test]
    fn tokens_gate_remote_access_but_not_stdio() {
        let mut document = document();
        let (token, evicted) = document.issue_token("human:2", Role::Viewer);
        assert_eq!(evicted, 0, "一枚令牌不该触发淘汰");
        let principal = document
            .authorize(None, TransportKind::Stdio, "local:stdio")
            .unwrap();
        assert_eq!(principal.role, Role::Owner);
        assert!(document.authorize(None, TransportKind::Http, "x").is_err());
        let principal = document
            .authorize(Some(&token), TransportKind::Http, "x")
            .unwrap();
        assert_eq!(principal.actor, "human:2");
        assert!(!principal.role.can_edit());
    }

    #[test]
    fn blob_gc_keeps_history_after_revert() {
        let mut document = document();
        for atom in drawing_atoms() {
            document.commit(atom).unwrap();
        }
        let head_before = document.head_seq();
        let (report, plan) = document
            .collect_garbage(yanshi_core::now_ms() + 30 * 24 * 60 * 60 * 1000)
            .unwrap();
        assert_eq!(report.deleted.len(), 0, "没有孤儿可清理");
        assert_eq!(plan.historical.len(), 0, "当前状态没有历史级 blob");
        assert_eq!(head_before, document.head_seq());
    }

    /// **P2-7**：分块刷新缩略图必须与整幅刷新**逐字节相同** ✓。
    #[test]
    fn document_preview_thumb_banded_matches_whole() {
        fn synthetic_render(width: u32, height: u32) -> RegionRender {
            let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
            for y in 0..height {
                for x in 0..width {
                    let checker = if (x / 3 + y / 3) % 2 == 0 { 0u8 } else { 255u8 };
                    rgba8.extend_from_slice(&[
                        ((x * 7 + y * 13) % 256) as u8 ^ checker,
                        ((x * 3 + y * 11) % 256) as u8,
                        ((x * 5 + y * 17) % 256) as u8 ^ checker,
                        255,
                    ]);
                }
            }
            RegionRender {
                bbox: Bbox::new(0.0, 0.0, width as f64, height as f64),
                width,
                height,
                rgba8,
                buffer: None,
                tiles: Vec::new(),
                stats: RenderStats::default(),
            }
        }

        fn check_case(doc_w: u32, doc_h: u32, region: Bbox, render: &RegionRender) {
            let doc_size = Bbox::new(0.0, 0.0, doc_w as f64, doc_h as f64);
            let mut whole = Thumb::new(ThumbKind::Doc256);
            let blocks = whole.dirty_blocks_for(&region, doc_size);
            let buffer = Buffer::from_f32(
                0,
                0,
                render.width,
                render.height,
                &linear_premul_from_u8x4(&render.rgba8),
            )
            .expect("整幅缓冲尺寸应当匹配");
            whole.update_blocks_from_region(&buffer, region, doc_size, &blocks);
            let mut banded = Thumb::new(ThumbKind::Doc256);
            let blocks = banded.dirty_blocks_for(&region, doc_size);
            Document::refresh_thumb_banded(&mut banded, render, region, doc_size, &blocks)
                .expect("分带刷新应当成功");
            assert_eq!(
                banded.rgba8, whole.rgba8,
                "分带与整幅的缩略图像素必须逐字节相同（{doc_w}×{doc_h}，region {region:?}）"
            );
            assert_eq!(
                banded.stats, whole.stats,
                "分带与整幅的 stats 必须相同（{doc_w}×{doc_h}，region {region:?}）"
            );
        }

        for (w, h) in [(4000, 3200), (2000, 1600), (1999, 1237), (64, 48)] {
            let render = synthetic_render(w, h);
            let region = Bbox::new(0.0, 0.0, w as f64, h as f64);
            check_case(w, h, region, &render);
        }
        let render = synthetic_render(1000, 800);
        let mut partial = render;
        partial.bbox = Bbox::new(500.0, 400.0, 1000.0, 800.0);
        check_case(2000, 1600, partial.bbox, &partial);
    }

    #[test]
    fn revert_and_reapply_use_incremental_fold_without_full_replay() {
        let mut doc = document();
        let mut stroke_atom_id = None;
        for atom in drawing_atoms() {
            if atom.kind == AtomKind::DrawStroke {
                stroke_atom_id = Some(atom.id.clone());
            }
            doc.commit(atom).unwrap();
        }
        let target_id = stroke_atom_id.expect("drawing_atoms should include DrawStroke");
        let (inc_before, reb_before, full_before, replayed_before) = doc.fold_counters();

        let revert = Atom::new(
            AtomKind::Revert,
            "human:1",
            "sess:1",
            json!({ "target": target_id }),
        );
        let revert_res = doc.commit_as(revert, "human:1", true, None).unwrap();
        assert!(!revert_res.duplicate);
        assert!(doc.state().objects.is_empty());

        let reapply = Atom::new(
            AtomKind::Reapply,
            "human:1",
            "sess:1",
            json!({ "target": target_id }),
        );
        let reapply_res = doc.commit_as(reapply, "human:1", true, None).unwrap();
        assert!(!reapply_res.duplicate);
        assert_eq!(doc.state().objects.len(), 1);

        let (inc_after, reb_after, full_after, replayed_after) = doc.fold_counters();
        assert_eq!(
            inc_after,
            inc_before + 2,
            "revert & reapply should fold incrementally"
        );
        assert_eq!(reb_after, reb_before, "no rebase expected");
        assert_eq!(full_after, full_before, "no full fold replay expected");
        assert_eq!(
            replayed_after,
            replayed_before + 2,
            "only the 2 incremental atoms should be accounted"
        );
    }

    #[test]
    fn region_cache_version_tracks_mutations_and_hits() {
        let mut doc = document();
        for atom in drawing_atoms() {
            doc.commit(atom).unwrap();
        }
        let v1 = doc.state_version;
        let full = Bbox::new(
            0.0,
            0.0,
            doc.state().width as f64,
            doc.state().height as f64,
        );
        let _ = doc.render_region_raw(full).unwrap();
        let hits_before = doc.region_cache_stats().hits;
        let _ = doc.render_region_raw(full).unwrap();
        assert_eq!(doc.region_cache_stats().hits, hits_before + 1);

        let obj_id = doc.state().objects.keys().next().unwrap().clone();
        let mv = Atom::new(
            AtomKind::Move,
            "human:1",
            "sess:1",
            json!({ "object_id": obj_id, "delta": { "dx": 12.0, "dy": -5.0 } }),
        );
        doc.commit(mv).unwrap();
        assert!(doc.state_version > v1);
        let v2 = doc.state_version;
        let _ = doc.render_region_raw(full).unwrap();
        assert_eq!(doc.region_cache_stats().hits, hits_before + 1);

        doc.rebuild().unwrap();
        assert!(doc.state_version > v2);
    }

    #[test]
    fn log_since_matches_full_filter_across_boundaries() {
        let mut doc = document();
        for atom in drawing_atoms() {
            doc.commit(atom).unwrap();
        }
        let head = doc.head_seq();
        for since in [0, 1, head.saturating_sub(1), head, head + 5] {
            let fast: Vec<Seq> = doc.log_since(since).into_iter().map(|a| a.seq).collect();
            let full: Vec<Seq> = doc
                .log()
                .iter()
                .filter(|a| a.seq > since)
                .map(|a| a.seq)
                .collect();
            assert_eq!(fast, full, "mismatch for since={since}");
        }
    }

    #[test]
    fn incremental_tile_cache_draw_move_layer_prop_matches_fresh_rebuild() {
        let mut doc = document();
        for atom in drawing_atoms() {
            doc.commit(atom).unwrap();
        }
        let full = Bbox::new(
            0.0,
            0.0,
            doc.state().width as f64,
            doc.state().height as f64,
        );
        let (_w0, _h0, _px0) = doc.render_region_raw(full).unwrap();
        assert!(
            !doc.complete_tiles.is_empty(),
            "warming full canvas should populate complete_tiles"
        );
        let tiles_after_warm = doc.complete_tiles.len();

        let stroke = Atom::new(
            AtomKind::DrawStroke,
            "human:1",
            "sess:1",
            json!({
                "object_id": "stroke_inc_1",
                "layer_id": "layer_1",
                "brush": "round",
                "color": { "r": 20, "g": 120, "b": 220, "a": 255 },
                "size": 10.0,
                "points": [
                    { "x": 40.0, "y": 40.0, "pressure": 1.0 },
                    { "x": 120.0, "y": 80.0, "pressure": 1.0 }
                ]
            }),
        );
        doc.commit_as(stroke, "human:1", true, None).unwrap();
        assert_eq!(
            doc.complete_tiles.len(),
            tiles_after_warm,
            "DrawStroke should update cached tiles without evicting complete_tiles"
        );
        let (w1, h1, inc_px_draw) = doc.render_region_raw(full).unwrap();

        let mv = Atom::new(
            AtomKind::Move,
            "human:1",
            "sess:1",
            json!({ "object_id": "stroke_inc_1", "delta": { "dx": 24.0, "dy": 16.0 } }),
        );
        doc.commit_as(mv, "human:1", true, None).unwrap();
        assert_eq!(
            doc.complete_tiles.len(),
            tiles_after_warm,
            "Move should recomposite cached tiles without evicting complete_tiles"
        );
        let (w2, h2, inc_px_move) = doc.render_region_raw(full).unwrap();

        let set_op = Atom::new(
            AtomKind::SetProperty,
            "human:1",
            "sess:1",
            json!({ "layer_id": "layer_1", "key": "opacity", "value": 0.6 }),
        );
        doc.commit_as(set_op, "human:1", true, None).unwrap();
        assert_eq!(
            doc.complete_tiles.len(),
            tiles_after_warm,
            "layer opacity SetProperty should recomposite without evicting complete_tiles"
        );
        let (w3, h3, inc_px_prop) = doc.render_region_raw(full).unwrap();
        assert_eq!((w1, h1), (w2, h2));
        assert_eq!((w2, h2), (w3, h3));
        assert_ne!(inc_px_draw, inc_px_move);
        assert_ne!(inc_px_move, inc_px_prop);

        doc.rebuild().unwrap();
        assert!(doc.complete_tiles.is_empty());
        let (wf, hf, fresh_px) = doc.render_region_raw(full).unwrap();
        assert_eq!((w3, h3), (wf, hf));
        let max_diff = inc_px_prop
            .iter()
            .zip(fresh_px.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 1,
            "incremental tile-cached render must match fresh rebuild within <= 1 LSB, got {max_diff}"
        );
    }
}
