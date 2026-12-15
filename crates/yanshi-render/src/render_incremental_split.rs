//! `Renderer` 分层拆分瓦片的盖章、擦除、新建对象与对象拖拽局部重合成路径（由 `render_incremental.rs` 拆分）。

use super::*;

impl Renderer {
    /// 多图层/半透明/混合模式层上的交互预览尾段增量盖章：
    /// 复用每瓦片的 `(below, active, above)` 缓冲，仅向 `active` 盖章并仅对紧致子矩形重合成回写瓦片。
    #[allow(clippy::too_many_arguments)]
    pub fn stamp_preview_tail_split_subrect(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        brush: &crate::brush::BrushSpec,
        tail_points: &[crate::brush::StrokePoint],
        cursor: &mut crate::geometry::StrokeCursor,
        state_version: u64,
    ) -> Result<(Option<Bbox>, Vec<TileKey>)> {
        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        let samples: Vec<(f64, f64, f64)> =
            tail_points.iter().map(|p| (p.x, p.y, p.pressure)).collect();
        let stamps = crate::geometry::dashed_line_from_tail(&samples, brush.dash, cursor);
        if stamps.is_empty() {
            return Ok((None, Vec::new()));
        }
        let base_index = cursor.stamp_index.saturating_sub(stamps.len() as u64);
        let canvas = (state.width, state.height);
        let passes = Self::preview_symmetry_passes(brush, stamps, canvas);
        let mut union_bb = passes[0].0;
        let mut keys: Vec<TileKey> = Vec::new();
        for (pass_bb, _) in &passes {
            union_bb = union_bb.union(pass_bb);
            for key in self.grid.keys_for_bbox(pass_bb) {
                if self.grid.contains(key) && !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        self.object_drag_split_cache = None;
        self.invalidate_layer_stack_for_tiles(&keys, layer_id);

        if self
            .layer_split_cache
            .as_ref()
            .is_none_or(|c| c.layer_id != layer_id)
        {
            self.layer_split_cache = Some(LayerSplitCache {
                layer_id: layer_id.to_owned(),
                tiles: std::collections::HashMap::new(),
            });
        }

        let missing_split: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|k| {
                !self
                    .layer_split_cache
                    .as_ref()
                    .is_some_and(|c| c.tiles.contains_key(k))
            })
            .collect();
        let uncached: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|&k| !self.cache.contains_key(k))
            .collect();

        if !missing_split.is_empty() || !uncached.is_empty() {
            let scene = self.prepare_scene_cached(state, state_version);
            for key in uncached {
                let _ = self.render_tile_ref_with_scene(state, store, key, Some(&scene))?;
            }
            self.ensure_layer_split_tiles_parallel(state, store, layer_id, &missing_split, &scene)?;
            crate::brush::reset_dab_cache_stroke();
        }

        Self::ensure_selection_bitmaps_registered(state, store);
        let sel_clip = Self::active_selection_clip_for_layer(state, layer_id);
        let tile_side = self.grid.tile_size();
        for &key in &keys {
            let bounds = self.grid.bounds(key);
            let tile_x = bounds.x as i64;
            let tile_y = bounds.y as i64;
            for (pass_bb, pass_stamps) in &passes {
                let rx0 = ((pass_bb.x.floor() as i64) - tile_x).clamp(0, tile_side as i64) as u32;
                let ry0 = ((pass_bb.y.floor() as i64) - tile_y).clamp(0, tile_side as i64) as u32;
                let rx1 = (((pass_bb.x + pass_bb.w).ceil() as i64) - tile_x)
                    .clamp(0, tile_side as i64) as u32;
                let ry1 = (((pass_bb.y + pass_bb.h).ceil() as i64) - tile_y)
                    .clamp(0, tile_side as i64) as u32;
                if rx1 <= rx0 || ry1 <= ry0 {
                    continue;
                }
                let rw = rx1 - rx0;
                let rh = ry1 - ry0;

                let Some(split) = self
                    .layer_split_cache
                    .as_mut()
                    .and_then(|c| c.tiles.get_mut(&key))
                else {
                    continue;
                };
                if let Some(ref clip) = sel_clip {
                    crate::brush::stamp_samples_clipped_from(
                        &mut split.active,
                        brush,
                        pass_stamps,
                        base_index,
                        &|x, y| clip.coverage(x, y),
                    );
                } else {
                    crate::brush::stamp_samples_from(
                        &mut split.active,
                        brush,
                        pass_stamps,
                        base_index,
                    );
                }
                split.active_bounds = Self::union_subrect(split.active_bounds, rx0, ry0, rw, rh);
                Self::composite_split_subrect(
                    split,
                    rx0,
                    ry0,
                    rw,
                    rh,
                    tile_side,
                    &mut self.subrect_scratch,
                );
                if let Some(tile) = self.cache.get_mut(key) {
                    tile.patch_rect_f32(rx0, ry0, rw, rh, &self.subrect_scratch);
                }
            }
        }

        Ok((Some(union_bb), keys))
    }

    /// 多图层/半透明/混合模式层上的单笔 `DrawStroke` 子矩形增量盖章：
    /// 若瓦片已在 `layer_split_cache` 中，直接向 `active` 盖章并子矩形重合成；
    /// 否则从已包含新笔触的 `state` 构建一次 `LayerSplitTile`（为后续连续落笔预热）并原地更新缓存瓦片。
    /// 判定给定对象是否为逐像素原地擦除（`ObjectType::Retouch` 且 `retouch_type == "erase"`）。
    /// 擦除不读取邻域像素，不触发局部外扩也不阻塞后续增量路径。
    #[inline]
    /// 统一计算单个对象的滤镜/羽化外扩像素半径、是否阻断增量直盖以及是否引入局部采样外扩。
    pub(super) fn classify_object_padding(
        obj: &yanshi_core::Object,
        canvas_size: (f64, f64),
        null_value: &Value,
    ) -> (u32, bool, bool) {
        match obj.object_type {
            yanshi_core::ObjectType::Adjustment => {
                let kind_name = obj
                    .data
                    .get("adjustment_type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let params = obj.data.get("params").unwrap_or(null_value);
                let pad = AdjustmentKind::from_name(kind_name)
                    .map(|kind| kind.padding(params, canvas_size))
                    .unwrap_or(0);
                (pad, true, false)
            }
            yanshi_core::ObjectType::Filter => {
                let name = obj
                    .data
                    .get("filter_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let params = obj.data.get("params").unwrap_or(null_value);
                let pad = FilterKind::from_name(name)
                    .map(|kind| kind.padding(params))
                    .unwrap_or(0);
                (pad, true, false)
            }
            yanshi_core::ObjectType::Retouch if Self::is_erase_retouch(obj) => (0, false, false),
            yanshi_core::ObjectType::Retouch | yanshi_core::ObjectType::Liquify => (0, true, true),
            yanshi_core::ObjectType::Stroke
            | yanshi_core::ObjectType::RasterPatch
            | yanshi_core::ObjectType::Text => (0, false, false),
            _ => {
                let pad = obj
                    .data
                    .get("geometry")
                    .and_then(|g| g.get("feather"))
                    .or_else(|| obj.data.get("feather"))
                    .and_then(Value::as_f64)
                    .filter(|&f| f > 0.0)
                    .map(|f| (f / 2.0).round().max(1.0) as u32 + 1)
                    .unwrap_or(0);
                (pad, false, false)
            }
        }
    }

    /// 检查除 `exclude_layer_id` 外的其他可见图层是否存在图层样式或非单位变换。
    pub(super) fn other_visible_layers_have_style_or_transform(
        &self,
        state: &DocumentState,
        alive_layers: &[&yanshi_core::Layer],
        exclude_layer_id: &str,
    ) -> bool {
        for &l in alive_layers {
            if l.id == exclude_layer_id {
                continue;
            }
            let vis = if let Some(only) = self.only_layer.as_deref() {
                l.id == only
            } else {
                effective_layer_factors(state, l).0 || self.options.include_hidden_layers
            };
            if !vis {
                continue;
            }
            if l.style.is_some() || l.transform != yanshi_core::Transform::IDENTITY {
                return true;
            }
        }
        false
    }

    pub(super) fn is_erase_retouch(object: &yanshi_core::Object) -> bool {
        object.object_type == yanshi_core::ObjectType::Retouch
            && object.data.get("retouch_type").and_then(Value::as_str) == Some("erase")
    }

    /// 计算笔触（含可选 `StrokeAppearance` 动力学偏移/尺寸放大）实际可能覆盖的包围盒。
    pub(super) fn stroke_stamps_bbox(
        brush: &crate::brush::BrushSpec,
        pts: &[crate::brush::StrokePoint],
        appearance: Option<&crate::brush::StrokeAppearance>,
    ) -> Option<Bbox> {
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
        if !min_x.is_finite() {
            return None;
        }
        let base_radius = brush.size / 2.0;
        let margin = if let Some(app) = appearance.filter(|a| a.active) {
            let radius_scale =
                f64::from(1.0 + app.dynamics.scatter) * f64::from(1.0 + app.dynamics.size_variance);
            base_radius * radius_scale + brush.jitter + f64::from(app.dynamics.jitter) + 2.0
        } else {
            base_radius + brush.jitter + 2.0
        };
        Some(Bbox::new(
            min_x - margin,
            min_y - margin,
            (max_x - min_x) + margin * 2.0,
            (max_y - min_y) + margin * 2.0,
        ))
    }

    /// 返回给定笔触（含可选 `StrokeAppearance` 动力学边距）在瓦片网格中相交的有效瓦片键列表。
    /// 并行构建缺失的 `LayerSplitTile` 并写入 `self.layer_split_cache`（遵循容量上限）。
    pub(super) fn ensure_layer_split_tiles_parallel(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        missing_split: &[TileKey],
        scene: &PreparedScene,
    ) -> Result<()> {
        if missing_split.is_empty() {
            return Ok(());
        }
        Self::ensure_selection_bitmaps_registered(state, store);
        if missing_split.len() == 1 {
            let key = missing_split[0];
            let split_tile = self.build_layer_split_tile(state, store, key, layer_id, scene)?;
            if let Some(cache) = self.layer_split_cache.as_mut() {
                if cache.tiles.len() >= MAX_LAYER_SPLIT_TILES {
                    cache.tiles.clear();
                }
                cache.tiles.insert(key, split_tile);
            }
            return Ok(());
        }
        let mut built: Vec<(TileKey, Option<Result<LayerSplitTile>>)> =
            missing_split.iter().copied().map(|k| (k, None)).collect();
        let this = &*self;
        parallel_impl::parallel_for_chunks_mut(&mut built, self.max_workers, |chunk| {
            for slot in chunk.iter_mut() {
                slot.1 = Some(this.build_layer_split_tile(state, store, slot.0, layer_id, scene));
            }
        });
        for (key, res) in built {
            let split_tile = res.expect("populated")?;
            if let Some(cache) = self.layer_split_cache.as_mut() {
                if cache.tiles.len() >= MAX_LAYER_SPLIT_TILES {
                    cache.tiles.clear();
                }
                cache.tiles.insert(key, split_tile);
            }
        }
        Ok(())
    }

    /// 返回笔划（含对称镜像）的紧致包围盒列表（1 个或 2 个），避免跨中轴合并成整幅大包围盒。
    pub(super) fn stroke_stamps_bboxes(
        &self,
        brush: &crate::brush::BrushSpec,
        pts: &[crate::brush::StrokePoint],
        appearance: Option<&crate::brush::StrokeAppearance>,
    ) -> Vec<Bbox> {
        let Some(primary) = Self::stroke_stamps_bbox(brush, pts, appearance) else {
            return Vec::new();
        };
        let cw = f64::from(self.grid.width());
        let ch = f64::from(self.grid.height());
        match brush.symmetry {
            crate::brush::Symmetry::None => vec![primary],
            crate::brush::Symmetry::Vertical => {
                let mirrored = Bbox::new(
                    cw - (primary.x + primary.w),
                    primary.y,
                    primary.w,
                    primary.h,
                );
                vec![primary, mirrored]
            }
            crate::brush::Symmetry::Horizontal => {
                let mirrored = Bbox::new(
                    primary.x,
                    ch - (primary.y + primary.h),
                    primary.w,
                    primary.h,
                );
                vec![primary, mirrored]
            }
        }
    }

    /// 收集与给定一组包围盒相交的去重有效瓦片键。
    pub(super) fn keys_for_bboxes(&self, bboxes: &[Bbox]) -> Vec<TileKey> {
        let mut keys: Vec<TileKey> = Vec::new();
        for bbox in bboxes {
            for key in self.grid.keys_for_bbox(bbox) {
                if self.grid.contains(key) && !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }

    /// 计算单个瓦片上与一组包围盒相交的合并紧致子矩形 `(rx0, ry0, rw, rh)`。
    pub(super) fn tile_subrect_for_bboxes(
        &self,
        key: TileKey,
        bboxes: &[Bbox],
    ) -> Option<(u32, u32, u32, u32)> {
        let tile_side = self.grid.tile_size();
        let bounds = self.grid.bounds(key);
        let tile_x = bounds.x as i64;
        let tile_y = bounds.y as i64;
        let mut out: Option<(u32, u32, u32, u32)> = None;
        for bbox in bboxes {
            let rx0 = ((bbox.x.floor() as i64) - tile_x).clamp(0, tile_side as i64) as u32;
            let ry0 = ((bbox.y.floor() as i64) - tile_y).clamp(0, tile_side as i64) as u32;
            let rx1 =
                (((bbox.x + bbox.w).ceil() as i64) - tile_x).clamp(0, tile_side as i64) as u32;
            let ry1 =
                (((bbox.y + bbox.h).ceil() as i64) - tile_y).clamp(0, tile_side as i64) as u32;
            if rx1 > rx0 && ry1 > ry0 {
                out = Self::union_subrect(out, rx0, ry0, rx1 - rx0, ry1 - ry0);
            }
        }
        out
    }

    /// 返回笔划（含对称镜像）所覆盖的有效瓦片键列表。
    pub fn stroke_tile_keys(
        &self,
        brush: &crate::brush::BrushSpec,
        geometry: &crate::brush::StrokeGeometry,
        appearance: Option<&crate::brush::StrokeAppearance>,
    ) -> Vec<TileKey> {
        let smoothed;
        let pts: &[crate::brush::StrokePoint] = if geometry.smooth {
            smoothed = crate::brush::catmull_rom_smooth(&geometry.points, 8);
            &smoothed
        } else {
            &geometry.points
        };
        let bboxes = self.stroke_stamps_bboxes(brush, pts, appearance);
        if bboxes.is_empty() {
            return Vec::new();
        }
        self.keys_for_bboxes(&bboxes)
    }

    /// 基于分层分片缓存（`LayerSplitCache`）在中间/混合/半透明层上增量盖章（支持可选 `StrokeAppearance`）。
    #[allow(clippy::too_many_arguments)]
    pub fn stamp_stroke_into_cached_tiles_split_subrect(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        object_id: &str,
        brush: &crate::brush::BrushSpec,
        geometry: &crate::brush::StrokeGeometry,
        appearance: Option<&crate::brush::StrokeAppearance>,
        state_version: u64,
    ) -> Result<Vec<TileKey>> {
        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        self.object_drag_split_cache = None;

        let active_app = appearance.filter(|a| a.active);
        let smoothed;
        let pts: &[crate::brush::StrokePoint] = if geometry.smooth {
            smoothed = crate::brush::catmull_rom_smooth(&geometry.points, 8);
            &smoothed
        } else {
            &geometry.points
        };
        let plain_stamps = if active_app.is_none() && brush.symmetry == crate::brush::Symmetry::None
        {
            let samples: Vec<(f64, f64, f64)> =
                pts.iter().map(|p| (p.x, p.y, p.pressure)).collect();
            let stamps = crate::geometry::dashed_line(&samples, brush.spacing_pixels(), brush.dash);
            if stamps.is_empty() {
                return Ok(Vec::new());
            }
            Some(stamps)
        } else {
            None
        };
        let stamps_bboxes = self.stroke_stamps_bboxes(brush, pts, active_app);
        if stamps_bboxes.is_empty() {
            return Ok(Vec::new());
        }
        let keys = self.keys_for_bboxes(&stamps_bboxes);
        self.invalidate_layer_stack_for_tiles(&keys, layer_id);

        if self
            .layer_split_cache
            .as_ref()
            .is_none_or(|c| c.layer_id != layer_id)
        {
            self.layer_split_cache = Some(LayerSplitCache {
                layer_id: layer_id.to_owned(),
                tiles: std::collections::HashMap::new(),
            });
        }

        // Only touch tiles already in the tile cache.
        let cached_keys: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|&k| self.cache.contains_key(k))
            .collect();
        let missing_split: Vec<TileKey> = cached_keys
            .iter()
            .copied()
            .filter(|k| {
                !self
                    .layer_split_cache
                    .as_ref()
                    .is_some_and(|c| c.tiles.contains_key(k))
            })
            .collect();

        let mut freshly_built: std::collections::HashSet<TileKey> =
            std::collections::HashSet::new();
        if !missing_split.is_empty() {
            let scene = self.prepare_scene_cached(state, state_version);
            self.ensure_layer_split_tiles_parallel(state, store, layer_id, &missing_split, &scene)?;
            freshly_built.extend(missing_split.iter().copied());
        }

        Self::ensure_selection_bitmaps_registered(state, store);
        let sel_clip = state
            .objects
            .get(object_id)
            .and_then(|obj| object_clip(state, layer_id, obj));
        let vector_cache_obj = if state
            .layers
            .get(layer_id)
            .is_some_and(|l| l.layer_type == yanshi_core::LayerType::Vector)
            && brush.blend_mode == BlendMode::Normal
            && active_app.is_none()
            && sel_clip.is_none()
        {
            state.objects.get(object_id)
        } else {
            None
        };
        let tile_side = self.grid.tile_size();
        let canvas_size = (self.grid.width(), self.grid.height());
        let mut split_cache = std::mem::take(&mut self.layer_split_cache);
        let mut subrect_scratch = std::mem::take(&mut self.subrect_scratch);
        if let Some(cache) = split_cache.as_mut() {
            for &key in &cached_keys {
                let Some((rx0, ry0, rw, rh)) = self.tile_subrect_for_bboxes(key, &stamps_bboxes)
                else {
                    continue;
                };

                let Some(split) = cache.tiles.get_mut(&key) else {
                    continue;
                };
                // Only stamp onto pre-existing split tiles; freshly built tiles already include the folded stroke!
                if !freshly_built.contains(&key) {
                    if let Some(obj) = vector_cache_obj {
                        if split.active.step() == 1 {
                            self.stamp_stroke_via_cache(
                                layer_id,
                                obj,
                                brush,
                                geometry,
                                active_app,
                                &mut split.active,
                            );
                        } else {
                            crate::brush::stamp_stroke_configured_on(
                                &mut split.active,
                                brush,
                                geometry,
                                active_app,
                                None,
                                canvas_size,
                            );
                        }
                    } else if let Some(ref stamps) = plain_stamps {
                        if let Some(ref clip) = sel_clip {
                            crate::brush::stamp_samples_clipped(
                                &mut split.active,
                                brush,
                                stamps,
                                &|x, y| clip.coverage(x, y),
                            );
                        } else {
                            crate::brush::stamp_samples_from(&mut split.active, brush, stamps, 0);
                        }
                    } else {
                        let cov_fn = |x: f64, y: f64| {
                            sel_clip.as_ref().map_or(1.0, |clip| clip.coverage(x, y))
                        };
                        let cov_ref: Option<&dyn Fn(f64, f64) -> f32> = sel_clip
                            .as_ref()
                            .map(|_| &cov_fn as &dyn Fn(f64, f64) -> f32);
                        crate::brush::stamp_stroke_configured_on(
                            &mut split.active,
                            brush,
                            geometry,
                            active_app,
                            cov_ref,
                            canvas_size,
                        );
                    }
                    split.active_bounds =
                        Self::union_subrect(split.active_bounds, rx0, ry0, rw, rh);
                }
                Self::composite_split_subrect(
                    split,
                    rx0,
                    ry0,
                    rw,
                    rh,
                    tile_side,
                    &mut subrect_scratch,
                );
                if let Some(tile) = self.cache.get_mut(key) {
                    tile.patch_rect_f32(rx0, ry0, rw, rh, &subrect_scratch);
                }
            }
        }
        self.subrect_scratch = subrect_scratch;
        self.layer_split_cache = split_cache;

        Ok(keys)
    }

    /// 基于分层分片缓存（`LayerSplitCache`）在任意符合条件的栅格层上零驱逐增量擦除（`AtomKind::Erase`）。
    #[allow(clippy::too_many_arguments)]
    pub fn erase_stroke_into_cached_tiles_split_subrect(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        object_id: &str,
        points: &[(f64, f64, f64)],
        size: f64,
        hardness: f64,
        opacity: f64,
        state_version: u64,
    ) -> Result<Vec<TileKey>> {
        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        self.object_drag_split_cache = None;

        let brush_radius = size.max(1.0) / 2.0;
        let erase_hardness = hardness.clamp(0.0, 1.0);
        let strength = opacity.clamp(0.0, 1.0);
        let spacing = (size.max(1.0) * 0.15).max(1.0);
        let samples: Vec<(f64, f64, f64)> = points
            .iter()
            .map(|&(x, y, p)| (x, y, strength * p.clamp(0.0, 1.0)))
            .collect();
        let stamps = crate::geometry::dashed_line(&samples, spacing, None);
        if stamps.is_empty() {
            return Ok(Vec::new());
        }
        let margin = brush_radius + 2.0;
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for &(x, y, _) in &stamps {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        let stamps_bbox = Bbox::new(
            min_x - margin,
            min_y - margin,
            (max_x - min_x) + margin * 2.0,
            (max_y - min_y) + margin * 2.0,
        );
        let keys: Vec<TileKey> = self
            .grid
            .keys_for_bbox(&stamps_bbox)
            .into_iter()
            .filter(|key| self.grid.contains(*key))
            .collect();
        self.invalidate_layer_stack_for_tiles(&keys, layer_id);

        if self
            .layer_split_cache
            .as_ref()
            .is_none_or(|c| c.layer_id != layer_id)
        {
            self.layer_split_cache = Some(LayerSplitCache {
                layer_id: layer_id.to_owned(),
                tiles: std::collections::HashMap::new(),
            });
        }

        let cached_keys: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|&k| self.cache.contains_key(k))
            .collect();
        let missing_split: Vec<TileKey> = cached_keys
            .iter()
            .copied()
            .filter(|k| {
                !self
                    .layer_split_cache
                    .as_ref()
                    .is_some_and(|c| c.tiles.contains_key(k))
            })
            .collect();

        let mut freshly_built: std::collections::HashSet<TileKey> =
            std::collections::HashSet::new();
        if !missing_split.is_empty() {
            let scene = self.prepare_scene_cached(state, state_version);
            self.ensure_layer_split_tiles_parallel(state, store, layer_id, &missing_split, &scene)?;
            freshly_built.extend(missing_split.iter().copied());
        }

        Self::ensure_selection_bitmaps_registered(state, store);
        let sel_clip = state
            .objects
            .get(object_id)
            .and_then(|obj| object_clip(state, layer_id, obj));
        let tile_side = self.grid.tile_size();
        for &key in &cached_keys {
            let bounds = self.grid.bounds(key);
            let tile_x = bounds.x as i64;
            let tile_y = bounds.y as i64;
            let rx0 = ((stamps_bbox.x.floor() as i64) - tile_x).clamp(0, tile_side as i64) as u32;
            let ry0 = ((stamps_bbox.y.floor() as i64) - tile_y).clamp(0, tile_side as i64) as u32;
            let rx1 = (((stamps_bbox.x + stamps_bbox.w).ceil() as i64) - tile_x)
                .clamp(0, tile_side as i64) as u32;
            let ry1 = (((stamps_bbox.y + stamps_bbox.h).ceil() as i64) - tile_y)
                .clamp(0, tile_side as i64) as u32;
            if rx1 <= rx0 || ry1 <= ry0 {
                continue;
            }
            let rw = rx1 - rx0;
            let rh = ry1 - ry0;

            let Some(split) = self
                .layer_split_cache
                .as_mut()
                .and_then(|c| c.tiles.get_mut(&key))
            else {
                continue;
            };
            // Only erase on pre-existing split tiles; freshly built tiles already include the folded erase!
            if !freshly_built.contains(&key) {
                crate::brush::reset_dab_cache_stroke();
                for &(sx, sy, st) in &stamps {
                    if let Some(ref clip) = sel_clip {
                        crate::brush::erase_stamp_clipped(
                            &mut split.active,
                            sx,
                            sy,
                            brush_radius,
                            erase_hardness,
                            st,
                            &|x, y| clip.coverage(x, y),
                        );
                    } else {
                        crate::brush::erase_stamp(
                            &mut split.active,
                            sx,
                            sy,
                            brush_radius,
                            erase_hardness,
                            st,
                        );
                    }
                }
            }
            Self::composite_split_subrect(
                split,
                rx0,
                ry0,
                rw,
                rh,
                tile_side,
                &mut self.subrect_scratch,
            );
            if let Some(tile) = self.cache.get_mut(key) {
                tile.patch_rect_f32(rx0, ry0, rw, rh, &self.subrect_scratch);
            }
        }

        Ok(keys)
    }

    /// 基于分层分片缓存（`LayerSplitCache`）将单个新落入的几何/文字/位图对象增量栅格化到已缓存瓦片，
    /// 跳过瓦片驱逐与整层历史对象重绘，并与冷渲染保持逐像素一致。
    #[allow(clippy::too_many_arguments)]
    pub fn render_new_object_into_cached_tiles_split_subrect(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        object_id: &str,
        dirty_bbox: Bbox,
        state_version: u64,
    ) -> Result<Vec<TileKey>> {
        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        self.object_drag_split_cache = None;

        let Some(layer) = state.layers.get(layer_id) else {
            return Ok(Vec::new());
        };
        let Some(obj) = state.objects.get(object_id) else {
            return Ok(Vec::new());
        };

        let padded_bbox = Bbox::new(
            dirty_bbox.x - 2.0,
            dirty_bbox.y - 2.0,
            dirty_bbox.w + 4.0,
            dirty_bbox.h + 4.0,
        );
        let keys: Vec<TileKey> = self
            .grid
            .keys_for_bbox(&padded_bbox)
            .into_iter()
            .filter(|key| self.grid.contains(*key))
            .collect();
        if keys.is_empty() {
            return Ok(keys);
        }
        self.invalidate_layer_stack_for_tiles(&keys, layer_id);

        if self
            .layer_split_cache
            .as_ref()
            .is_none_or(|c| c.layer_id != layer_id)
        {
            self.layer_split_cache = Some(LayerSplitCache {
                layer_id: layer_id.to_owned(),
                tiles: std::collections::HashMap::new(),
            });
        }

        let cached_keys: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|&k| self.cache.contains_key(k))
            .collect();
        let missing_split: Vec<TileKey> = cached_keys
            .iter()
            .copied()
            .filter(|k| {
                !self
                    .layer_split_cache
                    .as_ref()
                    .is_some_and(|c| c.tiles.contains_key(k))
            })
            .collect();

        let mut freshly_built: std::collections::HashSet<TileKey> =
            std::collections::HashSet::new();
        if !missing_split.is_empty() {
            let scene = self.prepare_scene_cached(state, state_version);
            self.ensure_layer_split_tiles_parallel(state, store, layer_id, &missing_split, &scene)?;
            freshly_built.extend(missing_split.iter().copied());
        }

        Self::ensure_selection_bitmaps_registered(state, store);
        let tile_side = self.grid.tile_size();
        let mut split_cache = std::mem::take(&mut self.layer_split_cache);
        let mut subrect_scratch = std::mem::take(&mut self.subrect_scratch);
        let mut result = Ok(());
        if let Some(cache) = split_cache.as_mut() {
            let single_obj = [obj];
            for &key in &cached_keys {
                let bounds = self.grid.bounds(key);
                let tile_x = bounds.x as i64;
                let tile_y = bounds.y as i64;
                let rx0 =
                    ((padded_bbox.x.floor() as i64) - tile_x).clamp(0, tile_side as i64) as u32;
                let ry0 =
                    ((padded_bbox.y.floor() as i64) - tile_y).clamp(0, tile_side as i64) as u32;
                let rx1 = (((padded_bbox.x + padded_bbox.w).ceil() as i64) - tile_x)
                    .clamp(0, tile_side as i64) as u32;
                let ry1 = (((padded_bbox.y + padded_bbox.h).ceil() as i64) - tile_y)
                    .clamp(0, tile_side as i64) as u32;
                if rx1 <= rx0 || ry1 <= ry0 {
                    continue;
                }
                let rw = rx1 - rx0;
                let rh = ry1 - ry0;

                let Some(split) = cache.tiles.get_mut(&key) else {
                    continue;
                };
                if !freshly_built.contains(&key) {
                    let mut track = ObjectTrack::default();
                    if let Err(err) = self.render_layer_objects_with(
                        state,
                        store,
                        layer,
                        Some(&single_obj),
                        None,
                        &mut split.active,
                        &mut track,
                        &self.bitmaps,
                    ) {
                        result = Err(err);
                        break;
                    }
                    split.active_bounds =
                        Self::union_subrect(split.active_bounds, rx0, ry0, rw, rh);
                }
                Self::composite_split_subrect(
                    split,
                    rx0,
                    ry0,
                    rw,
                    rh,
                    tile_side,
                    &mut subrect_scratch,
                );
                if let Some(tile) = self.cache.get_mut(key) {
                    tile.patch_rect_f32(rx0, ry0, rw, rh, &subrect_scratch);
                }
            }
        }
        self.subrect_scratch = subrect_scratch;
        self.layer_split_cache = split_cache;
        result?;

        Ok(keys)
    }
    /// 交互预览橡皮擦尾段增量擦除（基于 `LayerSplitCache`）：
    /// 复用每瓦片的 `(below, active, above)` 缓冲，仅对 `active` 执行尾段 `erase_stamp` 并重合成紧致子矩形，
    /// 零瓦片淘汰且与冷渲染逐字节一致。
    #[allow(clippy::too_many_arguments)]
    pub fn stamp_preview_erase_tail_split_subrect(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        tail_points: &[crate::brush::StrokePoint],
        size: f64,
        hardness: f64,
        opacity: f64,
        cursor: &mut crate::geometry::StrokeCursor,
        is_first_segment: bool,
        state_version: u64,
    ) -> Result<(Option<Bbox>, Vec<TileKey>)> {
        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        let brush_radius = size.max(1.0) / 2.0;
        let erase_hardness = hardness.clamp(0.0, 1.0);
        let strength = opacity.clamp(0.0, 1.0);
        let samples: Vec<(f64, f64, f64)> = tail_points
            .iter()
            .map(|p| (p.x, p.y, strength * p.pressure.clamp(0.0, 1.0)))
            .collect();
        let stamps = crate::geometry::dashed_line_from_tail(&samples, None, cursor);
        if stamps.is_empty() {
            return Ok((None, Vec::new()));
        }
        let margin = brush_radius + 2.0;
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for &(x, y, _) in &stamps {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        let stamps_bbox = Bbox::new(
            min_x - margin,
            min_y - margin,
            (max_x - min_x) + margin * 2.0,
            (max_y - min_y) + margin * 2.0,
        );
        let keys: Vec<TileKey> = self
            .grid
            .keys_for_bbox(&stamps_bbox)
            .into_iter()
            .filter(|key| self.grid.contains(*key))
            .collect();
        self.object_drag_split_cache = None;
        self.invalidate_layer_stack_for_tiles(&keys, layer_id);

        if self
            .layer_split_cache
            .as_ref()
            .is_none_or(|c| c.layer_id != layer_id)
        {
            self.layer_split_cache = Some(LayerSplitCache {
                layer_id: layer_id.to_owned(),
                tiles: std::collections::HashMap::new(),
            });
        }

        let missing_split: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|k| {
                !self
                    .layer_split_cache
                    .as_ref()
                    .is_some_and(|c| c.tiles.contains_key(k))
            })
            .collect();
        let uncached: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|&k| !self.cache.contains_key(k))
            .collect();

        if !missing_split.is_empty() || !uncached.is_empty() {
            let scene = self.prepare_scene_cached(state, state_version);
            for key in uncached {
                let _ = self.render_tile_ref_with_scene(state, store, key, Some(&scene))?;
            }
            self.ensure_layer_split_tiles_parallel(state, store, layer_id, &missing_split, &scene)?;
        }

        Self::ensure_selection_bitmaps_registered(state, store);
        let sel_clip = Self::active_selection_clip_for_layer(state, layer_id);
        let tile_side = self.grid.tile_size();
        for &key in &keys {
            let bounds = self.grid.bounds(key);
            let tile_x = bounds.x as i64;
            let tile_y = bounds.y as i64;
            let rx0 = ((stamps_bbox.x.floor() as i64) - tile_x).clamp(0, tile_side as i64) as u32;
            let ry0 = ((stamps_bbox.y.floor() as i64) - tile_y).clamp(0, tile_side as i64) as u32;
            let rx1 = (((stamps_bbox.x + stamps_bbox.w).ceil() as i64) - tile_x)
                .clamp(0, tile_side as i64) as u32;
            let ry1 = (((stamps_bbox.y + stamps_bbox.h).ceil() as i64) - tile_y)
                .clamp(0, tile_side as i64) as u32;
            if rx1 <= rx0 || ry1 <= ry0 {
                continue;
            }
            let rw = rx1 - rx0;
            let rh = ry1 - ry0;

            let Some(split) = self
                .layer_split_cache
                .as_mut()
                .and_then(|c| c.tiles.get_mut(&key))
            else {
                continue;
            };
            if is_first_segment {
                crate::brush::reset_dab_cache_stroke();
            }
            for &(sx, sy, st) in &stamps {
                if let Some(ref clip) = sel_clip {
                    crate::brush::erase_stamp_clipped(
                        &mut split.active,
                        sx,
                        sy,
                        brush_radius,
                        erase_hardness,
                        st,
                        &|x, y| clip.coverage(x, y),
                    );
                } else {
                    crate::brush::erase_stamp(
                        &mut split.active,
                        sx,
                        sy,
                        brush_radius,
                        erase_hardness,
                        st,
                    );
                }
            }
            Self::composite_split_subrect(
                split,
                rx0,
                ry0,
                rw,
                rh,
                tile_side,
                &mut self.subrect_scratch,
            );
            if let Some(tile) = self.cache.get_mut(key) {
                tile.patch_rect_f32(rx0, ry0, rw, rh, &self.subrect_scratch);
            }
        }

        Ok((Some(stamps_bbox), keys))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_object_drag_split_tile(
        &self,
        state: &DocumentState,
        store: &dyn BlobStore,
        key: TileKey,
        layer_id: &str,
        before_objects: &[&yanshi_core::Object],
        scene: &PreparedScene<'_>,
    ) -> Result<LayerSplitTile> {
        let bounds = self.grid.bounds(key);
        let tile_x = bounds.x as i64;
        let tile_y = bounds.y as i64;
        let tile_side = self.grid.tile_size();
        let background = self
            .options
            .background
            .or_else(|| parse_background(&state.background));
        let bg_linear = background
            .filter(|c| c[3] > 0)
            .map(u8x4_to_linear_premul)
            .unwrap_or([0.0; 4]);

        let mut below = Buffer::new(tile_x, tile_y, tile_side, tile_side);
        if bg_linear != [0.0; 4] {
            for px in below.pixels_mut().chunks_exact_mut(4) {
                px.copy_from_slice(&bg_linear);
            }
        }

        let visible_layers: Vec<&yanshi_core::Layer> = scene
            .alive_layers
            .iter()
            .copied()
            .filter(|layer| {
                if let Some(only) = self.only_layer.as_deref() {
                    layer.id == only
                } else {
                    layer.id == layer_id
                        || effective_layer_factors(state, layer).0
                        || self.options.include_hidden_layers
                }
            })
            .collect();
        let active_idx = visible_layers
            .iter()
            .position(|l| l.id == layer_id)
            .unwrap_or(0);

        let mut scratch_layer = Buffer::new(tile_x, tile_y, tile_side, tile_side);
        let mut active = Buffer::new(tile_x, tile_y, tile_side, tile_side);
        let mut active_mask: Option<Buffer> = None;
        let mut active_blend = BlendMode::Normal;
        let mut active_opacity = 1.0f32;
        let mut active_visible = true;
        let mut active_clipping_mask = false;
        let mut above: Vec<(Buffer, BlendMode, f32, bool)> = Vec::new();

        for (idx, &layer) in visible_layers.iter().enumerate() {
            let blend = BlendMode::from_name(&layer.blend_mode);
            let opacity = effective_layer_factors(state, layer).1 as f32;
            if idx < active_idx {
                if scene.layer_is_empty(layer.id.as_str()) {
                    continue;
                }
                scratch_layer.pixels_mut().fill(0.0);
                let mut track = ObjectTrack::default();
                self.render_layer_objects_with(
                    state,
                    store,
                    layer,
                    scene.layer_objects_opt(layer.id.as_str()),
                    scene.layer_spatial(layer.id.as_str()),
                    &mut scratch_layer,
                    &mut track,
                    &self.bitmaps,
                )?;
                if layer.mask_id.is_some() {
                    apply_layer_mask_warn(
                        state,
                        layer,
                        &mut scratch_layer,
                        &mut track.unsupported,
                        store,
                        &self.masks,
                    );
                }
                if layer.clipping_mask {
                    crate::simd::multiply_alpha_row(scratch_layer.pixels_mut(), below.pixels());
                }
                crate::simd::composite_blend_row(
                    below.pixels_mut(),
                    scratch_layer.pixels(),
                    opacity,
                    blend,
                );
            } else if idx == active_idx {
                active_blend = blend;
                active_opacity = opacity;
                active_visible = if self.only_layer.is_some() {
                    true
                } else {
                    effective_layer_factors(state, layer).0 || self.options.include_hidden_layers
                };
                active_clipping_mask = layer.clipping_mask;
                active_mask = self.build_active_mask_subrect(
                    state, store, layer, tile_x, tile_y, tile_side, tile_side,
                );
                if !before_objects.is_empty() {
                    let mut track = ObjectTrack::default();
                    self.render_layer_objects_with(
                        state,
                        store,
                        layer,
                        Some(before_objects),
                        None,
                        &mut active,
                        &mut track,
                        &self.bitmaps,
                    )?;
                }
            } else {
                if scene.layer_is_empty(layer.id.as_str()) {
                    continue;
                }
                let mut ab_buf = Buffer::new(tile_x, tile_y, tile_side, tile_side);
                let mut track = ObjectTrack::default();
                self.render_layer_objects_with(
                    state,
                    store,
                    layer,
                    scene.layer_objects_opt(layer.id.as_str()),
                    scene.layer_spatial(layer.id.as_str()),
                    &mut ab_buf,
                    &mut track,
                    &self.bitmaps,
                )?;
                if layer.mask_id.is_some() {
                    apply_layer_mask_warn(
                        state,
                        layer,
                        &mut ab_buf,
                        &mut track.unsupported,
                        store,
                        &self.masks,
                    );
                }
                above.push((ab_buf, blend, opacity, layer.clipping_mask));
            }
        }

        Ok(LayerSplitTile {
            below,
            active,
            active_mask,
            active_blend,
            active_opacity,
            active_visible,
            active_clipping_mask,
            active_bounds: None,
            above,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn composite_split_subrect_with_active(
        split: &LayerSplitTile,
        active_subrect_px: &[f32],
        rx0: u32,
        ry0: u32,
        rw: u32,
        rh: u32,
        tile_side: u32,
        scratch: &mut Vec<f32>,
    ) {
        let row_len = (rw as usize) * 4;
        let total = row_len * (rh as usize);
        scratch.resize(total, 0.0);
        let tile_stride = (tile_side as usize) * 4;
        let rx_off = (rx0 as usize) * 4;
        let below_px = split.below.pixels();
        let any_mod = (split.active_visible
            && (split.active_clipping_mask || split.active_mask.is_some()))
            || split.above.iter().any(|&(_, _, _, c)| c);
        let mut clip_row = if any_mod {
            vec![0.0f32; row_len]
        } else {
            Vec::new()
        };
        for row in 0..rh as usize {
            let src_base = (ry0 as usize + row) * tile_stride + rx_off;
            let dst_base = row * row_len;
            let dst_row = &mut scratch[dst_base..dst_base + row_len];
            dst_row.copy_from_slice(&below_px[src_base..src_base + row_len]);
            if split.active_visible {
                let src_row = &active_subrect_px[dst_base..dst_base + row_len];
                if split.active_mask.is_some() || split.active_clipping_mask {
                    clip_row.copy_from_slice(src_row);
                    if let Some(ref mask_buf) = split.active_mask {
                        let mask_row = &mask_buf.pixels()[src_base..src_base + row_len];
                        crate::simd::multiply_alpha_row(&mut clip_row, mask_row);
                    }
                    if split.active_clipping_mask {
                        crate::simd::multiply_alpha_row(&mut clip_row, dst_row);
                    }
                    crate::simd::composite_blend_row(
                        dst_row,
                        &clip_row,
                        split.active_opacity,
                        split.active_blend,
                    );
                } else {
                    crate::simd::composite_blend_row(
                        dst_row,
                        src_row,
                        split.active_opacity,
                        split.active_blend,
                    );
                }
            }
            for (ab_buf, ab_blend, ab_opacity, ab_clip) in &split.above {
                let ab_row = &ab_buf.pixels()[src_base..src_base + row_len];
                if *ab_clip {
                    clip_row.copy_from_slice(ab_row);
                    crate::simd::multiply_alpha_row(&mut clip_row, dst_row);
                    crate::simd::composite_blend_row(dst_row, &clip_row, *ab_opacity, *ab_blend);
                } else {
                    crate::simd::composite_blend_row(dst_row, ab_row, *ab_opacity, *ab_blend);
                }
            }
        }
    }

    #[inline]
    pub(super) fn object_drag_tail_eligible(obj: &yanshi_core::Object) -> bool {
        if obj.style.is_some() {
            return false;
        }
        let feather = obj
            .data
            .get("geometry")
            .and_then(|g| g.get("feather"))
            .or_else(|| obj.data.get("feather"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        if feather > 0.0 {
            return false;
        }
        if obj.object_type == yanshi_core::ObjectType::Stroke
            && crate::brush::StrokeAppearance::from_data_if_active(&obj.data)
                .is_some_and(|a| a.paint.mixing > 0.0)
        {
            return false;
        }
        true
    }

    /// 交互拖拽/变换单个对象（`Move` / `Transform` 及对应 `Revert` / `Reapply`）的原地零驱逐重合成：
    /// 复用每瓦片的 `(below, active_before_obj, above)` 缓冲，仅在紧致脏矩形子缓冲上重绘目标对象及其上方
    /// 少量同层尾部对象并重合成回写瓦片；若不满足条件则返回 `Ok(false)` 由调用方回退常规失效路径。
    #[allow(clippy::too_many_arguments)]
    pub fn recomposite_cached_tiles_for_object_drag(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        object_id: &str,
        dirty_bbox: Bbox,
        prev_version: u64,
        state_version: u64,
    ) -> Result<bool> {
        if let Some(only) = self.only_layer.as_deref() {
            if only != layer_id {
                return Ok(false);
            }
        }
        Self::ensure_selection_bitmaps_registered(state, store);
        let Some(target_layer) = state.layers.get(layer_id) else {
            return Ok(false);
        };
        if target_layer.is_deleted()
            || !matches!(
                target_layer.layer_type,
                yanshi_core::LayerType::Raster | yanshi_core::LayerType::Vector
            )
            || target_layer.style.is_some()
            || target_layer.transform != yanshi_core::Transform::IDENTITY
        {
            return Ok(false);
        }
        let Some(target_obj) = state.objects.get(object_id) else {
            return Ok(false);
        };
        if target_obj.layer_id != layer_id
            || !matches!(
                target_obj.object_type,
                yanshi_core::ObjectType::Stroke
                    | yanshi_core::ObjectType::Shape
                    | yanshi_core::ObjectType::Path
                    | yanshi_core::ObjectType::Text
                    | yanshi_core::ObjectType::RasterPatch
            )
            || !Self::object_drag_tail_eligible(target_obj)
        {
            return Ok(false);
        }

        let alive_layers = state.alive_layers();
        if self.other_visible_layers_have_style_or_transform(state, &alive_layers, layer_id) {
            return Ok(false);
        }
        let (global_padding, has_local_padding, active_blocked, _active_max_z, any_other_blocked) =
            self.query_incremental_eligibility(state, &alive_layers, layer_id, prev_version);
        if global_padding != 0 || has_local_padding || active_blocked || any_other_blocked {
            return Ok(false);
        }

        let padded_bbox = Bbox::new(
            dirty_bbox.x - 2.0,
            dirty_bbox.y - 2.0,
            dirty_bbox.w + 4.0,
            dirty_bbox.h + 4.0,
        );
        let keys: Vec<TileKey> = self
            .grid
            .keys_for_bbox(&padded_bbox)
            .into_iter()
            .filter(|key| self.grid.contains(*key))
            .collect();
        let cached_keys: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|&k| self.cache.contains_key(k))
            .collect();
        if cached_keys.is_empty() {
            self.invalidate_layer_split_for_tiles(&keys);
            self.invalidate_layer_stack_for_tiles(&keys, layer_id);
            self.advance_incremental_eligibility_version(prev_version, state_version);
            return Ok(true);
        }

        let cache_matches = self
            .object_drag_split_cache
            .as_ref()
            .is_some_and(|c| c.layer_id == layer_id && c.object_id == object_id);
        let missing_tiles: Vec<TileKey> = if cache_matches {
            cached_keys
                .iter()
                .copied()
                .filter(|k| {
                    !self
                        .object_drag_split_cache
                        .as_ref()
                        .is_some_and(|c| c.tiles.contains_key(k))
                })
                .collect()
        } else {
            cached_keys.clone()
        };

        if !cache_matches || !missing_tiles.is_empty() {
            let scene = self.prepare_scene_cached(state, state_version);
            let order = scene.layer_objects_or_collect(state, layer_id);
            let (before, tail, include_target_first) = if target_obj.deleted_by.is_some() {
                let pos = order
                    .iter()
                    .position(|o| {
                        (o.z_index, o.seq, o.id.as_str())
                            > (target_obj.z_index, target_obj.seq, target_obj.id.as_str())
                    })
                    .unwrap_or(order.len());
                (&order[..pos], &order[pos..], true)
            } else {
                let Some(pos) = order.iter().position(|o| o.id == object_id) else {
                    return Ok(false);
                };
                (&order[..pos], &order[pos..], false)
            };
            let total_tail = tail.len() + usize::from(include_target_first);
            if total_tail > MAX_OBJECT_DRAG_TAIL
                || tail.iter().any(|o| !Self::object_drag_tail_eligible(o))
            {
                return Ok(false);
            }
            if !cache_matches {
                let mut tail_ids = Vec::with_capacity(total_tail);
                if include_target_first {
                    tail_ids.push(object_id.to_owned());
                }
                for o in tail {
                    tail_ids.push(o.id.clone());
                }
                self.object_drag_split_cache = Some(ObjectDragSplitCache {
                    layer_id: layer_id.to_owned(),
                    object_id: object_id.to_owned(),
                    tail_ids,
                    tiles: std::collections::HashMap::new(),
                });
            }
            if missing_tiles.len() <= 1 {
                for key in missing_tiles {
                    let split_tile = self.build_object_drag_split_tile(
                        state, store, key, layer_id, before, &scene,
                    )?;
                    if let Some(cache) = self.object_drag_split_cache.as_mut() {
                        if cache.tiles.len() >= MAX_LAYER_SPLIT_TILES {
                            cache.tiles.clear();
                        }
                        cache.tiles.insert(key, split_tile);
                    }
                }
            } else {
                let mut built: Vec<(TileKey, Option<Result<LayerSplitTile>>)> =
                    missing_tiles.iter().copied().map(|k| (k, None)).collect();
                let this = &*self;
                let scene_ref = &scene;
                parallel_impl::parallel_for_chunks_mut(&mut built, self.max_workers, |chunk| {
                    for slot in chunk.iter_mut() {
                        slot.1 = Some(this.build_object_drag_split_tile(
                            state, store, slot.0, layer_id, before, scene_ref,
                        ));
                    }
                });
                for (key, res) in built {
                    let split_tile = res.expect("populated")?;
                    if let Some(cache) = self.object_drag_split_cache.as_mut() {
                        if cache.tiles.len() >= MAX_LAYER_SPLIT_TILES {
                            cache.tiles.clear();
                        }
                        cache.tiles.insert(key, split_tile);
                    }
                }
            }
        }

        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        let all_drag_keys = self.grid.keys_for_bbox(&dirty_bbox);
        self.invalidate_layer_split_for_tiles(&all_drag_keys);
        self.invalidate_layer_stack_for_tiles(&all_drag_keys, layer_id);

        let tile_side = self.grid.tile_size();
        let drag_cache = std::mem::take(&mut self.object_drag_split_cache);
        let mut subrect_scratch = std::mem::take(&mut self.subrect_scratch);
        let mut result = Ok(true);

        if let Some(cache) = drag_cache.as_ref() {
            let mut tail_objs: Vec<&yanshi_core::Object> = Vec::with_capacity(cache.tail_ids.len());
            for id in &cache.tail_ids {
                if let Some(obj) = state.objects.get(id) {
                    if obj.deleted_by.is_none() {
                        tail_objs.push(obj);
                    }
                }
            }
            let tile_stride = (tile_side as usize) * 4;
            if cached_keys.len() <= 1 {
                for &key in &cached_keys {
                    let bounds = self.grid.bounds(key);
                    let tile_x = bounds.x as i64;
                    let tile_y = bounds.y as i64;
                    let rx0 =
                        ((padded_bbox.x.floor() as i64) - tile_x).clamp(0, tile_side as i64) as u32;
                    let ry0 =
                        ((padded_bbox.y.floor() as i64) - tile_y).clamp(0, tile_side as i64) as u32;
                    let rx1 = (((padded_bbox.x + padded_bbox.w).ceil() as i64) - tile_x)
                        .clamp(0, tile_side as i64) as u32;
                    let ry1 = (((padded_bbox.y + padded_bbox.h).ceil() as i64) - tile_y)
                        .clamp(0, tile_side as i64) as u32;
                    if rx1 <= rx0 || ry1 <= ry0 {
                        continue;
                    }
                    let rw = rx1 - rx0;
                    let rh = ry1 - ry0;

                    let Some(split) = cache.tiles.get(&key) else {
                        continue;
                    };
                    let mut tmp_active =
                        Buffer::new(tile_x + rx0 as i64, tile_y + ry0 as i64, rw, rh);
                    let row_len = (rw as usize) * 4;
                    let rx_off = (rx0 as usize) * 4;
                    let active_px = split.active.pixels();
                    let tmp_px = tmp_active.pixels_mut();
                    for row in 0..rh as usize {
                        let src_base = (ry0 as usize + row) * tile_stride + rx_off;
                        let dst_base = row * row_len;
                        tmp_px[dst_base..dst_base + row_len]
                            .copy_from_slice(&active_px[src_base..src_base + row_len]);
                    }

                    let mut track = ObjectTrack::default();
                    if let Err(err) = self.render_layer_objects_with(
                        state,
                        store,
                        target_layer,
                        Some(&tail_objs),
                        None,
                        &mut tmp_active,
                        &mut track,
                        &self.bitmaps,
                    ) {
                        result = Err(err);
                        break;
                    }
                    Self::composite_split_subrect_with_active(
                        split,
                        tmp_active.pixels(),
                        rx0,
                        ry0,
                        rw,
                        rh,
                        tile_side,
                        &mut subrect_scratch,
                    );
                    if let Some(tile) = self.cache.get_mut(key) {
                        tile.patch_rect_f32(rx0, ry0, rw, rh, &subrect_scratch);
                    }
                }
            } else {
                let mut jobs: Vec<_> = Vec::with_capacity(cached_keys.len());
                for &key in &cached_keys {
                    let bounds = self.grid.bounds(key);
                    let tile_x = bounds.x as i64;
                    let tile_y = bounds.y as i64;
                    let rx0 =
                        ((padded_bbox.x.floor() as i64) - tile_x).clamp(0, tile_side as i64) as u32;
                    let ry0 =
                        ((padded_bbox.y.floor() as i64) - tile_y).clamp(0, tile_side as i64) as u32;
                    let rx1 = (((padded_bbox.x + padded_bbox.w).ceil() as i64) - tile_x)
                        .clamp(0, tile_side as i64) as u32;
                    let ry1 = (((padded_bbox.y + padded_bbox.h).ceil() as i64) - tile_y)
                        .clamp(0, tile_side as i64) as u32;
                    if rx1 <= rx0 || ry1 <= ry0 || !cache.tiles.contains_key(&key) {
                        continue;
                    }
                    jobs.push((key, rx0, ry0, rx1 - rx0, ry1 - ry0, None));
                }
                let this: &Self = self;
                parallel_impl::parallel_for_chunks_mut(&mut jobs, self.max_workers, |chunk| {
                    for (key, rx0, ry0, rw, rh, out) in chunk.iter_mut() {
                        let Some(split) = cache.tiles.get(key) else {
                            continue;
                        };
                        let bounds = this.grid.bounds(*key);
                        let mut tmp_active = Buffer::new(
                            bounds.x as i64 + *rx0 as i64,
                            bounds.y as i64 + *ry0 as i64,
                            *rw,
                            *rh,
                        );
                        let row_len = (*rw as usize) * 4;
                        let rx_off = (*rx0 as usize) * 4;
                        let active_px = split.active.pixels();
                        let tmp_px = tmp_active.pixels_mut();
                        for row in 0..(*rh as usize) {
                            let src_base = (*ry0 as usize + row) * tile_stride + rx_off;
                            let dst_base = row * row_len;
                            tmp_px[dst_base..dst_base + row_len]
                                .copy_from_slice(&active_px[src_base..src_base + row_len]);
                        }
                        let mut track = ObjectTrack::default();
                        if let Err(err) = this.render_layer_objects_with(
                            state,
                            store,
                            target_layer,
                            Some(&tail_objs),
                            None,
                            &mut tmp_active,
                            &mut track,
                            &this.bitmaps,
                        ) {
                            *out = Some(Err(err));
                            continue;
                        }
                        let mut local_scratch: Vec<f32> = Vec::new();
                        Self::composite_split_subrect_with_active(
                            split,
                            tmp_active.pixels(),
                            *rx0,
                            *ry0,
                            *rw,
                            *rh,
                            tile_side,
                            &mut local_scratch,
                        );
                        *out = Some(Ok(local_scratch));
                    }
                });
                let mut patches: std::collections::HashMap<
                    TileKey,
                    (u32, u32, u32, u32, Vec<f32>),
                > = std::collections::HashMap::with_capacity(jobs.len());
                for (key, rx0, ry0, rw, rh, out) in jobs {
                    match out {
                        Some(Ok(buf)) => {
                            patches.insert(key, (rx0, ry0, rw, rh, buf));
                        }
                        Some(Err(err)) => {
                            result = Err(err);
                            break;
                        }
                        None => {}
                    }
                }
                if result.is_ok() && !patches.is_empty() {
                    let key_set: std::collections::HashSet<TileKey> =
                        patches.keys().copied().collect();
                    let max_workers = self.max_workers;
                    let mut tile_refs = self.cache.tiles_mut_for_keys(&key_set);
                    parallel_impl::parallel_for_chunks_mut(&mut tile_refs, max_workers, |chunk| {
                        for (key, tile) in chunk.iter_mut() {
                            if let Some((rx0, ry0, rw, rh, buf)) = patches.get(key) {
                                tile.patch_rect_f32(*rx0, *ry0, *rw, *rh, buf);
                            }
                        }
                    });
                }
            }
        }
        self.subrect_scratch = subrect_scratch;
        self.object_drag_split_cache = drag_cache;
        let ok = result?;
        if ok {
            self.advance_incremental_eligibility_version(prev_version, state_version);
        }
        Ok(ok)
    }
}
