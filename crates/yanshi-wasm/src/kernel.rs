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
#[path = "kernel_tests.rs"]
mod kernel_tests;
