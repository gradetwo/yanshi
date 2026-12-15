//! `Renderer` 增量盖章、分层拆分与对象拖拽局部重合成路径（由 `render.rs` 拆分）。

use super::*;

impl Renderer {
    /// 把一笔笔迹**增量盖章**到已缓存的 tile 上（13.3 本地乐观渲染的关键路径）。
    pub fn stamp_into_tiles(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        brush: &crate::brush::BrushSpec,
        geometry: &crate::brush::StrokeGeometry,
    ) -> Result<Vec<TileKey>> {
        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        let Some(bbox) = geometry_bbox(geometry, brush.size) else {
            return Ok(Vec::new());
        };
        self.stamp_samples_into_tiles(state, store, brush, geometry, bbox, None)
    }

    /// 增量盖章（跨帧连续采样）：`cursor` 保证逐段与一次性整段的 stamp 逐点相同。
    pub fn stamp_into_tiles_incremental(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        brush: &crate::brush::BrushSpec,
        geometry: &crate::brush::StrokeGeometry,
        cursor: &mut crate::geometry::StrokeCursor,
    ) -> Result<Vec<TileKey>> {
        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        let Some(bbox) = geometry_bbox(geometry, brush.size) else {
            return Ok(Vec::new());
        };
        self.stamp_samples_into_tiles(state, store, brush, geometry, bbox, Some(cursor))
    }

    pub(super) fn stamp_samples_into_tiles(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        brush: &crate::brush::BrushSpec,
        geometry: &crate::brush::StrokeGeometry,
        bbox: Bbox,
        cursor: Option<&mut crate::geometry::StrokeCursor>,
    ) -> Result<Vec<TileKey>> {
        let samples: Vec<(f64, f64, f64)> = geometry
            .points
            .iter()
            .map(|point| (point.x, point.y, point.pressure))
            .collect();
        let spacing = brush.spacing_pixels();
        let (stamps, base_index) = match cursor {
            Some(cursor) => {
                let stamps = crate::geometry::dashed_line_from(&samples, brush.dash, cursor);
                let base = cursor.stamp_index.saturating_sub(stamps.len() as u64);
                (stamps, base)
            }
            None => (
                crate::geometry::dashed_line(&samples, spacing, brush.dash),
                0,
            ),
        };
        if stamps.is_empty() {
            return Ok(Vec::new());
        }
        let keys: Vec<TileKey> = self
            .grid
            .keys_for_bbox(&bbox)
            .into_iter()
            .filter(|key| self.grid.contains(*key))
            .collect();
        for key in &keys {
            if self.cache.get(*key).is_none() {
                self.render_tile(state, store, *key)?;
            }
            let Some(tile) = self.cache.get(*key).cloned() else {
                continue;
            };
            let bounds = self.grid.bounds(*key);
            let mut buffer = Buffer::new(
                bounds.x as i64,
                bounds.y as i64,
                bounds.w.max(1.0) as u32,
                bounds.h.max(1.0) as u32,
            );
            let rgba = tile.to_rgba8(None);
            let side = ((rgba.len() / 4) as f64).sqrt().round() as u32;
            buffer.blit_rgba8(0, 0, side, side, &rgba, 1.0);
            crate::brush::stamp_samples_from(&mut buffer, brush, &stamps, base_index);
            self.cache
                .insert(tile_from_buffer(&buffer, &self.grid, *key));
        }
        Ok(keys)
    }

    /// 拍下单个瓦片键的缓存快照（命中则连同 `rgba8_cache` 一并克隆，未命中返回 `None`）。
    pub fn snapshot_single_tile(&mut self, key: TileKey) -> Option<Tile> {
        self.cache.peek(key).map(Tile::clone_with_rgba8_cache)
    }

    /// 批量拍下指定瓦片键的缓存快照，用于单笔撤销/重做零淘汰恢复。
    pub fn snapshot_cached_tiles(&mut self, keys: &[TileKey]) -> Vec<(TileKey, Option<Tile>)> {
        keys.iter()
            .copied()
            .map(|k| (k, self.cache.peek(k).map(Tile::clone_with_rgba8_cache)))
            .collect()
    }

    /// 原地恢复撤销/重做瓦片快照（`Some` 直接写回缓存，`None` 移出缓存）并精准失效受影响瓦片的派生分片缓存。
    pub fn restore_tile_snapshot(&mut self, tiles: Vec<(TileKey, Option<Tile>)>) {
        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        self.object_drag_split_cache = None;
        let keys: Vec<TileKey> = tiles.iter().map(|(k, _)| *k).collect();
        self.invalidate_layer_split_for_tiles(&keys);
        self.invalidate_layer_stack_tiles(&keys);
        for (key, maybe_tile) in tiles {
            match maybe_tile {
                Some(tile) => self.cache.insert(tile),
                None => {
                    let _ = self.cache.remove(key);
                }
            }
        }
    }

    /// 清空交互预览期间持有的全精度 f32 瓦片工作集（落笔提交、取消预览或文档结构变更时调用）。
    pub fn clear_preview_f32_tiles(&mut self) {
        self.preview_f32_tiles.clear();
    }

    /// 清空多图层分层增量缓存（切换图层、取消预览或非增量修改时调用）。
    pub fn clear_layer_split_cache(&mut self) {
        self.layer_split_cache = None;
        self.object_drag_split_cache = None;
        self.layer_stack_split_cache = None;
    }

    /// 精准失效 `layer_split_cache` 中受 `keys` 影响的瓦片（保留未受影响瓦片继续命中）。
    pub(super) fn invalidate_layer_split_for_tiles(&mut self, keys: &[TileKey]) {
        if let Some(split) = self.layer_split_cache.as_mut() {
            for k in keys {
                split.tiles.remove(k);
            }
        }
    }

    /// 精准失效 `layer_stack_split_cache` 中受 `keys` 影响的单个图层 `layer_id` 缓冲
    /// （保留同瓦片其它图层及所有未受影响瓦片的整栈缓存）。
    pub(super) fn invalidate_layer_stack_for_tiles(&mut self, keys: &[TileKey], layer_id: &str) {
        if let Some(stack) = self.layer_stack_split_cache.as_mut() {
            for k in keys {
                if let Some(tile_entry) = stack.tiles.get_mut(k) {
                    tile_entry.layers.remove(layer_id);
                }
            }
        }
    }

    /// 精准失效 `layer_stack_split_cache` 中受 `keys` 影响的整块瓦片条目
    /// （保留所有未受影响瓦片的整栈缓存）。
    pub(super) fn invalidate_layer_stack_tiles(&mut self, keys: &[TileKey]) {
        if let Some(stack) = self.layer_stack_split_cache.as_mut() {
            for k in keys {
                stack.tiles.remove(k);
            }
        }
    }

    /// 判定在 `layer_id` 上以 `z_index` 叠加普通笔触时的增量盖章模式：
    /// 顶层不透明 Normal 栅格层返回 [`IncrementalStampMode::TopDirect`]，
    /// 其余符合条件的中间/底层、半透明层或混合模式层返回 [`IncrementalStampMode::LayerSplit`]。
    pub fn incremental_stamp_mode(
        &self,
        state: &DocumentState,
        layer_id: &str,
        z_index: i64,
        state_version: u64,
    ) -> IncrementalStampMode {
        self.incremental_stamp_mode_for_brush(state, layer_id, z_index, state_version, true)
    }

    /// 判定在给定 `layer_id`、`z_index` 及笔刷是否为 `BlendMode::Normal` 时可用的增量盖章模式：
    /// 确保文档中所有存活位图选区已向选区遮罩表注册（供增量/分片/拖拽路径与冷渲染共用）。
    pub(super) fn ensure_selection_bitmaps_registered(
        state: &DocumentState,
        store: &dyn BlobStore,
    ) {
        if state.selections.is_empty() {
            return;
        }
        let shapes: Vec<&serde_json::Value> = state
            .selections
            .values()
            .filter(|s| !s.is_deleted())
            .filter(|s| s.shape.get("kind").and_then(serde_json::Value::as_str) == Some("bitmap"))
            .map(|s| &s.shape)
            .collect();
        if !shapes.is_empty() {
            let _ = crate::selection::ensure_bitmap_masks_registered(&shapes, &|h| {
                h.parse::<yanshi_core::BlobHash>()
                    .ok()
                    .and_then(|hash| store.get(&hash).ok())
            });
        }
    }

    /// 返回当前作用于 `layer_id` 的全部存活选区集合（供交互预览笔触/擦除实时裁剪）。
    pub(super) fn active_selection_clip_for_layer(
        state: &DocumentState,
        layer_id: &str,
    ) -> Option<crate::selection::SelectionSet> {
        if state.selections.is_empty() {
            return None;
        }
        let sels = layer_selections(state, layer_id);
        if sels.is_empty() {
            return None;
        }
        let mut clip = crate::selection::SelectionSet::new();
        for (_, shape) in sels {
            clip.push(shape);
        }
        Some(clip)
    }

    /// 非 `Normal` 笔刷跳过 `TopDirect`，自动降级为独立的 `LayerSplit` 缓冲以保证与冷渲染逐位一致。
    pub fn incremental_stamp_mode_for_brush(
        &self,
        state: &DocumentState,
        layer_id: &str,
        z_index: i64,
        state_version: u64,
        brush_is_normal: bool,
    ) -> IncrementalStampMode {
        if let Some(only) = self.only_layer.as_deref() {
            if only != layer_id {
                return IncrementalStampMode::None;
            }
        }
        let has_layer_sel = state
            .selections
            .values()
            .any(|s| !s.is_deleted() && s.linked_layer.as_deref().is_none_or(|ll| ll == layer_id));
        let alive_layers = state.alive_layers();
        let visible_layers: Vec<&yanshi_core::Layer> = alive_layers
            .iter()
            .copied()
            .filter(|layer| {
                if let Some(only) = self.only_layer.as_deref() {
                    layer.id == only
                } else {
                    effective_layer_factors(state, layer).0 || self.options.include_hidden_layers
                }
            })
            .collect();
        let Some(active_idx) = visible_layers.iter().position(|l| l.id == layer_id) else {
            return IncrementalStampMode::None;
        };
        let active = visible_layers[active_idx];
        if !matches!(
            active.layer_type,
            yanshi_core::LayerType::Raster | yanshi_core::LayerType::Vector
        ) || active.style.is_some()
            || active.transform != yanshi_core::Transform::IDENTITY
        {
            return IncrementalStampMode::None;
        }

        let active_eff_opacity = if self.only_layer.is_some() {
            active.opacity.clamp(0.0, 1.0)
        } else {
            effective_layer_factors(state, active).1
        };
        let is_top_direct = brush_is_normal
            && active.layer_type == yanshi_core::LayerType::Raster
            && !has_layer_sel
            && active.mask_id.is_none()
            && !active.clipping_mask
            && active_idx + 1 == visible_layers.len()
            && BlendMode::from_name(&active.blend_mode) == BlendMode::Normal
            && (active_eff_opacity - 1.0).abs() <= f64::EPSILON;

        if !is_top_direct {
            for &l in &visible_layers {
                if l.style.is_some() || l.transform != yanshi_core::Transform::IDENTITY {
                    return IncrementalStampMode::None;
                }
            }
        }

        // Ensure eligibility cache is populated for `state_version` (O(1) on hit).
        let (global_padding, has_local_padding, active_blocked, active_max_z, any_other_blocked) =
            self.query_incremental_eligibility(state, &alive_layers, layer_id, state_version);

        if global_padding != 0 || has_local_padding || active_blocked || active_max_z > z_index {
            return IncrementalStampMode::None;
        }
        if is_top_direct {
            IncrementalStampMode::TopDirect
        } else if !any_other_blocked {
            IncrementalStampMode::LayerSplit
        } else {
            IncrementalStampMode::None
        }
    }

    pub(super) fn query_incremental_eligibility(
        &self,
        state: &DocumentState,
        alive_layers: &[&yanshi_core::Layer],
        layer_id: &str,
        state_version: u64,
    ) -> (u32, bool, bool, i64, bool) {
        if state_version != 0 {
            if let Ok(guard) = self.incremental_elig_cache.read() {
                if let Some(cached) = guard.as_ref() {
                    if cached.state_version == state_version
                        && cached.only_layer == self.only_layer
                        && cached.include_hidden_layers == self.options.include_hidden_layers
                    {
                        let active_blocked = cached
                            .layer_has_blocking
                            .get(layer_id)
                            .copied()
                            .unwrap_or(false);
                        let active_max_z = cached
                            .layer_max_z
                            .get(layer_id)
                            .copied()
                            .unwrap_or(i64::MIN);
                        let any_other_blocked = cached.layer_has_blocking.values().any(|&b| b);
                        return (
                            cached.global_padding,
                            cached.has_local_padding,
                            active_blocked,
                            active_max_z,
                            any_other_blocked,
                        );
                    }
                }
            }
        }

        let mut global_padding = 0u32;
        for &l in alive_layers {
            if let Some(mask_id) = &l.mask_id {
                if let Some(mask) = state.masks.get(mask_id) {
                    if !mask.is_deleted() && mask.feather > 0.0 {
                        let radius = (mask.feather / 2.0).round().max(1.0) as u32;
                        global_padding = global_padding.max(radius + 1);
                    }
                }
            }
        }
        let mut has_local_padding = false;
        let mut layer_max_z: std::collections::HashMap<String, i64> =
            std::collections::HashMap::with_capacity(alive_layers.len());
        let mut layer_has_blocking: std::collections::HashMap<String, bool> =
            std::collections::HashMap::with_capacity(alive_layers.len());
        let null_value = Value::Null;
        for obj in state.objects.values() {
            if obj.deleted_by.is_some() {
                continue;
            }
            let entry_z = layer_max_z.entry(obj.layer_id.clone()).or_insert(i64::MIN);
            if obj.z_index > *entry_z {
                *entry_z = obj.z_index;
            }
            let (pad, is_blocking, local_pad) = Self::classify_object_padding(
                obj,
                (state.width as f64, state.height as f64),
                &null_value,
            );
            if is_blocking {
                *layer_has_blocking
                    .entry(obj.layer_id.clone())
                    .or_insert(false) = true;
            }
            if local_pad {
                has_local_padding = true;
            }
            global_padding = global_padding.max(pad);
        }

        let active_blocked = layer_has_blocking.get(layer_id).copied().unwrap_or(false);
        let active_max_z = layer_max_z.get(layer_id).copied().unwrap_or(i64::MIN);
        let any_other_blocked = layer_has_blocking.values().any(|&b| b);

        if state_version != 0 {
            if let Ok(mut guard) = self.incremental_elig_cache.write() {
                *guard = Some(IncrementalEligibilityCache {
                    state_version,
                    only_layer: self.only_layer.clone(),
                    include_hidden_layers: self.options.include_hidden_layers,
                    global_padding,
                    has_local_padding,
                    layer_max_z,
                    layer_has_blocking,
                });
            }
        }
        (
            global_padding,
            has_local_padding,
            active_blocked,
            active_max_z,
            any_other_blocked,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_active_mask_subrect(
        &self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer: &yanshi_core::Layer,
        origin_x: i64,
        origin_y: i64,
        width: u32,
        height: u32,
    ) -> Option<Buffer> {
        let mask_id = layer.mask_id.as_deref()?;
        let mask = state.masks.get(mask_id)?;
        if mask.is_deleted() {
            return None;
        }
        let mut buf = Buffer::new(origin_x, origin_y, width, height);
        for px in buf.pixels_mut().chunks_exact_mut(4) {
            px[3] = 1.0;
        }
        let mut warnings = Vec::new();
        apply_layer_mask_warn(state, layer, &mut buf, &mut warnings, store, &self.masks);
        Some(buf)
    }

    pub(super) fn build_layer_split_tile<'a>(
        &self,
        state: &'a DocumentState,
        store: &dyn BlobStore,
        key: TileKey,
        layer_id: &str,
        scene: &PreparedScene<'a>,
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
                if !scene.layer_is_empty(layer.id.as_str()) {
                    let mut track = ObjectTrack::default();
                    self.render_layer_objects_with(
                        state,
                        store,
                        layer,
                        scene.layer_objects_opt(layer.id.as_str()),
                        scene.layer_spatial(layer.id.as_str()),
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

        let active_bounds = Self::buffer_nonzero_bounds(&active, tile_side);
        Ok(LayerSplitTile {
            below,
            active,
            active_mask,
            active_blend,
            active_opacity,
            active_visible,
            active_clipping_mask,
            active_bounds,
            above,
        })
    }

    pub(super) fn buffer_nonzero_bounds(
        buf: &Buffer,
        tile_side: u32,
    ) -> Option<(u32, u32, u32, u32)> {
        let side = tile_side as usize;
        let stride = side * 4;
        let px = buf.pixels();
        let mut min_x = side;
        let mut max_x = 0usize;
        let mut min_y = side;
        let mut max_y = 0usize;
        for y in 0..side {
            let row = &px[y * stride..(y + 1) * stride];
            let mut row_min = side;
            let mut row_max = 0usize;
            for (x, p) in row.chunks_exact(4).enumerate() {
                if p[3] != 0.0 || p[0] != 0.0 || p[1] != 0.0 || p[2] != 0.0 {
                    if row_min == side {
                        row_min = x;
                    }
                    row_max = x;
                }
            }
            if row_min < side {
                if min_y == side {
                    min_y = y;
                }
                max_y = y;
                min_x = min_x.min(row_min);
                max_x = max_x.max(row_max);
            }
        }
        if min_y < side {
            Some((
                min_x as u32,
                min_y as u32,
                (max_x - min_x + 1) as u32,
                (max_y - min_y + 1) as u32,
            ))
        } else {
            None
        }
    }

    pub(super) fn union_subrect(
        cur: Option<(u32, u32, u32, u32)>,
        rx0: u32,
        ry0: u32,
        rw: u32,
        rh: u32,
    ) -> Option<(u32, u32, u32, u32)> {
        if rw == 0 || rh == 0 {
            return cur;
        }
        match cur {
            None => Some((rx0, ry0, rw, rh)),
            Some((ax0, ay0, aw, ah)) => {
                let x0 = ax0.min(rx0);
                let y0 = ay0.min(ry0);
                let x1 = (ax0 + aw).max(rx0 + rw);
                let y1 = (ay0 + ah).max(ry0 + rh);
                Some((x0, y0, x1 - x0, y1 - y0))
            }
        }
    }

    pub(super) fn composite_split_subrect(
        split: &LayerSplitTile,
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
        let active_px = split.active.pixels();
        let any_mod = (split.active_visible
            && (split.active_clipping_mask || split.active_mask.is_some()))
            || split.above.iter().any(|&(_, _, _, c)| c);
        if rx0 == 0 && rw == tile_side && !any_mod {
            let start = (ry0 as usize) * tile_stride;
            let end = start + total;
            scratch.copy_from_slice(&below_px[start..end]);
            if split.active_visible {
                crate::simd::composite_blend_row(
                    scratch,
                    &active_px[start..end],
                    split.active_opacity,
                    split.active_blend,
                );
            }
            for (ab_buf, ab_blend, ab_opacity, _) in &split.above {
                crate::simd::composite_blend_row(
                    scratch,
                    &ab_buf.pixels()[start..end],
                    *ab_opacity,
                    *ab_blend,
                );
            }
            return;
        }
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
                let src_row = &active_px[src_base..src_base + row_len];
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

    /// 判定在 `layer_id` 上以 `z_index` 叠加普通画笔笔触时，是否可安全走子矩形增量盖章快路径
    /// （跳过瓦片淘汰与背景笔迹重栅格化，保证与全量重算视觉与合成顺序一致）。
    pub fn can_incremental_stamp(
        &self,
        state: &DocumentState,
        layer_id: &str,
        z_index: i64,
        state_version: u64,
    ) -> bool {
        if let Some(only) = self.only_layer.as_deref() {
            if only != layer_id {
                return false;
            }
        }
        if state
            .selections
            .values()
            .any(|s| !s.is_deleted() && s.linked_layer.as_deref().is_none_or(|ll| ll == layer_id))
        {
            return false;
        }
        let alive_layers = state.alive_layers();
        let top_layer = alive_layers.iter().rev().copied().find(|layer| {
            if let Some(only) = self.only_layer.as_deref() {
                layer.id == only
            } else {
                layer.visible || self.options.include_hidden_layers
            }
        });
        let Some(layer) = top_layer else {
            return false;
        };
        if layer.id != layer_id
            || layer.layer_type != yanshi_core::LayerType::Raster
            || (!layer.visible && !self.options.include_hidden_layers)
            || BlendMode::from_name(&layer.blend_mode) != BlendMode::Normal
            || (layer.opacity - 1.0).abs() > f64::EPSILON
            || layer.mask_id.is_some()
            || layer.style.is_some()
            || layer.clipping_mask
            || layer.parent_id.is_some()
            || layer.transform != yanshi_core::Transform::IDENTITY
        {
            return false;
        }

        // O(1) hit in incremental_elig_cache when state_version matches.
        if state_version != 0 {
            if let Ok(guard) = self.incremental_elig_cache.read() {
                if let Some(cached) = guard.as_ref() {
                    if cached.state_version == state_version
                        && cached.only_layer == self.only_layer
                        && cached.include_hidden_layers == self.options.include_hidden_layers
                    {
                        return cached.global_padding == 0
                            && !cached.has_local_padding
                            && !cached
                                .layer_has_blocking
                                .get(layer_id)
                                .copied()
                                .unwrap_or(false)
                            && cached
                                .layer_max_z
                                .get(layer_id)
                                .copied()
                                .unwrap_or(i64::MIN)
                                <= z_index;
                    }
                }
            }
        }

        // Single-pass scan to populate eligibility metadata.
        let mut global_padding = 0u32;
        for &l in &alive_layers {
            if let Some(mask_id) = &l.mask_id {
                if let Some(mask) = state.masks.get(mask_id) {
                    if !mask.is_deleted() && mask.feather > 0.0 {
                        let radius = (mask.feather / 2.0).round().max(1.0) as u32;
                        global_padding = global_padding.max(radius + 1);
                    }
                }
            }
        }
        let mut has_local_padding = false;
        let mut layer_max_z: std::collections::HashMap<String, i64> =
            std::collections::HashMap::with_capacity(alive_layers.len());
        let mut layer_has_blocking: std::collections::HashMap<String, bool> =
            std::collections::HashMap::with_capacity(alive_layers.len());
        let null_value = Value::Null;
        for obj in state.objects.values() {
            if obj.deleted_by.is_some() {
                continue;
            }
            let entry_z = layer_max_z.entry(obj.layer_id.clone()).or_insert(i64::MIN);
            if obj.z_index > *entry_z {
                *entry_z = obj.z_index;
            }
            let (pad, is_blocking, local_pad) = Self::classify_object_padding(
                obj,
                (state.width as f64, state.height as f64),
                &null_value,
            );
            if is_blocking {
                *layer_has_blocking
                    .entry(obj.layer_id.clone())
                    .or_insert(false) = true;
            }
            if local_pad {
                has_local_padding = true;
            }
            global_padding = global_padding.max(pad);
        }

        let ok = global_padding == 0
            && !has_local_padding
            && !layer_has_blocking.get(layer_id).copied().unwrap_or(false)
            && layer_max_z.get(layer_id).copied().unwrap_or(i64::MIN) <= z_index;

        if state_version != 0 {
            if let Ok(mut guard) = self.incremental_elig_cache.write() {
                *guard = Some(IncrementalEligibilityCache {
                    state_version,
                    only_layer: self.only_layer.clone(),
                    include_hidden_layers: self.options.include_hidden_layers,
                    global_padding,
                    has_local_padding,
                    layer_max_z,
                    layer_has_blocking,
                });
            }
        }
        ok
    }

    /// 当仅向 `layer_id` 追加了一条无阻断效应的普通 `Stroke`（版本号由 `prev_version` 递增至 `new_version`）时，
    /// 以 `O(1)` 同步推进增量盖章准入缓存的版本号，避免连续多笔落笔反复全量扫描对象表。
    pub fn advance_incremental_eligibility(
        &self,
        prev_version: u64,
        new_version: u64,
        layer_id: &str,
        z_index: i64,
    ) {
        if prev_version == 0 || new_version == 0 {
            return;
        }
        if let Ok(mut guard) = self.incremental_elig_cache.write() {
            if let Some(cached) = guard.as_mut() {
                if cached.state_version == prev_version
                    && cached.only_layer == self.only_layer
                    && cached.include_hidden_layers == self.options.include_hidden_layers
                {
                    cached.state_version = new_version;
                    let entry = cached
                        .layer_max_z
                        .entry(layer_id.to_owned())
                        .or_insert(i64::MIN);
                    if z_index > *entry {
                        *entry = z_index;
                    }
                }
            }
        }
    }

    /// 仅修改图层渲染属性（`opacity` / `blend_mode` / `visible`）不改变对象与滤镜集合，
    /// 直接推进 `incremental_elig_cache` 的版本号，避免每帧重扫全部对象。
    pub fn advance_incremental_eligibility_version(&self, prev_version: u64, new_version: u64) {
        if prev_version == 0 || new_version == 0 {
            return;
        }
        if let Ok(mut guard) = self.incremental_elig_cache.write() {
            if let Some(cached) = guard.as_mut() {
                if cached.state_version == prev_version
                    && cached.only_layer == self.only_layer
                    && cached.include_hidden_layers == self.options.include_hidden_layers
                {
                    cached.state_version = new_version;
                }
            }
        }
    }

    /// 计算交互预览尾段采样对应的 1 个（无对称）或 2 个（垂直/水平镜像对称）紧致包围盒及采样点序列。
    #[allow(clippy::type_complexity)]
    pub(super) fn preview_symmetry_passes(
        brush: &crate::brush::BrushSpec,
        stamps: Vec<(f64, f64, f64)>,
        canvas: (u32, u32),
    ) -> Vec<(Bbox, Vec<(f64, f64, f64)>)> {
        let margin = brush.size / 2.0 + brush.jitter + 2.0;
        let bbox_of = |pts: &[(f64, f64, f64)]| -> Bbox {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for &(x, y, _) in pts {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
            Bbox::new(
                min_x - margin,
                min_y - margin,
                (max_x - min_x) + margin * 2.0,
                (max_y - min_y) + margin * 2.0,
            )
        };
        let primary_bb = bbox_of(&stamps);
        if brush.symmetry == crate::brush::Symmetry::None {
            return vec![(primary_bb, stamps)];
        }
        let mirrored: Vec<(f64, f64, f64)> = stamps
            .iter()
            .map(|&(x, y, p)| {
                let (mx, my) = brush.symmetry.mirror(x, y, canvas);
                (mx, my, p)
            })
            .collect();
        let mirrored_bb = bbox_of(&mirrored);
        vec![(primary_bb, stamps), (mirrored_bb, mirrored)]
    }

    /// 交互预览尾段增量盖章（全精度 f32 瓦片工作集 + 紧致子矩形 f16/`rgba8_cache` 原地更新）：
    /// `tail_points` 须以「上一帧末点」开头（首帧传整段点列）；返回本次新增采样包围盒与触及的瓦片键。
    #[allow(clippy::too_many_arguments)]
    pub fn stamp_preview_tail_subrect(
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
        self.invalidate_layer_split_for_tiles(&keys);
        self.invalidate_layer_stack_for_tiles(&keys, layer_id);

        // Ensure any newly entered uncached tile is rendered from `state` BEFORE mutating tiles.
        let uncached: Vec<TileKey> = keys
            .iter()
            .copied()
            .filter(|&k| !self.cache.contains_key(k))
            .collect();
        if !uncached.is_empty() {
            let scene = self.prepare_scene_cached(state, state_version);
            for key in uncached {
                let _ = self.render_tile_ref_with_scene(state, store, key, Some(&scene))?;
            }
            crate::brush::reset_dab_cache_stroke();
        }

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

                if !self.preview_f32_tiles.contains_key(&key) {
                    let Some(tile) = self.cache.get(key) else {
                        continue;
                    };
                    let mut buf = Buffer::new(tile_x, tile_y, tile_side, tile_side);
                    tile.read_rect_f32(0, 0, tile_side, tile_side, &mut buf.pixels);
                    self.preview_f32_tiles.insert(key, buf);
                }
                let Some(buf) = self.preview_f32_tiles.get_mut(&key) else {
                    continue;
                };
                crate::brush::stamp_samples_from(buf, brush, pass_stamps, base_index);
                if let Some(tile) = self.cache.get_mut(key) {
                    tile.patch_rect_from_strided_f32(
                        rx0,
                        ry0,
                        rw,
                        rh,
                        &buf.pixels,
                        tile_side,
                        rx0,
                        ry0,
                    );
                }
            }
        }

        Ok((Some(union_bb), keys))
    }

    /// 把单条完整普通笔触以**紧致子矩形**原地盖章到「已命中本地缓存」的瓦片上（跳过未缓存瓦片、
    /// 零瓦片淘汰、零整块重编码、复用 `subrect_scratch` 零额外堆分配），返回受影响的瓦片键。
    /// 在顶层不透明 Normal 栅格层的已缓存瓦片上按子矩形直接增量盖章（支持可选 `StrokeAppearance`）。
    pub fn stamp_stroke_into_cached_tiles_subrect(
        &mut self,
        layer_id: &str,
        brush: &crate::brush::BrushSpec,
        geometry: &crate::brush::StrokeGeometry,
        appearance: Option<&crate::brush::StrokeAppearance>,
    ) -> Vec<TileKey> {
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
                return Vec::new();
            }
            Some(stamps)
        } else {
            None
        };
        let stamps_bboxes = self.stroke_stamps_bboxes(brush, pts, active_app);
        if stamps_bboxes.is_empty() {
            return Vec::new();
        }
        let keys = self.keys_for_bboxes(&stamps_bboxes);
        self.invalidate_layer_split_for_tiles(&keys);
        self.invalidate_layer_stack_for_tiles(&keys, layer_id);
        let canvas_size = (self.grid.width(), self.grid.height());

        for &key in &keys {
            let bounds = self.grid.bounds(key);
            let tile_x = bounds.x as i64;
            let tile_y = bounds.y as i64;
            let Some((rx0, ry0, rw, rh)) = self.tile_subrect_for_bboxes(key, &stamps_bboxes) else {
                continue;
            };

            let Some(tile) = self.cache.get_mut(key) else {
                continue;
            };
            let scratch = std::mem::take(&mut self.subrect_scratch);
            let mut buf =
                Buffer::from_raw_pixels(tile_x + rx0 as i64, tile_y + ry0 as i64, rw, rh, scratch);
            tile.read_rect_f32(rx0, ry0, rw, rh, &mut buf.pixels);
            if let Some(ref stamps) = plain_stamps {
                crate::brush::stamp_samples_from(&mut buf, brush, stamps, 0);
            } else {
                crate::brush::stamp_stroke_configured_on(
                    &mut buf,
                    brush,
                    geometry,
                    active_app,
                    None,
                    canvas_size,
                );
            }
            tile.patch_rect_f32(rx0, ry0, rw, rh, &buf.pixels);
            self.subrect_scratch = std::mem::take(&mut buf.pixels);
        }
        keys
    }
}
