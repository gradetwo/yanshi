//! 平台无关的 WASM 计算内核（设计文档 13.3 / 6.1「计算内核层单一来源」）。

use std::collections::BTreeSet;

use crate::host_blob::HostBlobStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use yanshi_core::blob::BlobStore;
use yanshi_core::fold::FoldWarning;
use yanshi_core::{
    Atom, AtomLog, Bbox, BlobHash, DocumentState, IncrementalFolder, ObjectType, Seq,
};
use yanshi_render::dirty::{plan_dirty_with_snapshot, DirtyKind, DirtySet, PreviousDirtySnapshot};
use yanshi_render::png::encode_png;
use yanshi_render::render::Renderer;
use yanshi_render::tile::{TileGrid, TileKey};

/// 默认硬内存上限（13.3 举例 500MB；客户端保守取 128MB，浏览器 tab 更安全）。
pub const DEFAULT_MEMORY_LIMIT: usize = 128 * 1024 * 1024;
/// 水位兜底触发比例（13.3：硬上限 90%）。
pub const WATERMARK_RATIO: f64 = 0.9;
/// 水位兜底的目标比例（淘汰到硬上限的 80%）。
pub const WATERMARK_TARGET_RATIO: f64 = 0.8;

/// 内核错误（与 5.7 错误码同名，便于 JS 侧统一处理）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelError {
    /// 错误码（复用 5.7 词表）。
    pub code: String,
    /// 说明。
    pub detail: String,
}

impl KernelError {
    /// 构造。
    pub fn new(code: &str, detail: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            detail: detail.into(),
        }
    }

    /// JSON 形状（`{"ok":false,"error_code":...,"context":{...}}`）。
    pub fn to_json(&self) -> Value {
        json!({
            "ok": false,
            "error_code": self.code,
            "retryable": self.code == "out_of_order",
            "context": {"detail": self.detail},
        })
    }
}

/// 落笔提交的结果：与 [`ApplyReport`] 的脏区部分同形，供调用方只重绘脏区。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommitReport {
    /// 归属的日志序号。
    pub seq: u64,
    /// dirty 类别（`none` / `geometry` / `structure` / `full` ✓）——
    pub dirty_kind: String,
    /// 触发脏区的原因（可观测性 ✓）—— 与 `DirtySet.reason` 逐字相同 ✓。
    pub dirty_reason: String,
    /// 需要重绘的区域。
    pub dirty_bbox: Option<[f64; 4]>,
    /// 被失效并重算的 tile。
    pub dirty_tiles: Vec<TileKey>,
    /// 本地日志 HEAD。
    pub head: u64,
}

/// 单次原子应用的报告（对应服务端 10.1 的 dirty 字段）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplyReport {
    /// 原子 id。
    pub atom_id: String,
    /// 权威 seq。
    pub seq: Seq,
    /// 是否幂等命中（已在本地日志里）。
    pub duplicate: bool,
    /// dirty 类别。
    pub dirty_kind: String,
    /// dirty 包围盒 `[x, y, w, h]`。
    pub dirty_bbox: Option<[f64; 4]>,
    /// 失效的 tile。
    pub dirty_tiles: Vec<TileKey>,
    /// 折叠警告（级联失效等）。
    pub warnings: Vec<FoldWarning>,
    /// 折叠后的 HEAD。
    pub head: Seq,
}

/// 内核统计（14.9 可观测性）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KernelStats {
    /// 已应用原子数。
    pub atoms: u64,
    /// 幂等命中次数。
    pub duplicates: u64,
    /// HEAD seq。
    pub head_seq: Seq,
    /// tile 缓存命中。
    pub cache_hits: u64,
    /// tile 缓存未命中。
    pub cache_misses: u64,
    /// tile 缓存淘汰（含 dirty 失效以外的 LRU/视口淘汰）。
    pub cache_evictions: u64,
    /// 水位兜底自动淘汰的 tile 数（13.3，不依赖 JS 调用）。
    pub auto_evictions: u64,
    /// 当前 tile 占用的字节。
    pub used_bytes: usize,
    /// 硬上限字节。
    pub memory_limit: usize,
    /// 水位比例。
    pub watermark: f64,
    /// 当前缓存 tile 数。
    pub tiles: usize,
    /// 本地 blob 数。
    pub blobs: usize,
}

/// 原生计算结果。
#[derive(Debug, Clone, PartialEq)]
pub struct RenderResult {
    /// 实际渲染区域 `[x, y, w, h]`。
    pub bbox: [f64; 4],
    /// 宽。
    pub width: u32,
    /// 高。
    pub height: u32,
    /// 直通 RGBA8（与 PNG 同源，供 canvas `ImageData` 零拷贝使用）。
    pub rgba8: Vec<u8>,
    /// PNG 字节（与服务端同一编码器 → 可直接比对哈希验证 bit-exact）。
    pub png: Vec<u8>,
    /// 涉及的 tile。
    pub tiles: Vec<TileKey>,
    /// 滤镜邻域扩展。
    pub filter_padding: u32,
    /// 不支持类型的警告。
    pub warnings: Vec<String>,
}

#[cfg(test)]
fn point_segment_distance(px: f64, py: f64, x0: f64, y0: f64, x1: f64, y1: f64) -> f64 {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let length_squared = dx * dx + dy * dy;
    if length_squared <= f64::EPSILON {
        return (((px - x0) * (px - x0)) + ((py - y0) * (py - y0))).sqrt();
    }
    let t = (((px - x0) * dx + (py - y0) * dy) / length_squared).clamp(0.0, 1.0);
    let (cx, cy) = (x0 + t * dx, y0 + t * dy);
    (((px - cx) * (px - cx)) + ((py - cy) * (py - cy))).sqrt()
}

fn union_bbox(a: Option<Bbox>, b: Option<Bbox>) -> Option<Bbox> {
    match (a, b) {
        (Some(a), Some(b)) => {
            let x = a.x.min(b.x);
            let y = a.y.min(b.y);
            let right = (a.x + a.w).max(b.x + b.w);
            let bottom = (a.y + a.h).max(b.y + b.h);
            Some(Bbox::new(x, y, right - x, bottom - y))
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn clamp_to_canvas(region: Bbox, width: u32, height: u32) -> Bbox {
    let x = region.x.max(0.0).min((width as f64 - 1.0).max(0.0));
    let y = region.y.max(0.0).min((height as f64 - 1.0).max(0.0));
    let w = region.w.max(1.0).min(width as f64 - x).max(1.0);
    let h = region.h.max(1.0).min(height as f64 - y).max(1.0);
    Bbox::new(x, y, w, h)
}

fn render_error(error: yanshi_core::YanshiError) -> KernelError {
    if error.code == yanshi_core::ErrorCode::MissingBakedBlob {
        KernelError::new("missing_baked_blob", error.to_string())
    } else {
        KernelError::new("invalid_argument", error.to_string())
    }
}

/// 本地待提交覆盖层的保留对象 id（不进原子日志，13.3 乐观渲染）。
pub const PREVIEW_OBJECT_ID: &str = "__yanshi_preview__";

const MAX_UNDO_TILE_SNAPSHOTS: usize = 16;
const MAX_SNAPSHOT_TILES_PER_STROKE: usize = 8;

struct StrokeTileSnapshot {
    atom_id: String,
    tiles: Vec<(TileKey, Option<yanshi_render::tile::Tile>)>,
}

/// 计算内核实例。
pub struct Kernel {
    doc_id: String,
    log: AtomLog,
    folder: IncrementalFolder,
    state: DocumentState,
    renderer: Renderer,
    /// 宿主侧 blob 存储（bake 二期第 4 项）：字节活在宿主后端里，
    store: HostBlobStore,
    /// **★ 缓存的 GPU 量化器 ✗ ★**（**第 487 轮 ✓；**目标第 6 条 ✓）
    #[cfg(feature = "gpu")]
    gpu_quantizer: Option<yanshi_gpu::Quantizer>,
    viewport: Bbox,
    memory_limit: usize,
    atoms_applied: u64,
    duplicates: u64,
    auto_evictions: u64,
    last_tiles: Vec<TileKey>,
    /// 上一次盖过章的点列（增量盖章的锚点）。
    preview_points: Option<Vec<yanshi_render::brush::StrokePoint>>,
    /// 跨帧采样游标（保证逐段盖章与一次性整段逐点一致）。
    preview_cursor: Option<yanshi_render::geometry::StrokeCursor>,
    /// 当前预览的增量盖章模式（`None` / 顶层直写 `TopDirect` / 多图层分层 `LayerSplit`）。
    preview_mode: yanshi_render::render::IncrementalStampMode,
    preview_pre_tiles: std::collections::HashMap<TileKey, Option<yanshi_render::tile::Tile>>,
    preview_snapshot_overflow: bool,
    undo_tile_snapshots: Vec<StrokeTileSnapshot>,
    redo_tile_snapshots: Vec<StrokeTileSnapshot>,
    /// 当前增量预览绑定的图层 id。
    preview_layer_id: Option<String>,
    /// 当前增量预览绑定的画笔参数。
    preview_brush: Option<yanshi_render::brush::BrushSpec>,
    /// 当前增量预览绑定的橡皮擦参数 `(size, hardness, opacity)`。
    preview_erase_params: Option<(f64, f64, f64)>,
    /// 单调递增的本地文档状态版本号（每次修改 `self.state` 时自增，供 `Renderer::prepare_scene_cached` 命中复用）。
    state_version: u64,
}

impl std::fmt::Debug for Kernel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kernel")
            .field("doc_id", &self.doc_id)
            .field("head_seq", &self.log.head_seq())
            .field("atoms", &self.log.len())
            .field("memory_limit", &self.memory_limit)
            .finish()
    }
}

impl Kernel {
    /// 新建内核。
    pub fn new(
        doc_id: impl Into<String>,
        tile_size: u32,
        width: u32,
        height: u32,
        memory_limit: usize,
    ) -> Result<Self, KernelError> {
        Self::new_with_blob_store(
            doc_id,
            tile_size,
            width,
            height,
            memory_limit,
            HostBlobStore::new(),
        )
    }

    /// 以指定宿主 blob 存储新建内核（测试故障注入与嵌入宿主用；
    pub fn new_with_blob_store(
        doc_id: impl Into<String>,
        tile_size: u32,
        width: u32,
        height: u32,
        memory_limit: usize,
        store: HostBlobStore,
    ) -> Result<Self, KernelError> {
        let grid = TileGrid::new(tile_size, width, height).ok_or_else(|| {
            KernelError::new(
                "invalid_argument",
                format!("tile_size/画布尺寸非法：{tile_size} {width}×{height}"),
            )
        })?;
        let memory_limit = memory_limit.max(tile_size as usize * tile_size as usize * 8);
        Ok(Self {
            doc_id: doc_id.into(),
            log: AtomLog::new(),
            folder: IncrementalFolder::new(),
            state: DocumentState::empty(),
            renderer: Renderer::with_budget(grid, memory_limit),
            store,
            #[cfg(feature = "gpu")]
            gpu_quantizer: None,
            viewport: Bbox::new(0.0, 0.0, width as f64, height as f64),
            memory_limit,
            atoms_applied: 0,
            duplicates: 0,
            auto_evictions: 0,
            last_tiles: Vec::new(),
            preview_points: None,
            preview_cursor: None,
            preview_mode: yanshi_render::render::IncrementalStampMode::None,
            preview_pre_tiles: std::collections::HashMap::new(),
            preview_snapshot_overflow: false,
            undo_tile_snapshots: Vec::new(),
            redo_tile_snapshots: Vec::new(),
            preview_layer_id: None,
            preview_brush: None,
            preview_erase_params: None,
            state_version: 1,
        })
    }

    /// 文档 id。
    pub fn doc_id(&self) -> &str {
        &self.doc_id
    }

    /// HEAD seq。
    pub fn head_seq(&self) -> Seq {
        self.log.head_seq()
    }

    /// 本地状态。
    pub const fn state(&self) -> &DocumentState {
        &self.state
    }

    #[inline]
    fn bump_state_version(&mut self) {
        self.state_version = self.state_version.wrapping_add(1).max(1);
    }

    /// 本地日志。
    pub const fn log(&self) -> &AtomLog {
        &self.log
    }

    /// 硬内存上限。
    pub const fn memory_limit(&self) -> usize {
        self.memory_limit
    }

    /// 设置硬上限；若已超水位会立刻兜底淘汰。
    pub fn set_memory_limit(&mut self, bytes: usize) {
        let one_tile = {
            let grid = self.renderer.grid();
            (grid.tile_size() * grid.tile_size() * 8) as usize
        };
        self.memory_limit = bytes.max(one_tile);
        self.renderer.cache_mut().set_budget(self.memory_limit);
        self.enforce_watermark();
    }

    /// 视口（用于数据流过滤与视口淘汰）。
    pub const fn viewport(&self) -> Bbox {
        self.viewport
    }

    /// 设置视口（JS 侧 `IntersectionObserver` / 视口矩阵驱动）。
    pub fn set_viewport(&mut self, viewport: Bbox) {
        self.viewport = viewport;
    }

    /// 13.3：JS 主动按视口淘汰，返回淘汰的 tile 数。
    pub fn evict_outside_viewport(&mut self, viewport: Bbox) -> usize {
        self.viewport = viewport;
        let evicted = self.renderer.cache_mut().evict_outside_viewport(&viewport);
        if evicted > 0 {
            self.clear_undo_redo_snapshots();
        }
        evicted
    }

    fn clear_undo_redo_snapshots(&mut self) {
        self.undo_tile_snapshots.clear();
        self.redo_tile_snapshots.clear();
    }

    fn push_undo_snapshot(
        &mut self,
        atom_id: String,
        tiles: Vec<(TileKey, Option<yanshi_render::tile::Tile>)>,
    ) {
        self.redo_tile_snapshots.clear();
        if self.undo_tile_snapshots.len() >= MAX_UNDO_TILE_SNAPSHOTS {
            self.undo_tile_snapshots.remove(0);
        }
        self.undo_tile_snapshots
            .push(StrokeTileSnapshot { atom_id, tiles });
    }

    fn capture_preview_pre_tiles(
        &mut self,
        pts: &[yanshi_render::brush::StrokePoint],
        brush: &yanshi_render::brush::BrushSpec,
    ) {
        let margin = brush.size / 2.0 + brush.jitter + 2.0;
        self.capture_preview_pre_tiles_margin(pts, margin);
        if brush.symmetry != yanshi_render::brush::Symmetry::None && !self.preview_snapshot_overflow
        {
            let canvas = (self.state.width, self.state.height);
            let mirrored: Vec<yanshi_render::brush::StrokePoint> = pts
                .iter()
                .map(|p| {
                    let (mx, my) = brush.symmetry.mirror(p.x, p.y, canvas);
                    yanshi_render::brush::StrokePoint {
                        x: mx,
                        y: my,
                        pressure: p.pressure,
                    }
                })
                .collect();
            self.capture_preview_pre_tiles_margin(&mirrored, margin);
        }
    }

    fn symmetry_halves_disjoint(
        pts: &[yanshi_render::brush::StrokePoint],
        brush: &yanshi_render::brush::BrushSpec,
        canvas: (u32, u32),
    ) -> bool {
        if brush.symmetry == yanshi_render::brush::Symmetry::None {
            return true;
        }
        if brush.jitter > 0.0 || pts.is_empty() {
            return false;
        }
        let margin = brush.size / 2.0 + 2.0;
        let mut pmin_x = f64::INFINITY;
        let mut pmin_y = f64::INFINITY;
        let mut pmax_x = f64::NEG_INFINITY;
        let mut pmax_y = f64::NEG_INFINITY;
        let mut mmin_x = f64::INFINITY;
        let mut mmin_y = f64::INFINITY;
        let mut mmax_x = f64::NEG_INFINITY;
        let mut mmax_y = f64::NEG_INFINITY;
        for p in pts {
            pmin_x = pmin_x.min(p.x);
            pmin_y = pmin_y.min(p.y);
            pmax_x = pmax_x.max(p.x);
            pmax_y = pmax_y.max(p.y);
            let (mx, my) = brush.symmetry.mirror(p.x, p.y, canvas);
            mmin_x = mmin_x.min(mx);
            mmin_y = mmin_y.min(my);
            mmax_x = mmax_x.max(mx);
            mmax_y = mmax_y.max(my);
        }
        let p_bb = Bbox::new(
            pmin_x - margin,
            pmin_y - margin,
            (pmax_x - pmin_x) + margin * 2.0,
            (pmax_y - pmin_y) + margin * 2.0,
        );
        let m_bb = Bbox::new(
            mmin_x - margin,
            mmin_y - margin,
            (mmax_x - mmin_x) + margin * 2.0,
            (mmax_y - mmin_y) + margin * 2.0,
        );
        !p_bb.intersects(&m_bb)
    }

    fn capture_preview_pre_tiles_margin(
        &mut self,
        pts: &[yanshi_render::brush::StrokePoint],
        margin: f64,
    ) {
        if self.preview_snapshot_overflow || pts.is_empty() {
            return;
        }
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for p in pts {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
        let bb = Bbox::new(
            min_x - margin,
            min_y - margin,
            (max_x - min_x) + margin * 2.0,
            (max_y - min_y) + margin * 2.0,
        );
        let keys: Vec<TileKey> = self
            .renderer
            .grid()
            .keys_for_bbox(&bb)
            .into_iter()
            .filter(|k| self.renderer.grid().contains(*k))
            .collect();
        for key in keys {
            if self.preview_pre_tiles.contains_key(&key) {
                continue;
            }
            if self.preview_pre_tiles.len() >= MAX_SNAPSHOT_TILES_PER_STROKE {
                self.preview_pre_tiles.clear();
                self.preview_snapshot_overflow = true;
                return;
            }
            let snap = self.renderer.snapshot_single_tile(key);
            self.preview_pre_tiles.insert(key, snap);
        }
    }

    fn reset_preview_incremental_fields(&mut self) {
        self.preview_mode = yanshi_render::render::IncrementalStampMode::None;
        self.preview_layer_id = None;
        self.preview_brush = None;
        self.preview_erase_params = None;
        self.preview_cursor = None;
        self.preview_pre_tiles.clear();
        self.preview_snapshot_overflow = false;
        self.renderer.clear_preview_f32_tiles();
    }

    fn reset_preview_incremental(&mut self) {
        if self.preview_mode == yanshi_render::render::IncrementalStampMode::LayerSplit {
            self.renderer.clear_layer_split_cache();
        }
        self.reset_preview_incremental_fields();
    }

    /// 设置/更新**本地待提交覆盖层**（13.3 乐观渲染）。
    pub fn set_preview_object(&mut self, json: &str) -> Result<Option<Bbox>, KernelError> {
        let value: Value = serde_json::from_str(json).map_err(|error| {
            KernelError::new("invalid_argument", format!("待提交对象解析失败：{error}"))
        })?;
        self.reset_preview_incremental();
        self.preview_points = None;
        self.upsert_preview_value(value, true)
    }

    /// 更新覆盖层状态：直接消费已解析的 `Value`，避免二次 JSON 往返与 `data` 深拷贝。
    fn upsert_preview_value(
        &mut self,
        mut value: Value,
        invalidate: bool,
    ) -> Result<Option<Bbox>, KernelError> {
        let layer_id = value
            .get("layer_id")
            .and_then(Value::as_str)
            .ok_or_else(|| KernelError::new("invalid_argument", "待提交对象缺少 layer_id"))?
            .to_owned();
        let object_type: ObjectType = serde_json::from_value(
            value
                .get_mut("type")
                .map(Value::take)
                .unwrap_or(Value::Null),
        )
        .map_err(|error| {
            KernelError::new("invalid_argument", format!("待提交对象类型非法：{error}"))
        })?;
        let data = value
            .get_mut("data")
            .map(Value::take)
            .unwrap_or(Value::Null);
        let z_index = value
            .get("z_index")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MAX);

        let layer_ok = self
            .state
            .layers
            .get(&layer_id)
            .map(|layer| !layer.is_deleted())
            .unwrap_or(false);
        let layer_id = if layer_ok {
            layer_id
        } else {
            self.state
                .alive_layers()
                .first()
                .map(|layer| layer.id.clone())
                .ok_or_else(|| KernelError::new("precondition_failed", "文档没有存活图层"))?
        };

        let object = yanshi_core::Object {
            seq: u64::MAX, // 预览对象：**画在最上面** ✓
            id: PREVIEW_OBJECT_ID.to_owned(),
            layer_id,
            object_type,
            z_index,
            visible: value
                .get("visible")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            enabled: value
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            locked: false,
            metadata: Value::Null,
            transform: yanshi_core::Transform::IDENTITY,
            style: None,
            versions: Vec::new(),
            current_version: None,
            created_by: "preview".to_owned(),
            deleted_by: None,
            data,
            blobs: Vec::new(),
        };

        let previous = self.remove_preview_bbox();
        let current = yanshi_render::object::object_bbox_in(&self.state, &object);
        self.state
            .objects
            .insert(PREVIEW_OBJECT_ID.to_owned(), object);
        self.bump_state_version();
        let dirty = union_bbox(previous, current);
        if invalidate {
            self.invalidate_bbox(dirty);
        }
        Ok(dirty)
    }

    fn points_match_prefix(
        prefix: &[yanshi_render::brush::StrokePoint],
        full: &[yanshi_render::brush::StrokePoint],
    ) -> bool {
        full.len() >= prefix.len()
            && prefix.iter().zip(full.iter()).all(|(a, b)| {
                (a.x - b.x).abs() < 1e-9
                    && (a.y - b.y).abs() < 1e-9
                    && (a.pressure - b.pressure).abs() < 1e-9
            })
    }

    fn resolve_preview_layer_id(&self, value: &Value) -> Option<String> {
        let requested = value
            .get("layer_id")
            .and_then(Value::as_str)
            .unwrap_or("L1");
        if self
            .state
            .layers
            .get(requested)
            .map(|layer| !layer.is_deleted())
            .unwrap_or(false)
        {
            Some(requested.to_owned())
        } else {
            self.state
                .alive_layers()
                .first()
                .map(|layer| layer.id.clone())
        }
    }

    /// 更新待提交笔迹：符合增量条件时走全精度 f32 子矩形增量盖章（零瓦片淘汰），否则回落整块失效。
    pub fn extend_preview_stroke(&mut self, json: &str) -> Result<Option<Bbox>, KernelError> {
        let value: Value = serde_json::from_str(json).map_err(|error| {
            KernelError::new("invalid_argument", format!("待提交笔迹解析失败：{error}"))
        })?;
        let object_type_str = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("stroke");
        let is_stroke_type = object_type_str == "stroke";
        let visible = value
            .get("visible")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let enabled = value
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let z_index = value
            .get("z_index")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MAX);
        let data = value.get("data").unwrap_or(&Value::Null);
        let is_erase_type = (object_type_str == "retouch"
            && data.get("retouch_type").and_then(Value::as_str) == Some("erase"))
            || object_type_str == "erase";
        let erase_params = if is_erase_type {
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(24.0);
            let hardness = data.get("hardness").and_then(Value::as_f64).unwrap_or(0.6);
            let opacity = data.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
            Some((size, hardness, opacity))
        } else {
            None
        };
        let geom = yanshi_render::brush::StrokeGeometry::from_value(data);
        let brush = yanshi_render::brush::BrushSpec::from_value(data);
        let stroke_eligible = is_stroke_type
            && visible
            && enabled
            && geom
                .as_ref()
                .is_some_and(|g| !g.smooth && !g.points.is_empty())
            && (brush.symmetry == yanshi_render::brush::Symmetry::None || brush.jitter <= 0.0)
            && yanshi_render::brush::StrokeAppearance::from_data_if_active(data).is_none();
        let erase_eligible = is_erase_type
            && visible
            && enabled
            && geom.as_ref().is_some_and(|g| !g.points.is_empty());

        let incoming = geom.map(|g| g.points);
        let previous = self.preview_points.take();
        let resolved_layer = self.resolve_preview_layer_id(&value);

        // Fast path A (erase): monotonic continuation of an active incremental erase preview.
        if erase_eligible
            && self.preview_mode == yanshi_render::render::IncrementalStampMode::LayerSplit
        {
            if let (Some(prev), Some(inc), Some(layer_id), Some((size, hardness, opacity))) =
                (&previous, &incoming, &resolved_layer, erase_params)
            {
                if self.preview_layer_id.as_deref() == Some(layer_id.as_str())
                    && self.preview_erase_params == Some((size, hardness, opacity))
                    && Self::points_match_prefix(prev, inc)
                    && self.preview_cursor.is_some()
                {
                    let bbox = if inc.len() > prev.len() {
                        let tail = &inc[prev.len().saturating_sub(1)..];
                        self.capture_preview_pre_tiles_margin(tail, size.max(1.0) / 2.0 + 2.0);
                        let mut cursor = self.preview_cursor.take().expect("checked");
                        let (stamps_bbox, _tiles) = self
                            .renderer
                            .stamp_preview_erase_tail_split_subrect(
                                &self.state,
                                &self.store,
                                layer_id,
                                tail,
                                size,
                                hardness,
                                opacity,
                                &mut cursor,
                                false,
                                self.state_version,
                            )
                            .map_err(render_error)?;
                        self.preview_cursor = Some(cursor);
                        let prev_ver = self.state_version;
                        let _ = self.upsert_preview_value(value, false)?;
                        self.renderer.advance_incremental_eligibility(
                            prev_ver,
                            self.state_version,
                            layer_id,
                            0,
                        );
                        stamps_bbox
                    } else {
                        None
                    };
                    self.preview_points = incoming;
                    return Ok(bbox);
                }
            }
        }

        // Fast path A (stroke): monotonic continuation of an active incremental preview stroke.
        if stroke_eligible && self.preview_mode != yanshi_render::render::IncrementalStampMode::None
        {
            if let (Some(prev), Some(inc), Some(layer_id)) = (&previous, &incoming, &resolved_layer)
            {
                if self.preview_layer_id.as_deref() == Some(layer_id.as_str())
                    && self.preview_brush.as_ref() == Some(&brush)
                    && Self::points_match_prefix(prev, inc)
                    && self.preview_cursor.is_some()
                {
                    let bbox = if inc.len() > prev.len() {
                        let tail = &inc[prev.len().saturating_sub(1)..];
                        self.capture_preview_pre_tiles(tail, &brush);
                        let mut cursor = self.preview_cursor.take().expect("checked");
                        let (stamps_bbox, _tiles) = match self.preview_mode {
                            yanshi_render::render::IncrementalStampMode::TopDirect => self
                                .renderer
                                .stamp_preview_tail_subrect(
                                    &self.state,
                                    &self.store,
                                    layer_id,
                                    &brush,
                                    tail,
                                    &mut cursor,
                                    self.state_version,
                                )
                                .map_err(render_error)?,
                            yanshi_render::render::IncrementalStampMode::LayerSplit => self
                                .renderer
                                .stamp_preview_tail_split_subrect(
                                    &self.state,
                                    &self.store,
                                    layer_id,
                                    &brush,
                                    tail,
                                    &mut cursor,
                                    self.state_version,
                                )
                                .map_err(render_error)?,
                            yanshi_render::render::IncrementalStampMode::None => unreachable!(),
                        };
                        self.preview_cursor = Some(cursor);
                        let prev_ver = self.state_version;
                        let _ = self.upsert_preview_value(value, false)?;
                        self.renderer.advance_incremental_eligibility(
                            prev_ver,
                            self.state_version,
                            layer_id,
                            0,
                        );
                        stamps_bbox
                    } else {
                        None
                    };
                    self.preview_points = incoming;
                    return Ok(bbox);
                }
            }
        }

        // Fast path B: fresh incremental preview stroke (first frame).
        if stroke_eligible
            && previous.is_none()
            && !self.state.objects.contains_key(PREVIEW_OBJECT_ID)
        {
            if let (Some(inc), Some(layer_id)) = (&incoming, &resolved_layer) {
                let mode = self.renderer.incremental_stamp_mode_for_brush(
                    &self.state,
                    layer_id,
                    z_index,
                    self.state_version,
                    brush.blend_mode == yanshi_render::blend::BlendMode::Normal,
                );
                if mode != yanshi_render::render::IncrementalStampMode::None {
                    self.preview_pre_tiles.clear();
                    self.preview_snapshot_overflow = false;
                    self.capture_preview_pre_tiles(inc, &brush);
                    let mut cursor =
                        yanshi_render::geometry::StrokeCursor::start(brush.spacing_pixels());
                    let (stamps_bbox, _tiles) = match mode {
                        yanshi_render::render::IncrementalStampMode::TopDirect => self
                            .renderer
                            .stamp_preview_tail_subrect(
                                &self.state,
                                &self.store,
                                layer_id,
                                &brush,
                                inc,
                                &mut cursor,
                                self.state_version,
                            )
                            .map_err(render_error)?,
                        yanshi_render::render::IncrementalStampMode::LayerSplit => self
                            .renderer
                            .stamp_preview_tail_split_subrect(
                                &self.state,
                                &self.store,
                                layer_id,
                                &brush,
                                inc,
                                &mut cursor,
                                self.state_version,
                            )
                            .map_err(render_error)?,
                        yanshi_render::render::IncrementalStampMode::None => unreachable!(),
                    };
                    let prev_ver = self.state_version;
                    let fallback_bbox = self.upsert_preview_value(value, false)?;
                    self.renderer.advance_incremental_eligibility(
                        prev_ver,
                        self.state_version,
                        layer_id,
                        0,
                    );
                    self.preview_mode = mode;
                    self.preview_layer_id = Some(layer_id.clone());
                    self.preview_brush = Some(brush);
                    self.preview_erase_params = None;
                    self.preview_cursor = Some(cursor);
                    self.preview_points = incoming;
                    return Ok(stamps_bbox.or(fallback_bbox));
                }
            }
        }

        // Fast path B (erase): fresh incremental erase preview (first frame).
        if erase_eligible
            && previous.is_none()
            && !self.state.objects.contains_key(PREVIEW_OBJECT_ID)
        {
            if let (Some(inc), Some(layer_id), Some((size, hardness, opacity))) =
                (&incoming, &resolved_layer, erase_params)
            {
                let mode = self.renderer.incremental_stamp_mode_for_brush(
                    &self.state,
                    layer_id,
                    z_index,
                    self.state_version,
                    false,
                );
                if mode == yanshi_render::render::IncrementalStampMode::LayerSplit {
                    self.preview_pre_tiles.clear();
                    self.preview_snapshot_overflow = false;
                    self.capture_preview_pre_tiles_margin(inc, size.max(1.0) / 2.0 + 2.0);
                    let spacing = (size.max(1.0) * 0.15).max(1.0);
                    let mut cursor = yanshi_render::geometry::StrokeCursor::start(spacing);
                    let (stamps_bbox, _tiles) = self
                        .renderer
                        .stamp_preview_erase_tail_split_subrect(
                            &self.state,
                            &self.store,
                            layer_id,
                            inc,
                            size,
                            hardness,
                            opacity,
                            &mut cursor,
                            true,
                            self.state_version,
                        )
                        .map_err(render_error)?;
                    let prev_ver = self.state_version;
                    let fallback_bbox = self.upsert_preview_value(value, false)?;
                    self.renderer.advance_incremental_eligibility(
                        prev_ver,
                        self.state_version,
                        layer_id,
                        0,
                    );
                    self.preview_mode = mode;
                    self.preview_layer_id = Some(layer_id.clone());
                    self.preview_brush = None;
                    self.preview_erase_params = Some((size, hardness, opacity));
                    self.preview_cursor = Some(cursor);
                    self.preview_points = incoming;
                    return Ok(stamps_bbox.or(fallback_bbox));
                }
            }
        }

        // Fallback path: invalidate affected tiles cleanly.
        self.reset_preview_incremental();
        let mut bbox = self.upsert_preview_value(value, true)?;
        let is_extension = match (&previous, &incoming) {
            (Some(previous), Some(incoming)) => {
                incoming.len() > previous.len() && Self::points_match_prefix(previous, incoming)
            }
            _ => false,
        };
        if is_extension {
            if let (Some(previous), Some(incoming)) = (&previous, &incoming) {
                let tail = &incoming[previous.len().saturating_sub(1)..];
                let margin = brush.size / 2.0 + brush.jitter + 1.0;
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for point in tail {
                    min_x = min_x.min(point.x);
                    min_y = min_y.min(point.y);
                    max_x = max_x.max(point.x);
                    max_y = max_y.max(point.y);
                }
                if min_x.is_finite() {
                    bbox = Some(Bbox::new(
                        min_x - margin,
                        min_y - margin,
                        (max_x - min_x) + margin * 2.0,
                        (max_y - min_y) + margin * 2.0,
                    ));
                }
            }
        }
        self.preview_points = incoming;
        Ok(bbox)
    }

    /// 落笔提交：若增量预览已把笔触盖章到瓦片上，则直接转正（仅补盖末尾新增点，零瓦片淘汰）；
    /// 否则并入本地日志并按脏区失效重算。
    pub fn commit_preview(&mut self, atom_json: &str) -> Result<CommitReport, KernelError> {
        let mut atom: Atom = serde_json::from_str(atom_json).map_err(|error| {
            KernelError::new("invalid_argument", format!("原子解析失败：{error}"))
        })?;
        let expected = self.log.head_seq() + 1;
        if atom.is_submitted() && atom.seq != expected {
            return Err(KernelError::new(
                "out_of_order",
                format!(
                    "原子 seq={} 与本地 HEAD={expected} 不连续，需要重新同步",
                    atom.seq
                ),
            ));
        }

        let prev_mode = self.preview_mode;
        let was_incremental = prev_mode != yanshi_render::render::IncrementalStampMode::None;
        let prev_points = self.preview_points.take();
        let mut prev_cursor = self.preview_cursor.take();
        let prev_layer = self.preview_layer_id.take();
        let prev_brush = self.preview_brush.take();
        let prev_erase = self.preview_erase_params.take();
        self.preview_mode = yanshi_render::render::IncrementalStampMode::None;

        // Check whether the committed DrawStroke matches our already-stamped incremental preview.
        let mut promoted = false;
        let mut promoted_layer_id: Option<String> = None;
        let mut promoted_z_index: i64 = 0;
        if was_incremental && atom.kind == yanshi_core::AtomKind::DrawStroke {
            let oid = atom.payload.get("object_id").and_then(Value::as_str);
            let lid = atom.payload.get("layer_id").and_then(Value::as_str);
            let is_new_obj = oid.is_some_and(|id| !self.state.objects.contains_key(id));
            let visible = atom
                .payload
                .get("visible")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let enabled = atom
                .payload
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let has_style = atom
                .payload
                .get("style_id")
                .and_then(Value::as_str)
                .is_some();
            let has_transform = atom.payload.get("transform").is_some();
            let z_idx = atom
                .payload
                .get("z_index")
                .and_then(Value::as_u64)
                .map(|z| z as i64)
                .unwrap_or(0);
            let data = atom.payload.get("data").unwrap_or(&atom.payload);
            let geom = yanshi_render::brush::StrokeGeometry::from_value(data);
            let brush = yanshi_render::brush::BrushSpec::from_value(data);
            if is_new_obj
                && visible
                && enabled
                && !has_style
                && !has_transform
                && z_idx >= 0
                && lid == prev_layer.as_deref()
                && prev_brush.as_ref() == Some(&brush)
                && yanshi_render::brush::StrokeAppearance::from_data_if_active(data).is_none()
            {
                if let (Some(prev_pts), Some(g), Some(cursor)) =
                    (prev_points.as_ref(), geom.as_ref(), prev_cursor.as_mut())
                {
                    let canvas = (self.state.width, self.state.height);
                    if !g.smooth
                        && Self::points_match_prefix(prev_pts, &g.points)
                        && Self::symmetry_halves_disjoint(&g.points, &brush, canvas)
                    {
                        if g.points.len() > prev_pts.len() {
                            let tail = &g.points[prev_pts.len().saturating_sub(1)..];
                            self.capture_preview_pre_tiles(tail, &brush);
                            match prev_mode {
                                yanshi_render::render::IncrementalStampMode::TopDirect => {
                                    if let Some(lid_str) = lid {
                                        let _ = self
                                            .renderer
                                            .stamp_preview_tail_subrect(
                                                &self.state,
                                                &self.store,
                                                lid_str,
                                                &brush,
                                                tail,
                                                cursor,
                                                self.state_version,
                                            )
                                            .map_err(render_error)?;
                                    }
                                }
                                yanshi_render::render::IncrementalStampMode::LayerSplit => {
                                    if let Some(lid_str) = lid {
                                        let _ = self
                                            .renderer
                                            .stamp_preview_tail_split_subrect(
                                                &self.state,
                                                &self.store,
                                                lid_str,
                                                &brush,
                                                tail,
                                                cursor,
                                                self.state_version,
                                            )
                                            .map_err(render_error)?;
                                    }
                                }
                                yanshi_render::render::IncrementalStampMode::None => {}
                            }
                        }
                        promoted = true;
                        promoted_layer_id = lid.map(str::to_owned);
                        promoted_z_index = z_idx;
                    }
                }
            }
        } else if was_incremental
            && prev_mode == yanshi_render::render::IncrementalStampMode::LayerSplit
            && atom.kind == yanshi_core::AtomKind::Erase
            && prev_erase.is_some()
        {
            let oid = atom.payload.get("object_id").and_then(Value::as_str);
            let lid = atom.payload.get("layer_id").and_then(Value::as_str);
            let is_new_obj = oid.is_some_and(|id| !self.state.objects.contains_key(id));
            let visible = atom
                .payload
                .get("visible")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let enabled = atom
                .payload
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let has_style = atom
                .payload
                .get("style_id")
                .and_then(Value::as_str)
                .is_some();
            let has_transform = atom.payload.get("transform").is_some();
            let z_idx = atom
                .payload
                .get("z_index")
                .and_then(Value::as_u64)
                .map(|z| z as i64)
                .unwrap_or(0);
            let data = atom.payload.get("data").unwrap_or(&atom.payload);
            let size = data.get("size").and_then(Value::as_f64).unwrap_or(24.0);
            let hardness = data.get("hardness").and_then(Value::as_f64).unwrap_or(0.6);
            let opacity = data.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
            let geom = yanshi_render::brush::StrokeGeometry::from_value(data);
            if is_new_obj
                && visible
                && enabled
                && !has_style
                && !has_transform
                && z_idx >= 0
                && lid == prev_layer.as_deref()
                && prev_erase == Some((size, hardness, opacity))
            {
                if let (Some(prev_pts), Some(g), Some(cursor), Some(lid_str)) = (
                    prev_points.as_ref(),
                    geom.as_ref(),
                    prev_cursor.as_mut(),
                    lid,
                ) {
                    if Self::points_match_prefix(prev_pts, &g.points) {
                        if g.points.len() > prev_pts.len() {
                            let tail = &g.points[prev_pts.len().saturating_sub(1)..];
                            self.capture_preview_pre_tiles_margin(tail, size.max(1.0) / 2.0 + 2.0);
                            let _ = self
                                .renderer
                                .stamp_preview_erase_tail_split_subrect(
                                    &self.state,
                                    &self.store,
                                    lid_str,
                                    tail,
                                    size,
                                    hardness,
                                    opacity,
                                    cursor,
                                    false,
                                    self.state_version,
                                )
                                .map_err(render_error)?;
                        }
                        promoted = true;
                        promoted_layer_id = Some(lid_str.to_owned());
                        promoted_z_index = z_idx;
                    }
                }
            }
        }

        let preview_bbox = self
            .state
            .objects
            .remove(PREVIEW_OBJECT_ID)
            .and_then(|object| yanshi_render::object::object_bbox_in(&self.state, &object));
        let can_restore_pre_tiles = was_incremental
            && !promoted
            && !self.preview_snapshot_overflow
            && !self.preview_pre_tiles.is_empty();
        let preview_snaps =
            if promoted && !self.preview_snapshot_overflow && !self.preview_pre_tiles.is_empty() {
                Some(self.preview_pre_tiles.drain().collect::<Vec<_>>())
            } else if can_restore_pre_tiles {
                let snaps = self.preview_pre_tiles.drain().collect::<Vec<_>>();
                self.renderer.restore_tile_snapshot(snaps);
                None
            } else {
                self.preview_pre_tiles.clear();
                None
            };
        self.preview_snapshot_overflow = false;
        self.renderer.clear_preview_f32_tiles();
        if was_incremental && !promoted && !can_restore_pre_tiles {
            // Preview stamped into tiles and snapshot overflowed: evict preview tiles & split cache.
            self.renderer.clear_layer_split_cache();
            self.invalidate_bbox(preview_bbox);
        }

        let new_object_id = if can_restore_pre_tiles {
            atom.payload
                .get("object_id")
                .and_then(Value::as_str)
                .filter(|id| !self.state.objects.contains_key(*id))
                .map(str::to_owned)
        } else {
            None
        };
        let applied_id = atom.id.clone();
        let need_prev = yanshi_core::fold::atom_needs_previous_state(atom.kind);
        atom.seq = 0;
        let previous = if need_prev {
            PreviousDirtySnapshot::capture(&self.state, &self.log, &atom)
        } else {
            PreviousDirtySnapshot::None
        };
        let outcome = self
            .log
            .append(atom)
            .map_err(|error| KernelError::new("precondition_failed", error.to_string()))?;
        let seq = outcome.seq();
        let applied = self.log.get(&applied_id).cloned();
        let prev_version = self.state_version;
        let base = std::mem::replace(&mut self.state, DocumentState::empty());
        let folded = match applied.as_ref() {
            Some(applied) => match self.folder.fold_append_with_log(&self.log, base, applied) {
                yanshi_core::FoldAppend::Applied(folded) => folded,
                yanshi_core::FoldAppend::NotApplicable(mut base) => self
                    .folder
                    .fold_from(&self.log, &mut base, self.log.head_seq())
                    .map_err(|error| KernelError::new("precondition_failed", error.to_string()))?,
            },
            None => {
                let mut base = base;
                self.folder
                    .fold_from(&self.log, &mut base, self.log.head_seq())
                    .map_err(|error| KernelError::new("precondition_failed", error.to_string()))?
            }
        };
        self.state = folded.state;
        self.bump_state_version();
        self.atoms_applied += 1;

        let dirty = match applied.as_ref() {
            Some(applied) => plan_dirty_with_snapshot(&self.state, &previous, &self.log, applied),
            None => DirtySet::none(),
        };
        let tiles = if promoted && dirty.kind == DirtyKind::Geometry {
            if let Some(lid) = promoted_layer_id.as_deref() {
                self.renderer.advance_incremental_eligibility(
                    prev_version,
                    self.state_version,
                    lid,
                    promoted_z_index,
                );
            }
            if let Some(snaps) = preview_snaps {
                self.push_undo_snapshot(applied_id.clone(), snaps);
            } else {
                self.clear_undo_redo_snapshots();
            }
            yanshi_render::dirty::invalidated_tiles(self.renderer.grid(), &self.state, &dirty)
        } else if can_restore_pre_tiles && dirty.kind == DirtyKind::Geometry {
            if let Some(oid) = new_object_id.as_deref() {
                if let Some(mut touched) =
                    self.try_stamp_new_object_incrementally(oid, &applied_id, prev_version, &dirty)?
                {
                    if let Some(pbb) = preview_bbox {
                        for key in self.renderer.grid().keys_for_bbox(&pbb) {
                            if self.renderer.grid().contains(key) && !touched.contains(&key) {
                                touched.push(key);
                            }
                        }
                    }
                    touched
                } else {
                    self.clear_undo_redo_snapshots();
                    self.renderer.apply_dirty(&self.state, &dirty)
                }
            } else {
                self.clear_undo_redo_snapshots();
                self.renderer.apply_dirty(&self.state, &dirty)
            }
        } else {
            self.clear_undo_redo_snapshots();
            self.renderer.apply_dirty(&self.state, &dirty)
        };
        self.last_tiles = tiles.clone();
        self.enforce_watermark();
        Ok(CommitReport {
            seq,
            dirty_kind: dirty.kind.as_str().to_owned(),
            dirty_reason: dirty.reason.clone(),
            dirty_bbox: dirty.bbox.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
            dirty_tiles: tiles,
            head: self.log.head_seq(),
        })
    }

    /// 清除本地待提交覆盖层（落笔提交或取消笔触后调用），返回需要重绘的区域。
    /// 若此前走的是增量预览且预快照未溢出，则原地恢复预览前瓦片快照（零瓦片淘汰）。
    pub fn clear_preview(&mut self) -> Option<Bbox> {
        self.preview_points = None;
        let can_restore = self.preview_mode != yanshi_render::render::IncrementalStampMode::None
            && !self.preview_snapshot_overflow
            && !self.preview_pre_tiles.is_empty();
        if can_restore {
            let snaps = self.preview_pre_tiles.drain().collect::<Vec<_>>();
            // `restore_tile_snapshot` surgically invalidates only the restored preview tiles
            // from `layer_split_cache` / `layer_stack_split_cache`, preserving untouched tiles.
            self.reset_preview_incremental_fields();
            self.renderer.restore_tile_snapshot(snaps);
            return self.remove_preview_bbox();
        }
        self.reset_preview_incremental();
        let bbox = self.remove_preview_bbox();
        self.invalidate_bbox(bbox);
        bbox
    }

    /// 当前是否存在待提交覆盖层。
    pub fn has_preview(&self) -> bool {
        self.state.objects.contains_key(PREVIEW_OBJECT_ID)
    }

    fn remove_preview_bbox(&mut self) -> Option<Bbox> {
        self.bump_state_version();
        self.state
            .objects
            .remove(PREVIEW_OBJECT_ID)
            .and_then(|object| yanshi_render::object::object_bbox_in(&self.state, &object))
    }

    /// 将刚提交到 `self.state` 的单个新建对象（笔触/对称笔触/平滑笔触/擦除/形状/路径/文本/栅格补丁/变换笔触）
    /// 以紧致子矩形零淘汰盖章到已缓存瓦片上，并压入 O(1) 撤销瓦片快照；不适用时返回 `Ok(None)`。
    fn try_stamp_new_object_incrementally(
        &mut self,
        oid: &str,
        applied_id: &str,
        prev_version: u64,
        dirty: &DirtySet,
    ) -> Result<Option<Vec<TileKey>>, KernelError> {
        let Some(obj) = self.state.objects.get(oid) else {
            return Ok(None);
        };
        if !obj.visible || !obj.enabled || obj.deleted_by.is_some() || obj.style.is_some() {
            return Ok(None);
        }
        let layer_id = obj.layer_id.clone();
        let z_index = obj.z_index;
        if obj.object_type == ObjectType::Stroke
            && obj.transform == yanshi_core::Transform::IDENTITY
        {
            if let Some(geom) = yanshi_render::brush::StrokeGeometry::from_value(&obj.data) {
                let brush = yanshi_render::brush::BrushSpec::from_value(&obj.data);
                let appearance =
                    yanshi_render::brush::StrokeAppearance::from_data_if_active(&obj.data);
                let can_top_direct_brush = brush.blend_mode
                    == yanshi_render::blend::BlendMode::Normal
                    && !appearance.as_ref().is_some_and(|a| a.paint.mixing > 0.0);
                let mode = self.renderer.incremental_stamp_mode_for_brush(
                    &self.state,
                    &layer_id,
                    z_index,
                    prev_version,
                    can_top_direct_brush,
                );
                if mode != yanshi_render::render::IncrementalStampMode::None {
                    let snap_keys =
                        self.renderer
                            .stroke_tile_keys(&brush, &geom, appearance.as_ref());
                    let pre_snap = if snap_keys.len() <= MAX_SNAPSHOT_TILES_PER_STROKE {
                        Some(self.renderer.snapshot_cached_tiles(&snap_keys))
                    } else {
                        None
                    };
                    let touched = match mode {
                        yanshi_render::render::IncrementalStampMode::TopDirect => {
                            self.renderer.stamp_stroke_into_cached_tiles_subrect(
                                &layer_id,
                                &brush,
                                &geom,
                                appearance.as_ref(),
                            )
                        }
                        yanshi_render::render::IncrementalStampMode::LayerSplit => self
                            .renderer
                            .stamp_stroke_into_cached_tiles_split_subrect(
                                &self.state,
                                &self.store,
                                &layer_id,
                                oid,
                                &brush,
                                &geom,
                                appearance.as_ref(),
                                self.state_version,
                            )
                            .map_err(render_error)?,
                        yanshi_render::render::IncrementalStampMode::None => unreachable!(),
                    };
                    self.renderer.advance_incremental_eligibility(
                        prev_version,
                        self.state_version,
                        &layer_id,
                        z_index,
                    );
                    if let Some(snaps) = pre_snap {
                        self.push_undo_snapshot(applied_id.to_owned(), snaps);
                    } else {
                        self.clear_undo_redo_snapshots();
                    }
                    return Ok(Some(touched));
                }
            }
        } else if obj.object_type == ObjectType::Retouch
            && obj.data.get("retouch_type").and_then(Value::as_str) == Some("erase")
            && obj.transform == yanshi_core::Transform::IDENTITY
        {
            let points: Vec<(f64, f64, f64)> = obj
                .data
                .get("points")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|pt| {
                            let pair = pt.as_array()?;
                            let x = pair.first()?.as_f64()?;
                            let y = pair.get(1)?.as_f64()?;
                            let p = pair.get(2).and_then(Value::as_f64).unwrap_or(1.0);
                            Some((x, y, p))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !points.is_empty() {
                let size = obj.data.get("size").and_then(Value::as_f64).unwrap_or(24.0);
                let hardness = obj
                    .data
                    .get("hardness")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.6);
                let opacity = obj
                    .data
                    .get("opacity")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0);
                let mode = self.renderer.incremental_stamp_mode_for_brush(
                    &self.state,
                    &layer_id,
                    z_index,
                    prev_version,
                    false,
                );
                if mode == yanshi_render::render::IncrementalStampMode::LayerSplit {
                    let snap_keys = yanshi_render::dirty::invalidated_tiles(
                        self.renderer.grid(),
                        &self.state,
                        dirty,
                    );
                    let pre_snap = if snap_keys.len() <= MAX_SNAPSHOT_TILES_PER_STROKE {
                        Some(self.renderer.snapshot_cached_tiles(&snap_keys))
                    } else {
                        None
                    };
                    let touched = self
                        .renderer
                        .erase_stroke_into_cached_tiles_split_subrect(
                            &self.state,
                            &self.store,
                            &layer_id,
                            oid,
                            &points,
                            size,
                            hardness,
                            opacity,
                            self.state_version,
                        )
                        .map_err(render_error)?;
                    self.renderer.advance_incremental_eligibility(
                        prev_version,
                        self.state_version,
                        &layer_id,
                        z_index,
                    );
                    if let Some(snaps) = pre_snap {
                        self.push_undo_snapshot(applied_id.to_owned(), snaps);
                    } else {
                        self.clear_undo_redo_snapshots();
                    }
                    return Ok(Some(touched));
                }
            }
        } else if (matches!(
            obj.object_type,
            ObjectType::Shape | ObjectType::Path | ObjectType::Text | ObjectType::RasterPatch
        ) || (obj.object_type == ObjectType::Stroke
            && obj.transform != yanshi_core::Transform::IDENTITY
            && yanshi_render::brush::BrushSpec::from_value(&obj.data).symmetry
                == yanshi_render::brush::Symmetry::None))
            && obj
                .data
                .get("geometry")
                .and_then(|g| g.get("feather"))
                .or_else(|| obj.data.get("feather"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                <= 0.0
        {
            if let Some(dirty_bbox) = dirty.bbox {
                let mode = self.renderer.incremental_stamp_mode_for_brush(
                    &self.state,
                    &layer_id,
                    z_index,
                    prev_version,
                    false,
                );
                if mode == yanshi_render::render::IncrementalStampMode::LayerSplit {
                    let padded = Bbox::new(
                        dirty_bbox.x - 2.0,
                        dirty_bbox.y - 2.0,
                        dirty_bbox.w + 4.0,
                        dirty_bbox.h + 4.0,
                    );
                    let snap_keys: Vec<TileKey> = self
                        .renderer
                        .grid()
                        .keys_for_bbox(&padded)
                        .into_iter()
                        .filter(|k| self.renderer.grid().contains(*k))
                        .collect();
                    let pre_snap = if snap_keys.len() <= MAX_SNAPSHOT_TILES_PER_STROKE {
                        Some(self.renderer.snapshot_cached_tiles(&snap_keys))
                    } else {
                        None
                    };
                    let touched = self
                        .renderer
                        .render_new_object_into_cached_tiles_split_subrect(
                            &self.state,
                            &self.store,
                            &layer_id,
                            oid,
                            dirty_bbox,
                            self.state_version,
                        )
                        .map_err(render_error)?;
                    self.renderer.advance_incremental_eligibility(
                        prev_version,
                        self.state_version,
                        &layer_id,
                        z_index,
                    );
                    if let Some(snaps) = pre_snap {
                        self.push_undo_snapshot(applied_id.to_owned(), snaps);
                    } else {
                        self.clear_undo_redo_snapshots();
                    }
                    return Ok(Some(touched));
                }
            }
        }
        Ok(None)
    }

    fn invalidate_bbox(&mut self, bbox: Option<Bbox>) {
        let Some(bbox) = bbox else { return };
        let keys = self.renderer.grid().keys_for_bbox(&bbox);
        let _ = self.renderer.invalidate_tiles(&keys);
    }

    /// 写入宿主 blob（设计 6.3：blob 先行），返回 CAS 哈希。
    pub fn blob_put(&mut self, bytes: &[u8]) -> Result<String, KernelError> {
        self.store
            .put(bytes)
            .map(|hash| hash.to_string())
            .map_err(|error| KernelError::new("resource_exhausted", error.to_string()))
    }

    /// 读取宿主 blob。
    pub fn blob_get(&mut self, hash: &str) -> Result<Vec<u8>, KernelError> {
        let hash: BlobHash = hash
            .parse()
            .map_err(|_| KernelError::new("invalid_argument", format!("非法 blob 哈希 {hash}")))?;
        if !self.store.exists(&hash) {
            return Err(KernelError::new(
                "reference_not_found",
                format!("本地缺少 blob {hash}（需先 blob_put）"),
            ));
        }
        self.store
            .get(&hash)
            .map_err(|error| KernelError::new(error.code.as_str(), error.to_string()))
    }

    /// 宿主 store 里是否存在该 blob（非法哈希字符串返回 `false`）。
    pub fn blob_exists(&self, hash: &str) -> bool {
        hash.parse::<BlobHash>()
            .map(|parsed| self.store.exists(&parsed))
            .unwrap_or(false)
    }

    /// 宿主 blob 后端名（见 [`HostBlobStore::backend_name`]）。
    pub fn blob_store_backend_name(&self) -> &'static str {
        self.store.backend_name()
    }

    /// view 模式批量装载（13.1：从日志一次性折叠）。
    pub fn load_atoms_json(&mut self, json_array: &str) -> Result<Value, KernelError> {
        let atoms: Vec<Atom> = serde_json::from_str(json_array).map_err(|error| {
            KernelError::new("invalid_argument", format!("原子数组解析失败：{error}"))
        })?;
        self.log = AtomLog::with_atoms(atoms)
            .map_err(|error| KernelError::new("invalid_argument", error.to_string()))?;
        let mut empty = DocumentState::empty();
        let folded = self
            .folder
            .fold_from(&self.log, &mut empty, self.log.head_seq())
            .map_err(|error| KernelError::new("precondition_failed", error.to_string()))?;
        self.state = folded.state;
        self.bump_state_version();
        self.renderer.cache_mut().clear();
        self.atoms_applied = self.log.len() as u64;
        Ok(json!({
            "ok": true,
            "head_seq": self.log.head_seq(),
            "atoms": self.log.len(),
            "eval_origin_seq": self.state.eval_origin_seq(),
            "warnings": folded.warnings,
        }))
    }

    /// 应用一个原子（本地乐观渲染路径：拿到就画，不等服务端）。
    pub fn apply_atom_json(&mut self, json: &str) -> Result<Value, KernelError> {
        let atom: Atom = serde_json::from_str(json).map_err(|error| {
            KernelError::new("invalid_argument", format!("原子解析失败：{error}"))
        })?;
        let report = self.apply_atom(atom)?;
        Ok(json!({"ok": true, "report": report}))
    }

    /// 见 [`Kernel::apply_atom_json`]。
    pub fn apply_atom(&mut self, atom: Atom) -> Result<ApplyReport, KernelError> {
        let expected = self.log.head_seq() + 1;
        if atom.is_submitted() && atom.seq != expected {
            if self.log.get(&atom.id).is_some() {
                self.duplicates += 1;
                let existing = self.log.get(&atom.id).expect("刚判定存在");
                return Ok(ApplyReport {
                    atom_id: atom.id.clone(),
                    seq: existing.seq,
                    duplicate: true,
                    dirty_kind: DirtyKind::None.as_str().to_owned(),
                    dirty_bbox: None,
                    dirty_tiles: Vec::new(),
                    warnings: Vec::new(),
                    head: self.log.head_seq(),
                });
            }
            return Err(KernelError::new(
                "out_of_order",
                format!(
                    "原子 seq={} 与本地 HEAD={expected} 不连续，需要重新同步",
                    atom.seq
                ),
            ));
        }

        let new_incremental_object_id = if matches!(
            atom.kind,
            yanshi_core::AtomKind::DrawStroke
                | yanshi_core::AtomKind::Erase
                | yanshi_core::AtomKind::DrawShape
                | yanshi_core::AtomKind::DrawText
                | yanshi_core::AtomKind::Fill
                | yanshi_core::AtomKind::ImportImage
                | yanshi_core::AtomKind::CreateObject
        ) && !self.has_preview()
        {
            atom.payload
                .get("object_id")
                .and_then(Value::as_str)
                .filter(|oid| !self.state.objects.contains_key(*oid))
                .map(str::to_owned)
        } else {
            None
        };
        let prev_reorder_order: Option<(String, Vec<String>)> = if !self.has_preview() {
            let reorder_src = if atom.kind == yanshi_core::AtomKind::ReorderObjects {
                Some(&atom)
            } else if matches!(
                atom.kind,
                yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
            ) {
                atom.target_atom()
                    .and_then(|tid| self.log.get(tid))
                    .filter(|t| t.kind == yanshi_core::AtomKind::ReorderObjects)
            } else {
                None
            };
            reorder_src.and_then(|ra| {
                let arr = ra.payload.get("order")?.as_array()?;
                let mut layer_id: Option<String> = None;
                for v in arr {
                    let oid = v.as_str()?;
                    let obj = self.state.objects.get(oid)?;
                    if obj.deleted_by.is_some() {
                        continue;
                    }
                    match &layer_id {
                        None => layer_id = Some(obj.layer_id.clone()),
                        Some(lid) if lid != &obj.layer_id => return None,
                        _ => {}
                    }
                }
                let lid = layer_id?;
                let mut objs: Vec<(&str, i64, u64)> = self
                    .state
                    .objects
                    .values()
                    .filter(|o| o.deleted_by.is_none() && o.layer_id == lid)
                    .map(|o| (o.id.as_str(), o.z_index, o.seq))
                    .collect();
                objs.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)).then(a.0.cmp(b.0)));
                Some((
                    lid,
                    objs.into_iter().map(|(id, _, _)| id.to_owned()).collect(),
                ))
            })
        } else {
            None
        };
        let prev_empty_create_layer: Option<String> =
            if !self.has_preview() {
                let create_src = if atom.kind == yanshi_core::AtomKind::CreateLayer {
                    Some(&atom)
                } else if matches!(
                    atom.kind,
                    yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
                ) {
                    atom.target_atom()
                        .and_then(|tid| self.log.get(tid))
                        .filter(|t| t.kind == yanshi_core::AtomKind::CreateLayer)
                } else {
                    None
                };
                create_src.and_then(|ca| {
                    let lid = ca.layer_id()?;
                    let has_refs =
                        self.state
                            .objects
                            .values()
                            .any(|o| o.deleted_by.is_none() && o.layer_id == lid)
                            || self.state.layers.values().any(|l| {
                                l.deleted_by.is_none() && l.parent_id.as_deref() == Some(lid)
                            });
                    if has_refs {
                        None
                    } else {
                        Some(lid.to_owned())
                    }
                })
            } else {
                None
            };
        let prev_supersede_layer: Option<(String, String)> = if !self.has_preview() {
            let sup_src = if atom.kind == yanshi_core::AtomKind::Supersede {
                Some(&atom)
            } else if matches!(
                atom.kind,
                yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
            ) {
                atom.target_atom()
                    .and_then(|tid| self.log.get(tid))
                    .filter(|t| t.kind == yanshi_core::AtomKind::Supersede)
            } else {
                None
            };
            sup_src.and_then(|sa| {
                let oid = sa.object_id()?;
                let obj = self.state.objects.get(oid)?;
                Some((oid.to_owned(), obj.layer_id.clone()))
            })
        } else {
            None
        };
        let prev_cross_layer_move: Option<(String, String)> = if !self.has_preview() {
            let move_src = if atom.kind == yanshi_core::AtomKind::SetProperty
                && atom.payload.get("object_id").is_some()
                && atom.payload.get("key").and_then(Value::as_str) == Some("layer_id")
            {
                Some(&atom)
            } else if matches!(
                atom.kind,
                yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
            ) {
                atom.target_atom()
                    .and_then(|tid| self.log.get(tid))
                    .filter(|t| {
                        t.kind == yanshi_core::AtomKind::SetProperty
                            && t.payload.get("object_id").is_some()
                            && t.payload.get("key").and_then(Value::as_str) == Some("layer_id")
                    })
            } else {
                None
            };
            move_src.and_then(|ma| {
                let oid = ma.object_id()?;
                let obj = self.state.objects.get(oid)?;
                if obj.deleted_by.is_some() {
                    return None;
                }
                Some((oid.to_owned(), obj.layer_id.clone()))
            })
        } else {
            None
        };
        let prev_selection_meta: Option<(String, String, Option<String>)> = if !self.has_preview() {
            let sel_src = if matches!(
                atom.kind,
                yanshi_core::AtomKind::CreateSelection
                    | yanshi_core::AtomKind::UpdateSelection
                    | yanshi_core::AtomKind::UpdateMask
            ) || (atom.kind == yanshi_core::AtomKind::Tombstone
                && atom
                    .payload
                    .get("selection_id")
                    .and_then(Value::as_str)
                    .is_some())
            {
                Some(&atom)
            } else if matches!(
                atom.kind,
                yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
            ) {
                atom.target_atom()
                    .and_then(|tid| self.log.get(tid))
                    .filter(|t| {
                        matches!(
                            t.kind,
                            yanshi_core::AtomKind::CreateSelection
                                | yanshi_core::AtomKind::UpdateSelection
                                | yanshi_core::AtomKind::UpdateMask
                        ) || (t.kind == yanshi_core::AtomKind::Tombstone
                            && t.payload
                                .get("selection_id")
                                .and_then(Value::as_str)
                                .is_some())
                    })
            } else {
                None
            };
            sel_src.and_then(|sa| {
                let sid = sa
                    .payload
                    .get("selection_id")
                    .or_else(|| sa.payload.get("mask_id"))
                    .and_then(Value::as_str)?;
                let sel = self.state.selections.get(sid)?;
                Some((
                    sid.to_owned(),
                    sel.created_by.clone(),
                    sel.linked_layer.clone(),
                ))
            })
        } else {
            None
        };
        let prev_mask_patch_count: Option<(String, usize)> = if !self.has_preview() {
            let mask_src = if atom.kind == yanshi_core::AtomKind::UpdateMask {
                Some(&atom)
            } else if matches!(
                atom.kind,
                yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
            ) {
                atom.target_atom()
                    .and_then(|tid| self.log.get(tid))
                    .filter(|t| t.kind == yanshi_core::AtomKind::UpdateMask)
            } else {
                None
            };
            mask_src.and_then(|ma| {
                let mid = ma.payload.get("mask_id").and_then(Value::as_str)?;
                let mask = self.state.masks.get(mid)?;
                Some((mid.to_owned(), mask.patches.len()))
            })
        } else {
            None
        };
        let prev_version = self.state_version;
        let need_prev = yanshi_core::fold::atom_needs_previous_state(atom.kind);
        let previous = if need_prev {
            PreviousDirtySnapshot::capture(&self.state, &self.log, &atom)
        } else {
            PreviousDirtySnapshot::None
        };
        let outcome = self
            .log
            .append(atom)
            .map_err(|error| KernelError::new("precondition_failed", error.to_string()))?;
        let seq = outcome.seq();
        let duplicate = !matches!(outcome, yanshi_core::AppendOutcome::Appended { .. });
        let applied = self
            .log
            .by_seq(seq)
            .cloned()
            .ok_or_else(|| KernelError::new("internal", "原子未进入本地日志"))?;

        let warnings = if duplicate {
            Vec::new()
        } else {
            if self.preview_mode != yanshi_render::render::IncrementalStampMode::None {
                self.reset_preview_incremental();
            }
            let base = std::mem::replace(&mut self.state, DocumentState::empty());
            let folded = match self.folder.fold_append_with_log(&self.log, base, &applied) {
                yanshi_core::FoldAppend::Applied(folded) => folded,
                yanshi_core::FoldAppend::NotApplicable(mut base) => self
                    .folder
                    .fold_from(&self.log, &mut base, self.log.head_seq())
                    .map_err(|error| KernelError::new("precondition_failed", error.to_string()))?,
            };
            self.state = folded.state;
            self.bump_state_version();
            folded.warnings
        };

        let dirty = plan_dirty_with_snapshot(&self.state, &previous, &self.log, &applied);
        let mut stamped_incrementally = false;
        let mut incremental_tiles: Option<Vec<TileKey>> = None;
        if !duplicate && dirty.kind == DirtyKind::Geometry {
            if let Some(ref oid) = new_incremental_object_id {
                if let Some(touched) =
                    self.try_stamp_new_object_incrementally(oid, &applied.id, prev_version, &dirty)?
                {
                    incremental_tiles = Some(touched);
                    stamped_incrementally = true;
                }
            }
        }
        let mut handled_undo_redo = false;
        if !duplicate && !stamped_incrementally && !self.has_preview() {
            if applied.kind == yanshi_core::AtomKind::Revert {
                let target = applied.target_atom();
                if self
                    .undo_tile_snapshots
                    .last()
                    .is_some_and(|top| Some(top.atom_id.as_str()) == target)
                {
                    let snap = self.undo_tile_snapshots.pop().expect("checked");
                    let keys: Vec<TileKey> = snap.tiles.iter().map(|(k, _)| *k).collect();
                    let post_tiles = self.renderer.snapshot_cached_tiles(&keys);
                    self.redo_tile_snapshots.push(StrokeTileSnapshot {
                        atom_id: snap.atom_id,
                        tiles: post_tiles,
                    });
                    self.renderer.restore_tile_snapshot(snap.tiles);
                    stamped_incrementally = true;
                    handled_undo_redo = true;
                }
            } else if applied.kind == yanshi_core::AtomKind::Reapply {
                let target = applied.target_atom();
                if self
                    .redo_tile_snapshots
                    .last()
                    .is_some_and(|top| Some(top.atom_id.as_str()) == target)
                {
                    let snap = self.redo_tile_snapshots.pop().expect("checked");
                    let keys: Vec<TileKey> = snap.tiles.iter().map(|(k, _)| *k).collect();
                    let pre_tiles = self.renderer.snapshot_cached_tiles(&keys);
                    self.undo_tile_snapshots.push(StrokeTileSnapshot {
                        atom_id: snap.atom_id,
                        tiles: pre_tiles,
                    });
                    self.renderer.restore_tile_snapshot(snap.tiles);
                    stamped_incrementally = true;
                    handled_undo_redo = true;
                }
            }
            if !stamped_incrementally {
                let is_non_visual_target = |t: &Atom| -> bool {
                    match t.kind {
                        yanshi_core::AtomKind::SetAnchor
                        | yanshi_core::AtomKind::DeleteAnchor
                        | yanshi_core::AtomKind::CreateCheckpoint
                        | yanshi_core::AtomKind::Checkpoint
                        | yanshi_core::AtomKind::Tag
                        | yanshi_core::AtomKind::Comment
                        | yanshi_core::AtomKind::Suggest
                        | yanshi_core::AtomKind::AcceptSuggestion
                        | yanshi_core::AtomKind::RejectSuggestion => true,
                        yanshi_core::AtomKind::CreateStyle => t
                            .payload
                            .get("style_id")
                            .and_then(Value::as_str)
                            .is_some_and(|sid| {
                                self.state.style.as_deref() != Some(sid)
                                    && !self.state.layers.values().any(|l| {
                                        l.deleted_by.is_none() && l.style.as_deref() == Some(sid)
                                    })
                                    && !self.state.objects.values().any(|o| {
                                        o.deleted_by.is_none() && o.style.as_deref() == Some(sid)
                                    })
                            }),
                        yanshi_core::AtomKind::Tombstone => t
                            .payload
                            .get("style_id")
                            .and_then(Value::as_str)
                            .is_some_and(|sid| {
                                self.state.style.as_deref() != Some(sid)
                                    && !self.state.layers.values().any(|l| {
                                        l.deleted_by.is_none() && l.style.as_deref() == Some(sid)
                                    })
                                    && !self.state.objects.values().any(|o| {
                                        o.deleted_by.is_none() && o.style.as_deref() == Some(sid)
                                    })
                            }),
                        _ => false,
                    }
                };
                let is_non_visual_noop = if matches!(
                    applied.kind,
                    yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
                ) {
                    applied
                        .target_atom()
                        .and_then(|tid| self.log.get(tid))
                        .is_some_and(is_non_visual_target)
                } else {
                    is_non_visual_target(&applied)
                };
                if is_non_visual_noop {
                    self.renderer
                        .advance_incremental_eligibility_version(prev_version, self.state_version);
                    incremental_tiles = Some(Vec::new());
                    stamped_incrementally = true;
                    handled_undo_redo = true;
                }
            }
            if !stamped_incrementally {
                let prop_source = if applied.kind == yanshi_core::AtomKind::SetProperty {
                    Some(&applied)
                } else if matches!(
                    applied.kind,
                    yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
                ) {
                    applied
                        .target_atom()
                        .and_then(|tid| self.log.get(tid))
                        .filter(|t| t.kind == yanshi_core::AtomKind::SetProperty)
                } else {
                    None
                };
                if let Some(prop_atom) = prop_source {
                    let key = prop_atom.payload.get("key").and_then(Value::as_str);
                    if prop_atom.payload.get("object_id").is_none() {
                        let layer_id = prop_atom.payload.get("layer_id").and_then(Value::as_str);
                        match (layer_id, key) {
                            (Some(_), Some(k))
                                if !matches!(
                                    k,
                                    "visible"
                                        | "clipping_mask"
                                        | "opacity"
                                        | "blend_mode"
                                        | "z_index"
                                        | "parent_id"
                                        | "mask_id"
                                        | "type"
                                ) =>
                            {
                                self.renderer.advance_incremental_eligibility_version(
                                    prev_version,
                                    self.state_version,
                                );
                                incremental_tiles = Some(Vec::new());
                                stamped_incrementally = true;
                                handled_undo_redo = true;
                            }
                            (Some(lid), Some("mask_id")) => {
                                let layer_bbox = dirty.bbox.unwrap_or_else(|| {
                                    Bbox::new(
                                        0.0,
                                        0.0,
                                        self.state.width as f64,
                                        self.state.height as f64,
                                    )
                                });
                                let padded = Bbox::new(
                                    (layer_bbox.x - 1.0).max(0.0),
                                    (layer_bbox.y - 1.0).max(0.0),
                                    layer_bbox.w + 2.0,
                                    layer_bbox.h + 2.0,
                                );
                                if self
                                    .renderer
                                    .recomposite_cached_tiles_for_layer_mask(
                                        &self.state,
                                        &self.store,
                                        lid,
                                        padded,
                                        prev_version,
                                        self.state_version,
                                        false,
                                    )
                                    .map_err(render_error)?
                                {
                                    self.clear_undo_redo_snapshots();
                                    stamped_incrementally = true;
                                }
                            }
                            (Some(_), Some("z_index" | "clipping_mask" | "parent_id")) => {
                                if self
                                    .renderer
                                    .recomposite_cached_tiles_for_layer_stack(
                                        &self.state,
                                        &self.store,
                                        prev_version,
                                        self.state_version,
                                        true,
                                    )
                                    .map_err(render_error)?
                                {
                                    self.clear_undo_redo_snapshots();
                                    stamped_incrementally = true;
                                }
                            }
                            (Some(lid), Some("opacity" | "blend_mode" | "visible")) => {
                                let mut recomposited =
                                    if self.renderer.has_layer_stack_split_cache()
                                        && !self.renderer.layer_split_cache_matches(lid)
                                    {
                                        self.renderer
                                            .recomposite_cached_tiles_for_layer_stack(
                                                &self.state,
                                                &self.store,
                                                prev_version,
                                                self.state_version,
                                                true,
                                            )
                                            .map_err(render_error)?
                                    } else {
                                        self.renderer
                                            .recomposite_cached_tiles_for_layer_property(
                                                &self.state,
                                                &self.store,
                                                lid,
                                                prev_version,
                                                self.state_version,
                                            )
                                            .map_err(render_error)?
                                    };
                                if !recomposited {
                                    recomposited = self
                                        .renderer
                                        .recomposite_cached_tiles_for_layer_stack(
                                            &self.state,
                                            &self.store,
                                            prev_version,
                                            self.state_version,
                                            true,
                                        )
                                        .map_err(render_error)?;
                                }
                                if recomposited {
                                    self.clear_undo_redo_snapshots();
                                    stamped_incrementally = true;
                                }
                            }
                            _ => {}
                        }
                    } else if let Some(oid) =
                        prop_atom.payload.get("object_id").and_then(Value::as_str)
                    {
                        if key == Some("locked") {
                            self.renderer.advance_incremental_eligibility_version(
                                prev_version,
                                self.state_version,
                            );
                            incremental_tiles = Some(Vec::new());
                            stamped_incrementally = true;
                            handled_undo_redo = true;
                        } else if key == Some("layer_id") {
                            if let Some((ref poid, ref old_lid)) = prev_cross_layer_move {
                                if poid == oid {
                                    if let Some(obj) = self.state.objects.get(oid) {
                                        if obj.deleted_by.is_none() {
                                            let new_lid = obj.layer_id.clone();
                                            if *old_lid == new_lid {
                                                self.renderer
                                                    .advance_incremental_eligibility_version(
                                                        prev_version,
                                                        self.state_version,
                                                    );
                                                incremental_tiles = Some(Vec::new());
                                                stamped_incrementally = true;
                                                handled_undo_redo = true;
                                            } else if let Some(b) =
                                                yanshi_render::object::object_bbox_in(
                                                    &self.state,
                                                    obj,
                                                )
                                            {
                                                let padded = Bbox::new(
                                                    (b.x - 2.0).max(0.0),
                                                    (b.y - 2.0).max(0.0),
                                                    b.w + 4.0,
                                                    b.h + 4.0,
                                                );
                                                if self
                                                    .renderer
                                                    .recomposite_cached_tiles_for_cross_layer_move(
                                                        &self.state,
                                                        &self.store,
                                                        old_lid,
                                                        &new_lid,
                                                        padded,
                                                        prev_version,
                                                        self.state_version,
                                                    )
                                                    .map_err(render_error)?
                                                {
                                                    self.clear_undo_redo_snapshots();
                                                    stamped_incrementally = true;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else if key == Some("z_index") {
                            if let Some(obj) = self.state.objects.get(oid) {
                                if obj.deleted_by.is_none() {
                                    let lid = obj.layer_id.clone();
                                    if let Some(b) =
                                        yanshi_render::object::object_bbox_in(&self.state, obj)
                                    {
                                        let padded = Bbox::new(
                                            (b.x - 1.0).max(0.0),
                                            (b.y - 1.0).max(0.0),
                                            b.w + 2.0,
                                            b.h + 2.0,
                                        );
                                        if self
                                            .renderer
                                            .recomposite_cached_tiles_for_layer_reorder_objects(
                                                &self.state,
                                                &self.store,
                                                &lid,
                                                padded,
                                                prev_version,
                                                self.state_version,
                                            )
                                            .map_err(render_error)?
                                        {
                                            self.clear_undo_redo_snapshots();
                                            stamped_incrementally = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !stamped_incrementally {
                if let Some(ref lid) = prev_empty_create_layer {
                    let still_empty =
                        !self
                            .state
                            .objects
                            .values()
                            .any(|o| o.deleted_by.is_none() && o.layer_id == *lid)
                            && !self.state.layers.values().any(|l| {
                                l.deleted_by.is_none() && l.parent_id.as_deref() == Some(lid)
                            });
                    let simple_layer = self.state.layers.get(lid).is_none_or(|l| {
                        l.mask_id.is_none()
                            && l.style.is_none()
                            && l.transform == yanshi_core::Transform::IDENTITY
                    });
                    if still_empty && simple_layer {
                        self.renderer.advance_incremental_eligibility_version(
                            prev_version,
                            self.state_version,
                        );
                        incremental_tiles = Some(Vec::new());
                        stamped_incrementally = true;
                        handled_undo_redo = true;
                    }
                }
            }
            if !stamped_incrementally {
                let is_sel_or_mask_target = |a: &Atom| -> bool {
                    matches!(
                        a.kind,
                        yanshi_core::AtomKind::CreateSelection
                            | yanshi_core::AtomKind::UpdateSelection
                            | yanshi_core::AtomKind::CreateMask
                            | yanshi_core::AtomKind::UpdateMask
                            | yanshi_core::AtomKind::DeleteMask
                    ) || (a.kind == yanshi_core::AtomKind::Tombstone
                        && (a
                            .payload
                            .get("selection_id")
                            .and_then(Value::as_str)
                            .is_some()
                            || a.payload.get("mask_id").and_then(Value::as_str).is_some()))
                };
                let sm_source = if is_sel_or_mask_target(&applied) {
                    Some(&applied)
                } else if matches!(
                    applied.kind,
                    yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
                ) {
                    applied
                        .target_atom()
                        .and_then(|tid| self.log.get(tid))
                        .filter(|t| is_sel_or_mask_target(t))
                } else {
                    None
                };
                if let Some(sm_atom) = sm_source {
                    let is_selection_atom = matches!(
                        sm_atom.kind,
                        yanshi_core::AtomKind::CreateSelection
                            | yanshi_core::AtomKind::UpdateSelection
                    ) || (sm_atom.kind == yanshi_core::AtomKind::Tombstone
                        && sm_atom
                            .payload
                            .get("selection_id")
                            .and_then(Value::as_str)
                            .is_some())
                        || (sm_atom.kind == yanshi_core::AtomKind::UpdateMask
                            && sm_atom
                                .payload
                                .get("mask_id")
                                .and_then(Value::as_str)
                                .is_some_and(|mid| {
                                    self.state.selections.contains_key(mid)
                                        || prev_selection_meta
                                            .as_ref()
                                            .is_some_and(|(sid, _, _)| sid == mid)
                                }));
                    if is_selection_atom {
                        let sid = sm_atom
                            .payload
                            .get("selection_id")
                            .or_else(|| sm_atom.payload.get("mask_id"))
                            .and_then(Value::as_str);
                        let meta = sid.and_then(|id| {
                            self.state
                                .selections
                                .get(id)
                                .map(|s| (s.created_by.as_str(), s.linked_layer.as_deref()))
                                .or_else(|| {
                                    prev_selection_meta
                                        .as_ref()
                                        .filter(|(pid, _, _)| pid == id)
                                        .map(|(_, cb, ll)| (cb.as_str(), ll.as_deref()))
                                })
                        });
                        if let Some((created_by, linked_layer)) = meta {
                            let affects_any_object = self.state.objects.values().any(|o| {
                                o.deleted_by.is_none()
                                    && created_by < o.created_by.as_str()
                                    && linked_layer.is_none_or(|ll| o.layer_id == ll)
                            });
                            if !affects_any_object {
                                self.renderer.advance_incremental_eligibility_version(
                                    prev_version,
                                    self.state_version,
                                );
                                incremental_tiles = Some(Vec::new());
                                stamped_incrementally = true;
                                handled_undo_redo = true;
                            }
                        }
                    } else if let Some(mid) = sm_atom.payload.get("mask_id").and_then(Value::as_str)
                    {
                        let host_layers: Vec<String> = self
                            .state
                            .layers
                            .values()
                            .filter(|l| l.deleted_by.is_none() && l.mask_id.as_deref() == Some(mid))
                            .map(|l| l.id.clone())
                            .collect();
                        if host_layers.is_empty() {
                            self.renderer.advance_incremental_eligibility_version(
                                prev_version,
                                self.state_version,
                            );
                            incremental_tiles = Some(Vec::new());
                            stamped_incrementally = true;
                            handled_undo_redo = true;
                        } else if host_layers.len() == 1 {
                            let full_bbox = Bbox::new(
                                0.0,
                                0.0,
                                self.state.width as f64,
                                self.state.height as f64,
                            );
                            let target_bbox = if sm_atom.kind == yanshi_core::AtomKind::UpdateMask {
                                let is_replace_all = sm_atom
                                    .payload
                                    .get("patch")
                                    .and_then(|p| p.get("op"))
                                    .and_then(Value::as_str)
                                    == Some("replace_all");
                                let both_have_patches = prev_mask_patch_count
                                    .as_ref()
                                    .is_some_and(|(pmid, cnt)| pmid == mid && *cnt > 0)
                                    && self
                                        .state
                                        .masks
                                        .get(mid)
                                        .is_some_and(|m| !m.patches.is_empty());
                                if !is_replace_all && both_have_patches {
                                    sm_atom
                                        .payload
                                        .get("patch")
                                        .and_then(|p| p.get("bbox"))
                                        .and_then(Value::as_array)
                                        .filter(|arr| arr.len() == 4)
                                        .and_then(|arr| {
                                            let x = arr[0].as_f64()?;
                                            let y = arr[1].as_f64()?;
                                            let w = arr[2].as_f64()?;
                                            let h = arr[3].as_f64()?;
                                            Some(Bbox::new(
                                                (x - 1.0).max(0.0),
                                                (y - 1.0).max(0.0),
                                                w + 2.0,
                                                h + 2.0,
                                            ))
                                        })
                                        .unwrap_or(full_bbox)
                                } else {
                                    full_bbox
                                }
                            } else {
                                full_bbox
                            };
                            if self
                                .renderer
                                .recomposite_cached_tiles_for_layer_mask(
                                    &self.state,
                                    &self.store,
                                    &host_layers[0],
                                    target_bbox,
                                    prev_version,
                                    self.state_version,
                                    sm_atom.kind == yanshi_core::AtomKind::UpdateMask,
                                )
                                .map_err(render_error)?
                            {
                                self.clear_undo_redo_snapshots();
                                stamped_incrementally = true;
                            }
                        }
                    }
                }
            }
            if !stamped_incrementally {
                let is_layer_stack_target = |a: &Atom| -> bool {
                    match a.kind {
                        yanshi_core::AtomKind::SetBackground
                        | yanshi_core::AtomKind::ReorderLayers => true,
                        yanshi_core::AtomKind::Tombstone => {
                            a.payload.get("object_id").is_none()
                                && a.payload.get("layer_id").and_then(Value::as_str).is_some()
                        }
                        _ => false,
                    }
                };
                let stack_source = if is_layer_stack_target(&applied) {
                    Some(&applied)
                } else if matches!(
                    applied.kind,
                    yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
                ) {
                    applied
                        .target_atom()
                        .and_then(|tid| self.log.get(tid))
                        .filter(|t| is_layer_stack_target(t))
                } else {
                    None
                };
                if let Some(stack_atom) = stack_source {
                    let allow_prev_elig = !(applied.kind == yanshi_core::AtomKind::Revert
                        && stack_atom.kind == yanshi_core::AtomKind::Tombstone);
                    if self
                        .renderer
                        .recomposite_cached_tiles_for_layer_stack(
                            &self.state,
                            &self.store,
                            prev_version,
                            self.state_version,
                            allow_prev_elig,
                        )
                        .map_err(render_error)?
                    {
                        self.clear_undo_redo_snapshots();
                        stamped_incrementally = true;
                    }
                }
            }
            if !stamped_incrementally {
                if let Some((lid, old_order)) = prev_reorder_order {
                    let mut new_objs: Vec<(&str, i64, u64)> = self
                        .state
                        .objects
                        .values()
                        .filter(|o| o.deleted_by.is_none() && o.layer_id == lid)
                        .map(|o| (o.id.as_str(), o.z_index, o.seq))
                        .collect();
                    new_objs.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)).then(a.0.cmp(b.0)));
                    let new_order: Vec<&str> = new_objs.into_iter().map(|(id, _, _)| id).collect();

                    if old_order.len() == new_order.len()
                        && old_order
                            .iter()
                            .map(String::as_str)
                            .eq(new_order.iter().copied())
                    {
                        stamped_incrementally = true;
                    } else {
                        let moved_ids: Vec<&str> = if old_order.len() == new_order.len() {
                            let l = old_order
                                .iter()
                                .zip(new_order.iter())
                                .position(|(a, b)| a.as_str() != *b)
                                .unwrap_or(0);
                            let r = old_order
                                .iter()
                                .zip(new_order.iter())
                                .rposition(|(a, b)| a.as_str() != *b)
                                .unwrap_or(old_order.len().saturating_sub(1));
                            let cand_a = old_order[l].as_str();
                            let cand_b = new_order[l];
                            let single_a = old_order
                                .iter()
                                .map(String::as_str)
                                .filter(|&id| id != cand_a)
                                .eq(new_order.iter().copied().filter(|&id| id != cand_a));
                            let single_b = old_order
                                .iter()
                                .map(String::as_str)
                                .filter(|&id| id != cand_b)
                                .eq(new_order.iter().copied().filter(|&id| id != cand_b));
                            if single_a {
                                vec![cand_a]
                            } else if single_b {
                                vec![cand_b]
                            } else {
                                let mut set: BTreeSet<&str> = BTreeSet::new();
                                for id in &old_order[l..=r] {
                                    set.insert(id.as_str());
                                }
                                for &id in &new_order[l..=r] {
                                    set.insert(id);
                                }
                                set.into_iter().collect()
                            }
                        } else {
                            new_order.clone()
                        };

                        let mut tight_bbox: Option<Bbox> = None;
                        let mut any_missing_bbox = false;
                        for oid in moved_ids {
                            if let Some(obj) = self.state.objects.get(oid) {
                                if let Some(b) =
                                    yanshi_render::object::object_bbox_in(&self.state, obj)
                                {
                                    tight_bbox = union_bbox(tight_bbox, Some(b));
                                } else {
                                    any_missing_bbox = true;
                                    break;
                                }
                            }
                        }
                        let final_bbox = if any_missing_bbox {
                            Bbox::new(0.0, 0.0, self.state.width as f64, self.state.height as f64)
                        } else if let Some(b) = tight_bbox {
                            Bbox::new(
                                (b.x - 1.0).max(0.0),
                                (b.y - 1.0).max(0.0),
                                b.w + 2.0,
                                b.h + 2.0,
                            )
                        } else {
                            Bbox::new(0.0, 0.0, 0.0, 0.0)
                        };

                        if final_bbox.w <= 0.0 || final_bbox.h <= 0.0 {
                            stamped_incrementally = true;
                        } else if self
                            .renderer
                            .recomposite_cached_tiles_for_layer_reorder_objects(
                                &self.state,
                                &self.store,
                                &lid,
                                final_bbox,
                                prev_version,
                                self.state_version,
                            )
                            .map_err(render_error)?
                        {
                            self.clear_undo_redo_snapshots();
                            stamped_incrementally = true;
                        }
                    }
                }
            }
            if !stamped_incrementally
                && matches!(dirty.kind, DirtyKind::Geometry | DirtyKind::Structure)
            {
                let is_object_drag_target = |a: &Atom| -> bool {
                    match a.kind {
                        yanshi_core::AtomKind::Move | yanshi_core::AtomKind::Transform => true,
                        yanshi_core::AtomKind::Supersede => {
                            a.payload.get("object_id").and_then(Value::as_str).is_some()
                                && a.payload.get("z_index").is_none()
                        }
                        yanshi_core::AtomKind::Tombstone => {
                            a.payload.get("object_id").and_then(Value::as_str).is_some()
                        }
                        yanshi_core::AtomKind::SetProperty => {
                            a.payload.get("object_id").and_then(Value::as_str).is_some()
                                && !matches!(
                                    a.payload.get("key").and_then(Value::as_str),
                                    Some(
                                        "layer_id"
                                            | "z_index"
                                            | "type"
                                            | "style_id"
                                            | "mask_id"
                                            | "master_ref"
                                            | "group_transform"
                                            | "sync_policy"
                                            | "locked"
                                    )
                                )
                        }
                        _ => false,
                    }
                };
                let drag_source = if is_object_drag_target(&applied) {
                    Some(&applied)
                } else if matches!(
                    applied.kind,
                    yanshi_core::AtomKind::Revert | yanshi_core::AtomKind::Reapply
                ) {
                    applied
                        .target_atom()
                        .and_then(|tid| self.log.get(tid))
                        .filter(|t| is_object_drag_target(t))
                } else {
                    None
                };
                if let (Some(drag_atom), Some(dirty_bbox)) = (drag_source, dirty.bbox) {
                    if let Some(oid) = drag_atom.payload.get("object_id").and_then(Value::as_str) {
                        if let Some(obj) = self.state.objects.get(oid) {
                            let same_layer = if drag_atom.kind == yanshi_core::AtomKind::Supersede {
                                prev_supersede_layer.as_ref().is_some_and(|(poid, plid)| {
                                    poid == oid && *plid == obj.layer_id
                                })
                            } else {
                                true
                            };
                            if same_layer {
                                let lid = obj.layer_id.clone();
                                let tight_bbox =
                                    if matches!(drag_atom.kind, yanshi_core::AtomKind::Tombstone)
                                        || (drag_atom.kind == yanshi_core::AtomKind::SetProperty
                                            && matches!(
                                                drag_atom
                                                    .payload
                                                    .get("key")
                                                    .and_then(Value::as_str),
                                                Some("visible" | "enabled")
                                            ))
                                    {
                                        yanshi_render::object::object_bbox_in(&self.state, obj)
                                            .unwrap_or(dirty_bbox)
                                    } else {
                                        dirty_bbox
                                    };
                                let mut ok = self
                                    .renderer
                                    .recomposite_cached_tiles_for_object_drag(
                                        &self.state,
                                        &self.store,
                                        &lid,
                                        oid,
                                        tight_bbox,
                                        prev_version,
                                        self.state_version,
                                    )
                                    .map_err(render_error)?;
                                if !ok {
                                    let padded = Bbox::new(
                                        (tight_bbox.x - 2.0).max(0.0),
                                        (tight_bbox.y - 2.0).max(0.0),
                                        tight_bbox.w + 4.0,
                                        tight_bbox.h + 4.0,
                                    );
                                    ok = self
                                        .renderer
                                        .recomposite_cached_tiles_for_layer_reorder_objects(
                                            &self.state,
                                            &self.store,
                                            &lid,
                                            padded,
                                            prev_version,
                                            self.state_version,
                                        )
                                        .map_err(render_error)?;
                                }
                                if ok {
                                    self.clear_undo_redo_snapshots();
                                    stamped_incrementally = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        if !duplicate && !stamped_incrementally && !handled_undo_redo {
            self.clear_undo_redo_snapshots();
        }
        let tiles = if stamped_incrementally {
            incremental_tiles.unwrap_or_else(|| {
                yanshi_render::dirty::invalidated_tiles(self.renderer.grid(), &self.state, &dirty)
            })
        } else {
            self.renderer.apply_dirty(&self.state, &dirty)
        };
        self.last_tiles = tiles.clone();
        self.atoms_applied += 1;
        if duplicate {
            self.duplicates += 1;
        }

        self.enforce_watermark();

        Ok(ApplyReport {
            atom_id: applied.id.clone(),
            seq,
            duplicate,
            dirty_kind: dirty.kind.as_str().to_owned(),
            dirty_bbox: dirty.bbox.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
            dirty_tiles: tiles,
            warnings,
            head: self.log.head_seq(),
        })
    }

    /// **E2：一段原子一次折叠**（timelapse 段重放；交互落笔仍走逐原子的 [`Self::apply_atom`]）。
    pub fn apply_segment(&mut self, atoms: Vec<Atom>) -> Result<ApplyReport, KernelError> {
        if atoms.is_empty() {
            return Ok(ApplyReport {
                atom_id: String::new(),
                seq: self.log.head_seq(),
                duplicate: false,
                dirty_kind: DirtyKind::None.as_str().to_owned(),
                dirty_bbox: None,
                dirty_tiles: Vec::new(),
                warnings: Vec::new(),
                head: self.log.head_seq(),
            });
        }
        self.clear_undo_redo_snapshots();
        if yanshi_core::fold::segment_needs_atomic_path(&atoms) {
            return self.apply_segment_atom_by_atom(atoms);
        }
        let mut expected = self.log.head_seq() + 1;
        for atom in &atoms {
            if self.log.get(&atom.id).is_some() {
                continue;
            }
            if atom.is_submitted() && atom.seq != expected {
                return Err(KernelError::new(
                    "out_of_order",
                    format!(
                        "原子 seq={} 与本地 HEAD={expected} 不连续，需要重新同步",
                        atom.seq
                    ),
                ));
            }
            expected += 1;
        }
        if !self.renderer.cache().is_empty() && atoms.len() <= 64 {
            let report = self.apply_segment_atom_by_atom(atoms)?;
            self.clear_undo_redo_snapshots();
            return Ok(report);
        }
        let need_prev = atoms
            .iter()
            .any(|atom| yanshi_core::fold::atom_needs_previous_state(atom.kind));
        let mut appended: Vec<Atom> = Vec::with_capacity(atoms.len());
        let mut duplicates = 0u64;
        for atom in atoms {
            match self.log.append(atom) {
                Ok(yanshi_core::AppendOutcome::Appended { seq }) => {
                    let stored = self
                        .log
                        .by_seq(seq)
                        .cloned()
                        .ok_or_else(|| KernelError::new("internal", "原子未进入本地日志"))?;
                    appended.push(stored);
                }
                Ok(yanshi_core::AppendOutcome::Duplicate { .. }) => {
                    duplicates += 1;
                }
                Err(error) => {
                    return Err(KernelError::new("precondition_failed", error.to_string()));
                }
            }
        }
        let snapshots: Vec<PreviousDirtySnapshot> = if need_prev && !appended.is_empty() {
            appended
                .iter()
                .map(|atom| {
                    if yanshi_core::fold::atom_needs_previous_state(atom.kind) {
                        PreviousDirtySnapshot::capture(&self.state, &self.log, atom)
                    } else {
                        PreviousDirtySnapshot::None
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let warnings = if appended.is_empty() {
            Vec::new()
        } else {
            let mut base = std::mem::replace(&mut self.state, DocumentState::empty());
            let folded = match self
                .folder
                .fold_from(&self.log, &mut base, self.log.head_seq())
            {
                Ok(folded) => folded,
                Err(error) => {
                    self.state = base;
                    return Err(KernelError::new("precondition_failed", error.to_string()));
                }
            };
            self.state = folded.state;
            self.bump_state_version();
            folded.warnings
        };
        let mut tile_set: BTreeSet<TileKey> = BTreeSet::new();
        let mut bbox: Option<Bbox> = None;
        let mut kind = DirtyKind::None;
        let empty_snap = PreviousDirtySnapshot::None;
        for (idx, atom) in appended.iter().enumerate() {
            let snap = snapshots.get(idx).unwrap_or(&empty_snap);
            let dirty = plan_dirty_with_snapshot(&self.state, snap, &self.log, atom);
            for tile in self.renderer.apply_dirty(&self.state, &dirty) {
                tile_set.insert(tile);
            }
            bbox = union_bbox(bbox, dirty.bbox);
            kind = match (kind, dirty.kind) {
                (DirtyKind::Full, _) | (_, DirtyKind::Full) => DirtyKind::Full,
                (DirtyKind::Structure, _) | (_, DirtyKind::Structure) => DirtyKind::Structure,
                (DirtyKind::Geometry, _) | (_, DirtyKind::Geometry) => DirtyKind::Geometry,
                _ => DirtyKind::None,
            };
        }
        let tiles: Vec<TileKey> = tile_set.into_iter().collect();
        self.last_tiles = tiles.clone();
        self.atoms_applied += appended.len() as u64;
        if duplicates > 0 {
            self.duplicates += duplicates;
        }
        self.enforce_watermark();
        let (last_seq, last_id) = appended
            .last()
            .map(|atom| (atom.seq, atom.id.clone()))
            .unwrap_or((self.log.head_seq(), String::new()));
        Ok(ApplyReport {
            atom_id: last_id,
            seq: last_seq,
            duplicate: appended.is_empty(),
            dirty_kind: kind.as_str().to_owned(),
            dirty_bbox: bbox.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]),
            dirty_tiles: tiles,
            warnings,
            head: self.log.head_seq(),
        })
    }

    /// `apply_segment` 的逐原子回退：段内含结构类原子／`declare_head` 时用。
    fn apply_segment_atom_by_atom(&mut self, atoms: Vec<Atom>) -> Result<ApplyReport, KernelError> {
        let mut tiles: Vec<TileKey> = Vec::new();
        let mut bbox: Option<Bbox> = None;
        let mut kind = DirtyKind::None;
        let mut last_report: Option<ApplyReport> = None;
        for atom in atoms {
            let report = self.apply_atom(atom)?;
            for tile in &report.dirty_tiles {
                if !tiles.contains(tile) {
                    tiles.push(*tile);
                }
            }
            bbox = match (bbox, report.dirty_bbox) {
                (Some(a), Some([x, y, w, h])) => Some(a.union(&Bbox::new(x, y, w, h))),
                (Some(a), None) => Some(a),
                (None, Some([x, y, w, h])) => Some(Bbox::new(x, y, w, h)),
                (None, None) => None,
            };
            kind = match (kind, report.dirty_kind.as_str()) {
                (DirtyKind::Full, _) | (_, "full") => DirtyKind::Full,
                (DirtyKind::Structure, _) | (_, "structure") => DirtyKind::Structure,
                (DirtyKind::Geometry, _) | (_, "geometry") => DirtyKind::Geometry,
                _ => DirtyKind::None,
            };
            last_report = Some(report);
        }
        let mut report =
            last_report.ok_or_else(|| KernelError::new("internal", "空段不应走到逐原子回退"))?;
        report.dirty_tiles = tiles.clone();
        report.dirty_bbox = bbox.map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h]);
        report.dirty_kind = kind.as_str().to_owned();
        self.last_tiles = tiles;
        Ok(report)
    }

    /// **E2 仪器**：折叠器计数（增量／续折／全量／重放原子数），供 timelapse
    pub fn fold_counters(&self) -> (usize, usize, usize, usize) {
        (
            self.folder.incremental_steps(),
            self.folder.rebase_steps(),
            self.folder.full_steps(),
            self.folder.replayed_atoms(),
        )
    }

    /// 渲染区域（乐观渲染 / 校正渲染都用它）。
    #[cfg(feature = "gpu")]
    pub async fn render_region_rgba_async(&mut self, region: Bbox) -> Result<Vec<u8>, KernelError> {
        let rendered = self
            .renderer
            .render_region(&self.state, &self.store, region)
            .map_err(render_error)?;
        if self.gpu_quantizer.is_none() {
            let lut = yanshi_render::color::srgb_encode_table();
            self.gpu_quantizer = yanshi_gpu::Quantizer::new_async(&lut[..]).await.ok();
        }
        let gpu_pair = (self.gpu_quantizer.as_ref(), rendered.buffer.as_ref());
        if let (Some(quantizer), Some(buffer)) = gpu_pair {
            let width = buffer.width() as usize;
            let height = buffer.height() as usize;
            let count = width * height;
            let background = self
                .renderer
                .options()
                .background
                .or_else(|| yanshi_render::render::parse_background(&self.state.background));
            let bg_linear = background.map(yanshi_render::color::background_linear_premul);
            if let Ok(out) = quantizer
                .quantize_async(buffer.as_f32(), count, bg_linear)
                .await
            {
                let mut want = vec![0u8; count * 4];
                yanshi_render::rows::encode_quantized_rows(
                    buffer.as_f32(),
                    &mut want,
                    0,
                    height,
                    width,
                    bg_linear,
                );
                if want == out {
                    return Ok(out);
                }
            }
        }
        Ok(rendered.rgba8)
    }

    /// **直绘**：用 `Renderer::render_region` 的 scratch 路径渲染一个小区域（不做 tile 组合）。
    pub fn render_region_direct_rgba(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, KernelError> {
        let bbox = Bbox::new(x as f64, y as f64, width as f64, height as f64);
        let rendered = self
            .renderer
            .render_region(&self.state, &self.store, bbox)
            .map_err(render_error)?;
        Ok(rendered.rgba8)
    }

    /// 按 tile 组合渲染区域并输出直通 RGBA8（跨瓦片共享 `PreparedScene`、零瓦片克隆、复用单块 RGBA 暂存缓冲）。
    #[allow(clippy::type_complexity)]
    fn render_region_tiles(
        &mut self,
        region: Bbox,
    ) -> Result<(Bbox, u32, u32, Vec<u8>, Vec<TileKey>, Option<u32>), KernelError> {
        let grid = self.renderer.grid().clone();
        let clamped = clamp_to_canvas(region, grid.width(), grid.height());
        let background = self
            .renderer
            .options()
            .background
            .or_else(|| yanshi_render::render::parse_background(&self.state.background));

        let origin_x = clamped.x.floor() as i64;
        let origin_y = clamped.y.floor() as i64;
        let width = ((clamped.x + clamped.w).ceil() as i64 - origin_x).max(1) as u32;
        let height = ((clamped.y + clamped.h).ceil() as i64 - origin_y).max(1) as u32;
        let mut rgba8 = vec![0u8; width as usize * height as usize * 4];
        let keys = grid.keys_for_bbox(&clamped);
        let mut tiles = Vec::with_capacity(keys.len());
        let mut tile_rgba: Vec<u8> = Vec::new();
        let mut scene: Option<yanshi_render::render::PreparedScene<'_>> = None;
        let uncached: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|&key| !self.renderer.is_tile_cached(key))
            .collect();
        if uncached.len() >= 2 {
            let built = self
                .renderer
                .prepare_scene_cached(&self.state, self.state_version);
            self.renderer
                .render_tiles_batch_with_scene(
                    &self.state,
                    &self.store,
                    &uncached,
                    &built,
                    background,
                )
                .map_err(render_error)?;
            scene = Some(built);
        }

        for key in keys {
            if scene.is_none() && !self.renderer.is_tile_cached(key) {
                scene = Some(
                    self.renderer
                        .prepare_scene_cached(&self.state, self.state_version),
                );
            }
            let tile = self
                .renderer
                .render_tile_ref_with_scene(&self.state, &self.store, key, scene.as_ref())
                .map_err(render_error)?;
            tiles.push(key);
            let bounds = grid.bounds(key);
            let tile_size = tile.size() as i64;
            let dx = bounds.x as i64 - origin_x;
            let dy = bounds.y as i64 - origin_y;
            let first_column = dx.max(0);
            let last_column = (dx + tile_size).min(width as i64);
            let first_row = (-dy).max(0);
            let last_row = (height as i64 - dy).min(tile_size);
            if last_column <= first_column || last_row <= first_row {
                continue;
            }
            let tile_bytes: &[u8] = if let Some(cached) = tile.get_or_init_rgba8(background) {
                cached
            } else {
                tile.to_rgba8_into(background, &mut tile_rgba);
                &tile_rgba
            };
            let span = (last_column - first_column) as usize * 4;
            let src_col = (first_column - dx) as usize;
            let tile_stride = tile_size as usize * 4;
            let out_stride = width as usize * 4;
            let dst_col_bytes = first_column as usize * 4;
            let src_col_bytes = src_col * 4;
            for row in first_row..last_row {
                let src = row as usize * tile_stride + src_col_bytes;
                let dst = (dy + row) as usize * out_stride + dst_col_bytes;
                rgba8[dst..dst + span].copy_from_slice(&tile_bytes[src..src + span]);
            }
        }
        let scene_padding = scene.as_ref().map(|s| s.global_padding());
        drop(scene);
        Ok((clamped, width, height, rgba8, tiles, scene_padding))
    }

    /// 渲染区域并返回直通 RGBA8（跳过不需要的 PNG 压缩与冗余 `filter_padding` 扫描）。
    pub fn render_region_rgba(&mut self, region: Bbox) -> Result<Vec<u8>, KernelError> {
        let (_clamped, _width, _height, rgba8, _tiles, _scene_padding) =
            self.render_region_tiles(region)?;
        self.enforce_watermark();
        Ok(rgba8)
    }

    /// 实现按 **tile 组合**而不是 `Renderer::render_region` 的 scratch 直绘：
    pub fn render_region(&mut self, region: Bbox) -> Result<RenderResult, KernelError> {
        let (clamped, width, height, rgba8, tiles, scene_padding) =
            self.render_region_tiles(region)?;
        let png = encode_png(width, height, &rgba8)
            .ok_or_else(|| KernelError::new("internal", "PNG 编码失败（尺寸与像素数不匹配）"))?;
        let filter_padding = scene_padding.unwrap_or_else(|| {
            self.renderer
                .cached_filter_padding(&self.state, self.state_version)
        });
        let result = RenderResult {
            bbox: [clamped.x, clamped.y, width as f64, height as f64],
            width,
            height,
            rgba8,
            png,
            tiles,
            filter_padding,
            warnings: Vec::new(),
        };
        self.enforce_watermark();
        Ok(result)
    }

    /// 状态摘要（与服务端 `get_state` 对齐的裁剪版）。
    pub fn state_json(&self) -> Value {
        json!({
            "doc_id": self.doc_id,
            "head_seq": self.log.head_seq(),
            "eval_origin_seq": self.state.eval_origin_seq(),
            "width": self.state.width,
            "height": self.state.height,
            "layers": self.state.alive_layer_count(),
            "objects": self.state.alive_object_count(),
            "atoms": self.log.len(),
            "suppressed": self.suppressed().len(),
        })
    }

    /// 本地被有效 revert 撤销的原子（有效集抑制结果）。
    pub fn suppressed(&self) -> BTreeSet<String> {
        yanshi_core::fold::compute_suppressed(self.log.atoms())
            .into_iter()
            .collect()
    }

    /// 统计。
    pub fn stats(&self) -> KernelStats {
        let cache = self.renderer.cache().stats();
        KernelStats {
            atoms: self.atoms_applied,
            duplicates: self.duplicates,
            head_seq: self.log.head_seq(),
            cache_hits: cache.hits,
            cache_misses: cache.misses,
            cache_evictions: cache.evictions,
            auto_evictions: self.auto_evictions,
            used_bytes: cache.used_bytes,
            memory_limit: self.memory_limit,
            watermark: self.renderer.cache().watermark(),
            tiles: cache.tiles,
            blobs: self.store.len(),
        }
    }

    /// 最近一次 dirty 的 tile。
    pub fn last_dirty_tiles(&self) -> &[TileKey] {
        &self.last_tiles
    }

    /// 13.3 水位兜底：先淘汰视口外，再按 LRU 淘汰到 80%，都不依赖 JS 调用。
    fn enforce_watermark(&mut self) {
        if self.memory_limit == 0 {
            return;
        }
        let threshold = self.memory_limit as f64 * WATERMARK_RATIO;
        if (self.renderer.cache().stats().used_bytes as f64) < threshold {
            return;
        }
        let evicted = self
            .renderer
            .cache_mut()
            .evict_outside_viewport(&self.viewport);
        let mut total_evicted = evicted;
        self.auto_evictions += evicted as u64;
        if (self.renderer.cache().stats().used_bytes as f64) >= threshold {
            let target = (self.memory_limit as f64 * WATERMARK_TARGET_RATIO) as usize;
            let evicted = self.renderer.cache_mut().evict_to_bytes(target);
            total_evicted += evicted;
            self.auto_evictions += evicted as u64;
        }
        if total_evicted > 0 {
            self.clear_undo_redo_snapshots();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scene_atoms() -> Vec<Value> {
        vec![
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA01", "seq": 1, "kind": "create_document",
                   "actor": "human:1", "session": "s", "timestamp": 1,
                   "payload": {"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                               "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}),
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA02", "seq": 2, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 2,
                   "payload": {"layer_id": "layer_1", "name": "ink"}}),
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA03", "seq": 3, "kind": "draw_stroke",
                   "actor": "human:1", "session": "s", "timestamp": 3,
                   "payload": {"object_id": "obj_1", "layer_id": "layer_1",
                               "data": {"points": [[10.0, 10.0], [110.0, 40.0]], "size": 6.0,
                                        "color": [30, 30, 40, 255]}}}),
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA04", "seq": 4, "kind": "draw_shape",
                   "actor": "human:1", "session": "s", "timestamp": 4,
                   "payload": {"object_id": "obj_2", "layer_id": "layer_1",
                               "data": {"geometry": {"kind": "rect", "bbox": {"x": 20, "y": 60, "w": 40, "h": 30}},
                                        "color": "#c0392b"}}}),
        ]
    }

    fn kernel_with(atoms: &[Value], memory_limit: usize) -> Kernel {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, memory_limit).unwrap();
        for atom in atoms {
            kernel
                .apply_atom_json(&atom.to_string())
                .unwrap_or_else(|error| panic!("应用原子失败：{error:?}"));
        }
        kernel
    }

    #[test]
    fn applies_atoms_incrementally_and_matches_full_fold() {
        let atoms = scene_atoms();
        let kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        assert_eq!(kernel.head_seq(), 4);
        assert_eq!(kernel.state().objects.len(), 2);
        assert_eq!(kernel.state().layers.len(), 2);

        let mut full = Kernel::new("doc_1", 32, 128, 128, DEFAULT_MEMORY_LIMIT).unwrap();
        let array = serde_json::to_string(&atoms).unwrap();
        full.load_atoms_json(&array).unwrap();
        assert_eq!(
            serde_json::to_value(full.state()).unwrap(),
            serde_json::to_value(kernel.state()).unwrap()
        );
        assert_eq!(full.head_seq(), kernel.head_seq());
    }

    #[test]
    fn duplicate_and_out_of_order_atoms_are_handled() {
        let atoms = scene_atoms();
        let mut kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);

        let report = kernel.apply_atom_json(&atoms[2].to_string()).unwrap();
        assert_eq!(report["report"]["duplicate"], json!(true));
        assert_eq!(kernel.head_seq(), 4);
        assert_eq!(kernel.stats().duplicates, 1);

        let mut skipped = atoms[3].clone();
        skipped["id"] = json!("01AAAAAAAAAAAAAAAAAAAAAAAA09");
        skipped["seq"] = json!(9);
        let error = kernel.apply_atom_json(&skipped.to_string()).unwrap_err();
        assert_eq!(error.code, "out_of_order");
        assert!(error.to_json()["retryable"].as_bool().unwrap());
        assert_eq!(kernel.head_seq(), 4, "拒绝的原子不应进入本地日志");
    }

    #[test]
    fn revert_suppresses_and_reapply_restores_locally() {
        let mut atoms = scene_atoms();
        atoms.push(
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA05", "seq": 5, "kind": "revert",
                          "actor": "human:1", "session": "s", "timestamp": 5,
                          "payload": {"target": "01AAAAAAAAAAAAAAAAAAAAAAAA03"}}),
        );
        let mut kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        assert!(kernel.suppressed().contains("01AAAAAAAAAAAAAAAAAAAAAAAA03"));

        atoms.push(
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA06", "seq": 6, "kind": "reapply",
                          "actor": "human:1", "session": "s", "timestamp": 6,
                          "payload": {"target": "01AAAAAAAAAAAAAAAAAAAAAAAA03"}}),
        );
        let reapply = atoms.last().unwrap().clone();
        kernel.apply_atom_json(&reapply.to_string()).unwrap();
        assert!(kernel.suppressed().is_empty(), "reapply 后恢复");
    }

    #[test]
    fn watermark_auto_evicts_without_js_and_keeps_pixels_identical() {
        let atoms = scene_atoms();
        let tiny = 2 * 32 * 32 * 8;
        let mut kernel = kernel_with(&atoms, tiny);
        kernel.set_viewport(Bbox::new(0.0, 0.0, 64.0, 64.0));

        let first = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        assert!(
            kernel.stats().auto_evictions > 0,
            "达到 90% 水位应自动淘汰：{:?}",
            kernel.stats()
        );
        assert!(kernel.stats().used_bytes <= kernel.memory_limit());

        let generous = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let mut generous = generous;
        let second = generous
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        assert_eq!(
            first.png, second.png,
            "水位淘汰后的渲染必须与宽预算渲染 bit-exact"
        );
        assert_eq!(first.rgba8, second.rgba8);
        assert!(kernel.stats().watermark <= 0.9);
    }

    #[test]
    fn evict_outside_viewport_is_driven_by_js_and_reports_counts() {
        let atoms = scene_atoms();
        let mut kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let before = kernel.stats().tiles;
        assert!(before > 1, "128×128 至少两块 tile：{before}");

        let evicted = kernel.evict_outside_viewport(Bbox::new(0.0, 0.0, 32.0, 32.0));
        assert!(evicted > 0);
        assert_eq!(kernel.stats().tiles, before - evicted);
        assert!(kernel.stats().cache_evictions >= evicted as u64);

        let after = kernel
            .render_region(Bbox::new(0.0, 0.0, 32.0, 32.0))
            .unwrap();
        let mut reference = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let full = reference
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let expected: Vec<u8> = (0..32)
            .flat_map(|y| {
                let start = ((y * 128) * 4) as usize;
                full.rgba8[start..start + 32 * 4].to_vec()
            })
            .collect();
        assert_eq!(after.rgba8, expected, "视口内像素应与整幅渲染一致");
    }

    /// Phase 2 出口条件：客户端（按 tile 组合）与服务端（整幅区域渲染）必须 bit-exact。
    #[test]
    fn tile_composed_render_is_bit_exact_with_whole_region_render() {
        use yanshi_core::blob::MemoryBlobStore;
        use yanshi_render::render::Renderer;
        use yanshi_render::tile::TileGrid;

        let atoms = scene_atoms();
        let kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let state = kernel.state();

        for tile_size in [32u32, 64] {
            let grid = TileGrid::new(tile_size, state.width, state.height).unwrap();
            let mut server_side = Renderer::with_budget(grid, DEFAULT_MEMORY_LIMIT);
            let whole = server_side
                .render_region(
                    state,
                    &MemoryBlobStore::new(),
                    Bbox::new(0.0, 0.0, state.width as f64, state.height as f64),
                )
                .unwrap();

            let mut client_side = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
            let composed = client_side
                .render_region(Bbox::new(0.0, 0.0, state.width as f64, state.height as f64))
                .unwrap();

            assert_eq!(whole.width, composed.width);
            assert_eq!(whole.height, composed.height);
            assert_eq!(
                whole.rgba8, composed.rgba8,
                "tile_size={tile_size}：服务端整幅渲染与客户端按 tile 组合必须逐字节一致"
            );
        }
    }

    /// 待提交覆盖层：笔迹随指针增长可见，且**完全不动原子日志**。
    #[test]
    fn preview_overlay_grows_without_touching_the_atom_log() {
        let atoms = scene_atoms();
        let mut kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let log_before = kernel.log().len();
        let head_before = kernel.head_seq();

        let stroke = |points: serde_json::Value| {
            json!({
                "id": "preview",
                "layer_id": "layer_1",
                "type": "stroke",
                "visible": true,
                "data": {"points": points, "size": 6.0, "color": [20, 20, 30, 255]},
            })
            .to_string()
        };

        let first = kernel
            .set_preview_object(&stroke(json!([[10.0, 10.0], [40.0, 20.0]])))
            .unwrap()
            .expect("应返回重绘区域");
        assert!(kernel.has_preview());
        let painted = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let sample = |rgba: &[u8], x: u32, y: u32| {
            let index = ((y * 128 + x) * 4) as usize;
            rgba[index]
        };
        let dark = |rgba: &[u8], y: u32| (0..128).filter(|x| sample(rgba, *x, y) < 200).count();
        let dark_before = dark(&painted.rgba8, 15);
        assert!(dark_before > 0, "第一段应画出来");

        let second = kernel
            .set_preview_object(&stroke(json!([[10.0, 10.0], [110.0, 90.0]])))
            .unwrap()
            .expect("应返回重绘区域");
        assert!(
            second.w > first.w || second.h > first.h,
            "并集区域应覆盖增长后的笔迹：{first:?} → {second:?}"
        );
        let painted = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let dark_after = dark(&painted.rgba8, 15) + dark(&painted.rgba8, 40);
        assert!(
            dark_after > dark_before,
            "笔迹应随指针增长：{dark_before} → {dark_after}"
        );

        assert_eq!(kernel.log().len(), log_before, "覆盖层不得写入原子日志");
        assert_eq!(kernel.head_seq(), head_before);

        let cleared = kernel.clear_preview().expect("应返回重绘区域");
        assert!(!kernel.has_preview());
        assert!(cleared.w > 0.0);
        let after = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let mut baseline = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let baseline = baseline
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        assert_eq!(after.rgba8, baseline.rgba8, "清除覆盖层后应回到提交状态");
        assert_eq!(kernel.log().len(), log_before);
    }

    /// 增量盖章路径：逐帧延长笔迹后，像素必须与「一次性整段覆盖层」一致（允许接缝处极小差异）。
    #[test]
    fn incremental_preview_stroke_matches_single_shot_overlay() {
        let atoms = scene_atoms();
        let stroke = |points: Vec<[f64; 2]>| {
            json!({
                "layer_id": "layer_1",
                "type": "stroke",
                "data": {"points": points, "size": 6.0, "color": [20, 20, 30, 255], "hardness": 0.7},
            })
            .to_string()
        };
        let full_points: Vec<[f64; 2]> = (0..9)
            .map(|i| [10.0 + i as f64 * 11.0, 20.0 + i as f64 * 9.0])
            .collect();

        let mut incremental = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        for count in 1..=full_points.len() {
            incremental
                .extend_preview_stroke(&stroke(full_points[..count].to_vec()))
                .unwrap();
            if std::env::var("YANSHI_DEBUG_PROBE").is_ok() {
                let probe = incremental
                    .render_region(Bbox::new(36.0, 15.0, 1.0, 1.0))
                    .unwrap();
                println!(
                    "  帧 {count}: 场景(36,15) = {:?}",
                    [
                        probe.rgba8[0],
                        probe.rgba8[1],
                        probe.rgba8[2],
                        probe.rgba8[3]
                    ]
                );
            }
        }
        let incremental_pixels = incremental
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();

        let mut single = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        single
            .set_preview_object(&stroke(full_points[..full_points.len()].to_vec()))
            .unwrap();
        let single_pixels = single
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();

        let mut diff = 0usize;
        let mut far_from_stroke = 0usize;
        for (index, (a, b)) in incremental_pixels
            .rgba8
            .iter()
            .zip(single_pixels.rgba8.iter())
            .enumerate()
        {
            if a == b {
                continue;
            }
            diff += 1;
            let pixel = index / 4;
            let x = (pixel % 128) as f64;
            let y = (pixel / 128) as f64;
            let distance = point_segment_distance(x, y, 10.0, 20.0, 98.0, 92.0);
            if distance > 20.0 {
                far_from_stroke += 1;
            }
        }
        assert_eq!(
            diff,
            0,
            "覆盖层路径必须与一次性整段渲染逐字节一致（差异 {diff}/{}）",
            incremental_pixels.rgba8.len()
        );
        assert_eq!(far_from_stroke, 0);
        assert_eq!(incremental.head_seq(), single.head_seq(), "覆盖层不改 HEAD");
        assert_eq!(
            incremental.log().len(),
            single.log().len(),
            "覆盖层不写日志"
        );
    }

    #[test]
    fn blobs_are_stored_locally_and_required_before_use() {
        let mut kernel = Kernel::new("doc_1", 32, 64, 64, DEFAULT_MEMORY_LIMIT).unwrap();
        let hash = kernel.blob_put(&[1u8, 2, 3, 4]).unwrap();
        assert!(hash.starts_with("sha256:"));
        assert_eq!(kernel.blob_get(&hash).unwrap(), vec![1, 2, 3, 4]);
        let missing = format!("sha256:{}", "0".repeat(64));
        assert_eq!(
            kernel.blob_get(&missing).unwrap_err().code,
            "reference_not_found"
        );
        assert_eq!(kernel.stats().blobs, 1);
    }

    #[test]
    fn state_json_exposes_the_summary_used_by_the_editor() {
        let atoms = scene_atoms();
        let kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let summary = kernel.state_json();
        assert_eq!(summary["doc_id"], json!("doc_1"));
        assert_eq!(summary["head_seq"], json!(4));
        assert_eq!(summary["layers"], json!(2));
        assert_eq!(summary["objects"], json!(2));
        assert_eq!(summary["width"], json!(128));
    }

    /// 压平基底缺 Blob 时，两条渲染路都必须报 `missing_baked_blob`
    #[test]
    fn missing_baked_base_renders_missing_baked_blob_error() {
        let mut kernel = kernel_with(&scene_atoms(), DEFAULT_MEMORY_LIMIT);
        let missing = BlobHash::from_bytes(b"never put into the host store");
        let atom = json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA05", "seq": 5, "kind": "bake_layer",
            "actor": "human:1", "session": "s", "timestamp": 5,
            "payload": {"layer_id": "layer_1", "blob_hash": missing.to_string(), "up_to_seq": 4}});
        kernel.apply_atom_json(&atom.to_string()).unwrap();
        assert!(!kernel.blob_exists(&missing.to_string()));
        let region = Bbox::new(0.0, 0.0, 128.0, 128.0);
        let tile_err = kernel.render_region(region).unwrap_err();
        assert_eq!(
            tile_err.code, "missing_baked_blob",
            "tile 组合路必须报缺基底码：{tile_err:?}"
        );
        assert!(
            tile_err.detail.contains("layer_1"),
            "detail 必须写明图层：{}",
            tile_err.detail
        );
        let direct_err = kernel
            .render_region_direct_rgba(0, 0, 128, 128)
            .unwrap_err();
        assert_eq!(
            direct_err.code, "missing_baked_blob",
            "直绘路必须报同一码：{direct_err:?}"
        );
    }

    /// 压平基底经宿主 store 推入后，两条渲染路都必须画出基底像素。
    #[test]
    fn baked_base_renders_after_host_blob_put() {
        let mut kernel = kernel_with(&scene_atoms(), DEFAULT_MEMORY_LIMIT);
        let mut rgba = vec![0u8; 128 * 128 * 4];
        for pixel in rgba.chunks_mut(4) {
            pixel[0] = 200;
            pixel[1] = 30;
            pixel[2] = 60;
            pixel[3] = 255;
        }
        let png = yanshi_render::png::encode_png(128, 128, &rgba).expect("PNG 编码");
        let hash = kernel.blob_put(&png).unwrap();
        assert!(kernel.blob_exists(&hash));
        assert_eq!(kernel.stats().blobs, 1);
        let atom = json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA05", "seq": 5, "kind": "bake_layer",
            "actor": "human:1", "session": "s", "timestamp": 5,
            "payload": {"layer_id": "layer_1", "blob_hash": hash, "up_to_seq": 4}});
        kernel.apply_atom_json(&atom.to_string()).unwrap();
        let rendered = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        assert_eq!(&rendered.rgba8[0..4], &[200, 30, 60, 255]);
        let direct = kernel.render_region_direct_rgba(0, 0, 128, 128).unwrap();
        assert_eq!(&direct[0..4], &[200, 30, 60, 255]);
    }
}

#[cfg(test)]
mod second_layer_tests {
    use super::*;
    use serde_json::json;

    fn atom(id_suffix: u8, seq: u64, kind: &str, payload: Value) -> Value {
        json!({
            "id": format!("01BBBBBBBBBBBBBBBBBBBBBBBB{id_suffix:02}"),
            "seq": seq,
            "kind": kind,
            "actor": "human:1",
            "session": "s",
            "timestamp": seq,
            "payload": payload,
        })
    }

    /// 回归：**第二个图层上的内容必须被内核渲染出来**。
    #[test]
    fn content_on_the_second_layer_is_rendered() {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, 8 * 1024 * 1024).unwrap();
        let atoms = [
            atom(
                1,
                1,
                "create_document",
                json!({"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                       "background": {"r": 255, "g": 255, "b": 255, "a": 255}}),
            ),
            atom(
                2,
                2,
                "create_layer",
                json!({"layer_id": "layer_1", "name": "first"}),
            ),
            atom(
                3,
                3,
                "create_layer",
                json!({"layer_id": "layer_2", "name": "second"}),
            ),
            atom(
                4,
                4,
                "draw_stroke",
                json!({"object_id": "obj_first", "layer_id": "layer_1",
                       "data": {"points": [[10.0, 10.0], [40.0, 10.0]], "size": 6.0,
                                "color": [20, 20, 20, 255]}}),
            ),
            atom(
                5,
                5,
                "draw_stroke",
                json!({"object_id": "obj_second", "layer_id": "layer_2",
                       "data": {"points": [[70.0, 90.0], [110.0, 90.0]], "size": 8.0,
                                "color": [200, 20, 20, 255]}}),
            ),
        ];
        for value in &atoms {
            kernel
                .apply_atom_json(&value.to_string())
                .unwrap_or_else(|error| panic!("应用原子失败：{error:?}"));
        }

        let result = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .expect("渲染应成功");

        let mut red_on_second = 0;
        for y in 80..100usize {
            for x in 60..120usize {
                let index = (y * 128 + x) * 4;
                let (r, g, b) = (
                    result.rgba8[index],
                    result.rgba8[index + 1],
                    result.rgba8[index + 2],
                );
                if r > 120 && g < 120 && b < 120 {
                    red_on_second += 1;
                }
            }
        }
        let mut dark_on_first = 0;
        for y in 0..25usize {
            for x in 0..50usize {
                let index = (y * 128 + x) * 4;
                if result.rgba8[index] < 120 {
                    dark_on_first += 1;
                }
            }
        }
        assert!(
            dark_on_first > 0,
            "第一个图层上的笔迹也没渲染出来（基线不成立）"
        );
        assert!(
            red_on_second > 0,
            "第二个图层上的内容没有被渲染（第二个图层被跳过）——这是实际使用中报告的空白画布缺陷"
        );
    }
}

#[cfg(test)]
mod preview_commit_tests {
    use super::*;
    use serde_json::json;

    fn doc_and_layers() -> Vec<Value> {
        vec![
            json!({"id": "01CCCCCCCCCCCCCCCCCCCCCCCC01", "seq": 1, "kind": "create_document",
                   "actor": "human:1", "session": "s", "timestamp": 1,
                   "payload": {"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                               "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}),
            json!({"id": "01CCCCCCCCCCCCCCCCCCCCCCCC02", "seq": 2, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 2,
                   "payload": {"layer_id": "layer_1", "name": "first"}}),
            json!({"id": "01CCCCCCCCCCCCCCCCCCCCCCCC03", "seq": 3, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 3,
                   "payload": {"layer_id": "layer_2", "name": "second"}}),
        ]
    }

    fn red_pixels(result: &RenderResult, region: (usize, usize, usize, usize)) -> usize {
        let (x0, y0, x1, y1) = region;
        let width = result.width as usize;
        let mut count = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                let index = (y * width + x) * 4;
                if result.rgba8[index] > 120
                    && result.rgba8[index + 1] < 120
                    && result.rgba8[index + 2] < 120
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// 回归（用户实际报告）：**在第二个图层上落笔后，画布不能变空白**。
    #[test]
    fn stroke_committed_on_the_second_layer_stays_visible() {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, 8 * 1024 * 1024).unwrap();
        for value in doc_and_layers() {
            kernel.apply_atom_json(&value.to_string()).unwrap();
        }

        let preview = json!({"object_id": PREVIEW_OBJECT_ID, "layer_id": "layer_2",
                             "type": "stroke",
                             "data": {"points": [[20.0, 100.0], [100.0, 100.0]], "size": 10.0,
                                      "color": {"r": 220, "g": 20, "b": 20, "a": 255}}});
        kernel
            .extend_preview_stroke(&preview.to_string())
            .expect("覆盖层盖章应成功");

        let atom = json!({"id": "01CCCCCCCCCCCCCCCCCCCCCCCC04", "kind": "draw_stroke",
                          "actor": "human:web", "session": "session:wasm", "timestamp": 4,
                          "payload": {"object_id": "obj_second", "layer_id": "layer_2",
                                      "data": {"points": [[20.0, 100.0], [100.0, 100.0]], "size": 10.0,
                                               "color": [220, 20, 20, 255]}}});
        let report = kernel
            .commit_preview(&atom.to_string())
            .expect("落笔提交应成功");
        assert!(
            report.dirty_bbox.is_some(),
            "落笔提交必须给出脏区，否则调用方无从重绘（这正是画布空白的原因）"
        );

        let result = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .expect("渲染应成功");
        let red = red_pixels(&result, (0, 85, 128, 115));
        assert!(
            red > 0,
            "落笔后第二个图层上的笔迹没有出现在渲染结果里（画布空白缺陷复发）"
        );
    }
}

#[cfg(test)]
mod preview_bbox_tests {
    use super::*;
    use serde_json::json;

    fn setup() -> Kernel {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, 8 * 1024 * 1024).unwrap();
        for value in [
            json!({"id": "01DDDDDDDDDDDDDDDDDDDDDDDD01", "seq": 1, "kind": "create_document",
                   "actor": "human:1", "session": "s", "timestamp": 1,
                   "payload": {"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                               "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}),
            json!({"id": "01DDDDDDDDDDDDDDDDDDDDDDDD02", "seq": 2, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 2,
                   "payload": {"layer_id": "layer_1", "name": "first"}}),
            json!({"id": "01DDDDDDDDDDDDDDDDDDDDDDDD03", "seq": 3, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 3,
                   "payload": {"layer_id": "layer_2", "name": "second"}}),
        ] {
            kernel.apply_atom_json(&value.to_string()).unwrap();
        }
        kernel
    }

    fn preview(points: Value) -> String {
        json!({"object_id": PREVIEW_OBJECT_ID, "layer_id": "layer_2", "type": "stroke",
               "data": {"points": points, "size": 10.0,
                        "color": {"r": 220, "g": 20, "b": 20, "a": 255}}})
        .to_string()
    }

    /// 查看器每次 pointermove 都会增量盖章，**每一次都必须返回可重绘的区域**。
    #[test]
    fn every_preview_stamp_reports_a_repaint_bbox() {
        let mut kernel = setup();
        let first = kernel
            .extend_preview_stroke(&preview(json!([[20.0, 100.0], [60.0, 100.0]])))
            .expect("第一次盖章");
        assert!(first.is_some(), "第一次盖章必须给出脏区");

        let second = kernel
            .extend_preview_stroke(&preview(json!([
                [20.0, 100.0],
                [60.0, 100.0],
                [100.0, 100.0]
            ])))
            .expect("第二次盖章（增量）");
        assert!(
            second.is_some(),
            "增量盖章必须给出新增笔段的脏区，否则查看器无法重绘（画布空白缺陷）"
        );

        let third = kernel.extend_preview_stroke(&preview(json!([
            [20.0, 100.0],
            [60.0, 100.0],
            [100.0, 100.0]
        ])));
        assert!(third.is_ok(), "重复盖章不应失败：{third:?}");
    }
}

#[cfg(test)]
mod direct_render_tests {
    use super::*;
    use serde_json::json;

    /// 回归：**预览盖章后立刻直接渲染**必须能工作（查看器每次 pointermove 都这么做）。
    #[test]
    fn direct_render_after_preview_on_second_layer() {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, 8 * 1024 * 1024).unwrap();
        for value in [
            json!({"id": "01EEEEEEEEEEEEEEEEEEEEEEEE01", "seq": 1, "kind": "create_document",
                   "actor": "human:1", "session": "s", "timestamp": 1,
                   "payload": {"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                               "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}),
            json!({"id": "01EEEEEEEEEEEEEEEEEEEEEEEE02", "seq": 2, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 2,
                   "payload": {"layer_id": "layer_1", "name": "first"}}),
            json!({"id": "01EEEEEEEEEEEEEEEEEEEEEEEE03", "seq": 3, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 3,
                   "payload": {"layer_id": "layer_2", "name": "second"}}),
        ] {
            kernel.apply_atom_json(&value.to_string()).unwrap();
        }

        let preview = json!({"object_id": PREVIEW_OBJECT_ID, "layer_id": "layer_2", "type": "stroke",
                             "data": {"points": [[20.0, 100.0]], "size": 10.0,
                                      "color": {"r": 220, "g": 20, "b": 20, "a": 255}}});
        let bbox = kernel
            .extend_preview_stroke(&preview.to_string())
            .expect("盖章应成功")
            .expect("应给出脏区");

        let x = bbox.x.floor().max(0.0) as u32;
        let y = bbox.y.floor().max(0.0) as u32;
        let w = bbox.w.ceil().max(1.0) as u32;
        let h = bbox.h.ceil().max(1.0) as u32;
        let rgba = kernel
            .render_region_direct_rgba(x, y, w, h)
            .expect("直接渲染不应失败（查看器依赖它做拖动反馈）");
        assert_eq!(rgba.len(), (w * h * 4) as usize, "像素数应与区域匹配");
        let mut dark = 0;
        for index in (0..rgba.len()).step_by(4) {
            if rgba[index] < 200 || rgba[index + 1] < 200 || rgba[index + 2] < 200 {
                dark += 1;
            }
        }
        assert!(dark > 0, "直接渲染应包含刚盖章的笔迹");
    }

    /// **离线落笔那条路必须真的画出像素** ✓ —— 这是 `viewer-app.js` 的 `paintBrushOffline` 的内核一侧：
    #[test]
    fn imported_raster_patch_pixels_render_locally() {
        let mut kernel = Kernel::new("doc_1", 256, 320, 240, DEFAULT_MEMORY_LIMIT).unwrap();
        kernel
            .load_atoms_json(
                &json!([{"id": "01AAAAAAAAAAAAAAAAAAAAAAAA01", "seq": 1, "kind": "create_document",
                        "actor": "human:web", "session": "s", "timestamp": 1,
                        "payload": {"doc_id": "doc_1", "width": 320, "height": 240,
                                    "color_space": "srgb",
                                    "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}])
                .to_string(),
            )
            .unwrap();
        let layer = kernel.state().alive_layers().first().map(|l| l.id.clone());
        let layer_id = layer.expect("create_document 必须留下一个可画图层");
        let before = kernel
            .render_region(Bbox::new(0.0, 0.0, 320.0, 240.0))
            .unwrap();
        assert!(before.rgba8.len() == 320 * 240 * 4);
        let region = json!({"x": 46, "y": 46, "w": 108, "h": 48});
        let (w, h) = (108usize, 48usize);
        let mut pixels = vec![0u8; w * h * 4];
        for pixel in pixels.chunks_mut(4) {
            pixel[0] = 200;
            pixel[1] = 30;
            pixel[2] = 60;
            pixel[3] = 255;
        }
        let hash = kernel.blob_put(&pixels).unwrap();
        let atom = json!({
            "id": "01AAAAAAAAAAAAAAAAAAAAAAAA02", "kind": "import_image",
            "actor": "human:web", "session": "session:wasm", "timestamp": 2,
            "payload": {
                "object_id": "obj_offline", "layer_id": layer_id, "type": "raster_patch",
                "bitmap": {"blob_hash": hash, "size": pixels.len(), "mime_type": "image/x-yanshi-raw"},
                "region": region, "width": w, "height": h,
            },
        });
        let report = kernel.commit_preview(&atom.to_string()).unwrap();
        assert_eq!(report.head, 2);
        let rendered = kernel
            .render_region(Bbox::new(0.0, 0.0, 320.0, 240.0))
            .unwrap();
        let mut ink = 0;
        for index in (0..rendered.rgba8.len()).step_by(4) {
            let (r, g, b, a) = (
                rendered.rgba8[index],
                rendered.rgba8[index + 1],
                rendered.rgba8[index + 2],
                rendered.rgba8[index + 3],
            );
            if a > 8 && !(r == 255 && g == 255 && b == 255) {
                ink += 1;
            }
        }
        assert!(
            ink > 0,
            "离线落笔的 import_image 必须渲染出像素（实际 {ink}）"
        );
        assert_eq!(kernel.stats().blobs, 1, "blob 必须先落进本地 CAS");
    }

    #[test]
    fn incremental_preview_commit_and_direct_stroke_avoid_eviction_and_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_inc", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_inc", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let doc_atom = Atom::new(
            yanshi_core::AtomKind::CreateDocument,
            "u",
            "s",
            json!({
                "doc_id": "doc_inc",
                "width": 512,
                "height": 256,
                "background": { "r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0 }
            }),
        );
        live.apply_atom(doc_atom.clone()).unwrap();
        cold.apply_atom(doc_atom).unwrap();

        // Warm tile cache on `live`
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Live preview (10 frames) + pen-up commit with 2 extra tail points
        let mut pts = Vec::new();
        for f in 0..10 {
            pts.push(
                json!({ "x": 40.0 + f as f64 * 10.0, "y": 80.0 + f as f64 * 4.0, "pressure": 0.9 }),
            );
            let preview = json!({
                "layer_id": "layer_default",
                "type": "stroke",
                "data": {
                    "points": pts,
                    "size": 8.0,
                    "hardness": 0.75,
                    "opacity": 0.9,
                    "spacing": 0.25,
                    "color": [30, 80, 200, 255]
                }
            })
            .to_string();
            let dirty = live.extend_preview_stroke(&preview).unwrap();
            if let Some(bb) = dirty {
                let _ = live.render_region_rgba(bb).unwrap();
            }
        }
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental preview must not evict cached tiles"
        );

        // Add 2 final tail points at pen-up commit
        pts.push(json!({ "x": 140.0, "y": 120.0, "pressure": 0.85 }));
        pts.push(json!({ "x": 152.0, "y": 125.0, "pressure": 0.8 }));
        let mut commit_atom = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_live_1",
                "layer_id": "layer_default",
                "points": pts,
                "size": 8.0,
                "hardness": 0.75,
                "opacity": 0.9,
                "spacing": 0.25,
                "color": [30, 80, 200, 255]
            }),
        );
        commit_atom.id = "a_live_1".to_owned();
        let commit_json = serde_json::to_string(&commit_atom).unwrap();
        live.commit_preview(&commit_json).unwrap();
        cold.apply_atom(commit_atom).unwrap();

        let live_after_commit = live.render_region_rgba(viewport).unwrap();
        let cold_after_commit = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "promoted commit_preview must not evict cached tiles"
        );
        assert_eq!(
            live_after_commit, cold_after_commit,
            "promoted commit_preview must be byte-exact with cold render"
        );

        // 2. Direct apply_atom(DrawStroke) on cached tiles
        let mut direct_atom = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_direct_1",
                "layer_id": "layer_default",
                "points": [
                    { "x": 220.0, "y": 50.0, "pressure": 0.9 },
                    { "x": 310.0, "y": 140.0, "pressure": 0.8 }
                ],
                "size": 10.0,
                "hardness": 0.8,
                "opacity": 0.85,
                "spacing": 0.25,
                "color": [200, 40, 60, 255]
            }),
        );
        direct_atom.id = "a_direct_1".to_owned();
        live.apply_atom(direct_atom.clone()).unwrap();
        cold.apply_atom(direct_atom).unwrap();

        let live_after_direct = live.render_region_rgba(viewport).unwrap();
        let cold_after_direct = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "direct DrawStroke incremental stamping must not evict cached tiles"
        );
        assert_eq!(
            live_after_direct, cold_after_direct,
            "direct DrawStroke incremental stamping must be byte-exact with cold render"
        );
    }

    #[test]
    fn multilayer_blended_incremental_preview_commit_and_direct_stroke_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_ml", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_ml", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let setup_atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "doc_ml",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.94, "b": 0.90, "a": 1.0 }
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_bg_1",
                    "layer_id": "layer_default",
                    "points": [
                        { "x": 40.0, "y": 60.0, "pressure": 0.9 },
                        { "x": 380.0, "y": 180.0, "pressure": 0.9 }
                    ],
                    "size": 36.0,
                    "hardness": 0.5,
                    "opacity": 0.8,
                    "spacing": 0.25,
                    "color": [220, 180, 90, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_mid",
                    "name": "Shading",
                    "blend_mode": "multiply",
                    "opacity": 0.75
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_mid_0",
                    "layer_id": "layer_mid",
                    "points": [
                        { "x": 120.0, "y": 40.0, "pressure": 0.85 },
                        { "x": 320.0, "y": 140.0, "pressure": 0.85 }
                    ],
                    "size": 14.0,
                    "hardness": 0.7,
                    "opacity": 0.7,
                    "spacing": 0.25,
                    "color": [90, 60, 170, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_top",
                    "name": "Highlight",
                    "blend_mode": "overlay",
                    "opacity": 0.6
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_top_1",
                    "layer_id": "layer_top",
                    "points": [
                        { "x": 160.0, "y": 30.0, "pressure": 0.9 },
                        { "x": 300.0, "y": 210.0, "pressure": 0.9 }
                    ],
                    "size": 24.0,
                    "hardness": 0.6,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [240, 230, 120, 255]
                }),
            ),
        ];
        for atom in setup_atoms {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
        }

        // Warm tile cache on `live`
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Live preview on middle Multiply(0.75) layer crossing tile boundary (x=256)
        let mut pts = Vec::new();
        for f in 0..10 {
            pts.push(json!({
                "x": 180.0 + f as f64 * 14.0,
                "y": 70.0 + f as f64 * 6.0,
                "pressure": 0.85
            }));
            let preview = json!({
                "layer_id": "layer_mid",
                "type": "stroke",
                "data": {
                    "points": pts,
                    "size": 10.0,
                    "hardness": 0.75,
                    "opacity": 0.8,
                    "spacing": 0.25,
                    "color": [35, 110, 190, 255]
                }
            })
            .to_string();
            let dirty = live.extend_preview_stroke(&preview).unwrap();
            if let Some(bb) = dirty {
                let _ = live.render_region_rgba(bb).unwrap();
            }
        }
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "multi-layer split preview must not evict cached tiles"
        );

        // Pen-up commit with 2 extra tail points
        pts.push(json!({ "x": 320.0, "y": 130.0, "pressure": 0.8 }));
        pts.push(json!({ "x": 334.0, "y": 136.0, "pressure": 0.75 }));
        let mut commit_atom = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_ml_live_1",
                "layer_id": "layer_mid",
                "points": pts,
                "size": 10.0,
                "hardness": 0.75,
                "opacity": 0.8,
                "spacing": 0.25,
                "color": [35, 110, 190, 255]
            }),
        );
        commit_atom.id = "a_ml_live_1".to_owned();
        let commit_json = serde_json::to_string(&commit_atom).unwrap();
        live.commit_preview(&commit_json).unwrap();
        cold.apply_atom(commit_atom).unwrap();

        let live_after_commit = live.render_region_rgba(viewport).unwrap();
        let cold_after_commit = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "multi-layer promoted commit_preview must not evict cached tiles"
        );
        assert_eq!(
            live_after_commit, cold_after_commit,
            "multi-layer promoted commit_preview must be byte-exact with cold render"
        );

        // 2. Two consecutive direct apply_atom(DrawStroke) calls on layer_mid (reusing warm split cache)
        for (idx, (x0, y0, x1, y1)) in [(190.0, 120.0, 290.0, 170.0), (210.0, 60.0, 310.0, 110.0)]
            .into_iter()
            .enumerate()
        {
            let mut direct_atom = Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": format!("o_ml_direct_{idx}"),
                    "layer_id": "layer_mid",
                    "points": [
                        { "x": x0, "y": y0, "pressure": 0.9 },
                        { "x": x1, "y": y1, "pressure": 0.8 }
                    ],
                    "size": 12.0,
                    "hardness": 0.8,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [180, 50, 70, 255]
                }),
            );
            direct_atom.id = format!("a_ml_direct_{idx}");
            live.apply_atom(direct_atom.clone()).unwrap();
            cold.apply_atom(direct_atom).unwrap();
        }

        let live_after_direct = live.render_region_rgba(viewport).unwrap();
        let cold_after_direct = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "multi-layer direct DrawStroke split stamping must not evict cached tiles"
        );
        assert_eq!(
            live_after_direct, cold_after_direct,
            "multi-layer direct DrawStroke split stamping must be byte-exact with cold render"
        );
    }

    #[test]
    fn layer_property_recomposite_and_smooth_blended_strokes_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_b68", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_b68", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let setup_atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "doc_b68",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.94, "b": 0.90, "a": 1.0 }
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_bg",
                    "layer_id": "layer_default",
                    "points": [
                        { "x": 30.0, "y": 50.0, "pressure": 0.9 },
                        { "x": 420.0, "y": 190.0, "pressure": 0.9 }
                    ],
                    "size": 32.0,
                    "hardness": 0.5,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [220, 170, 80, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_mid",
                    "name": "Mid",
                    "blend_mode": "multiply",
                    "opacity": 0.75
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_mid",
                    "layer_id": "layer_mid",
                    "points": [
                        { "x": 100.0, "y": 40.0, "pressure": 0.85 },
                        { "x": 360.0, "y": 180.0, "pressure": 0.85 }
                    ],
                    "size": 18.0,
                    "hardness": 0.7,
                    "opacity": 0.8,
                    "spacing": 0.25,
                    "color": [70, 90, 190, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_top",
                    "name": "Top",
                    "blend_mode": "overlay",
                    "opacity": 0.6
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_top",
                    "layer_id": "layer_top",
                    "points": [
                        { "x": 140.0, "y": 30.0, "pressure": 0.9 },
                        { "x": 340.0, "y": 210.0, "pressure": 0.9 }
                    ],
                    "size": 24.0,
                    "hardness": 0.6,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [240, 230, 110, 255]
                }),
            ),
        ];
        for atom in setup_atoms {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
        }

        // Warm both viewport tiles on `live`
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Layer SetProperty (opacity, blend_mode, visible false -> true) with zero tile evictions
        let prop_atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.35 }),
            ),
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "blend_mode", "value": "screen" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "visible", "value": false }),
            ),
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "visible", "value": true }),
            ),
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.8 }),
            ),
        ];
        for atom in prop_atoms {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            let live_px = live.render_region_rgba(viewport).unwrap();
            let cold_px = cold.render_region_rgba(viewport).unwrap();
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "layer SetProperty recomposite must not evict cached tiles"
            );
            assert_eq!(
                live_px, cold_px,
                "layer SetProperty recomposite must be byte-exact with cold render"
            );
        }

        // 2. Direct smooth + blended DrawStroke on middle layer & top layer
        for (idx, lid) in ["layer_mid", "layer_top"].into_iter().enumerate() {
            let stroke = Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": format!("o_smooth_blend_{idx}"),
                    "layer_id": lid,
                    "smooth": true,
                    "blend_mode": "multiply",
                    "points": [
                        { "x": 180.0 + idx as f64 * 20.0, "y": 70.0, "pressure": 0.8 },
                        { "x": 230.0 + idx as f64 * 20.0, "y": 110.0, "pressure": 0.9 },
                        { "x": 280.0 + idx as f64 * 20.0, "y": 90.0, "pressure": 0.85 },
                        { "x": 330.0 + idx as f64 * 20.0, "y": 140.0, "pressure": 0.75 }
                    ],
                    "size": 14.0,
                    "hardness": 0.7,
                    "opacity": 0.8,
                    "spacing": 0.25,
                    "color": [50, 130, 200, 255]
                }),
            );
            live.apply_atom(stroke.clone()).unwrap();
            cold.apply_atom(stroke).unwrap();
        }
        let live_after_sb = live.render_region_rgba(viewport).unwrap();
        let cold_after_sb = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "smooth + blended direct DrawStroke must not evict cached tiles"
        );
        assert_eq!(
            live_after_sb, cold_after_sb,
            "smooth + blended direct DrawStroke must be byte-exact with cold render"
        );
    }

    #[test]
    fn undo_redo_stroke_tile_snapshots_avoid_eviction_and_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_b69", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_b69", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let setup_atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "doc_b69",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.94, "b": 0.90, "a": 1.0 }
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_bg",
                    "layer_id": "layer_default",
                    "points": [
                        { "x": 30.0, "y": 50.0, "pressure": 0.9 },
                        { "x": 420.0, "y": 190.0, "pressure": 0.9 }
                    ],
                    "size": 30.0,
                    "hardness": 0.5,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [220, 170, 80, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_mid",
                    "name": "Mid",
                    "blend_mode": "multiply",
                    "opacity": 0.75
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_top",
                    "name": "Top",
                    "blend_mode": "overlay",
                    "opacity": 0.6
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_top",
                    "layer_id": "layer_top",
                    "points": [
                        { "x": 140.0, "y": 30.0, "pressure": 0.9 },
                        { "x": 340.0, "y": 210.0, "pressure": 0.9 }
                    ],
                    "size": 24.0,
                    "hardness": 0.6,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [240, 230, 110, 255]
                }),
            ),
        ];
        for atom in setup_atoms {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
        }

        // Warm viewport tiles
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Live preview + promoted commit on layer_mid
        let mut pts = Vec::new();
        for f in 0..5 {
            pts.push(json!({ "x": 200.0 + f as f64 * 18.0, "y": 80.0 + f as f64 * 10.0, "pressure": 0.85 }));
            let preview = json!({
                "layer_id": "layer_mid",
                "type": "stroke",
                "data": {
                    "points": pts,
                    "size": 12.0,
                    "hardness": 0.75,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [35, 110, 190, 255]
                }
            })
            .to_string();
            let _ = live.extend_preview_stroke(&preview).unwrap();
        }
        let mut s1 = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_ur_1",
                "layer_id": "layer_mid",
                "points": pts,
                "size": 12.0,
                "hardness": 0.75,
                "opacity": 0.85,
                "spacing": 0.25,
                "color": [35, 110, 190, 255]
            }),
        );
        s1.id = "a_ur_1".to_owned();
        live.commit_preview(&serde_json::to_string(&s1).unwrap())
            .unwrap();
        cold.apply_atom(s1).unwrap();

        // 2. Direct DrawStroke on layer_mid
        let mut s2 = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_ur_2",
                "layer_id": "layer_mid",
                "points": [
                    { "x": 160.0, "y": 140.0, "pressure": 0.85 },
                    { "x": 310.0, "y": 180.0, "pressure": 0.85 }
                ],
                "size": 14.0,
                "hardness": 0.7,
                "opacity": 0.8,
                "spacing": 0.25,
                "color": [180, 50, 70, 255]
            }),
        );
        s2.id = "a_ur_2".to_owned();
        live.apply_atom(s2.clone()).unwrap();
        cold.apply_atom(s2).unwrap();

        // 3. Undo s2, then Undo s1 -> zero cache misses & byte-exact with cold render
        for target in ["a_ur_2", "a_ur_1"] {
            let rev = Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": target }),
            );
            live.apply_atom(rev.clone()).unwrap();
            cold.apply_atom(rev).unwrap();
            let live_px = live.render_region_rgba(viewport).unwrap();
            let cold_px = cold.render_region_rgba(viewport).unwrap();
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "LIFO Revert of {target} must not evict cached tiles"
            );
            assert_eq!(
                live_px, cold_px,
                "LIFO Revert of {target} must be byte-exact with cold render"
            );
        }

        // 4. Redo s1, then Redo s2 -> zero cache misses & byte-exact with cold render
        for target in ["a_ur_1", "a_ur_2"] {
            let reap = Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": target }),
            );
            live.apply_atom(reap.clone()).unwrap();
            cold.apply_atom(reap).unwrap();
            let live_px = live.render_region_rgba(viewport).unwrap();
            let cold_px = cold.render_region_rgba(viewport).unwrap();
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "LIFO Reapply of {target} must not evict cached tiles"
            );
            assert_eq!(
                live_px, cold_px,
                "LIFO Reapply of {target} must be byte-exact with cold render"
            );
        }

        // 5. Out-of-order Revert (s1 while s2 is on top) cleanly falls back & stays byte-exact
        let ooo_rev = Atom::new(
            yanshi_core::AtomKind::Revert,
            "u",
            "s",
            json!({ "target": "a_ur_1" }),
        );
        live.apply_atom(ooo_rev.clone()).unwrap();
        cold.apply_atom(ooo_rev).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "out-of-order Revert fallback must be byte-exact with cold render"
        );
    }

    #[test]
    fn erase_and_artistic_stroke_avoid_eviction_and_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_b70", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_b70", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let setup = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "doc_b70",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.94, "b": 0.90, "a": 1.0 }
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_bg",
                    "layer_id": "layer_default",
                    "points": [
                        { "x": 40.0, "y": 60.0, "pressure": 0.9 },
                        { "x": 380.0, "y": 180.0, "pressure": 0.9 }
                    ],
                    "size": 36.0,
                    "hardness": 0.5,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [220, 180, 90, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_mid",
                    "name": "Mid",
                    "blend_mode": "multiply",
                    "opacity": 0.75
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_mid",
                    "layer_id": "layer_mid",
                    "points": [
                        { "x": 80.0, "y": 50.0, "pressure": 0.9 },
                        { "x": 340.0, "y": 200.0, "pressure": 0.9 }
                    ],
                    "size": 32.0,
                    "hardness": 0.6,
                    "opacity": 0.9,
                    "spacing": 0.25,
                    "color": [80, 120, 200, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_top",
                    "name": "Top"
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_top",
                    "layer_id": "layer_top",
                    "points": [
                        { "x": 100.0, "y": 80.0, "pressure": 0.9 },
                        { "x": 320.0, "y": 160.0, "pressure": 0.9 }
                    ],
                    "size": 28.0,
                    "hardness": 0.7,
                    "opacity": 0.9,
                    "spacing": 0.25,
                    "color": [210, 60, 70, 255]
                }),
            ),
        ];
        live.apply_segment(setup.clone()).unwrap();
        cold.apply_segment(setup).unwrap();
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Erase on middle Multiply layer -> zero cache misses & byte-exact
        let mut er_mid = Atom::new(
            yanshi_core::AtomKind::Erase,
            "u",
            "s",
            json!({
                "object_id": "er_mid_1",
                "layer_id": "layer_mid",
                "points": [[120.0, 80.0, 0.9], [280.0, 170.0, 0.8]],
                "size": 24.0,
                "hardness": 0.6,
                "opacity": 0.85
            }),
        );
        er_mid.id = "a_er_mid".to_owned();
        live.apply_atom(er_mid.clone()).unwrap();
        cold.apply_atom(er_mid).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "incremental Erase on middle Multiply layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental Erase must not evict cached tiles"
        );

        // 2. Undo & Redo of Erase -> zero cache misses & byte-exact
        for (kind, label) in [
            (yanshi_core::AtomKind::Revert, "Revert"),
            (yanshi_core::AtomKind::Reapply, "Reapply"),
        ] {
            let op = Atom::new(kind, "u", "s", json!({ "target": "a_er_mid" }));
            live.apply_atom(op.clone()).unwrap();
            cold.apply_atom(op).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "LIFO {label} of Erase must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "LIFO {label} of Erase must not evict cached tiles"
            );
        }

        // 3. Configured artistic DrawStroke (curves + dynamics + wet paint mixing) on layer_mid
        //    even AFTER an Erase exists in the document -> zero cache misses & byte-exact
        let art = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_art_1",
                "layer_id": "layer_mid",
                "points": [
                    { "x": 140.0, "y": 70.0, "pressure": 0.7 },
                    { "x": 220.0, "y": 120.0, "pressure": 1.0 },
                    { "x": 300.0, "y": 150.0, "pressure": 0.6 }
                ],
                "size": 18.0,
                "hardness": 0.65,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [40, 150, 110, 230],
                "appearance": {
                    "curves": {
                        "size": [[0.0, 0.4], [0.5, 1.0], [1.0, 0.3]],
                        "opacity": [[0.0, 0.6], [1.0, 1.0]]
                    },
                    "dynamics": {
                        "jitter": 3.0,
                        "scatter": 0.15,
                        "size_variance": 0.15,
                        "seed": 77,
                        "texture": { "kind": "paper", "scale": 12.0, "strength": 0.35 }
                    },
                    "paint": {
                        "wetness": 0.25,
                        "mixing": 0.2,
                        "paint_load": 0.85
                    }
                }
            }),
        );
        live.apply_atom(art.clone()).unwrap();
        cold.apply_atom(art).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "incremental artistic StrokeAppearance on Multiply layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental artistic StrokeAppearance must not evict cached tiles"
        );

        // 4. DrawShape + DrawText on layer_mid -> zero cache misses & byte-exact, plus Undo/Redo
        let mut shape = Atom::new(
            yanshi_core::AtomKind::DrawShape,
            "u",
            "s",
            json!({
                "object_id": "o_shape_1",
                "layer_id": "layer_mid",
                "shape": "rect",
                "bbox": [160.0, 90.0, 120.0, 70.0],
                "color": [230, 120, 40, 220],
                "stroke_width": 4.0,
                "stroke_color": [30, 40, 60, 255]
            }),
        );
        shape.id = "a_shape_1".to_owned();
        live.apply_atom(shape.clone()).unwrap();
        cold.apply_atom(shape).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "incremental DrawShape on Multiply layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental DrawShape must not evict cached tiles"
        );

        let mut text = Atom::new(
            yanshi_core::AtomKind::DrawText,
            "u",
            "s",
            json!({
                "object_id": "o_text_1",
                "layer_id": "layer_mid",
                "text": "Hi",
                "position": [200.0, 110.0],
                "font_size": 24.0,
                "color": [20, 30, 40, 255]
            }),
        );
        text.id = "a_text_1".to_owned();
        live.apply_atom(text.clone()).unwrap();
        cold.apply_atom(text).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "incremental DrawText on Multiply layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental DrawText must not evict cached tiles"
        );

        // Undo text & shape -> zero cache misses & byte-exact
        for target in ["a_text_1", "a_shape_1"] {
            let rev = Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": target }),
            );
            live.apply_atom(rev.clone()).unwrap();
            cold.apply_atom(rev).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "LIFO Revert of {target} must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "LIFO Revert of {target} must not evict cached tiles"
            );
        }

        // 5. SetProperty (opacity) + Revert + Reapply -> zero cache misses & byte-exact
        let mut set_op = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.35 }),
        );
        set_op.id = "a_prop_op".to_owned();
        live.apply_atom(set_op.clone()).unwrap();
        cold.apply_atom(set_op).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "SetProperty opacity must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "SetProperty opacity must not evict cached tiles"
        );

        for (kind, label) in [
            (yanshi_core::AtomKind::Revert, "Revert"),
            (yanshi_core::AtomKind::Reapply, "Reapply"),
        ] {
            let op = Atom::new(kind, "u", "s", json!({ "target": "a_prop_op" }));
            live.apply_atom(op.clone()).unwrap();
            cold.apply_atom(op).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "{label} of layer SetProperty must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "{label} of layer SetProperty must not evict cached tiles"
            );
        }
    }

    #[test]
    fn zero_eviction_object_drag_and_live_erase_preview_are_byte_exact() {
        let setup = |k: &mut Kernel| {
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "d_b71",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.95, "g": 0.95, "b": 0.95, "a": 1.0 }
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "name": "mid", "z_index": 1, "blend_mode": "multiply", "opacity": 0.75 }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({ "layer_id": "layer_top", "name": "top", "z_index": 2, "opacity": 0.85 }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "bg_mid",
                    "layer_id": "layer_mid",
                    "z_index": 1,
                    "points": [{ "x": 60.0, "y": 60.0 }, { "x": 380.0, "y": 180.0 }],
                    "size": 36.0,
                    "hardness": 0.7,
                    "color": [210, 80, 50, 230]
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u",
                "s",
                json!({
                    "object_id": "drag_shape",
                    "layer_id": "layer_mid",
                    "z_index": 10,
                    "shape": "rect",
                    "bbox": [120.0, 70.0, 90.0, 60.0],
                    "color": [40, 140, 220, 220],
                    "stroke_width": 4.0,
                    "stroke_color": [20, 30, 60, 255]
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "drag_stroke",
                    "layer_id": "layer_top",
                    "z_index": 10,
                    "points": [{ "x": 140.0, "y": 80.0 }, { "x": 260.0, "y": 140.0 }],
                    "size": 20.0,
                    "hardness": 0.6,
                    "color": [40, 180, 90, 220]
                }),
            ))
            .unwrap();
        };

        let mut live = Kernel::new("d_b71", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("d_b71", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        setup(&mut live);
        setup(&mut cold);

        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap()
        );
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Move drag_shape on Multiply middle layer + Revert + Reapply (O(1) fold + 0 cache misses)
        let mut mv1 = Atom::new(
            yanshi_core::AtomKind::Move,
            "u",
            "s",
            json!({ "object_id": "drag_shape", "delta": { "dx": 24.0, "dy": 14.0 } }),
        );
        mv1.id = "a_mv_1".to_owned();
        let mut mv2 = Atom::new(
            yanshi_core::AtomKind::Move,
            "u",
            "s",
            json!({ "object_id": "drag_shape", "delta": { "dx": 18.0, "dy": -8.0 } }),
        );
        mv2.id = "a_mv_2".to_owned();
        for atom in [mv1, mv2] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "Move on Multiply layer must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "Move on Multiply layer must not evict cached tiles"
            );
        }

        let (_, _, full_before_undo, _) = live.fold_counters();
        for (kind, target, label) in [
            (yanshi_core::AtomKind::Revert, "a_mv_2", "Revert mv2"),
            (yanshi_core::AtomKind::Revert, "a_mv_1", "Revert mv1"),
            (yanshi_core::AtomKind::Reapply, "a_mv_1", "Reapply mv1"),
        ] {
            let op = Atom::new(kind, "u", "s", json!({ "target": target }));
            live.apply_atom(op.clone()).unwrap();
            cold.apply_atom(op).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "{label} must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "{label} must not evict cached tiles"
            );
        }
        let (_, _, full_after_undo, _) = live.fold_counters();
        assert_eq!(
            full_after_undo, full_before_undo,
            "Move Revert/Reapply must fold incrementally without full replay"
        );

        // 2. Transform drag_stroke on top layer -> 0 cache misses & byte-exact
        let tf = Atom::new(
            yanshi_core::AtomKind::Transform,
            "u",
            "s",
            json!({
                "object_id": "drag_stroke",
                "transform": { "matrix": [1.0, 0.0, 0.0, 1.0, 32.0, 18.0] }
            }),
        );
        live.apply_atom(tf.clone()).unwrap();
        cold.apply_atom(tf).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "Transform on top layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "Transform on top layer must not evict cached tiles"
        );

        // 3. Live eraser preview across multiple frames + commit_preview + Undo/Redo
        let pts_seq: Vec<[f64; 3]> = vec![
            [110.0, 80.0, 0.9],
            [155.0, 100.0, 0.85],
            [210.0, 120.0, 0.95],
            [275.0, 135.0, 0.8],
        ];
        for n in 1..=pts_seq.len() {
            let preview = json!({
                "type": "retouch",
                "layer_id": "layer_mid",
                "z_index": 50,
                "data": {
                    "retouch_type": "erase",
                    "points": &pts_seq[..n],
                    "size": 24.0,
                    "hardness": 0.6,
                    "opacity": 0.85
                }
            });
            let _ = live.extend_preview_stroke(&preview.to_string()).unwrap();
            let _ = live.render_region_rgba(viewport).unwrap();
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "live erase preview frame {n} must not evict cached tiles"
            );
        }
        let mut commit_erase = Atom::new(
            yanshi_core::AtomKind::Erase,
            "u",
            "s",
            json!({
                "object_id": "o_live_er",
                "layer_id": "layer_mid",
                "z_index": 50,
                "points": pts_seq,
                "size": 24.0,
                "hardness": 0.6,
                "opacity": 0.85
            }),
        );
        commit_erase.id = "a_live_er".to_owned();
        live.commit_preview(&serde_json::to_string(&commit_erase).unwrap())
            .unwrap();
        cold.apply_atom(commit_erase).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "commit_preview of live erase must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "commit_preview of live erase must not evict cached tiles"
        );

        for (kind, label) in [
            (yanshi_core::AtomKind::Revert, "Revert"),
            (yanshi_core::AtomKind::Reapply, "Reapply"),
        ] {
            let op = Atom::new(kind, "u", "s", json!({ "target": "a_live_er" }));
            live.apply_atom(op.clone()).unwrap();
            cold.apply_atom(op).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "{label} after live erase commit_preview must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "{label} after live erase commit_preview must not evict cached tiles"
            );
        }
    }

    #[test]
    fn zero_eviction_tombstone_visibility_and_o1_undo_folds_are_byte_exact() {
        let setup = |k: &mut Kernel| {
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "d_b72",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.96, "b": 0.96, "a": 1.0 }
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "name": "mid", "z_index": 1, "blend_mode": "multiply", "opacity": 0.75 }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({ "layer_id": "layer_top", "name": "top", "z_index": 2, "opacity": 0.9 }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "bg_mid",
                    "layer_id": "layer_mid",
                    "z_index": 1,
                    "points": [{ "x": 50.0, "y": 50.0 }, { "x": 380.0, "y": 190.0 }],
                    "size": 34.0,
                    "hardness": 0.7,
                    "color": [210, 70, 50, 230]
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u",
                "s",
                json!({
                    "object_id": "target_shape",
                    "layer_id": "layer_mid",
                    "z_index": 10,
                    "shape": "rect",
                    "bbox": [120.0, 70.0, 96.0, 64.0],
                    "color": [40, 140, 220, 220],
                    "stroke_width": 4.0,
                    "stroke_color": [20, 30, 60, 255]
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "target_stroke",
                    "layer_id": "layer_top",
                    "z_index": 10,
                    "points": [{ "x": 140.0, "y": 80.0 }, { "x": 260.0, "y": 140.0 }],
                    "size": 18.0,
                    "hardness": 0.65,
                    "color": [40, 180, 90, 220]
                }),
            ))
            .unwrap();
        };

        let mut live = Kernel::new("d_b72", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("d_b72", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        setup(&mut live);
        setup(&mut cold);

        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap()
        );
        let misses0 = live.stats().cache_misses;
        let (_, _, full0, _) = live.fold_counters();

        // 1. Layer SetProperty + Revert + Reapply (0 full folds, 0 cache misses, byte-exact)
        let mut lp1 = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.4 }),
        );
        lp1.id = "a_lp1".to_owned();
        let mut lp2 = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.2 }),
        );
        lp2.id = "a_lp2".to_owned();
        for atom in [
            lp1,
            lp2,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_lp2" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_lp1" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": "a_lp1" }),
            ),
        ] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap()
            );
            assert_eq!(live.stats().cache_misses, misses0);
        }

        // 2. Transform + Revert + Reapply (0 full folds, 0 cache misses, byte-exact)
        let mut tf1 = Atom::new(
            yanshi_core::AtomKind::Transform,
            "u",
            "s",
            json!({ "object_id": "target_stroke", "transform": { "matrix": [1.0, 0.0, 0.0, 1.0, 20.0, 12.0] } }),
        );
        tf1.id = "a_tf1".to_owned();
        let mut tf2 = Atom::new(
            yanshi_core::AtomKind::Transform,
            "u",
            "s",
            json!({ "object_id": "target_stroke", "transform": { "matrix": [1.0, 0.0, 0.0, 1.0, 40.0, 24.0] } }),
        );
        tf2.id = "a_tf2".to_owned();
        for atom in [
            tf1,
            tf2,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_tf2" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_tf1" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": "a_tf1" }),
            ),
        ] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap()
            );
            assert_eq!(live.stats().cache_misses, misses0);
        }

        // 3. Object Tombstone + Revert + Reapply + Revert (0 full folds, 0 cache misses, byte-exact)
        let mut tomb = Atom::new(
            yanshi_core::AtomKind::Tombstone,
            "u",
            "s",
            json!({ "object_id": "target_shape" }),
        );
        tomb.id = "a_tomb".to_owned();
        for atom in [
            tomb,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_tomb" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": "a_tomb" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_tomb" }),
            ),
        ] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap()
            );
            assert_eq!(live.stats().cache_misses, misses0);
        }

        // 4. Object SetProperty (visible / enabled) + Revert + Reapply (0 full folds, 0 cache misses, byte-exact)
        let mut hide = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "object_id": "target_shape", "key": "visible", "value": false }),
        );
        hide.id = "a_hide".to_owned();
        let mut disable = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "object_id": "target_shape", "key": "enabled", "value": false }),
        );
        disable.id = "a_disable".to_owned();
        for atom in [
            hide,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_hide" }),
            ),
            disable,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_disable" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": "a_disable" }),
            ),
        ] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap()
            );
            assert_eq!(live.stats().cache_misses, misses0);
        }

        let (_, _, full1, _) = live.fold_counters();
        assert_eq!(
            full1, full0,
            "all Batch 72 Revert/Reapply operations must fold incrementally without full replay"
        );
    }

    #[test]
    fn zero_eviction_layer_stack_background_reorder_tombstone_and_o1_undo_are_byte_exact() {
        let mut atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({
                    "doc_id": "doc_b73",
                    "width": 512,
                    "height": 256,
                    "background": {"r": 250, "g": 248, "b": 244, "a": 255},
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L1", "name": "L1", "z_index": 1, "blend_mode": "multiply", "opacity": 0.75}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L2", "name": "L2", "z_index": 2, "blend_mode": "normal", "opacity": 0.85}),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "s0",
                    "layer_id": "layer_default",
                    "brush": {"type": "round", "size": 24.0, "color": "#2266aa", "opacity": 1.0, "hardness": 0.8},
                    "points": [{"x": 40.0, "y": 40.0, "pressure": 1.0}, {"x": 240.0, "y": 200.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "s1",
                    "layer_id": "L1",
                    "brush": {"type": "round", "size": 28.0, "color": "#dd5533", "opacity": 0.9, "hardness": 0.7},
                    "points": [{"x": 80.0, "y": 180.0, "pressure": 1.0}, {"x": 380.0, "y": 60.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "s2",
                    "layer_id": "L2",
                    "brush": {"type": "round", "size": 22.0, "color": "#22aa66", "opacity": 0.95, "hardness": 0.9},
                    "points": [{"x": 120.0, "y": 50.0, "pressure": 1.0}, {"x": 440.0, "y": 210.0, "pressure": 1.0}]
                }),
            ),
        ];

        let mut kernel = Kernel::new("doc_b73", 256, 512, 256, 64 * 1024 * 1024).unwrap();
        for a in &atoms {
            kernel.apply_atom(a.clone()).unwrap();
        }
        let region = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let _ = kernel.render_region_rgba(region).unwrap();

        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |a: Atom, atoms: &mut Vec<Atom>, kernel: &mut Kernel| {
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
            let hot_px = kernel.render_region_rgba(region).unwrap();
            let mut cold = Kernel::new("doc_b73", 256, 512, 256, 64 * 1024 * 1024).unwrap();
            for x in atoms.iter() {
                cold.apply_atom(x.clone()).unwrap();
            }
            let cold_px = cold.render_region_rgba(region).unwrap();
            assert_eq!(
                hot_px,
                cold_px,
                "pixel mismatch after {:?}",
                atoms.last().unwrap().kind
            );
            assert_eq!(kernel.state().background, cold.state().background);
            assert_eq!(
                kernel.state().alive_layers().len(),
                cold.state().alive_layers().len()
            );
        };

        // 1. SetBackground + Undo + Redo
        let bg1 = Atom::new(
            yanshi_core::AtomKind::SetBackground,
            "u1",
            "s1",
            json!({"background": {"r": 30, "g": 40, "b": 60, "a": 255}}),
        );
        let bg1_id = bg1.id.clone();
        push_and_check(bg1, &mut atoms, &mut kernel);
        let bg2 = Atom::new(
            yanshi_core::AtomKind::SetBackground,
            "u1",
            "s1",
            json!({"background": {"r": 210, "g": 230, "b": 245, "a": 255}}),
        );
        let bg2_id = bg2.id.clone();
        push_and_check(bg2, &mut atoms, &mut kernel);
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": bg2_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": bg1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": bg1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 2. ReorderLayers + Undo + Redo
        let ro1 = Atom::new(
            yanshi_core::AtomKind::ReorderLayers,
            "u1",
            "s1",
            json!({"order": ["L2", "layer_default", "L1"]}),
        );
        let ro1_id = ro1.id.clone();
        push_and_check(ro1, &mut atoms, &mut kernel);
        let ro2 = Atom::new(
            yanshi_core::AtomKind::ReorderLayers,
            "u1",
            "s1",
            json!({"order": ["L1", "L2", "layer_default"]}),
        );
        let ro2_id = ro2.id.clone();
        push_and_check(ro2, &mut atoms, &mut kernel);
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": ro2_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": ro1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": ro1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 3. Cross-layer SetProperty reusing hot layer_stack_split_cache
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L1", "key": "opacity", "value": 0.45}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L2", "key": "blend_mode", "value": "screen"}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 4. Layer Tombstone + Undo + Redo
        let del_l1 = Atom::new(
            yanshi_core::AtomKind::Tombstone,
            "u1",
            "s1",
            json!({"layer_id": "L1"}),
        );
        let del_l1_id = del_l1.id.clone();
        push_and_check(del_l1, &mut atoms, &mut kernel);
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": del_l1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": del_l1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds"
        );
    }

    #[test]
    fn zero_eviction_reorder_objects_and_o1_undo_are_byte_exact() {
        let mut atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({
                    "doc_id": "doc_b74",
                    "width": 512,
                    "height": 256,
                    "background": {"r": 248, "g": 246, "b": 242, "a": 255},
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L1", "name": "L1", "z_index": 1, "blend_mode": "multiply", "opacity": 0.75}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L2", "name": "L2", "z_index": 2, "blend_mode": "normal", "opacity": 0.85}),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "bg_s",
                    "layer_id": "layer_default",
                    "brush": {"type": "round", "size": 30.0, "color": "#225588", "opacity": 1.0, "hardness": 0.8},
                    "points": [{"x": 40.0, "y": 40.0, "pressure": 1.0}, {"x": 240.0, "y": 200.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "a1",
                    "layer_id": "L1",
                    "brush": {"type": "round", "size": 36.0, "color": "#dd3322", "opacity": 0.9, "hardness": 0.9},
                    "points": [{"x": 80.0, "y": 80.0, "pressure": 1.0}, {"x": 180.0, "y": 140.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "a2",
                    "layer_id": "L1",
                    "brush": {"type": "round", "size": 36.0, "color": "#22aa44", "opacity": 0.9, "hardness": 0.9},
                    "points": [{"x": 100.0, "y": 70.0, "pressure": 1.0}, {"x": 160.0, "y": 160.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "a3",
                    "layer_id": "L1",
                    "brush": {"type": "round", "size": 36.0, "color": "#3366ee", "opacity": 0.9, "hardness": 0.9},
                    "points": [{"x": 90.0, "y": 110.0, "pressure": 1.0}, {"x": 190.0, "y": 110.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "top_s",
                    "layer_id": "L2",
                    "brush": {"type": "round", "size": 24.0, "color": "#eeaa22", "opacity": 0.7, "hardness": 0.8},
                    "points": [{"x": 110.0, "y": 60.0, "pressure": 1.0}, {"x": 170.0, "y": 180.0, "pressure": 1.0}]
                }),
            ),
        ];

        let mut kernel = Kernel::new("doc_b74", 256, 512, 256, 64 * 1024 * 1024).unwrap();
        for a in &atoms {
            kernel.apply_atom(a.clone()).unwrap();
        }
        let region = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let _ = kernel.render_region_rgba(region).unwrap();

        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |a: Atom, atoms: &mut Vec<Atom>, kernel: &mut Kernel| {
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
            let hot_px = kernel.render_region_rgba(region).unwrap();
            let mut cold = Kernel::new("doc_b74", 256, 512, 256, 64 * 1024 * 1024).unwrap();
            for x in atoms.iter() {
                cold.apply_atom(x.clone()).unwrap();
            }
            let cold_px = cold.render_region_rgba(region).unwrap();
            assert_eq!(
                hot_px,
                cold_px,
                "pixel mismatch after {:?}",
                atoms.last().unwrap().kind
            );
        };

        let r1 = Atom::new(
            yanshi_core::AtomKind::ReorderObjects,
            "u1",
            "s1",
            json!({"order": ["a2", "a3", "a1"]}),
        );
        let r1_id = r1.id.clone();
        push_and_check(r1, &mut atoms, &mut kernel);

        let r2 = Atom::new(
            yanshi_core::AtomKind::ReorderObjects,
            "u1",
            "s1",
            json!({"order": ["a3", "a2", "a1"]}),
        );
        let r2_id = r2.id.clone();
        push_and_check(r2, &mut atoms, &mut kernel);

        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": r2_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": r1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": r1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds"
        );
    }

    #[test]
    fn zero_eviction_b75_props_create_layer_supersede_are_byte_exact() {
        let mut kernel = Kernel::new("doc_b75_test", 128, 256, 256, 16 * 1024 * 1024).unwrap();
        let mut atoms: Vec<Atom> = Vec::new();
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);

        let setup = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({"document_id": "doc_b75_test", "width": 256, "height": 256, "background": "#faf6f0"}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L0", "name": "L0", "z_index": 0, "blend_mode": "normal", "opacity": 0.9}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L1", "name": "L1", "z_index": 10, "blend_mode": "multiply", "opacity": 0.75}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L2", "name": "L2", "z_index": 20, "blend_mode": "normal", "opacity": 0.85}),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "base_rect",
                    "layer_id": "L0",
                    "z_index": 1,
                    "shape": "rect",
                    "geometry": {"x": 20.0, "y": 20.0, "w": 180.0, "h": 180.0},
                    "fill": "#2980b9",
                    "opacity": 0.8,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "mid_a",
                    "layer_id": "L1",
                    "z_index": 10,
                    "shape": "rect",
                    "geometry": {"x": 50.0, "y": 50.0, "w": 120.0, "h": 120.0},
                    "fill": "#c0392b",
                    "opacity": 0.85,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "mid_b",
                    "layer_id": "L1",
                    "z_index": 20,
                    "shape": "rect",
                    "geometry": {"x": 80.0, "y": 80.0, "w": 120.0, "h": 120.0},
                    "fill": "#27ae60",
                    "opacity": 0.85,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "top_rect",
                    "layer_id": "L2",
                    "z_index": 1,
                    "shape": "rect",
                    "geometry": {"x": 100.0, "y": 40.0, "w": 100.0, "h": 140.0},
                    "fill": "#8e44ad",
                    "opacity": 0.5,
                }),
            ),
        ];
        for mut a in setup {
            a.seq = (atoms.len() as u64) + 1;
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
        }
        let _ = kernel.render_region(full).unwrap();

        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |mut a: Atom, atoms: &mut Vec<Atom>, kernel: &mut Kernel| -> String {
            a.seq = (atoms.len() as u64) + 1;
            let id = a.id.clone();
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
            let got = kernel.render_region(full).unwrap();
            let mut cold = Kernel::new("doc_b75_test", 128, 256, 256, 16 * 1024 * 1024).unwrap();
            for ca in atoms.iter() {
                cold.apply_atom(ca.clone()).unwrap();
            }
            let expected = cold.render_region(full).unwrap();
            assert_eq!(got.rgba8, expected.rgba8, "mismatch after atom {id}");
            id
        };

        // 1. Layer name + locked + Revert/Reapply
        let name_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L1", "key": "name", "value": "Renamed"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let lock_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L1", "key": "locked", "value": true}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": lock_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": name_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": name_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 2. Empty CreateLayer + Revert + Reapply
        let tmp_layer_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L_tmp", "name": "Tmp", "z_index": 99}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": tmp_layer_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": tmp_layer_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 3. Layer z_index + Revert + Reapply
        let lz_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L1", "key": "z_index", "value": 30}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": lz_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": lz_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 4. Object fill + opacity + locked + Revert/Reapply
        let fill_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mid_b", "key": "fill", "value": "#f39c12"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let obj_lock_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mid_b", "key": "locked", "value": true}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": obj_lock_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": fill_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": fill_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 5. Object Supersede + Revert + Reapply
        let sup_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Supersede,
                "u1",
                "s1",
                json!({
                    "object_id": "mid_b",
                    "data": {
                        "shape": "rect",
                        "geometry": {"x": 60.0, "y": 60.0, "w": 130.0, "h": 110.0},
                        "fill": "#16a085",
                        "opacity": 0.7,
                    }
                }),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": sup_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": sup_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 6. Object z_index + Revert + Reapply
        let oz_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mid_b", "key": "z_index", "value": 5}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": oz_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": oz_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds"
        );
    }

    #[test]
    fn zero_eviction_b76_cross_layer_move_alpha_lock_transform_are_byte_exact() {
        let mut kernel = Kernel::new("doc_b76_test", 128, 256, 256, 16 * 1024 * 1024).unwrap();
        let mut atoms: Vec<Atom> = Vec::new();
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);

        let setup = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({"document_id": "doc_b76_test", "width": 256, "height": 256, "background": "#faf6f0"}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L0", "name": "L0", "z_index": 0, "blend_mode": "normal", "opacity": 0.9}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L1", "name": "L1", "z_index": 10, "blend_mode": "multiply", "opacity": 0.75}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L2", "name": "L2", "z_index": 20, "blend_mode": "normal", "opacity": 0.85}),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "base_rect",
                    "layer_id": "L0",
                    "z_index": 1,
                    "shape": "rect",
                    "geometry": {"x": 20.0, "y": 20.0, "w": 200.0, "h": 200.0},
                    "fill": "#2980b9",
                    "opacity": 0.8,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "mover",
                    "layer_id": "L1",
                    "z_index": 10,
                    "shape": "rect",
                    "geometry": {"x": 60.0, "y": 60.0, "w": 140.0, "h": 140.0},
                    "fill": "#e67e22",
                    "opacity": 0.85,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "top_rect",
                    "layer_id": "L2",
                    "z_index": 1,
                    "shape": "rect",
                    "geometry": {"x": 100.0, "y": 40.0, "w": 110.0, "h": 150.0},
                    "fill": "#8e44ad",
                    "opacity": 0.5,
                }),
            ),
        ];
        for mut a in setup {
            a.seq = (atoms.len() as u64) + 1;
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
        }
        let _ = kernel.render_region_rgba(full).unwrap();

        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |mut a: Atom, atoms: &mut Vec<Atom>, kernel: &mut Kernel| -> String {
            a.seq = (atoms.len() as u64) + 1;
            let id = a.id.clone();
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
            let got = kernel.render_region_rgba(full).unwrap();
            let mut cold = Kernel::new("doc_b76_test", 128, 256, 256, 16 * 1024 * 1024).unwrap();
            for ca in atoms.iter() {
                cold.apply_atom(ca.clone()).unwrap();
            }
            let expected = cold.render_region_rgba(full).unwrap();
            assert_eq!(got, expected, "mismatch after atom {id}");
            id
        };

        // 1. Cross-layer move L1 -> L2 -> L0 + Revert + Reapply
        let m1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mover", "key": "layer_id", "value": "L2"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let m2 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mover", "key": "layer_id", "value": "L0"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": m2}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": m1}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": m1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 2. Layer alpha_lock + Revert + Reapply
        let al_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L2", "key": "alpha_lock", "value": true}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": al_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": al_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 3. Object SetProperty("transform") + Revert + Reapply
        let tf_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mover", "key": "transform", "value": [1.0, 0.0, 0.0, 1.0, 18.0, -12.0]}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": tf_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": tf_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds"
        );
    }

    #[test]
    fn zero_eviction_b77_selection_and_mask_ops_are_byte_exact() {
        let mut kernel = Kernel::new("doc_b77_test", 128, 256, 256, 32 * 1024 * 1024).unwrap();
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);
        let mut atoms: Vec<Atom> = Vec::new();
        let mut blobs: Vec<Vec<u8>> = Vec::new();

        let make_l8_patch = |w: u32, h: u32, val: u8| -> Vec<u8> {
            let mut px = vec![0u8; (w * h) as usize];
            for y in 2..h.saturating_sub(2) {
                for x in 2..w.saturating_sub(2) {
                    px[(y * w + x) as usize] = val;
                }
            }
            yanshi_render::png::encode_png_l8(w, h, &px).expect("encode_png_l8")
        };

        let mut push_seed = |a: Atom, k: &mut Kernel| {
            let rep = k.apply_atom(a.clone()).unwrap();
            let applied = k.log.by_seq(rep.seq).unwrap().clone();
            atoms.push(applied);
        };
        push_seed(
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({"document_id": "doc_b77_test", "width": 256, "height": 256, "background": "#faf6f0"}),
            ),
            &mut kernel,
        );
        for (lid, z, blend) in [
            ("l0", 10, "normal"),
            ("l1", 20, "multiply"),
            ("l2", 30, "normal"),
        ] {
            push_seed(
                Atom::new(
                    yanshi_core::AtomKind::CreateLayer,
                    "u1",
                    "s1",
                    json!({"layer_id": lid, "name": lid, "z_index": z, "blend_mode": blend, "opacity": 0.85}),
                ),
                &mut kernel,
            );
        }
        for i in 0..12usize {
            let lid = ["l0", "l1", "l2"][i % 3];
            let x = 20.0 + (i as f64) * 14.0;
            let y = 24.0 + ((i * 23) % 160) as f64;
            push_seed(
                Atom::new(
                    yanshi_core::AtomKind::DrawStroke,
                    "u1",
                    "s1",
                    json!({
                        "object_id": format!("s_{i}"),
                        "layer_id": lid,
                        "z_index": (i as i64) * 2,
                        "brush": {"size": 18.0, "color": "#c0392b", "opacity": 0.7, "hardness": 0.75},
                        "points": [[x, y, 1.0], [x + 48.0, y + 32.0, 0.9]],
                    }),
                ),
                &mut kernel,
            );
        }
        let _ = kernel.render_region_rgba(full).unwrap();
        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check =
            |a: Atom, atoms: &mut Vec<Atom>, blobs: &[Vec<u8>], k: &mut Kernel| -> String {
                let rep = k.apply_atom(a).unwrap();
                let applied = k.log.by_seq(rep.seq).unwrap().clone();
                let id = applied.id.clone();
                atoms.push(applied);
                let actual = k.render_region_rgba(full).unwrap();

                let mut fresh =
                    Kernel::new("doc_b77_test", 128, 256, 256, 32 * 1024 * 1024).unwrap();
                for b in blobs {
                    fresh.blob_put(b).unwrap();
                }
                for item in atoms.iter() {
                    fresh.apply_atom(item.clone()).unwrap();
                }
                let expected = fresh.render_region_rgba(full).unwrap();
                assert_eq!(actual, expected, "mismatch after atom {id}");
                id
            };

        // 1. Selection lifecycle (CreateSelection -> UpdateSelection -> Tombstone -> Revert/Reapply)
        let cs_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateSelection,
                "u1",
                "s1",
                json!({"selection_id": "sel_1", "shape": {"kind": "rect", "x": 16, "y": 16, "w": 120, "h": 120}}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let us_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::UpdateSelection,
                "u1",
                "s1",
                json!({"selection_id": "sel_1", "invert": true, "feather": 2.0}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let ts_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Tombstone,
                "u1",
                "s1",
                json!({"selection_id": "sel_1"}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        for tid in [ts_id.clone(), us_id.clone(), cs_id.clone()] {
            push_and_check(
                Atom::new(
                    yanshi_core::AtomKind::Revert,
                    "u1",
                    "s1",
                    json!({"target": tid}),
                ),
                &mut atoms,
                &blobs,
                &mut kernel,
            );
        }
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": cs_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": cs_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );

        // 2. Unattached mask CreateMask -> DeleteMask -> Revert/Reapply
        let cm_unattached = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateMask,
                "u1",
                "s1",
                json!({"mask_id": "m_unused", "shape": {"kind": "rect", "x": 10, "y": 10, "w": 64, "h": 64}}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let dm_unattached = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::DeleteMask,
                "u1",
                "s1",
                json!({"mask_id": "m_unused"}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": dm_unattached}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": cm_unattached}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );

        // 3. Attached mask: CreateMask -> SetProperty(mask_id) -> UpdateMask patches -> Revert/Reapply -> detach -> Revert
        let p1_bytes = make_l8_patch(48, 48, 220);
        let p1_hash = kernel.blob_put(&p1_bytes).unwrap();
        blobs.push(p1_bytes);
        let p2_bytes = make_l8_patch(48, 48, 180);
        let p2_hash = kernel.blob_put(&p2_bytes).unwrap();
        blobs.push(p2_bytes);

        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateMask,
                "u1",
                "s1",
                json!({"mask_id": "m_live", "shape": {"kind": "rect", "x": 32, "y": 32, "w": 160, "h": 160}}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let attach_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "l1", "key": "mask_id", "value": "m_live"}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let um1_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::UpdateMask,
                "u1",
                "s1",
                json!({
                    "mask_id": "m_live",
                    "patch": {"bbox": [40, 40, 48, 48], "target_u8": 0, "op": "lerp_deposit", "blob": p1_hash}
                }),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let um2_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::UpdateMask,
                "u1",
                "s1",
                json!({
                    "mask_id": "m_live",
                    "patch": {"bbox": [96, 80, 48, 48], "target_u8": 255, "op": "lerp_deposit", "blob": p2_hash}
                }),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": um2_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": um2_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": um2_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": um1_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": attach_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": attach_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses across all B77 selection & mask ops"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds across all B77 selection & mask ops"
        );
    }

    #[test]
    fn zero_eviction_b78_metadata_anchors_styles_collab_are_byte_exact() {
        let mut kernel = Kernel::new("doc_b78_test", 128, 256, 256, 32 * 1024 * 1024).unwrap();
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);
        let mut atoms: Vec<Atom> = Vec::new();

        let mut push_seed = |a: Atom, k: &mut Kernel| {
            let rep = k.apply_atom(a).unwrap();
            atoms.push(k.log.by_seq(rep.seq).unwrap().clone());
        };
        push_seed(
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({"document_id": "doc_b78_test", "width": 256, "height": 256, "background": "#faf6f0"}),
            ),
            &mut kernel,
        );
        push_seed(
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "l0", "name": "L0", "z_index": 10}),
            ),
            &mut kernel,
        );
        push_seed(
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "s_0",
                    "layer_id": "l0",
                    "z_index": 1,
                    "brush": {"size": 16.0, "color": "#2980b9", "opacity": 0.8, "hardness": 0.7},
                    "points": [[32.0, 32.0, 1.0], [180.0, 160.0, 0.9]],
                }),
            ),
            &mut kernel,
        );
        let _ = kernel.render_region_rgba(full).unwrap();
        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |a: Atom, atoms: &mut Vec<Atom>, k: &mut Kernel| -> String {
            let rep = k.apply_atom(a).unwrap();
            let applied = k.log.by_seq(rep.seq).unwrap().clone();
            let id = applied.id.clone();
            atoms.push(applied);
            let actual = k.render_region_rgba(full).unwrap();

            let mut fresh = Kernel::new("doc_b78_test", 128, 256, 256, 32 * 1024 * 1024).unwrap();
            for item in atoms.iter() {
                fresh.apply_atom(item.clone()).unwrap();
            }
            let expected = fresh.render_region_rgba(full).unwrap();
            assert_eq!(actual, expected, "mismatch after atom {id}");
            id
        };

        let a1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetAnchor,
                "u1",
                "s1",
                json!({"name": "p1", "x": 100.0, "y": 120.0, "note": "n1"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let a2 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::DeleteAnchor,
                "u1",
                "s1",
                json!({"name": "p1"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": a2}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": a1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        let st1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateStyle,
                "u1",
                "s1",
                json!({"style_id": "st1", "name": "Ink"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let st_del = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Tombstone,
                "u1",
                "s1",
                json!({"style_id": "st1"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": st_del}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": st1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        let c1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Comment,
                "u1",
                "s1",
                json!({"text": "note"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": c1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        let ck1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateCheckpoint,
                "u1",
                "s1",
                json!({"checkpoint_id": "ck1", "name": "v1"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": ck1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        let md1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "l0", "key": "metadata", "value": {"tag": "hero"}}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": md1}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": md1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses across all B78 metadata/anchor/style/collab ops"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds across all B78 metadata/anchor/style/collab ops"
        );
    }

    #[test]
    fn zero_eviction_b79_symmetry_and_transformed_strokes_are_byte_exact() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b79", 128, 256, 256, 64 * 1024 * 1024).expect("new");
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let mut push = |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| {
            let mut a =
                Atom::new(kind, "human:1", "session:a", payload).with_id(format!("a_{seq}"));
            a.seq = seq;
            seq += 1;
            log.push(a.clone());
            k.apply_atom(a).expect("apply");
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            json!({ "width": 256, "height": 256 }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            json!({ "layer_id": "L1", "z_index": 0 }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            json!({ "layer_id": "L2", "z_index": 1, "opacity": 0.85 }),
        );
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);
        let blank = k.render_region_rgba(full).expect("warm");
        let misses_before = k.stats().cache_misses;
        let full_before = k.fold_counters().2;

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| -> Vec<u8> {
            let live = k.render_region_rgba(full).expect("live");
            let mut cold =
                Kernel::new("doc_b79_cold", 128, 256, 256, 64 * 1024 * 1024).expect("cold new");
            for a in log {
                cold.apply_atom(a.clone()).expect("cold apply");
            }
            let expected = cold.render_region_rgba(full).expect("cold");
            assert_eq!(live, expected, "mismatch at {label}");
            live
        };

        // 1. Vertical symmetry stroke on top layer L2 (LayerSplit due to opacity < 1)
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            json!({
                "object_id": "s_vert",
                "layer_id": "L2",
                "z_index": 0,
                "points": [
                    { "x": 24.0, "y": 40.0, "pressure": 0.8 },
                    { "x": 64.0, "y": 96.0, "pressure": 1.0 }
                ],
                "size": 14.0,
                "hardness": 0.7,
                "opacity": 1.0,
                "spacing": 0.25,
                "color": [230, 50, 50, 255],
                "symmetry": "vertical"
            }),
        );
        let vert_id = log.last().unwrap().id.clone();
        let after_vert = assert_cold_eq(&mut k, &log, "vertical symmetry stroke");
        assert_ne!(after_vert, blank, "vertical symmetry stroke must paint ink");
        // Verify mirrored side (x = 256 - 24 = 232, y = 40) actually received red ink
        let m_idx = ((40 * 256 + 232) * 4) as usize;
        assert!(
            after_vert[m_idx + 3] > 0,
            "mirrored pixel must be painted by vertical symmetry stroke"
        );

        // 2. Horizontal symmetry stroke on bottom layer L1 (LayerSplit)
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            json!({
                "object_id": "s_horiz",
                "layer_id": "L1",
                "z_index": 0,
                "points": [
                    { "x": 36.0, "y": 30.0, "pressure": 0.9 },
                    { "x": 140.0, "y": 62.0, "pressure": 0.8 }
                ],
                "size": 12.0,
                "hardness": 0.6,
                "opacity": 1.0,
                "spacing": 0.25,
                "color": [25, 130, 230, 255],
                "symmetry": "horizontal"
            }),
        );
        let horiz_id = log.last().unwrap().id.clone();
        let after_horiz = assert_cold_eq(&mut k, &log, "horizontal symmetry stroke");
        let mh_idx = (((256 - 30) * 256 + 36) * 4) as usize;
        assert!(
            after_horiz[mh_idx + 3] > 0,
            "mirrored pixel must be painted by horizontal symmetry stroke"
        );

        // 3. Transformed stroke (non-identity transform)
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            json!({
                "object_id": "s_xform",
                "layer_id": "L2",
                "z_index": 1,
                "transform": { "matrix": [1.0, 0.0, 0.0, 1.0, 30.0, 20.0], "pivot": [0.0, 0.0] },
                "points": [
                    { "x": 50.0, "y": 50.0, "pressure": 1.0 },
                    { "x": 110.0, "y": 110.0, "pressure": 0.9 }
                ],
                "size": 10.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.25,
                "color": [25, 205, 50, 255]
            }),
        );
        let xform_id = log.last().unwrap().id.clone();
        let after_xform = assert_cold_eq(&mut k, &log, "transformed stroke");
        assert_ne!(
            after_xform, after_horiz,
            "transformed stroke must paint ink"
        );

        // 4. Undo & Redo transformed stroke, horizontal symmetry stroke, vertical symmetry stroke
        for (label, tid) in [("xform", xform_id), ("horiz", horiz_id), ("vert", vert_id)] {
            push(&mut k, &mut log, AtomKind::Revert, json!({ "target": tid }));
            let _ = assert_cold_eq(&mut k, &log, &format!("revert {label}"));
            push(
                &mut k,
                &mut log,
                AtomKind::Reapply,
                json!({ "target": tid }),
            );
            let _ = assert_cold_eq(&mut k, &log, &format!("reapply {label}"));
            push(&mut k, &mut log, AtomKind::Revert, json!({ "target": tid }));
            let _ = assert_cold_eq(&mut k, &log, &format!("revert2 {label}"));
        }

        assert_eq!(
            k.stats().cache_misses,
            misses_before,
            "symmetry and transformed strokes + undo/redo must incur zero tile cache misses"
        );
        assert_eq!(
            k.fold_counters().2,
            full_before,
            "symmetry and transformed strokes + undo/redo must incur zero full folds"
        );
    }

    #[test]
    fn zero_eviction_b80_symmetry_preview_smooth_commit_and_cancel_are_byte_exact() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc-b80", 64, 256, 256, 32 * 1024 * 1024).unwrap();
        let full_bbox = Bbox::new(0.0, 0.0, 256.0, 256.0);
        let mut seq = 1u64;
        let mut log: Vec<String> = Vec::new();
        let make_atom = |seq: &mut u64, kind: AtomKind, payload: Value| -> (String, String) {
            let id = format!("a{}", *seq);
            let mut atom = Atom::new(kind, "human:1", "session:a", payload).with_id(id.clone());
            atom.seq = *seq;
            *seq += 1;
            (id, serde_json::to_string(&atom).unwrap())
        };
        let push = |k: &mut Kernel,
                    log: &mut Vec<String>,
                    seq: &mut u64,
                    kind: AtomKind,
                    payload: Value|
         -> String {
            let (id, s) = make_atom(seq, kind, payload);
            k.apply_atom_json(&s).unwrap();
            log.push(s);
            id
        };
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::CreateDocument,
            serde_json::json!({"width": 256, "height": 256}),
        );
        let assert_cold_eq = |k: &mut Kernel, log: &[String], max_tol: u8, label: &str| {
            let hot = k.render_region_rgba(full_bbox).unwrap();
            let mut cold = Kernel::new("doc-b80-cold", 64, 256, 256, 32 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom_json(a).unwrap();
            }
            let expected = cold.render_region_rgba(full_bbox).unwrap();
            let mut max_diff = 0u8;
            let mut diffs = 0usize;
            for (&a, &b) in hot.iter().zip(expected.iter()) {
                let d = a.abs_diff(b);
                if d > max_diff {
                    max_diff = d;
                }
                if d > max_tol {
                    diffs += 1;
                }
            }
            assert_eq!(
                diffs, 0,
                "RGBA mismatch at {label}: {diffs} channels exceed tol={max_tol} (max_diff={max_diff})"
            );
        };

        // 3 layers: L1 (bottom), L2 (middle, opacity 0.8), L3 (top)
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base"}),
        );
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Mid", "opacity": 0.8}),
        );
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "Top"}),
        );
        // Seed strokes on all layers
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "seed_l1",
                "layer_id": "L1",
                "points": [[16.0, 16.0, 1.0], [240.0, 240.0, 1.0]],
                "size": 12.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "color": [0.9, 0.2, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "seed_l3",
                "layer_id": "L3",
                "points": [[240.0, 20.0, 1.0], [20.0, 240.0, 1.0]],
                "size": 8.0,
                "hardness": 0.9,
                "opacity": 0.5,
                "color": [0.2, 0.3, 0.9, 1.0]
            }),
        );
        let _ = k.render_region_rgba(full_bbox).unwrap();

        let misses_before = k.stats().cache_misses;
        let full_before = k.fold_counters().2;

        // Case 1: Live Symmetry::Vertical preview (non-axis-crossing) on TopDirect (L3) -> direct promote + undo/redo
        let pts_left = vec![
            [24.0, 40.0, 0.7],
            [42.0, 68.0, 0.85],
            [64.0, 96.0, 0.95],
            [82.0, 128.0, 0.8],
        ];
        for end in 2..=pts_left.len() {
            let preview = serde_json::json!({
                "layer_id": "L3",
                "type": "stroke",
                "data": {
                    "points": &pts_left[..end],
                    "size": 10.0,
                    "hardness": 0.75,
                    "opacity": 0.8,
                    "spacing": 0.2,
                    "color": [0.1, 0.75, 0.3, 1.0],
                    "symmetry": "vertical"
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let (c1_id, c1_atom) = make_atom(
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "sym_v_top",
                "layer_id": "L3",
                "points": pts_left,
                "size": 10.0,
                "hardness": 0.75,
                "opacity": 0.8,
                "spacing": 0.2,
                "color": [0.1, 0.75, 0.3, 1.0],
                "symmetry": "vertical"
            }),
        );
        k.commit_preview(&c1_atom).unwrap();
        log.push(c1_atom);
        assert_cold_eq(&mut k, &log, 0, "case1 commit sym_v_top");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Revert,
            serde_json::json!({"target": c1_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case1 revert sym_v_top");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Reapply,
            serde_json::json!({"target": c1_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case1 reapply sym_v_top");

        // Case 2: Live Symmetry::Vertical preview (non-axis-crossing) on LayerSplit (L2) -> direct promote + undo/redo
        let pts_l2 = vec![
            [30.0, 150.0, 0.85],
            [55.0, 175.0, 0.85],
            [78.0, 200.0, 0.85],
        ];
        for end in 2..=pts_l2.len() {
            let preview = serde_json::json!({
                "layer_id": "L2",
                "type": "stroke",
                "data": {
                    "points": &pts_l2[..end],
                    "size": 12.0,
                    "hardness": 0.7,
                    "opacity": 0.85,
                    "spacing": 0.2,
                    "color": [0.85, 0.5, 0.1, 1.0],
                    "symmetry": "vertical"
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let (c2_id, c2_atom) = make_atom(
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "sym_v_mid",
                "layer_id": "L2",
                "points": pts_l2,
                "size": 12.0,
                "hardness": 0.7,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.85, 0.5, 0.1, 1.0],
                "symmetry": "vertical"
            }),
        );
        k.commit_preview(&c2_atom).unwrap();
        log.push(c2_atom);
        assert_cold_eq(&mut k, &log, 0, "case2 commit sym_v_mid");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Revert,
            serde_json::json!({"target": c2_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case2 revert sym_v_mid");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Reapply,
            serde_json::json!({"target": c2_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case2 reapply sym_v_mid");

        // Case 4: Raw preview -> pointer-up smoothed commit (`smooth: true`) -> zero-eviction restore + smooth stamp
        let pts_smooth = vec![
            [150.0, 30.0, 0.7],
            [175.0, 60.0, 0.9],
            [205.0, 48.0, 0.85],
            [225.0, 90.0, 0.75],
        ];
        for end in 2..=pts_smooth.len() {
            let preview = serde_json::json!({
                "layer_id": "L2",
                "type": "stroke",
                "data": {
                    "points": &pts_smooth[..end],
                    "size": 9.0,
                    "hardness": 0.8,
                    "opacity": 0.9,
                    "spacing": 0.2,
                    "color": [0.1, 0.6, 0.9, 1.0]
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let (c4_id, c4_atom) = make_atom(
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "smooth_commit_l2",
                "layer_id": "L2",
                "points": pts_smooth,
                "smooth": true,
                "size": 9.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.1, 0.6, 0.9, 1.0]
            }),
        );
        k.commit_preview(&c4_atom).unwrap();
        log.push(c4_atom);
        assert_cold_eq(&mut k, &log, 0, "case4 commit smooth_commit_l2");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Revert,
            serde_json::json!({"target": c4_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case4 revert smooth_commit_l2");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Reapply,
            serde_json::json!({"target": c4_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case4 reapply smooth_commit_l2");

        // Case 3: Axis-crossing Symmetry::Horizontal preview -> non-promoted zero-eviction restore + exact re-stamp
        let pts_cross = vec![[50.0, 100.0, 0.8], [90.0, 128.0, 0.9], [140.0, 156.0, 0.85]];
        for end in 2..=pts_cross.len() {
            let preview = serde_json::json!({
                "layer_id": "L3",
                "type": "stroke",
                "data": {
                    "points": &pts_cross[..end],
                    "size": 14.0,
                    "hardness": 0.65,
                    "opacity": 0.6,
                    "spacing": 0.2,
                    "color": [0.6, 0.1, 0.85, 1.0],
                    "symmetry": "horizontal"
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let (c3_id, c3_atom) = make_atom(
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "sym_h_cross",
                "layer_id": "L3",
                "points": pts_cross,
                "size": 14.0,
                "hardness": 0.65,
                "opacity": 0.6,
                "spacing": 0.2,
                "color": [0.6, 0.1, 0.85, 1.0],
                "symmetry": "horizontal"
            }),
        );
        k.commit_preview(&c3_atom).unwrap();
        log.push(c3_atom);
        assert_cold_eq(&mut k, &log, 1, "case3 commit axis-crossing sym_h");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Revert,
            serde_json::json!({"target": c3_id}),
        );
        assert_cold_eq(&mut k, &log, 1, "case3 revert axis-crossing sym_h");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Reapply,
            serde_json::json!({"target": c3_id}),
        );
        assert_cold_eq(&mut k, &log, 1, "case3 reapply axis-crossing sym_h");

        // Case 5: Live symmetry preview cancelled via `clear_preview()` -> zero-eviction pre-tile restore
        let pts_cancel = [[30.0, 30.0, 0.9], [60.0, 60.0, 0.9], [90.0, 90.0, 0.9]];
        for end in 2..=pts_cancel.len() {
            let preview = serde_json::json!({
                "layer_id": "L3",
                "type": "stroke",
                "data": {
                    "points": &pts_cancel[..end],
                    "size": 16.0,
                    "hardness": 0.8,
                    "opacity": 0.95,
                    "spacing": 0.2,
                    "color": [0.95, 0.1, 0.1, 1.0],
                    "symmetry": "vertical"
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let cancelled_bb = k.clear_preview();
        assert!(cancelled_bb.is_some());
        assert_cold_eq(&mut k, &log, 1, "case5 after clear_preview symmetry cancel");

        assert_eq!(
            k.stats().cache_misses,
            misses_before,
            "Batch 80 symmetry preview, smooth commit, axis-crossing commit, and cancel must incur zero tile cache misses"
        );
        assert_eq!(
            k.fold_counters().2,
            full_before,
            "Batch 80 must incur zero full folds"
        );
    }

    #[test]
    fn zero_eviction_b81_clipping_mask_segment_metadata_and_symmetry() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b81", 128, 384, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let full = Bbox::new(0.0, 0.0, 384.0, 256.0);

        let make_atom = |seq: &mut u64, kind: AtomKind, payload: Value| -> Atom {
            let s = *seq;
            *seq += 1;
            let mut a = Atom::new(kind, "human:test", "s1", payload);
            a.id = format!("a_{s}");
            a.seq = s;
            a
        };

        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                let a = make_atom(&mut seq, kind, payload);
                let id = a.id.clone();
                k.apply_atom(a.clone()).unwrap();
                log.push(a);
                id
            };

        // Transparent canvas so clipping_mask visibly clips against lower layer alpha
        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({
                "doc_id": "doc_b81",
                "width": 384,
                "height": 256,
                "background": [0, 0, 0, 0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "z_index": 0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Clip", "z_index": 1}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "Top", "z_index": 2}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "base_s",
                "layer_id": "L1",
                "points": [[60.0, 60.0, 1.0], [180.0, 140.0, 1.0]],
                "size": 48.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.15, 0.55, 0.9, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "clip_s",
                "layer_id": "L2",
                "points": [[40.0, 120.0, 1.0], [260.0, 80.0, 1.0]],
                "size": 44.0,
                "hardness": 0.8,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.95, 0.25, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "sym_s",
                "layer_id": "L1",
                "points": [[30.0, 40.0, 0.9], [70.0, 190.0, 0.9]],
                "size": 16.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.1, 0.85, 0.3, 1.0],
                "symmetry": "vertical"
            }),
        );

        // Warm tile cache
        let _ = k.render_region_rgba(full).unwrap();
        let warm_tiles = k.renderer.cache().len();
        assert!(warm_tiles > 0);
        let misses_baseline = k.renderer.cache().stats().misses;

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let live = k.render_region_rgba(full).unwrap();
            assert_eq!(
                k.renderer.cache().len(),
                warm_tiles,
                "{label}: tile cache must not shrink"
            );
            assert_eq!(
                k.renderer.cache().stats().misses,
                misses_baseline,
                "{label}: must incur 0 tile cache misses (0 evictions)"
            );
            let mut cold = Kernel::new("doc_b81_cold", 128, 384, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom(a.clone()).unwrap();
            }
            let expected = cold.render_region_rgba(full).unwrap();
            if live != expected {
                let mut diff_cnt = 0usize;
                let mut first = None;
                for i in (0..live.len()).step_by(4) {
                    if live[i..i + 4] != expected[i..i + 4] {
                        diff_cnt += 1;
                        if first.is_none() {
                            let px = i / 4;
                            first =
                                Some((px % 384, px / 384, &live[i..i + 4], &expected[i..i + 4]));
                        }
                    }
                }
                panic!("{label}: {diff_cnt} differing pixels, first={first:?}");
            }
        };

        // 1. Toggle clipping_mask + blend_mode + opacity + Revert/Reapply (0 evictions)
        let clip_on = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "clipping_mask", "value": true}),
        );
        assert_cold_eq(&mut k, &log, "clipping_mask on");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "blend_mode", "value": "multiply"}),
        );
        assert_cold_eq(&mut k, &log, "blend_mode with clipping_mask");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.55}),
        );
        assert_cold_eq(&mut k, &log, "opacity with clipping_mask");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": clip_on}),
        );
        assert_cold_eq(&mut k, &log, "revert clipping_mask");

        push(
            &mut k,
            &mut log,
            AtomKind::Reapply,
            serde_json::json!({"target": clip_on}),
        );
        assert_cold_eq(&mut k, &log, "reapply clipping_mask");

        // 2. Custom layer metadata key (0 dirty tiles & 0 evictions)
        let meta_id = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L1", "key": "color_tag", "value": "orange"}),
        );
        assert_eq!(
            k.last_tiles.len(),
            0,
            "custom layer metadata must report 0 dirty tiles"
        );
        assert_cold_eq(&mut k, &log, "custom layer metadata");
        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": meta_id}),
        );
        assert_eq!(k.last_tiles.len(), 0);
        assert_cold_eq(&mut k, &log, "revert custom layer metadata");

        // Turn clipping_mask off before cross-layer / reorder / tombstone symmetry tests
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "clipping_mask", "value": false}),
        );
        assert_cold_eq(&mut k, &log, "clipping_mask off");

        // 3. Symmetry stroke cross-layer move, z_index, tombstone (both halves bit-exact)
        let move_sym = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"object_id": "sym_s", "key": "layer_id", "value": "L3"}),
        );
        assert_cold_eq(&mut k, &log, "symmetry cross-layer move");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": move_sym}),
        );
        assert_cold_eq(&mut k, &log, "revert symmetry cross-layer move");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"object_id": "sym_s", "key": "z_index", "value": -1}),
        );
        assert_cold_eq(&mut k, &log, "symmetry z_index");

        let tomb_sym = push(
            &mut k,
            &mut log,
            AtomKind::Tombstone,
            serde_json::json!({"object_id": "sym_s"}),
        );
        assert_cold_eq(&mut k, &log, "symmetry tombstone");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": tomb_sym}),
        );
        assert_cold_eq(&mut k, &log, "revert symmetry tombstone");

        // 4. Warm-cache apply_segment (mixed strokes + layer props <= 64 atoms) -> 0 evictions + bit-exact
        let mut bad_atom = Atom::new(
            AtomKind::SetProperty,
            "human:test",
            "s1",
            serde_json::json!({"layer_id": "L1", "key": "name", "value": "Bad"}),
        );
        bad_atom.id = "bad_ooo".to_owned();
        bad_atom.seq = seq + 99;
        assert!(
            k.apply_segment(vec![bad_atom]).is_err(),
            "out-of-order segment must fail atomically"
        );

        let seg_atoms = vec![
            make_atom(
                &mut seq,
                AtomKind::DrawStroke,
                serde_json::json!({
                    "object_id": "seg_s1",
                    "layer_id": "L3",
                    "points": [[100.0, 20.0, 0.8], [220.0, 60.0, 0.9]],
                    "size": 12.0,
                    "hardness": 0.7,
                    "opacity": 0.8,
                    "spacing": 0.2,
                    "color": [0.9, 0.8, 0.1, 1.0]
                }),
            ),
            make_atom(
                &mut seq,
                AtomKind::SetProperty,
                serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.75}),
            ),
            make_atom(
                &mut seq,
                AtomKind::SetProperty,
                serde_json::json!({"layer_id": "L3", "key": "color_tag", "value": "blue"}),
            ),
        ];
        let _seg_report = k.apply_segment(seg_atoms.clone()).unwrap();
        log.extend(seg_atoms);
        assert_cold_eq(&mut k, &log, "warm-cache apply_segment");

        // 5. Regression: TopDirect stroke on L3 after L2 opacity split-cache, then L2 opacity again
        let seg2 = vec![
            make_atom(
                &mut seq,
                AtomKind::DrawStroke,
                serde_json::json!({
                    "object_id": "seg_s2",
                    "layer_id": "L3",
                    "points": [[140.0, 100.0, 0.9], [260.0, 140.0, 0.9]],
                    "size": 14.0,
                    "hardness": 0.8,
                    "opacity": 0.9,
                    "spacing": 0.2,
                    "color": [0.2, 0.9, 0.8, 1.0]
                }),
            ),
            make_atom(
                &mut seq,
                AtomKind::SetProperty,
                serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.6}),
            ),
        ];
        let _ = k.apply_segment(seg2.clone()).unwrap();
        log.extend(seg2);
        assert_cold_eq(
            &mut k,
            &log,
            "top-direct invalidates lower layer_split_cache",
        );
    }

    #[test]
    fn zero_eviction_b82_layer_group_and_surgical_cache_invalidation() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b82", 128, 384, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let full = Bbox::new(0.0, 0.0, 384.0, 256.0);

        let make_atom = |seq: &mut u64, kind: AtomKind, payload: Value| -> Atom {
            let s = *seq;
            *seq += 1;
            let mut a = Atom::new(kind, "human:test", "s1", payload);
            a.id = format!("a_{s}");
            a.seq = s;
            a
        };

        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                let a = make_atom(&mut seq, kind, payload);
                let id = a.id.clone();
                k.apply_atom(a.clone()).unwrap();
                log.push(a);
                id
            };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({
                "doc_id": "doc_b82",
                "width": 384,
                "height": 256,
                "background": [250, 248, 245, 255]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "G1", "name": "Group1", "type": "layer_group", "z_index": 0, "opacity": 0.8}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Child1", "parent_id": "G1", "z_index": 1}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Child2", "parent_id": "G1", "z_index": 2}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "Top", "z_index": 3}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s1",
                "layer_id": "L1",
                "points": [[40.0, 40.0, 1.0], [180.0, 120.0, 1.0]],
                "size": 30.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.1, 0.45, 0.9, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s2",
                "layer_id": "L2",
                "points": [[80.0, 140.0, 1.0], [280.0, 60.0, 1.0]],
                "size": 28.0,
                "hardness": 0.8,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.95, 0.25, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s3",
                "layer_id": "L3",
                "points": [[240.0, 160.0, 1.0], [340.0, 210.0, 1.0]],
                "size": 24.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.2, 0.8, 0.3, 1.0]
            }),
        );

        let _ = k.render_region_rgba(full).unwrap();
        let warm_tiles = k.renderer.cache().len();
        let misses_baseline = k.renderer.cache().stats().misses;

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let live = k.render_region_rgba(full).unwrap();
            assert_eq!(k.renderer.cache().len(), warm_tiles, "{label}: cache size");
            assert_eq!(
                k.renderer.cache().stats().misses,
                misses_baseline,
                "{label}: must incur 0 cache misses"
            );
            let mut cold = Kernel::new("doc_b82_cold", 128, 384, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom(a.clone()).unwrap();
            }
            let expected = cold.render_region_rgba(full).unwrap();
            let max_diff = live
                .iter()
                .zip(expected.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(max_diff <= 1, "{label}: max_diff={max_diff} vs cold render");
        };

        // 1. LayerGroup opacity, visibility, reparenting (parent_id)
        let g_op = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "G1", "key": "opacity", "value": 0.45}),
        );
        assert!(k.renderer.has_layer_stack_split_cache());
        assert_cold_eq(&mut k, &log, "group opacity");

        let g_vis = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "G1", "key": "visible", "value": false}),
        );
        assert_cold_eq(&mut k, &log, "group hide");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": g_vis}),
        );
        assert_cold_eq(&mut k, &log, "group show via revert");

        let reparent = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L3", "key": "parent_id", "value": "G1"}),
        );
        assert_cold_eq(&mut k, &log, "reparent L3 into G1");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": reparent}),
        );
        assert_cold_eq(&mut k, &log, "revert reparent L3");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": g_op}),
        );
        assert_cold_eq(&mut k, &log, "revert group opacity");

        // 2. Surgical cache invalidation across TopDirect, LayerSplit, and ObjectDrag
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L1", "key": "parent_id", "value": null}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "parent_id", "value": null}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::Tombstone,
            serde_json::json!({"layer_id": "G1"}),
        );
        assert!(k.renderer.has_layer_stack_split_cache());
        assert_cold_eq(&mut k, &log, "after removing group");

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_top_surgical",
                "layer_id": "L3",
                "points": [[20.0, 20.0, 0.9], [50.0, 50.0, 0.9]],
                "size": 12.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.9, 0.6, 0.1, 1.0]
            }),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "TopDirect stroke must surgically preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "surgical TopDirect stroke");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.55}),
        );
        assert_cold_eq(&mut k, &log, "L2 opacity after surgical TopDirect");

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_mid_surgical",
                "layer_id": "L2",
                "points": [[290.0, 30.0, 0.9], [340.0, 70.0, 0.9]],
                "size": 14.0,
                "hardness": 0.7,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.6, 0.1, 0.9, 1.0]
            }),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "LayerSplit stroke must surgically preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "surgical LayerSplit stroke");

        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "s1", "dx": 12.0, "dy": 8.0}),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "ObjectDrag must surgically preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "surgical ObjectDrag");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L1", "key": "opacity", "value": 0.7}),
        );
        assert_cold_eq(&mut k, &log, "L1 opacity after surgical ObjectDrag");
    }

    #[test]
    fn zero_eviction_b83_preview_undo_and_cross_layer_group_clip() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b83", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);

        let make_atom = |seq: &mut u64, kind: AtomKind, payload: Value| -> Atom {
            let s = *seq;
            *seq += 1;
            let mut a = Atom::new(kind, "human:test", "s1", payload);
            a.id = format!("b83_{s}");
            a.seq = 0;
            a
        };

        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                let a = make_atom(&mut seq, kind, payload);
                let id = a.id.clone();
                k.apply_atom(a.clone()).unwrap();
                log.push(a);
                id
            };

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let misses_before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot");
            let misses_after = k.stats().cache_misses;
            assert_eq!(
                misses_after, misses_before,
                "{label}: must incur 0 tile cache misses (0 evictions)"
            );
            let mut cold = Kernel::new("doc_b83", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom(a.clone()).expect("cold apply");
            }
            let expected = cold.render_region_rgba(full).expect("cold");
            assert_eq!(hot.len(), expected.len(), "{label}: length mismatch");
            let max_diff = hot
                .iter()
                .zip(expected.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(
                max_diff <= 1,
                "{label}: pixel mismatch (max_diff={max_diff})"
            );
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({
                "doc_id": "doc_b83",
                "width": 512,
                "height": 256,
                "background": [240, 236, 228, 255]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "G1", "name": "Group", "layer_type": "layer_group", "z_index": 0, "opacity": 0.9}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "parent_id": "G1", "z_index": 1, "blend_mode": "multiply", "opacity": 0.85}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Clip", "parent_id": "G1", "z_index": 2, "clipping_mask": true, "opacity": 0.8}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "Top", "z_index": 3}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_base",
                "layer_id": "L1",
                "points": [[60.0, 60.0, 1.0], [200.0, 180.0, 1.0]],
                "size": 36.0,
                "hardness": 0.8,
                "opacity": 0.95,
                "spacing": 0.2,
                "color": [0.85, 0.3, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_clip",
                "layer_id": "L2",
                "points": [[80.0, 40.0, 1.0], [180.0, 200.0, 1.0]],
                "size": 28.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.15, 0.45, 0.9, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_top",
                "layer_id": "L3",
                "points": [[300.0, 60.0, 1.0], [440.0, 180.0, 1.0]],
                "size": 20.0,
                "hardness": 0.85,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.1, 0.7, 0.35, 1.0]
            }),
        );

        // Warm tile cache + layer_stack_split_cache.
        let _ = k.render_region_rgba(full).expect("warm");
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "G1", "key": "opacity", "value": 0.8}),
        );
        assert!(k.renderer.has_layer_stack_split_cache());
        assert_cold_eq(&mut k, &log, "warm layer_stack_split_cache");

        // 1. Live TopDirect preview -> commit_preview preserves layer_stack_split_cache.
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L3",
            "points": [[310.0, 50.0, 1.0], [340.0, 80.0, 1.0]],
            "size": 12.0,
            "hardness": 0.8,
            "opacity": 1.0,
            "spacing": 0.2,
            "color": [0.9, 0.1, 0.2, 1.0]
        });
        let p2 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L3",
            "points": [[310.0, 50.0, 1.0], [340.0, 80.0, 1.0], [370.0, 110.0, 1.0]],
            "size": 12.0,
            "hardness": 0.8,
            "opacity": 1.0,
            "spacing": 0.2,
            "color": [0.9, 0.1, 0.2, 1.0]
        });
        let _ = k.extend_preview_stroke(&p1.to_string()).expect("preview 1");
        let _ = k.extend_preview_stroke(&p2.to_string()).expect("preview 2");
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "TopDirect live preview must preserve layer_stack_split_cache"
        );
        let mut commit_atom = Atom::new(
            AtomKind::DrawStroke,
            "human:test",
            "s1",
            serde_json::json!({
                "object_id": "s_live_top",
                "layer_id": "L3",
                "points": [[310.0, 50.0, 1.0], [340.0, 80.0, 1.0], [370.0, 110.0, 1.0]],
                "size": 12.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.9, 0.1, 0.2, 1.0]
            }),
        );
        commit_atom.id = "b83_commit_live".to_owned();
        let commit_id = commit_atom.id.clone();
        log.push(commit_atom.clone());
        let commit_json = serde_json::to_string(&commit_atom).unwrap();
        k.commit_preview(&commit_json).expect("commit preview");
        assert!(k.renderer.has_layer_stack_split_cache());
        assert_cold_eq(&mut k, &log, "TopDirect preview commit");

        // 2. LIFO Revert + Reapply via restore_tile_snapshot preserves layer_stack_split_cache.
        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": commit_id}),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "LIFO Revert restore_tile_snapshot must preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "LIFO Revert of TopDirect stroke");

        push(
            &mut k,
            &mut log,
            AtomKind::Reapply,
            serde_json::json!({"target": commit_id}),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "LIFO Reapply restore_tile_snapshot must preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "LIFO Reapply of TopDirect stroke");

        // 3. LayerSplit live preview cancelled via clear_preview preserves layer_stack_split_cache.
        let p_mid = serde_json::json!({
            "type": "stroke",
            "layer_id": "L1",
            "points": [[90.0, 90.0, 1.0], [130.0, 130.0, 1.0]],
            "size": 16.0,
            "hardness": 0.7,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.2, 0.8, 0.3, 1.0]
        });
        let _ = k
            .extend_preview_stroke(&p_mid.to_string())
            .expect("preview mid");
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "LayerSplit live preview must preserve layer_stack_split_cache"
        );
        let _ = k.clear_preview();
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "clear_preview restore_tile_snapshot must preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "after LayerSplit clear_preview");

        // 4. Cross-layer move inside LayerGroup + clipping_mask + Multiply + non-transparent bg.
        let move_id = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"object_id": "s_clip", "key": "layer_id", "value": "L3"}),
        );
        assert_cold_eq(
            &mut k,
            &log,
            "cross-layer move out of clipping_mask LayerGroup",
        );

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": move_id}),
        );
        assert_cold_eq(&mut k, &log, "Revert cross-layer move");

        push(
            &mut k,
            &mut log,
            AtomKind::Reapply,
            serde_json::json!({"target": move_id}),
        );
        assert_cold_eq(&mut k, &log, "Reapply cross-layer move");
    }

    #[test]
    fn zero_eviction_b84_layer_split_drag_reorder_in_group_and_clip() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b84", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);

        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                let s = seq;
                seq += 1;
                let mut a = Atom::new(kind, "human:test", "s1", payload);
                a.id = format!("b84_{s}");
                a.seq = 0;
                let id = a.id.clone();
                k.apply_atom(a.clone()).unwrap();
                log.push(a);
                id
            };

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let misses_before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot");
            let misses_after = k.stats().cache_misses;
            assert_eq!(
                misses_after, misses_before,
                "{label}: must incur 0 tile cache misses (0 evictions)"
            );
            let mut cold = Kernel::new("doc_b84", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom(a.clone()).expect("cold apply");
            }
            let expected = cold.render_region_rgba(full).expect("cold");
            assert_eq!(hot.len(), expected.len(), "{label}: length mismatch");
            let max_diff = hot
                .iter()
                .zip(expected.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(
                max_diff <= 1,
                "{label}: pixel mismatch (max_diff={max_diff})"
            );
        };

        // Transparent background so clipping_mask alpha clipping is strongly exercised!
        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({"doc_id": "doc_b84", "width": 512, "height": 256}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "G1", "name": "Group", "type": "layer_group", "z_index": 0, "opacity": 0.85}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "parent_id": "G1", "z_index": 1, "opacity": 0.9}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Clip", "parent_id": "G1", "z_index": 2, "clipping_mask": true, "blend_mode": "multiply", "opacity": 0.8}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "TopChild", "parent_id": "G1", "z_index": 3, "opacity": 1.0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_base_a",
                "layer_id": "L1",
                "points": [[60.0, 60.0, 1.0], [200.0, 180.0, 1.0]],
                "size": 44.0,
                "hardness": 0.8,
                "opacity": 0.95,
                "spacing": 0.2,
                "color": [0.9, 0.35, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_base_b",
                "layer_id": "L1",
                "points": [[100.0, 40.0, 1.0], [160.0, 200.0, 1.0]],
                "size": 36.0,
                "hardness": 0.75,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.2, 0.8, 0.3, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_clip_a",
                "layer_id": "L2",
                "points": [[40.0, 120.0, 1.0], [230.0, 120.0, 1.0]],
                "size": 40.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.15, 0.45, 0.95, 1.0]
            }),
        );

        // Warm tile cache.
        let _ = k.render_region_rgba(full).expect("warm");

        // 1. Direct DrawStroke on child base layer L1 (under clipping_mask L2) -> LayerSplit, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_base_c",
                "layer_id": "L1",
                "points": [[50.0, 150.0, 1.0], [210.0, 90.0, 1.0]],
                "size": 24.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.95, 0.75, 0.1, 1.0]
            }),
        );
        assert_cold_eq(
            &mut k,
            &log,
            "LayerSplit DrawStroke on L1 under clipping_mask",
        );

        // 2. Direct DrawStroke + Erase on clipping_mask layer L2 -> LayerSplit, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_clip_b",
                "layer_id": "L2",
                "points": [[70.0, 70.0, 1.0], [220.0, 170.0, 1.0]],
                "size": 26.0,
                "hardness": 0.75,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.8, 0.15, 0.75, 1.0]
            }),
        );
        assert_cold_eq(&mut k, &log, "LayerSplit DrawStroke on clipping_mask L2");

        push(
            &mut k,
            &mut log,
            AtomKind::Erase,
            serde_json::json!({
                "object_id": "e_clip",
                "layer_id": "L2",
                "points": [[100.0, 100.0, 1.0], [160.0, 140.0, 1.0]],
                "size": 22.0,
                "hardness": 0.7,
                "opacity": 0.8
            }),
        );
        assert_cold_eq(&mut k, &log, "LayerSplit Erase on clipping_mask L2");

        // 3. Live preview + commit on top child layer L3 (parent G1 has opacity 0.85 -> must use LayerSplit, NOT TopDirect!).
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L3",
            "points": [[280.0, 60.0, 1.0], [340.0, 120.0, 1.0]],
            "size": 18.0,
            "hardness": 0.8,
            "opacity": 1.0,
            "spacing": 0.2,
            "color": [0.2, 0.6, 0.9, 1.0]
        });
        let _ = k
            .extend_preview_stroke(&p1.to_string())
            .expect("preview L3");
        let mut c_atom = Atom::new(
            AtomKind::DrawStroke,
            "human:test",
            "s1",
            serde_json::json!({
                "object_id": "s_top_child",
                "layer_id": "L3",
                "points": [[280.0, 60.0, 1.0], [340.0, 120.0, 1.0]],
                "size": 18.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.2, 0.6, 0.9, 1.0]
            }),
        );
        c_atom.id = "b84_commit_l3".to_owned();
        c_atom.seq = 0;
        log.push(c_atom.clone());
        k.commit_preview(&serde_json::to_string(&c_atom).unwrap())
            .expect("commit L3");
        assert_cold_eq(
            &mut k,
            &log,
            "live preview + commit on L3 inside opacity<1 group",
        );

        // 4. Object drag (Move) on L1 (under clipping_mask) AND on L2 (clipping_mask itself) -> 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "s_base_c", "dx": 18.0, "dy": -12.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag on L1 under clipping_mask");

        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "s_clip_b", "dx": -14.0, "dy": 16.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag on clipping_mask L2");

        // 5. ReorderObjects on L1 (under clipping_mask) -> 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::ReorderObjects,
            serde_json::json!({"layer_id": "L1", "order": ["s_base_c", "s_base_b", "s_base_a"]}),
        );
        assert_cold_eq(&mut k, &log, "ReorderObjects on L1 under clipping_mask");

        // 6. Layer SetProperty on clipping_mask L2 -> LayerSplit recomposite, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.55}),
        );
        assert_cold_eq(&mut k, &log, "SetProperty opacity on clipping_mask L2");
    }

    #[test]
    fn zero_eviction_b85_masked_layer_alpha_lock_and_empty_group_create() {
        use yanshi_core::AtomKind;

        let mut k = Kernel::new("doc_b85", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut idx = 0u64;
        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                idx += 1;
                let mut a = Atom::new(kind, "human:test", "s1", payload);
                a.id = format!("b85_{idx}");
                a.seq = 0;
                log.push(a.clone());
                k.apply_atom(a).expect("apply");
                format!("b85_{idx}")
            };
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let assert_cold_eq_tol = |k: &mut Kernel, log: &[Atom], label: &str, tol: u8| {
            let before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot render");
            let after = k.stats().cache_misses;
            assert_eq!(after, before, "{label}: expected 0 tile cache misses");

            let mut cold_k = Kernel::new("doc_b85", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold_k.apply_atom(a.clone()).expect("cold apply");
            }
            let cold = cold_k.render_region_rgba(full).expect("cold render");
            let max_diff = hot
                .iter()
                .zip(cold.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            let diff_px = hot
                .chunks_exact(4)
                .zip(cold.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            assert!(
                max_diff <= tol,
                "{label}: hot vs cold pixel mismatch (max_diff={max_diff}, diff_px={diff_px}, tol={tol})"
            );
        };
        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            assert_cold_eq_tol(k, log, label, 0);
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({"width": 512, "height": 256, "background": "transparent"}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "z_index": 0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateMask,
            serde_json::json!({
                "mask_id": "M1",
                "shape": {"kind": "rect", "x": 60.0, "y": 40.0, "w": 220.0, "h": 170.0}
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({
                "layer_id": "L2",
                "name": "Masked",
                "z_index": 1,
                "mask_id": "M1",
                "blend_mode": "multiply",
                "opacity": 0.85
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({
                "layer_id": "L3",
                "name": "TopAlphaLock",
                "z_index": 2,
                "alpha_lock": true
            }),
        );

        // Seed strokes on L1, L2 (masked), and L3 (alpha_lock).
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l1",
                "layer_id": "L1",
                "points": [[20.0, 20.0, 1.0], [460.0, 220.0, 1.0]],
                "size": 50.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.9, 0.85, 0.7, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_a",
                "layer_id": "L2",
                "points": [[30.0, 80.0, 1.0], [340.0, 140.0, 1.0]],
                "size": 36.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.85, 0.2, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_b",
                "layer_id": "L2",
                "points": [[120.0, 30.0, 1.0], [180.0, 230.0, 1.0]],
                "size": 24.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.15, 0.45, 0.9, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l3_a",
                "layer_id": "L3",
                "points": [[300.0, 40.0, 1.0], [420.0, 160.0, 1.0]],
                "size": 22.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.2, 0.75, 0.35, 1.0]
            }),
        );

        // Warm tile cache.
        let _ = k.render_region_rgba(full).expect("warm");
        assert_cold_eq(&mut k, &log, "initial warm");

        // 1. DrawStroke directly on masked layer L2 -> LayerSplit with active_mask, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_c",
                "layer_id": "L2",
                "points": [[40.0, 190.0, 1.0], [320.0, 70.0, 1.0]],
                "size": 28.0,
                "hardness": 0.6,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.7, 0.1, 0.8, 1.0]
            }),
        );
        assert_cold_eq(&mut k, &log, "DrawStroke on masked layer L2");

        // 2. Live preview + commit on masked layer L2 -> 0 evictions.
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L2",
            "points": [[50.0, 50.0, 1.0], [140.0, 120.0, 1.0]],
            "size": 20.0,
            "hardness": 0.7,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.1, 0.8, 0.7, 1.0]
        });
        let _ = k
            .extend_preview_stroke(&p1.to_string())
            .expect("preview 1 on masked L2");
        let p2 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L2",
            "points": [[50.0, 50.0, 1.0], [140.0, 120.0, 1.0], [220.0, 180.0, 1.0], [310.0, 210.0, 1.0]],
            "size": 20.0,
            "hardness": 0.7,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.1, 0.8, 0.7, 1.0]
        });
        let _ = k
            .extend_preview_stroke(&p2.to_string())
            .expect("preview 2 on masked L2");
        let mut c_atom = Atom::new(
            AtomKind::DrawStroke,
            "human:test",
            "s1",
            serde_json::json!({
                "object_id": "s_l2_prev",
                "layer_id": "L2",
                "points": [
                    [50.0, 50.0, 1.0],
                    [140.0, 120.0, 1.0],
                    [220.0, 180.0, 1.0],
                    [310.0, 210.0, 1.0]
                ],
                "size": 20.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.1, 0.8, 0.7, 1.0]
            }),
        );
        c_atom.id = "b85_commit_l2".to_owned();
        c_atom.seq = 0;
        log.push(c_atom.clone());
        k.commit_preview(&serde_json::to_string(&c_atom).unwrap())
            .expect("commit preview on masked L2");
        assert_cold_eq(&mut k, &log, "live preview + commit on masked L2");

        // 3. Erase on masked layer L2 -> 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::Erase,
            serde_json::json!({
                "object_id": "e_l2",
                "layer_id": "L2",
                "points": [[100.0, 90.0, 1.0], [200.0, 150.0, 1.0]],
                "size": 22.0,
                "hardness": 0.7,
                "opacity": 0.8
            }),
        );
        assert_cold_eq(&mut k, &log, "Erase on masked layer L2");

        // 4. ObjectDrag (Move) on masked layer L2 -> ObjectDrag with active_mask, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "s_l2_c", "dx": 22.0, "dy": -14.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag on masked layer L2");

        // 5. UpdateMask (patch) + Revert + Reapply -> recomposite_cached_tiles_for_layer_mask, 0 evictions.
        let um_id = push(
            &mut k,
            &mut log,
            AtomKind::UpdateMask,
            serde_json::json!({
                "mask_id": "M1",
                "patch": {
                    "op": "subtract",
                    "shape": {"kind": "rect", "x": 110.0, "y": 80.0, "w": 90.0, "h": 70.0},
                    "bbox": [110.0, 80.0, 90.0, 70.0]
                }
            }),
        );
        assert_cold_eq(&mut k, &log, "UpdateMask patch on M1");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": um_id}),
        );
        assert_cold_eq(&mut k, &log, "Revert UpdateMask on M1");

        push(
            &mut k,
            &mut log,
            AtomKind::Reapply,
            serde_json::json!({"target": um_id}),
        );
        assert_cold_eq(&mut k, &log, "Reapply UpdateMask on M1");

        // 6. Detach and re-attach mask_id via SetProperty -> 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "mask_id", "value": Value::Null}),
        );
        assert_cold_eq(&mut k, &log, "Detach mask_id on L2");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "mask_id", "value": "M1"}),
        );
        assert_cold_eq(&mut k, &log, "Re-attach mask_id on L2");

        // 7. DrawStroke on top layer L3 with alpha_lock: true -> TopDirect, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l3_b",
                "layer_id": "L3",
                "points": [[310.0, 170.0, 1.0], [450.0, 70.0, 1.0]],
                "size": 18.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.95, 0.5, 0.1, 1.0]
            }),
        );
        assert_cold_eq_tol(&mut k, &log, "DrawStroke on alpha_lock top layer L3", 1);

        // 8. Create empty LayerGroup, empty child layer, and empty clipping_mask layer -> 0 evictions.
        let _ = push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "G_empty", "name": "EmptyGroup", "type": "layer_group", "z_index": 3}),
        );
        assert_cold_eq_tol(&mut k, &log, "CreateLayer empty LayerGroup", 1);

        let c_empty_id = push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L_child_empty", "name": "EmptyChild", "parent_id": "G_empty", "clipping_mask": true, "z_index": 4}),
        );
        assert_cold_eq_tol(
            &mut k,
            &log,
            "CreateLayer empty child clipping_mask layer",
            1,
        );

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": c_empty_id}),
        );
        assert_cold_eq_tol(&mut k, &log, "Revert empty child clipping_mask layer", 1);

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L3", "key": "alpha_lock", "value": false}),
        );
        assert_cold_eq_tol(&mut k, &log, "SetProperty alpha_lock O(1) toggle", 1);
    }

    #[test]
    fn zero_eviction_b86_active_selection_stroke_preview_erase_drag_and_linked_layer() {
        use yanshi_core::AtomKind;

        let mut k = Kernel::new("doc_b86", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 0u64;
        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                seq += 1;
                let id = format!("b86_{seq:04}");
                let mut a = Atom::new(kind, "human:test", "s1", payload);
                a.id = id.clone();
                a.seq = 0;
                log.push(a.clone());
                k.apply_atom(a).expect("apply");
                id
            };
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let assert_cold_eq_tol = |k: &mut Kernel, log: &[Atom], label: &str, tol: u8| {
            let before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot render");
            let after = k.stats().cache_misses;
            assert_eq!(after, before, "{label}: expected 0 tile cache misses");

            let mut cold_k = Kernel::new("doc_b86", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold_k.apply_atom(a.clone()).expect("cold apply");
            }
            let cold = cold_k.render_region_rgba(full).expect("cold render");
            let max_diff = hot
                .iter()
                .zip(cold.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            let diff_px = hot
                .chunks_exact(4)
                .zip(cold.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            assert!(
                max_diff <= tol,
                "{label}: hot vs cold pixel mismatch (max_diff={max_diff}, diff_px={diff_px}, tol={tol})"
            );
        };
        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            assert_cold_eq_tol(k, log, label, 0);
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({"width": 512, "height": 256, "background": "transparent"}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "z_index": 0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Top", "z_index": 1}),
        );
        // Base strokes on L1 & L2 before any selection.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l1_base",
                "layer_id": "L1",
                "points": [[30.0, 40.0, 1.0], [260.0, 200.0, 1.0]],
                "size": 28.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.2, 0.4, 0.85, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_base",
                "layer_id": "L2",
                "points": [[60.0, 180.0, 1.0], [420.0, 70.0, 1.0]],
                "size": 26.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.85, 0.25, 0.2, 1.0]
            }),
        );
        // Warm tile cache.
        let _ = k.render_region_rgba(full).expect("warm");
        assert_cold_eq(&mut k, &log, "initial warm");

        // 1. Create global selection SEL_GLOBAL -> 0 evictions, bit-exact.
        let sel_global_id = push(
            &mut k,
            &mut log,
            AtomKind::CreateSelection,
            serde_json::json!({
                "selection_id": "SEL_GLOBAL",
                "shape": {"kind": "rect", "x": 80.0, "y": 50.0, "w": 220.0, "h": 150.0}
            }),
        );
        assert_cold_eq(&mut k, &log, "CreateSelection global SEL_GLOBAL");

        // 2. Live stroke preview + clear + commit DrawStroke under SEL_GLOBAL -> LayerSplit, 0 evictions, bit-exact.
        let misses_prev = k.stats().cache_misses;
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L2",
            "points": [[40.0, 120.0, 1.0], [180.0, 120.0, 1.0]],
            "size": 24.0,
            "hardness": 0.8,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.95, 0.8, 0.1, 1.0]
        });
        let _ = k.extend_preview_stroke(&p1.to_string()).expect("preview 1");
        let p2 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L2",
            "points": [[40.0, 120.0, 1.0], [180.0, 120.0, 1.0], [340.0, 120.0, 1.0]],
            "size": 24.0,
            "hardness": 0.8,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.95, 0.8, 0.1, 1.0]
        });
        let _ = k.extend_preview_stroke(&p2.to_string()).expect("preview 2");
        let _ = k.render_region_rgba(full).expect("render preview");
        assert_eq!(
            k.stats().cache_misses,
            misses_prev,
            "Preview stroke under SEL_GLOBAL should have 0 tile misses"
        );
        let _ = k.clear_preview();

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_sel_a",
                "layer_id": "L2",
                "points": [[40.0, 120.0, 1.0], [180.0, 120.0, 1.0], [340.0, 120.0, 1.0]],
                "size": 24.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.95, 0.8, 0.1, 1.0]
            }),
        );
        assert_cold_eq(&mut k, &log, "DrawStroke #1 under SEL_GLOBAL");

        // Second DrawStroke on already-built split tiles -> exercises pre-existing split tile clipped stamping.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_sel_b",
                "layer_id": "L2",
                "points": [[60.0, 80.0, 1.0], [320.0, 190.0, 1.0]],
                "size": 22.0,
                "hardness": 0.7,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.6, 0.2, 0.9, 1.0]
            }),
        );
        assert_cold_eq(
            &mut k,
            &log,
            "DrawStroke #2 (cached split) under SEL_GLOBAL",
        );

        // 3. Live erase preview + clear + commit Erase under SEL_GLOBAL -> 0 evictions, bit-exact.
        let misses_eprev = k.stats().cache_misses;
        let ep1 = serde_json::json!({
            "type": "retouch",
            "retouch_type": "erase",
            "layer_id": "L2",
            "points": [[60.0, 110.0, 1.0], [200.0, 130.0, 1.0]],
            "size": 28.0,
            "hardness": 0.7,
            "opacity": 1.0
        });
        let _ = k
            .extend_preview_stroke(&ep1.to_string())
            .expect("erase preview");
        let _ = k.render_region_rgba(full).expect("render erase preview");
        assert_eq!(
            k.stats().cache_misses,
            misses_eprev,
            "Preview erase under SEL_GLOBAL should have 0 tile misses"
        );
        let _ = k.clear_preview();

        push(
            &mut k,
            &mut log,
            AtomKind::Erase,
            serde_json::json!({
                "object_id": "e_l2_sel",
                "layer_id": "L2",
                "points": [[60.0, 110.0, 1.0], [200.0, 130.0, 1.0], [330.0, 130.0, 1.0]],
                "size": 28.0,
                "hardness": 0.7,
                "opacity": 1.0
            }),
        );
        assert_cold_eq(&mut k, &log, "Erase under SEL_GLOBAL");

        // 4. CreateObject (Shape) under SEL_GLOBAL -> LayerSplit, 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::CreateObject,
            serde_json::json!({
                "object_id": "sh_l2_sel",
                "layer_id": "L2",
                "object_type": "shape",
                "data": {
                    "kind": "rect",
                    "x": 150.0,
                    "y": 30.0,
                    "w": 180.0,
                    "h": 140.0,
                    "color": [0.1, 0.8, 0.85, 0.9]
                }
            }),
        );
        assert_cold_eq(&mut k, &log, "CreateObject Shape under SEL_GLOBAL");

        // 5. ObjectDrag (Move) under SEL_GLOBAL -> 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "sh_l2_sel", "dx": -30.0, "dy": 25.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag Move under SEL_GLOBAL");

        // 6. Remove SEL_GLOBAL, create selection linked ONLY to L1 -> L2 uses TopDirect (0 evictions).
        let _ = sel_global_id;
        push(
            &mut k,
            &mut log,
            AtomKind::Tombstone,
            serde_json::json!({"selection_id": "SEL_GLOBAL", "target": sel_global_id}),
        );
        // Re-warm after removing SEL_GLOBAL (which affected objects created after it).
        let _ = k
            .render_region_rgba(full)
            .expect("rewarm after tombstoning SEL_GLOBAL");
        push(
            &mut k,
            &mut log,
            AtomKind::CreateSelection,
            serde_json::json!({
                "selection_id": "SEL_L1",
                "linked_layer": "L1",
                "shape": {"kind": "rect", "x": 40.0, "y": 40.0, "w": 160.0, "h": 140.0}
            }),
        );
        assert_cold_eq(&mut k, &log, "CreateSelection linked to L1");

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_unclipped",
                "layer_id": "L2",
                "points": [[280.0, 40.0, 1.0], [460.0, 210.0, 1.0]],
                "size": 20.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.1, 0.75, 0.35, 1.0]
            }),
        );
        assert_cold_eq_tol(
            &mut k,
            &log,
            "DrawStroke on L2 with selection linked to L1",
            1,
        );
    }

    #[test]
    fn zero_eviction_b87_vector_layer_draw_preview_erase_supersede_drag_and_tombstone() {
        use yanshi_core::AtomKind;

        let mut k = Kernel::new("doc_b87", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 0u64;
        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                seq += 1;
                let id = format!("b87_{seq:04}");
                let mut a = Atom::new(kind, "human:test", "s1", payload);
                a.id = id.clone();
                a.seq = 0;
                log.push(a.clone());
                k.apply_atom(a).expect("apply");
                id
            };
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot render");
            let after = k.stats().cache_misses;
            assert_eq!(after, before, "{label}: expected 0 tile cache misses");

            let mut cold_k = Kernel::new("doc_b87", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold_k.apply_atom(a.clone()).expect("cold apply");
            }
            let cold = cold_k.render_region_rgba(full).expect("cold render");
            let max_diff = hot
                .iter()
                .zip(cold.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            let diff_px = hot
                .chunks_exact(4)
                .zip(cold.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(
                max_diff, 0,
                "{label}: hot vs cold pixel mismatch (max_diff={max_diff}, diff_px={diff_px})"
            );
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({"width": 512, "height": 256, "background": "transparent"}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "RasterBase", "z_index": 0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "V1", "name": "VectorInk", "type": "vector", "z_index": 1}),
        );
        // Seed strokes on L1 and V1.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "r_base",
                "layer_id": "L1",
                "points": [[20.0, 30.0, 1.0], [460.0, 210.0, 1.0]],
                "size": 36.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.85, 0.8, 0.65, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "v_s1",
                "layer_id": "V1",
                "points": [[40.0, 60.0, 1.0], [320.0, 190.0, 1.0]],
                "size": 24.0,
                "hardness": 0.75,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.15, 0.35, 0.85, 1.0]
            }),
        );
        // Warm tile cache.
        let _ = k.render_region_rgba(full).expect("warm");
        assert_cold_eq(&mut k, &log, "initial warm");

        // 1. Live stroke preview + clear + commit DrawStroke #1 & #2 on Vector layer V1 -> LayerSplit + vector_raster cache, 0 evictions, bit-exact.
        let misses_prev = k.stats().cache_misses;
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "V1",
            "points": [[80.0, 200.0, 1.0], [220.0, 110.0, 1.0]],
            "size": 20.0,
            "hardness": 0.8,
            "opacity": 0.8,
            "spacing": 0.2,
            "color": [0.9, 0.2, 0.3, 1.0]
        });
        let _ = k.extend_preview_stroke(&p1.to_string()).expect("preview 1");
        let p2 = serde_json::json!({
            "type": "stroke",
            "layer_id": "V1",
            "points": [[80.0, 200.0, 1.0], [220.0, 110.0, 1.0], [380.0, 60.0, 1.0]],
            "size": 20.0,
            "hardness": 0.8,
            "opacity": 0.8,
            "spacing": 0.2,
            "color": [0.9, 0.2, 0.3, 1.0]
        });
        let _ = k.extend_preview_stroke(&p2.to_string()).expect("preview 2");
        let _ = k.render_region_rgba(full).expect("render preview");
        assert_eq!(
            k.stats().cache_misses,
            misses_prev,
            "Preview stroke on Vector layer V1 should have 0 tile misses"
        );
        let _ = k.clear_preview();

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "v_s2",
                "layer_id": "V1",
                "points": [[80.0, 200.0, 1.0], [220.0, 110.0, 1.0], [380.0, 60.0, 1.0]],
                "size": 20.0,
                "hardness": 0.8,
                "opacity": 0.8,
                "spacing": 0.2,
                "color": [0.9, 0.2, 0.3, 1.0]
            }),
        );
        assert_cold_eq(&mut k, &log, "DrawStroke #1 on Vector layer V1");

        // Second stroke hits pre-existing LayerSplit tiles -> exercises stamp_stroke_via_cache in split loop.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "v_s3",
                "layer_id": "V1",
                "points": [[120.0, 40.0, 1.0], [340.0, 210.0, 1.0]],
                "size": 18.0,
                "hardness": 0.7,
                "opacity": 0.75,
                "spacing": 0.2,
                "color": [0.1, 0.75, 0.4, 1.0]
            }),
        );
        assert_cold_eq(
            &mut k,
            &log,
            "DrawStroke #2 (cached split) on Vector layer V1",
        );

        // 2. Erase on Vector layer V1 -> 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::Erase,
            serde_json::json!({
                "object_id": "v_e1",
                "layer_id": "V1",
                "points": [[150.0, 100.0, 1.0], [270.0, 150.0, 1.0]],
                "size": 26.0,
                "hardness": 0.7,
                "opacity": 1.0
            }),
        );
        assert_cold_eq(&mut k, &log, "Erase on Vector layer V1");

        // 3. CreateObject (Shape) + Move (ObjectDrag) on Vector layer V1 -> 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::CreateObject,
            serde_json::json!({
                "object_id": "v_sh1",
                "layer_id": "V1",
                "object_type": "shape",
                "data": {
                    "kind": "rect",
                    "x": 200.0,
                    "y": 60.0,
                    "w": 110.0,
                    "h": 90.0,
                    "color": [0.7, 0.2, 0.9, 0.85]
                }
            }),
        );
        assert_cold_eq(&mut k, &log, "CreateObject Shape on Vector layer V1");

        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "v_sh1", "dx": 35.0, "dy": 25.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag Move Shape on Vector layer V1");

        // 4. Move a vector stroke (v_s3) -> ObjectDrag + vector_raster fingerprint update, 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "v_s3", "dx": -24.0, "dy": 18.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag Move Stroke on Vector layer V1");

        // 5. Supersede a vector stroke (v_s2) in place -> ObjectDrag, 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::Supersede,
            serde_json::json!({
                "object_id": "v_s2",
                "layer_id": "V1",
                "object_type": "stroke",
                "data": {
                    "points": [[90.0, 190.0, 1.0], [260.0, 90.0, 1.0], [410.0, 80.0, 1.0]],
                    "size": 22.0,
                    "hardness": 0.8,
                    "opacity": 0.9,
                    "spacing": 0.2,
                    "color": [0.95, 0.55, 0.1, 1.0]
                }
            }),
        );
        assert_cold_eq(&mut k, &log, "Supersede Stroke on Vector layer V1");

        // 6. Tombstone + Revert on Vector layer V1 -> ObjectDrag, 0 evictions, bit-exact.
        let tomb_id = push(
            &mut k,
            &mut log,
            AtomKind::Tombstone,
            serde_json::json!({"object_id": "v_sh1"}),
        );
        assert_cold_eq(&mut k, &log, "Tombstone Shape on Vector layer V1");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": tomb_id}),
        );
        assert_cold_eq(&mut k, &log, "Revert Tombstone Shape on Vector layer V1");
    }
}
