//! 渲染器分层拆分缓存、场景缓存与空间网格索引（`LayerSpatialIndex`）。

use super::*;

pub(super) const MAX_LAYER_SPLIT_TILES: usize = 32;

pub(super) struct LayerSplitTile {
    pub(super) below: Buffer,
    /// 未施加图层蒙版的活动层像素缓冲；若活动层存在 `mask_id`，蒙版逐像素缩放因子独立缓存在 `active_mask`。
    pub(super) active: Buffer,
    /// 活动层的独立蒙版 alpha 缓冲（`[0.0, 0.0, 0.0, mask_alpha]`）；无有效蒙版时为 `None`。
    pub(super) active_mask: Option<Buffer>,
    pub(super) active_blend: BlendMode,
    pub(super) active_opacity: f32,
    pub(super) active_visible: bool,
    pub(super) active_clipping_mask: bool,
    /// `active` 缓冲内非零像素的紧致子矩形 `(rx0, ry0, rw, rh)`；`None` 表示整块为空。
    pub(super) active_bounds: Option<(u32, u32, u32, u32)>,
    pub(super) above: Vec<(Buffer, BlendMode, f32, bool)>,
}

pub(super) struct LayerSplitCache {
    pub(super) layer_id: String,
    pub(super) tiles: std::collections::HashMap<TileKey, LayerSplitTile>,
}

pub(super) const MAX_OBJECT_DRAG_TAIL: usize = 32;

pub(super) struct ObjectDragSplitCache {
    pub(super) layer_id: String,
    pub(super) object_id: String,
    pub(super) tail_ids: Vec<String>,
    pub(super) tiles: std::collections::HashMap<TileKey, LayerSplitTile>,
}

pub(super) const MAX_LAYER_STACK_TILES: usize = 32;
pub(super) const MAX_LAYER_STACK_LAYERS: usize = 16;

type LayerStackEntry = (Buffer, (u32, u32, u32, u32));

pub(super) struct LayerStackTile {
    pub(super) layers: std::collections::HashMap<String, Option<LayerStackEntry>>,
}

pub(super) struct LayerStackSplitCache {
    pub(super) tiles: std::collections::HashMap<TileKey, LayerStackTile>,
}

pub(super) struct IncrementalEligibilityCache {
    pub(super) state_version: u64,
    pub(super) only_layer: Option<String>,
    pub(super) include_hidden_layers: bool,
    pub(super) global_padding: u32,
    pub(super) has_local_padding: bool,
    pub(super) layer_max_z: std::collections::HashMap<String, i64>,
    pub(super) layer_has_blocking: std::collections::HashMap<String, bool>,
}

pub(super) struct CachedScene {
    pub(super) state_version: u64,
    pub(super) only_layer: Option<String>,
    pub(super) include_hidden_layers: bool,
    pub(super) alive_layer_ids: Vec<String>,
    pub(super) layer_spatials: std::collections::HashMap<String, std::sync::Arc<LayerSpatialIndex>>,
    pub(super) layer_is_empty: std::collections::HashMap<String, bool>,
    pub(super) layer_is_adjustment_only: std::collections::HashMap<String, bool>,
    pub(super) global_padding: u32,
    pub(super) has_local_padding: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct CullPlan {
    /// `true` ⇒ 本对象按整层处理（Adjustment／Filter／Unsupported），不裁剪。
    pub(super) whole_layer: bool,
    /// `true` ⇒ 不缓存裁剪结论，每次现算（Instance：包围盒依赖 master，master
    pub(super) live: bool,
    /// 非整层且非 `live` 时的文档坐标包围盒（`None` ⇒ 按旧口径裁掉）。
    pub(super) bbox: Option<Bbox>,
}

#[derive(Clone)]
pub(super) struct LayerIndexEntry {
    pub(super) id: String,
    pub(super) version: Option<String>,
    pub(super) transform_bits: ([u64; 6], [u64; 2]),
    pub(super) visible: bool,
    pub(super) enabled: bool,
    pub(super) plan: CullPlan,
}

pub(super) const SPATIAL_CELL_SHIFT: i32 = 8; // 256px cells matching default TileGrid
pub(super) const SPATIAL_GRID_MIN_OBJECTS: usize = 64;
pub(super) const SPATIAL_MAX_CELLS_PER_OBJ: i64 = 64;
pub(super) const SPATIAL_MAX_QUERY_CELLS: i64 = 256;
pub(super) const SPATIAL_COORD_LIMIT: f64 = 1e12;

#[derive(Clone, Default)]
pub(super) struct SpatialGrid {
    pub(super) cells: std::collections::HashMap<(i32, i32), Vec<u32>>,
}

#[derive(Clone, Default)]
pub(super) struct LayerSpatialIndex {
    pub(super) entries: Vec<LayerIndexEntry>,
    pub(super) active_count: usize,
    pub(super) always: Vec<u32>,
    pub(super) grid: Option<SpatialGrid>,
}

pub(super) enum SpatialCandidates<'a> {
    All,
    Slice(&'a [u32]),
    Owned(Vec<u32>),
}

#[inline]
pub(super) fn bbox_cell_range(bbox: &Bbox) -> Option<(i32, i32, i32, i32)> {
    if bbox.w <= 0.0
        || bbox.h <= 0.0
        || !bbox.x.is_finite()
        || !bbox.y.is_finite()
        || !bbox.w.is_finite()
        || !bbox.h.is_finite()
        || bbox.x.abs() >= SPATIAL_COORD_LIMIT
        || bbox.y.abs() >= SPATIAL_COORD_LIMIT
        || bbox.w >= SPATIAL_COORD_LIMIT
        || bbox.h >= SPATIAL_COORD_LIMIT
    {
        return None;
    }
    let x0 = (bbox.x.floor() as i64) >> SPATIAL_CELL_SHIFT;
    let y0 = (bbox.y.floor() as i64) >> SPATIAL_CELL_SHIFT;
    let x1 = (((bbox.x + bbox.w).ceil() as i64).saturating_sub(1) >> SPATIAL_CELL_SHIFT).max(x0);
    let y1 = (((bbox.y + bbox.h).ceil() as i64).saturating_sub(1) >> SPATIAL_CELL_SHIFT).max(y0);
    Some((x0 as i32, y0 as i32, x1 as i32, y1 as i32))
}

impl LayerSpatialIndex {
    pub(super) fn insert_into_spatial(
        grid: &mut SpatialGrid,
        always: &mut Vec<u32>,
        idx: u32,
        plan: CullPlan,
    ) {
        if plan.whole_layer || plan.live {
            always.push(idx);
            return;
        }
        let Some(bbox) = plan.bbox else {
            return;
        };
        if bbox.w <= 0.0 || bbox.h <= 0.0 {
            return;
        }
        let Some((x0, y0, x1, y1)) = bbox_cell_range(&bbox) else {
            always.push(idx);
            return;
        };
        let span = (x1 as i64 - x0 as i64 + 1).saturating_mul(y1 as i64 - y0 as i64 + 1);
        if span > SPATIAL_MAX_CELLS_PER_OBJ {
            always.push(idx);
            return;
        }
        for cy in y0..=y1 {
            for cx in x0..=x1 {
                grid.cells.entry((cx, cy)).or_default().push(idx);
            }
        }
    }

    pub(super) fn rebuild_spatial(&mut self) {
        self.active_count = self
            .entries
            .iter()
            .filter(|e| e.visible && e.enabled)
            .count();
        self.always.clear();
        if self.entries.len() < SPATIAL_GRID_MIN_OBJECTS {
            self.grid = None;
            return;
        }
        let mut grid = SpatialGrid::default();
        for (i, entry) in self.entries.iter().enumerate() {
            Self::insert_into_spatial(&mut grid, &mut self.always, i as u32, entry.plan);
        }
        self.grid = Some(grid);
    }

    pub(super) fn query_candidates(&self, region: &Bbox) -> SpatialCandidates<'_> {
        let Some(grid) = self.grid.as_ref() else {
            return SpatialCandidates::All;
        };
        if region.w <= 0.0 || region.h <= 0.0 {
            return if self.always.is_empty() {
                SpatialCandidates::Slice(&[])
            } else {
                SpatialCandidates::Slice(&self.always)
            };
        }
        let Some((qx0, qy0, qx1, qy1)) = bbox_cell_range(region) else {
            return SpatialCandidates::All;
        };
        let cell_count = (qx1 as i64 - qx0 as i64 + 1).saturating_mul(qy1 as i64 - qy0 as i64 + 1);
        if cell_count > SPATIAL_MAX_QUERY_CELLS {
            return SpatialCandidates::All;
        }
        if cell_count == 1 && self.always.is_empty() {
            return match grid.cells.get(&(qx0, qy0)) {
                Some(bucket) => SpatialCandidates::Slice(bucket.as_slice()),
                None => SpatialCandidates::Slice(&[]),
            };
        }
        let mut first_slice: Option<&[u32]> = if self.always.is_empty() {
            None
        } else {
            Some(self.always.as_slice())
        };
        let mut out: Option<Vec<u32>> = None;
        for cy in qy0..=qy1 {
            for cx in qx0..=qx1 {
                let Some(bucket) = grid.cells.get(&(cx, cy)) else {
                    continue;
                };
                if bucket.is_empty() {
                    continue;
                }
                if let Some(vec) = out.as_mut() {
                    vec.extend_from_slice(bucket);
                } else if let Some(prev) = first_slice {
                    let mut vec = Vec::with_capacity(prev.len() + bucket.len());
                    vec.extend_from_slice(prev);
                    vec.extend_from_slice(bucket);
                    out = Some(vec);
                } else {
                    first_slice = Some(bucket.as_slice());
                }
            }
        }
        if let Some(mut vec) = out {
            vec.sort_unstable();
            vec.dedup();
            SpatialCandidates::Owned(vec)
        } else if let Some(slice) = first_slice {
            SpatialCandidates::Slice(slice)
        } else {
            SpatialCandidates::Slice(&[])
        }
    }

    pub(super) fn has_active_candidate_in(&self, region: &Bbox) -> bool {
        if self.active_count == 0 {
            return false;
        }
        let check = |idx: usize| -> bool {
            let entry = &self.entries[idx];
            if !entry.visible || !entry.enabled {
                return false;
            }
            if entry.plan.whole_layer || entry.plan.live {
                return true;
            }
            entry
                .plan
                .bbox
                .is_some_and(|bbox| bbox.w > 0.0 && bbox.h > 0.0 && bbox.intersects(region))
        };
        match self.query_candidates(region) {
            SpatialCandidates::All => (0..self.entries.len()).any(check),
            SpatialCandidates::Slice(sl) => sl.iter().any(|&i| check(i as usize)),
            SpatialCandidates::Owned(v) => v.into_iter().any(|i| check(i as usize)),
        }
    }
}

pub(super) fn transform_bits(transform: &yanshi_core::Transform) -> ([u64; 6], [u64; 2]) {
    let mut matrix = [0u64; 6];
    for (slot, value) in matrix.iter_mut().zip(transform.matrix.iter()) {
        *slot = value.to_bits();
    }
    let mut pivot = [0u64; 2];
    for (slot, value) in pivot.iter_mut().zip(transform.pivot.iter()) {
        *slot = value.to_bits();
    }
    (matrix, pivot)
}
