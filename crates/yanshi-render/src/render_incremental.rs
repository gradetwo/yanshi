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

    fn stamp_samples_into_tiles(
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
    fn invalidate_layer_stack_for_tiles(&mut self, keys: &[TileKey], layer_id: &str) {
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
    fn active_selection_clip_for_layer(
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

    fn query_incremental_eligibility(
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
    fn build_active_mask_subrect(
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

    fn build_layer_split_tile<'a>(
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

    fn buffer_nonzero_bounds(buf: &Buffer, tile_side: u32) -> Option<(u32, u32, u32, u32)> {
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

    fn union_subrect(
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

    fn composite_split_subrect(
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

    /// 图层属性（`opacity` / `blend_mode` / `visible`）原地重合成：
    /// 复用每瓦片的 `(below, active, above)` 缓冲，零笔触重光栅、零瓦片淘汰；
    /// 首次拖动时按当前已缓存瓦片构建一次分片缓存，后续帧仅更新目标层属性并原地重合成回写。
    /// 若当前场景不满足分片条件或已缓存瓦片数超过上限，返回 `Ok(false)` 由调用方回退常规失效路径。
    pub fn recomposite_cached_tiles_for_layer_property(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        prev_version: u64,
        state_version: u64,
    ) -> Result<bool> {
        if let Some(only) = self.only_layer.as_deref() {
            if only != layer_id {
                return Ok(false);
            }
        }
        let Some(target_layer) = state.layers.get(layer_id) else {
            return Ok(false);
        };
        if target_layer.is_deleted()
            || matches!(target_layer.layer_type, yanshi_core::LayerType::LayerGroup)
            || target_layer.style.is_some()
            || target_layer.transform != yanshi_core::Transform::IDENTITY
        {
            return Ok(false);
        }
        let alive_layers = state.alive_layers();
        if alive_layers
            .iter()
            .any(|l| l.parent_id.as_deref() == Some(layer_id))
        {
            // Parent layer opacity/visibility affects child layers' effective_layer_factors;
            // delegate to layer-stack recomposite so every descendant updates cleanly.
            return Ok(false);
        }
        if self.other_visible_layers_have_style_or_transform(state, &alive_layers, layer_id) {
            return Ok(false);
        }
        let (global_padding, has_local_padding, _active_blocked, _active_max_z, any_other_blocked) =
            self.query_incremental_eligibility(state, &alive_layers, layer_id, prev_version);
        if global_padding != 0 || has_local_padding || any_other_blocked {
            return Ok(false);
        }
        let cached_keys = self.cache.keys();
        if cached_keys.is_empty() || cached_keys.len() > MAX_LAYER_SPLIT_TILES {
            return Ok(false);
        }

        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        self.object_drag_split_cache = None;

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
        if !missing_split.is_empty() {
            if let Some(cache) = self.layer_split_cache.as_mut() {
                if cache.tiles.len() + missing_split.len() > MAX_LAYER_SPLIT_TILES {
                    let keep: std::collections::HashSet<TileKey> =
                        cached_keys.iter().copied().collect();
                    cache.tiles.retain(|k, _| keep.contains(k));
                }
            }
            let scene = self.prepare_scene_cached(state, state_version);
            let mut built: Vec<(TileKey, Option<Result<LayerSplitTile>>)> =
                missing_split.into_iter().map(|k| (k, None)).collect();
            let this: &Self = self;
            parallel_impl::parallel_for_chunks_mut(&mut built, self.max_workers, |chunk| {
                for (key, out) in chunk.iter_mut() {
                    *out = Some(this.build_layer_split_tile(state, store, *key, layer_id, &scene));
                }
            });
            for (key, out) in built {
                let split_tile = out.expect("parallel slot")?;
                if let Some(cache) = self.layer_split_cache.as_mut() {
                    cache.tiles.insert(key, split_tile);
                }
            }
        }

        let new_blend = BlendMode::from_name(&target_layer.blend_mode);
        let new_opacity = if self.only_layer.is_some() {
            target_layer.opacity.clamp(0.0, 1.0) as f32
        } else {
            effective_layer_factors(state, target_layer).1 as f32
        };
        let new_visible = if self.only_layer.is_some() {
            true
        } else {
            effective_layer_factors(state, target_layer).0 || self.options.include_hidden_layers
        };

        let tile_side = self.grid.tile_size();
        if let Some(cache) = self.layer_split_cache.as_mut() {
            for &key in &cached_keys {
                if let Some(split) = cache.tiles.get_mut(&key) {
                    split.active_blend = new_blend;
                    split.active_opacity = new_opacity;
                    split.active_visible = new_visible;
                    split.active_clipping_mask = target_layer.clipping_mask;
                }
            }
        }
        let split_ref = self.layer_split_cache.as_ref();
        let key_set: std::collections::HashSet<TileKey> = cached_keys.iter().copied().collect();
        let mut tile_refs = self.cache.tiles_mut_for_keys(&key_set);
        let max_workers = self.max_workers;
        parallel_impl::parallel_for_chunks_mut(&mut tile_refs, max_workers, |chunk| {
            let mut scratch = Vec::new();
            for (key, tile) in chunk.iter_mut() {
                let Some(split) = split_ref.and_then(|c| c.tiles.get(key)) else {
                    continue;
                };
                let Some((rx0, ry0, rw, rh)) = split.active_bounds else {
                    continue;
                };
                Self::composite_split_subrect(split, rx0, ry0, rw, rh, tile_side, &mut scratch);
                tile.patch_rect_f32(rx0, ry0, rw, rh, &scratch);
            }
        });
        self.advance_incremental_eligibility_version(prev_version, state_version);
        Ok(true)
    }

    /// 当前是否已构建多图层整栈分片缓存（用于跨层属性切换、背景色拖动、图层重排与删层撤销重做）。
    pub fn has_layer_stack_split_cache(&self) -> bool {
        self.layer_stack_split_cache
            .as_ref()
            .is_some_and(|c| !c.tiles.is_empty())
    }

    /// 当前单层分片缓存是否已命中目标图层。
    pub fn layer_split_cache_matches(&self, layer_id: &str) -> bool {
        self.layer_split_cache
            .as_ref()
            .is_some_and(|c| c.layer_id == layer_id && !c.tiles.is_empty())
    }

    /// 零淘汰整栈重合成（用于 `SetBackground`、`ReorderLayers`、图层 `Tombstone` 及其 `Revert`/`Reapply`，
    /// 以及整栈缓存已热时的跨层 `SetProperty`）：
    /// 按瓦片缓存各可见图层的独立线性预乘像素与非零包围盒，后续变更仅重合成，不重光栅化任何图元。
    pub fn recomposite_cached_tiles_for_layer_stack(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        prev_version: u64,
        state_version: u64,
        allow_prev_elig: bool,
    ) -> Result<bool> {
        if self.only_layer.is_some() {
            return Ok(false);
        }
        let alive_layers = state.alive_layers();
        if alive_layers.len() > MAX_LAYER_STACK_LAYERS {
            return Ok(false);
        }
        for &l in &alive_layers {
            let vis = effective_layer_factors(state, l).0 || self.options.include_hidden_layers;
            if !vis {
                continue;
            }
            if l.style.is_some() || l.transform != yanshi_core::Transform::IDENTITY {
                return Ok(false);
            }
        }
        let elig_ver = if allow_prev_elig {
            prev_version
        } else {
            state_version
        };
        let (global_padding, has_local_padding, _active_blocked, _active_max_z, any_other_blocked) =
            self.query_incremental_eligibility(state, &alive_layers, "", elig_ver);
        if global_padding != 0 || has_local_padding || any_other_blocked {
            return Ok(false);
        }
        let cached_keys = self.cache.keys();
        if cached_keys.is_empty() || cached_keys.len() > MAX_LAYER_STACK_TILES {
            return Ok(false);
        }

        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        self.layer_split_cache = None;
        self.object_drag_split_cache = None;

        let mut stack_cache =
            self.layer_stack_split_cache
                .take()
                .unwrap_or_else(|| LayerStackSplitCache {
                    tiles: std::collections::HashMap::new(),
                });
        if stack_cache.tiles.len() > MAX_LAYER_STACK_TILES {
            let keep: std::collections::HashSet<TileKey> = cached_keys.iter().copied().collect();
            stack_cache.tiles.retain(|k, _| keep.contains(k));
        }

        let visible_layers: Vec<&yanshi_core::Layer> = alive_layers
            .iter()
            .copied()
            .filter(|l| effective_layer_factors(state, l).0 || self.options.include_hidden_layers)
            .collect();

        let mut missing_pairs: Vec<(TileKey, usize)> = Vec::new();
        for &key in &cached_keys {
            let tile_entry = stack_cache
                .tiles
                .entry(key)
                .or_insert_with(|| LayerStackTile {
                    layers: std::collections::HashMap::new(),
                });
            for (lidx, &layer) in visible_layers.iter().enumerate() {
                if !tile_entry.layers.contains_key(layer.id.as_str()) {
                    missing_pairs.push((key, lidx));
                }
            }
        }

        let tile_side = self.grid.tile_size();
        if !missing_pairs.is_empty() {
            Self::ensure_selection_bitmaps_registered(state, store);
            let scene = self.prepare_scene_cached(state, state_version);
            let mut jobs: Vec<_> = missing_pairs
                .into_iter()
                .map(|(k, lidx)| (k, lidx, None))
                .collect();
            let this: &Self = self;
            parallel_impl::parallel_for_chunks_mut(&mut jobs, self.max_workers, |chunk| {
                for (key, lidx, out) in chunk.iter_mut() {
                    let layer = visible_layers[*lidx];
                    if scene.layer_is_empty(layer.id.as_str()) {
                        *out = Some(Ok(None));
                        continue;
                    }
                    let bounds = this.grid.bounds(*key);
                    let mut buf =
                        Buffer::new(bounds.x as i64, bounds.y as i64, tile_side, tile_side);
                    let mut track = ObjectTrack::default();
                    let res = this.render_layer_objects_with(
                        state,
                        store,
                        layer,
                        scene.layer_objects_opt(layer.id.as_str()),
                        scene.layer_spatial(layer.id.as_str()),
                        &mut buf,
                        &mut track,
                        &this.bitmaps,
                    );
                    *out = Some(res.map(|()| {
                        if layer.mask_id.is_some() {
                            apply_layer_mask_warn(
                                state,
                                layer,
                                &mut buf,
                                &mut track.unsupported,
                                store,
                                &this.masks,
                            );
                        }
                        Self::buffer_nonzero_bounds(&buf, tile_side).map(|b| (buf, b))
                    }));
                }
            });
            for (key, lidx, out) in jobs {
                let rendered = out.expect("parallel slot")?;
                let layer = visible_layers[lidx];
                if let Some(tile_entry) = stack_cache.tiles.get_mut(&key) {
                    tile_entry.layers.insert(layer.id.clone(), rendered);
                }
            }
        }

        let background = self
            .options
            .background
            .or_else(|| parse_background(&state.background));
        let bg_linear = background
            .filter(|c| c[3] > 0)
            .map(u8x4_to_linear_premul)
            .unwrap_or([0.0; 4]);

        let tile_stride = (tile_side as usize) * 4;
        let total = tile_stride * (tile_side as usize);
        let layer_params: Vec<(&str, BlendMode, f32, bool)> = visible_layers
            .iter()
            .filter_map(|&l| {
                let opacity = effective_layer_factors(state, l).1 as f32;
                if opacity <= 0.0 {
                    None
                } else {
                    Some((
                        l.id.as_str(),
                        BlendMode::from_name(&l.blend_mode),
                        opacity,
                        l.clipping_mask,
                    ))
                }
            })
            .collect();
        let any_clipping = layer_params.iter().any(|&(_, _, _, clip)| clip);

        let key_set: std::collections::HashSet<TileKey> = cached_keys.iter().copied().collect();
        let mut tile_refs = self.cache.tiles_mut_for_keys(&key_set);
        let stack_ref = &stack_cache;
        let max_workers = self.max_workers;
        parallel_impl::parallel_for_chunks_mut(&mut tile_refs, max_workers, |chunk| {
            let mut scratch = vec![0.0f32; total];
            let mut clip_row = if any_clipping {
                vec![0.0f32; tile_stride]
            } else {
                Vec::new()
            };
            for (key, tile) in chunk.iter_mut() {
                let Some(tile_entry) = stack_ref.tiles.get(key) else {
                    continue;
                };
                if bg_linear == [0.0; 4] {
                    scratch.fill(0.0);
                } else {
                    for px in scratch.chunks_exact_mut(4) {
                        px.copy_from_slice(&bg_linear);
                    }
                }
                for &(lid, blend, opacity, clipping_mask) in &layer_params {
                    let Some((buf, (rx0, ry0, rw, rh))) =
                        tile_entry.layers.get(lid).and_then(Option::as_ref)
                    else {
                        continue;
                    };
                    let src_px = buf.pixels();
                    if clipping_mask {
                        let x_off = (*rx0 as usize) * 4;
                        let row_len = (*rw as usize) * 4;
                        for dy in 0..(*rh as usize) {
                            let start = ((*ry0 as usize) + dy) * tile_stride + x_off;
                            let end = start + row_len;
                            clip_row[..row_len].copy_from_slice(&src_px[start..end]);
                            crate::simd::multiply_alpha_row(
                                &mut clip_row[..row_len],
                                &scratch[start..end],
                            );
                            crate::simd::composite_blend_row(
                                &mut scratch[start..end],
                                &clip_row[..row_len],
                                opacity,
                                blend,
                            );
                        }
                    } else if *rx0 == 0 && *rw == tile_side {
                        let start = (*ry0 as usize) * tile_stride;
                        let end = start + (*rh as usize) * tile_stride;
                        crate::simd::composite_blend_row(
                            &mut scratch[start..end],
                            &src_px[start..end],
                            opacity,
                            blend,
                        );
                    } else {
                        let x_off = (*rx0 as usize) * 4;
                        let row_len = (*rw as usize) * 4;
                        for dy in 0..(*rh as usize) {
                            let start = ((*ry0 as usize) + dy) * tile_stride + x_off;
                            let end = start + row_len;
                            crate::simd::composite_blend_row(
                                &mut scratch[start..end],
                                &src_px[start..end],
                                opacity,
                                blend,
                            );
                        }
                    }
                }
                tile.patch_full_f32_with_bg(&scratch, background);
            }
        });

        self.layer_stack_split_cache = Some(stack_cache);
        self.advance_incremental_eligibility_version(prev_version, state_version);
        Ok(true)
    }

    /// 同层对象重排（`ReorderObjects` 及其 `Revert`/`Reapply`）的零淘汰局部子矩形重合成：
    /// 复用目标图层的 `LayerSplitCache`（保留所有其它图层的 `below`/`above` 缓冲不重光栅化），
    /// 仅对受影响包围盒 `dirty_bbox` 内的紧致子矩形重绘目标层并原地合成回写瓦片。
    #[allow(clippy::too_many_arguments)]
    pub fn recomposite_cached_tiles_for_layer_reorder_objects(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        dirty_bbox: Bbox,
        prev_version: u64,
        state_version: u64,
    ) -> Result<bool> {
        if let Some(only) = self.only_layer.as_deref() {
            if only != layer_id {
                return Ok(false);
            }
        }
        let Some(target_layer) = state.layers.get(layer_id) else {
            return Ok(false);
        };
        if target_layer.is_deleted()
            || matches!(target_layer.layer_type, yanshi_core::LayerType::LayerGroup)
            || target_layer.style.is_some()
            || target_layer.transform != yanshi_core::Transform::IDENTITY
        {
            return Ok(false);
        }
        let alive_layers = state.alive_layers();
        if self.other_visible_layers_have_style_or_transform(state, &alive_layers, layer_id) {
            return Ok(false);
        }
        let (global_padding, has_local_padding, _active_blocked, _active_max_z, any_other_blocked) =
            self.query_incremental_eligibility(state, &alive_layers, layer_id, prev_version);
        if global_padding != 0 || has_local_padding || any_other_blocked {
            return Ok(false);
        }

        let all_keys = self.grid.keys_for_bbox(&dirty_bbox);
        let target_keys: Vec<TileKey> = all_keys
            .iter()
            .copied()
            .filter(|k| self.cache.contains_key(*k))
            .collect();
        if target_keys.is_empty() {
            self.invalidate_layer_stack_for_tiles(&all_keys, layer_id);
            self.object_drag_split_cache = None;
            self.advance_incremental_eligibility_version(prev_version, state_version);
            return Ok(true);
        }
        if target_keys.len() > MAX_LAYER_SPLIT_TILES {
            return Ok(false);
        }

        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        self.object_drag_split_cache = None;
        self.invalidate_layer_stack_for_tiles(&all_keys, layer_id);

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

        let scene = self.prepare_scene_cached(state, state_version);
        let tile_side = self.grid.tile_size();
        let tile_stride = (tile_side as usize) * 4;

        let missing_keys: Vec<TileKey> = target_keys
            .iter()
            .copied()
            .filter(|k| {
                !self
                    .layer_split_cache
                    .as_ref()
                    .is_some_and(|c| c.tiles.contains_key(k))
            })
            .collect();
        let freshly_built: std::collections::HashSet<TileKey> =
            missing_keys.iter().copied().collect();
        if missing_keys.len() == 1 {
            let key = missing_keys[0];
            let split_tile = self.build_layer_split_tile(state, store, key, layer_id, &scene)?;
            if let Some(cache) = self.layer_split_cache.as_mut() {
                cache.tiles.insert(key, split_tile);
            }
        } else if missing_keys.len() > 1 {
            let mut built: Vec<(TileKey, Option<Result<LayerSplitTile>>)> =
                missing_keys.iter().copied().map(|k| (k, None)).collect();
            let this = &*self;
            let scene_ref = &scene;
            parallel_impl::parallel_for_chunks_mut(&mut built, self.max_workers, |chunk| {
                for slot in chunk.iter_mut() {
                    slot.1 = Some(
                        this.build_layer_split_tile(state, store, slot.0, layer_id, scene_ref),
                    );
                }
            });
            for (key, res) in built {
                let split_tile = res.expect("populated")?;
                if let Some(cache) = self.layer_split_cache.as_mut() {
                    cache.tiles.insert(key, split_tile);
                }
            }
        }

        if target_keys.len() <= 1 {
            for &key in &target_keys {
                let bounds = self.grid.bounds(key);
                let tile_x = bounds.x as i64;
                let tile_y = bounds.y as i64;
                let already_built = !freshly_built.contains(&key);

                let ix0 = (dirty_bbox.x.floor() as i64 - tile_x).clamp(0, tile_side as i64) as u32;
                let iy0 = (dirty_bbox.y.floor() as i64 - tile_y).clamp(0, tile_side as i64) as u32;
                let ix1 = ((dirty_bbox.x + dirty_bbox.w).ceil() as i64 - tile_x)
                    .clamp(0, tile_side as i64) as u32;
                let iy1 = ((dirty_bbox.y + dirty_bbox.h).ceil() as i64 - tile_y)
                    .clamp(0, tile_side as i64) as u32;
                if ix1 <= ix0 || iy1 <= iy0 {
                    continue;
                }
                let rw = ix1 - ix0;
                let rh = iy1 - iy0;

                if already_built {
                    let mut sub = Buffer::new(tile_x + ix0 as i64, tile_y + iy0 as i64, rw, rh);
                    if !scene.layer_is_empty(layer_id) {
                        let mut track = ObjectTrack::default();
                        self.render_layer_objects_with(
                            state,
                            store,
                            target_layer,
                            scene.layer_objects_opt(layer_id),
                            scene.layer_spatial(layer_id),
                            &mut sub,
                            &mut track,
                            &self.bitmaps,
                        )?;
                    }
                    if let Some(split) = self
                        .layer_split_cache
                        .as_mut()
                        .and_then(|c| c.tiles.get_mut(&key))
                    {
                        let sub_px = sub.pixels();
                        let active_px = split.active.pixels_mut();
                        let row_len = (rw as usize) * 4;
                        let x_off = (ix0 as usize) * 4;
                        for dy in 0..(rh as usize) {
                            let dst = ((iy0 as usize) + dy) * tile_stride + x_off;
                            let src = dy * row_len;
                            active_px[dst..dst + row_len]
                                .copy_from_slice(&sub_px[src..src + row_len]);
                        }
                        split.active_bounds =
                            Self::union_subrect(split.active_bounds, ix0, iy0, rw, rh);
                    }
                }

                if let Some(split) = self
                    .layer_split_cache
                    .as_ref()
                    .and_then(|c| c.tiles.get(&key))
                {
                    Self::composite_split_subrect(
                        split,
                        ix0,
                        iy0,
                        rw,
                        rh,
                        tile_side,
                        &mut self.subrect_scratch,
                    );
                    if let Some(tile) = self.cache.get_mut(key) {
                        tile.patch_rect_f32(ix0, iy0, rw, rh, &self.subrect_scratch);
                    }
                }
            }
        } else {
            let mut sub_jobs: Vec<_> = Vec::new();
            let mut rects: std::collections::HashMap<TileKey, (u32, u32, u32, u32)> =
                std::collections::HashMap::with_capacity(target_keys.len());
            for &key in &target_keys {
                let bounds = self.grid.bounds(key);
                let tile_x = bounds.x as i64;
                let tile_y = bounds.y as i64;
                let ix0 = (dirty_bbox.x.floor() as i64 - tile_x).clamp(0, tile_side as i64) as u32;
                let iy0 = (dirty_bbox.y.floor() as i64 - tile_y).clamp(0, tile_side as i64) as u32;
                let ix1 = ((dirty_bbox.x + dirty_bbox.w).ceil() as i64 - tile_x)
                    .clamp(0, tile_side as i64) as u32;
                let iy1 = ((dirty_bbox.y + dirty_bbox.h).ceil() as i64 - tile_y)
                    .clamp(0, tile_side as i64) as u32;
                if ix1 <= ix0 || iy1 <= iy0 {
                    continue;
                }
                let rw = ix1 - ix0;
                let rh = iy1 - iy0;
                rects.insert(key, (ix0, iy0, rw, rh));
                if !freshly_built.contains(&key) {
                    sub_jobs.push((key, ix0, iy0, rw, rh, None));
                }
            }
            if !sub_jobs.is_empty() {
                let this: &Self = self;
                let scene_ref = &scene;
                parallel_impl::parallel_for_chunks_mut(&mut sub_jobs, self.max_workers, |chunk| {
                    for (key, ix0, iy0, rw, rh, out) in chunk.iter_mut() {
                        let bounds = this.grid.bounds(*key);
                        let mut sub = Buffer::new(
                            bounds.x as i64 + *ix0 as i64,
                            bounds.y as i64 + *iy0 as i64,
                            *rw,
                            *rh,
                        );
                        if !scene_ref.layer_is_empty(layer_id) {
                            let mut track = ObjectTrack::default();
                            let res = this.render_layer_objects_with(
                                state,
                                store,
                                target_layer,
                                scene_ref.layer_objects_opt(layer_id),
                                scene_ref.layer_spatial(layer_id),
                                &mut sub,
                                &mut track,
                                &this.bitmaps,
                            );
                            if let Err(err) = res {
                                *out = Some(Err(err));
                                continue;
                            }
                        }
                        *out = Some(Ok(sub));
                    }
                });
                for (key, ix0, iy0, rw, rh, out) in sub_jobs {
                    let sub = out.expect("populated")?;
                    if let Some(split) = self
                        .layer_split_cache
                        .as_mut()
                        .and_then(|c| c.tiles.get_mut(&key))
                    {
                        let sub_px = sub.pixels();
                        let active_px = split.active.pixels_mut();
                        let row_len = (rw as usize) * 4;
                        let x_off = (ix0 as usize) * 4;
                        for dy in 0..(rh as usize) {
                            let dst = ((iy0 as usize) + dy) * tile_stride + x_off;
                            let src = dy * row_len;
                            active_px[dst..dst + row_len]
                                .copy_from_slice(&sub_px[src..src + row_len]);
                        }
                        split.active_bounds =
                            Self::union_subrect(split.active_bounds, ix0, iy0, rw, rh);
                    }
                }
            }

            let split_cache = self.layer_split_cache.take();
            if let Some(cache_ref) = split_cache.as_ref() {
                let key_set: std::collections::HashSet<TileKey> = rects.keys().copied().collect();
                let max_workers = self.max_workers;
                let mut tile_refs = self.cache.tiles_mut_for_keys(&key_set);
                parallel_impl::parallel_for_chunks_mut(&mut tile_refs, max_workers, |chunk| {
                    let mut scratch: Vec<f32> = Vec::new();
                    for (key, tile) in chunk.iter_mut() {
                        let Some(&(ix0, iy0, rw, rh)) = rects.get(key) else {
                            continue;
                        };
                        let Some(split) = cache_ref.tiles.get(key) else {
                            continue;
                        };
                        Self::composite_split_subrect(
                            split,
                            ix0,
                            iy0,
                            rw,
                            rh,
                            tile_side,
                            &mut scratch,
                        );
                        tile.patch_rect_f32(ix0, iy0, rw, rh, &scratch);
                    }
                });
            }
            self.layer_split_cache = split_cache;
        }

        self.advance_incremental_eligibility_version(prev_version, state_version);
        Ok(true)
    }

    /// 图层蒙版更新（`UpdateMask` / `SetProperty("mask_id")` / `CreateMask` / `DeleteMask` 及其 `Revert` / `Reapply`）
    /// 的零驱逐局部子矩形重合成：复用每瓦片的 `(below, active, above)` 缓冲，零对象重光栅，
    /// 仅更新 `active_mask` 的脏子矩形并原地重合成回写瓦片。
    #[allow(clippy::too_many_arguments)]
    pub fn recomposite_cached_tiles_for_layer_mask(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        layer_id: &str,
        dirty_bbox: Bbox,
        prev_version: u64,
        state_version: u64,
        allow_prev_elig: bool,
    ) -> Result<bool> {
        if let Some(only) = self.only_layer.as_deref() {
            if only != layer_id {
                return Ok(false);
            }
        }
        let Some(target_layer) = state.layers.get(layer_id) else {
            return Ok(false);
        };
        if target_layer.is_deleted()
            || matches!(target_layer.layer_type, yanshi_core::LayerType::LayerGroup)
            || target_layer.style.is_some()
            || target_layer.transform != yanshi_core::Transform::IDENTITY
        {
            return Ok(false);
        }
        let alive_layers = state.alive_layers();
        if self.other_visible_layers_have_style_or_transform(state, &alive_layers, layer_id) {
            return Ok(false);
        }
        let elig_ver = if allow_prev_elig {
            prev_version
        } else {
            state_version
        };
        let (global_padding, has_local_padding, _active_blocked, _active_max_z, any_other_blocked) =
            self.query_incremental_eligibility(state, &alive_layers, layer_id, elig_ver);
        if global_padding != 0 || has_local_padding || any_other_blocked {
            return Ok(false);
        }

        let all_keys = self.grid.keys_for_bbox(&dirty_bbox);
        let target_keys: Vec<TileKey> = all_keys
            .iter()
            .copied()
            .filter(|k| self.cache.contains_key(*k))
            .collect();
        if target_keys.is_empty() {
            self.invalidate_layer_stack_for_tiles(&all_keys, layer_id);
            self.object_drag_split_cache = None;
            self.advance_incremental_eligibility_version(prev_version, state_version);
            return Ok(true);
        }
        if target_keys.len() > MAX_LAYER_SPLIT_TILES {
            return Ok(false);
        }

        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        self.object_drag_split_cache = None;
        self.invalidate_layer_stack_for_tiles(&all_keys, layer_id);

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

        let tile_side = self.grid.tile_size();
        let tile_stride = (tile_side as usize) * 4;
        let missing_keys: Vec<TileKey> = target_keys
            .iter()
            .copied()
            .filter(|k| {
                !self
                    .layer_split_cache
                    .as_ref()
                    .is_some_and(|c| c.tiles.contains_key(k))
            })
            .collect();
        let freshly_built: std::collections::HashSet<TileKey> =
            missing_keys.iter().copied().collect();
        if !missing_keys.is_empty() {
            let scene = self.prepare_scene_cached(state, state_version);
            if missing_keys.len() == 1 {
                let key = missing_keys[0];
                let split_tile =
                    self.build_layer_split_tile(state, store, key, layer_id, &scene)?;
                if let Some(cache) = self.layer_split_cache.as_mut() {
                    cache.tiles.insert(key, split_tile);
                }
            } else {
                let mut built: Vec<(TileKey, Option<Result<LayerSplitTile>>)> =
                    missing_keys.iter().copied().map(|k| (k, None)).collect();
                let this = &*self;
                let scene_ref = &scene;
                parallel_impl::parallel_for_chunks_mut(&mut built, self.max_workers, |chunk| {
                    for slot in chunk.iter_mut() {
                        slot.1 = Some(
                            this.build_layer_split_tile(state, store, slot.0, layer_id, scene_ref),
                        );
                    }
                });
                for (key, res) in built {
                    let split_tile = res.expect("populated")?;
                    if let Some(cache) = self.layer_split_cache.as_mut() {
                        cache.tiles.insert(key, split_tile);
                    }
                }
            }
        }

        let has_live_mask = target_layer
            .mask_id
            .as_deref()
            .and_then(|mid| state.masks.get(mid))
            .is_some_and(|m| !m.is_deleted());

        let mut rects: std::collections::HashMap<TileKey, (u32, u32, u32, u32)> =
            std::collections::HashMap::with_capacity(target_keys.len());
        type MaskJob = (TileKey, u32, u32, u32, u32, bool, Option<Option<Buffer>>);
        let mut mask_jobs: Vec<MaskJob> = Vec::new();
        for &key in &target_keys {
            let bounds = self.grid.bounds(key);
            let tile_x = bounds.x as i64;
            let tile_y = bounds.y as i64;
            let ix0 = (dirty_bbox.x.floor() as i64 - tile_x).clamp(0, tile_side as i64) as u32;
            let iy0 = (dirty_bbox.y.floor() as i64 - tile_y).clamp(0, tile_side as i64) as u32;
            let ix1 = ((dirty_bbox.x + dirty_bbox.w).ceil() as i64 - tile_x)
                .clamp(0, tile_side as i64) as u32;
            let iy1 = ((dirty_bbox.y + dirty_bbox.h).ceil() as i64 - tile_y)
                .clamp(0, tile_side as i64) as u32;
            if ix1 <= ix0 || iy1 <= iy0 {
                continue;
            }
            let rw = ix1 - ix0;
            let rh = iy1 - iy0;
            rects.insert(key, (ix0, iy0, rw, rh));
            if !freshly_built.contains(&key) {
                if !has_live_mask {
                    if let Some(split) = self
                        .layer_split_cache
                        .as_mut()
                        .and_then(|c| c.tiles.get_mut(&key))
                    {
                        split.active_mask = None;
                    }
                } else {
                    let need_full = self
                        .layer_split_cache
                        .as_ref()
                        .and_then(|c| c.tiles.get(&key))
                        .is_some_and(|s| s.active_mask.is_none());
                    mask_jobs.push((key, ix0, iy0, rw, rh, need_full, None));
                }
            }
        }

        if mask_jobs.len() == 1 {
            let (key, ix0, iy0, rw, rh, need_full, _) = mask_jobs.remove(0);
            let bounds = self.grid.bounds(key);
            let tile_x = bounds.x as i64;
            let tile_y = bounds.y as i64;
            if need_full {
                let full_mask = self.build_active_mask_subrect(
                    state,
                    store,
                    target_layer,
                    tile_x,
                    tile_y,
                    tile_side,
                    tile_side,
                );
                if let Some(split) = self
                    .layer_split_cache
                    .as_mut()
                    .and_then(|c| c.tiles.get_mut(&key))
                {
                    split.active_mask = full_mask;
                }
            } else if let Some(sub_mask) = self.build_active_mask_subrect(
                state,
                store,
                target_layer,
                tile_x + ix0 as i64,
                tile_y + iy0 as i64,
                rw,
                rh,
            ) {
                if let Some(mask_buf) = self
                    .layer_split_cache
                    .as_mut()
                    .and_then(|c| c.tiles.get_mut(&key))
                    .and_then(|s| s.active_mask.as_mut())
                {
                    let sub_px = sub_mask.pixels();
                    let dst_px = mask_buf.pixels_mut();
                    let row_len = (rw as usize) * 4;
                    let x_off = (ix0 as usize) * 4;
                    for dy in 0..(rh as usize) {
                        let dst = ((iy0 as usize) + dy) * tile_stride + x_off;
                        let src = dy * row_len;
                        dst_px[dst..dst + row_len].copy_from_slice(&sub_px[src..src + row_len]);
                    }
                }
            }
        } else if mask_jobs.len() > 1 {
            let this: &Self = self;
            parallel_impl::parallel_for_chunks_mut(&mut mask_jobs, self.max_workers, |chunk| {
                for (key, ix0, iy0, rw, rh, need_full, out) in chunk.iter_mut() {
                    let bounds = this.grid.bounds(*key);
                    let tile_x = bounds.x as i64;
                    let tile_y = bounds.y as i64;
                    let built = if *need_full {
                        this.build_active_mask_subrect(
                            state,
                            store,
                            target_layer,
                            tile_x,
                            tile_y,
                            tile_side,
                            tile_side,
                        )
                    } else {
                        this.build_active_mask_subrect(
                            state,
                            store,
                            target_layer,
                            tile_x + *ix0 as i64,
                            tile_y + *iy0 as i64,
                            *rw,
                            *rh,
                        )
                    };
                    *out = Some(built);
                }
            });
            for (key, ix0, iy0, rw, rh, need_full, out) in mask_jobs {
                let built = out.expect("populated");
                if let Some(split) = self
                    .layer_split_cache
                    .as_mut()
                    .and_then(|c| c.tiles.get_mut(&key))
                {
                    if need_full {
                        split.active_mask = built;
                    } else if let (Some(sub_mask), Some(mask_buf)) =
                        (built, split.active_mask.as_mut())
                    {
                        let sub_px = sub_mask.pixels();
                        let dst_px = mask_buf.pixels_mut();
                        let row_len = (rw as usize) * 4;
                        let x_off = (ix0 as usize) * 4;
                        for dy in 0..(rh as usize) {
                            let dst = ((iy0 as usize) + dy) * tile_stride + x_off;
                            let src = dy * row_len;
                            dst_px[dst..dst + row_len].copy_from_slice(&sub_px[src..src + row_len]);
                        }
                    }
                }
            }
        }

        if rects.len() <= 1 {
            for (&key, &(ix0, iy0, rw, rh)) in &rects {
                if let Some(split) = self
                    .layer_split_cache
                    .as_ref()
                    .and_then(|c| c.tiles.get(&key))
                {
                    Self::composite_split_subrect(
                        split,
                        ix0,
                        iy0,
                        rw,
                        rh,
                        tile_side,
                        &mut self.subrect_scratch,
                    );
                    if let Some(tile) = self.cache.get_mut(key) {
                        tile.patch_rect_f32(ix0, iy0, rw, rh, &self.subrect_scratch);
                    }
                }
            }
        } else {
            let split_cache = self.layer_split_cache.take();
            if let Some(cache_ref) = split_cache.as_ref() {
                let key_set: std::collections::HashSet<TileKey> = rects.keys().copied().collect();
                let max_workers = self.max_workers;
                let mut tile_refs = self.cache.tiles_mut_for_keys(&key_set);
                parallel_impl::parallel_for_chunks_mut(&mut tile_refs, max_workers, |chunk| {
                    let mut scratch = Vec::new();
                    for (key, tile) in chunk.iter_mut() {
                        let Some(&(ix0, iy0, rw, rh)) = rects.get(key) else {
                            continue;
                        };
                        let Some(split) = cache_ref.tiles.get(key) else {
                            continue;
                        };
                        Self::composite_split_subrect(
                            split,
                            ix0,
                            iy0,
                            rw,
                            rh,
                            tile_side,
                            &mut scratch,
                        );
                        tile.patch_rect_f32(ix0, iy0, rw, rh, &scratch);
                    }
                });
            }
            self.layer_split_cache = split_cache;
        }

        self.advance_incremental_eligibility_version(prev_version, state_version);
        Ok(true)
    }

    /// 跨层移动单个对象（`SetProperty("layer_id")` 及对应 `Revert` / `Reapply`）的原地零驱逐重合成：
    /// 复用 `LayerStackSplitCache`，仅在 `dirty_bbox ∩ tile` 子矩形内重绘受影响的旧/新两层并回填，
    /// 跳过其余所有未变图层与无关瓦片；若不满足条件则返回 `Ok(false)` 回退常规失效路径。
    #[allow(clippy::too_many_arguments)]
    pub fn recomposite_cached_tiles_for_cross_layer_move(
        &mut self,
        state: &DocumentState,
        store: &dyn BlobStore,
        old_layer_id: &str,
        new_layer_id: &str,
        dirty_bbox: Bbox,
        prev_version: u64,
        state_version: u64,
    ) -> Result<bool> {
        if self.only_layer.is_some() {
            return Ok(false);
        }
        let alive_layers = state.alive_layers();
        if alive_layers.len() > MAX_LAYER_STACK_LAYERS {
            return Ok(false);
        }
        for &l in &alive_layers {
            let vis = effective_layer_factors(state, l).0 || self.options.include_hidden_layers;
            if !vis {
                continue;
            }
            if l.style.is_some() || l.transform != yanshi_core::Transform::IDENTITY {
                return Ok(false);
            }
        }
        let (global_padding, has_local_padding, _active_blocked, _active_max_z, any_other_blocked) =
            self.query_incremental_eligibility(state, &alive_layers, "", prev_version);
        if global_padding != 0 || has_local_padding || any_other_blocked {
            return Ok(false);
        }

        let all_keys = self.grid.keys_for_bbox(&dirty_bbox);
        let target_keys: Vec<TileKey> = all_keys
            .iter()
            .copied()
            .filter(|k| self.cache.contains_key(*k))
            .collect();
        if target_keys.is_empty() {
            self.object_drag_split_cache = None;
            self.invalidate_layer_split_for_tiles(&all_keys);
            self.invalidate_layer_stack_for_tiles(&all_keys, old_layer_id);
            self.invalidate_layer_stack_for_tiles(&all_keys, new_layer_id);
            self.advance_incremental_eligibility_version(prev_version, state_version);
            return Ok(true);
        }
        if target_keys.len() > MAX_LAYER_STACK_TILES {
            return Ok(false);
        }

        if let Ok(mut guard) = self.below.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.above.write() {
            *guard = None;
        }
        self.preview_f32_tiles.clear();
        self.invalidate_layer_split_for_tiles(&target_keys);
        self.object_drag_split_cache = None;

        let mut stack_cache =
            self.layer_stack_split_cache
                .take()
                .unwrap_or_else(|| LayerStackSplitCache {
                    tiles: std::collections::HashMap::new(),
                });
        if stack_cache.tiles.len() > MAX_LAYER_STACK_TILES {
            let keep: std::collections::HashSet<TileKey> = target_keys.iter().copied().collect();
            stack_cache.tiles.retain(|k, _| keep.contains(k));
        }

        let visible_layers: Vec<&yanshi_core::Layer> = alive_layers
            .iter()
            .copied()
            .filter(|l| effective_layer_factors(state, l).0 || self.options.include_hidden_layers)
            .collect();

        let tile_side = self.grid.tile_size();
        let tile_stride = (tile_side as usize) * 4;
        let mut rects: std::collections::HashMap<TileKey, (u32, u32, u32, u32)> =
            std::collections::HashMap::with_capacity(target_keys.len());
        for &key in &target_keys {
            let bounds = self.grid.bounds(key);
            let tile_x = bounds.x as i64;
            let tile_y = bounds.y as i64;
            let ix0 = (dirty_bbox.x.floor() as i64 - tile_x).clamp(0, tile_side as i64) as u32;
            let iy0 = (dirty_bbox.y.floor() as i64 - tile_y).clamp(0, tile_side as i64) as u32;
            let ix1 = ((dirty_bbox.x + dirty_bbox.w).ceil() as i64 - tile_x)
                .clamp(0, tile_side as i64) as u32;
            let iy1 = ((dirty_bbox.y + dirty_bbox.h).ceil() as i64 - tile_y)
                .clamp(0, tile_side as i64) as u32;
            if ix1 > ix0 && iy1 > iy0 {
                rects.insert(key, (ix0, iy0, ix1 - ix0, iy1 - iy0));
            }
        }
        if rects.is_empty() {
            self.layer_stack_split_cache = Some(stack_cache);
            self.advance_incremental_eligibility_version(prev_version, state_version);
            return Ok(true);
        }

        let mut missing_pairs: Vec<(TileKey, usize)> = Vec::new();
        let mut patch_pairs: Vec<(TileKey, usize)> = Vec::new();
        for &key in rects.keys() {
            let tile_entry = stack_cache
                .tiles
                .entry(key)
                .or_insert_with(|| LayerStackTile {
                    layers: std::collections::HashMap::new(),
                });
            for (lidx, &layer) in visible_layers.iter().enumerate() {
                if !tile_entry.layers.contains_key(layer.id.as_str()) {
                    missing_pairs.push((key, lidx));
                } else if layer.id == old_layer_id || layer.id == new_layer_id {
                    patch_pairs.push((key, lidx));
                }
            }
        }

        if !missing_pairs.is_empty() || !patch_pairs.is_empty() {
            let scene = self.prepare_scene_cached(state, state_version);
            if !missing_pairs.is_empty() {
                let mut jobs: Vec<_> = missing_pairs
                    .into_iter()
                    .map(|(k, lidx)| (k, lidx, None))
                    .collect();
                let this: &Self = self;
                parallel_impl::parallel_for_chunks_mut(&mut jobs, self.max_workers, |chunk| {
                    for (key, lidx, out) in chunk.iter_mut() {
                        let layer = visible_layers[*lidx];
                        if scene.layer_is_empty(layer.id.as_str()) {
                            *out = Some(Ok(None));
                            continue;
                        }
                        let bounds = this.grid.bounds(*key);
                        let mut buf =
                            Buffer::new(bounds.x as i64, bounds.y as i64, tile_side, tile_side);
                        let mut track = ObjectTrack::default();
                        let res = this.render_layer_objects_with(
                            state,
                            store,
                            layer,
                            scene.layer_objects_opt(layer.id.as_str()),
                            scene.layer_spatial(layer.id.as_str()),
                            &mut buf,
                            &mut track,
                            &this.bitmaps,
                        );
                        *out = Some(res.map(|()| {
                            if layer.mask_id.is_some() {
                                apply_layer_mask_warn(
                                    state,
                                    layer,
                                    &mut buf,
                                    &mut track.unsupported,
                                    store,
                                    &this.masks,
                                );
                            }
                            Self::buffer_nonzero_bounds(&buf, tile_side).map(|b| (buf, b))
                        }));
                    }
                });
                for (key, lidx, out) in jobs {
                    let rendered = out.expect("parallel slot")?;
                    let layer = visible_layers[lidx];
                    if let Some(tile_entry) = stack_cache.tiles.get_mut(&key) {
                        tile_entry.layers.insert(layer.id.clone(), rendered);
                    }
                }
            }
            if !patch_pairs.is_empty() {
                let mut pjobs: Vec<_> = patch_pairs
                    .into_iter()
                    .map(|(k, lidx)| (k, lidx, None))
                    .collect();
                let this: &Self = self;
                parallel_impl::parallel_for_chunks_mut(&mut pjobs, self.max_workers, |chunk| {
                    for (key, lidx, out) in chunk.iter_mut() {
                        let layer = visible_layers[*lidx];
                        let Some(&(ix0, iy0, rw, rh)) = rects.get(key) else {
                            *out = Some(Ok(None));
                            continue;
                        };
                        if scene.layer_is_empty(layer.id.as_str()) {
                            *out = Some(Ok(None));
                            continue;
                        }
                        let bounds = this.grid.bounds(*key);
                        let mut sub = Buffer::new(
                            bounds.x as i64 + ix0 as i64,
                            bounds.y as i64 + iy0 as i64,
                            rw,
                            rh,
                        );
                        let mut track = ObjectTrack::default();
                        let res = this.render_layer_objects_with(
                            state,
                            store,
                            layer,
                            scene.layer_objects_opt(layer.id.as_str()),
                            scene.layer_spatial(layer.id.as_str()),
                            &mut sub,
                            &mut track,
                            &this.bitmaps,
                        );
                        *out = Some(res.map(|()| {
                            if layer.mask_id.is_some() {
                                apply_layer_mask_warn(
                                    state,
                                    layer,
                                    &mut sub,
                                    &mut track.unsupported,
                                    store,
                                    &this.masks,
                                );
                            }
                            Some(sub)
                        }));
                    }
                });
                for (key, lidx, out) in pjobs {
                    let maybe_sub = out.expect("parallel slot")?;
                    let layer = visible_layers[lidx];
                    let Some(&(ix0, iy0, rw, rh)) = rects.get(&key) else {
                        continue;
                    };
                    if let Some(tile_entry) = stack_cache.tiles.get_mut(&key) {
                        let bounds = self.grid.bounds(key);
                        let row_len = (rw as usize) * 4;
                        let x_off = (ix0 as usize) * 4;
                        match (tile_entry.layers.get_mut(layer.id.as_str()), maybe_sub) {
                            (Some(Some((buf, nz_bounds))), Some(sub)) => {
                                let sub_px = sub.pixels();
                                let dst_px = buf.pixels_mut();
                                for dy in 0..(rh as usize) {
                                    let dst = ((iy0 as usize) + dy) * tile_stride + x_off;
                                    let src = dy * row_len;
                                    dst_px[dst..dst + row_len]
                                        .copy_from_slice(&sub_px[src..src + row_len]);
                                }
                                *nz_bounds =
                                    Self::union_subrect(Some(*nz_bounds), ix0, iy0, rw, rh)
                                        .unwrap_or(*nz_bounds);
                            }
                            (Some(slot @ None), Some(sub)) => {
                                let mut buf = Buffer::new(
                                    bounds.x as i64,
                                    bounds.y as i64,
                                    tile_side,
                                    tile_side,
                                );
                                let sub_px = sub.pixels();
                                let dst_px = buf.pixels_mut();
                                for dy in 0..(rh as usize) {
                                    let dst = ((iy0 as usize) + dy) * tile_stride + x_off;
                                    let src = dy * row_len;
                                    dst_px[dst..dst + row_len]
                                        .copy_from_slice(&sub_px[src..src + row_len]);
                                }
                                *slot =
                                    Self::buffer_nonzero_bounds(&buf, tile_side).map(|b| (buf, b));
                            }
                            (Some(slot), None) => {
                                *slot = None;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        let background = self
            .options
            .background
            .or_else(|| parse_background(&state.background));
        let bg_linear = background
            .filter(|c| c[3] > 0)
            .map(u8x4_to_linear_premul)
            .unwrap_or([0.0; 4]);

        let layer_params: Vec<(&str, BlendMode, f32, bool)> = visible_layers
            .iter()
            .filter_map(|&l| {
                let opacity = effective_layer_factors(state, l).1 as f32;
                if opacity <= 0.0 {
                    None
                } else {
                    Some((
                        l.id.as_str(),
                        BlendMode::from_name(&l.blend_mode),
                        opacity,
                        l.clipping_mask,
                    ))
                }
            })
            .collect();
        let any_clipping = layer_params.iter().any(|&(_, _, _, clip)| clip);

        let key_set: std::collections::HashSet<TileKey> = rects.keys().copied().collect();
        let max_workers = self.max_workers;
        let stack_ref = &stack_cache;
        let mut tile_refs = self.cache.tiles_mut_for_keys(&key_set);
        parallel_impl::parallel_for_chunks_mut(&mut tile_refs, max_workers, |chunk| {
            let mut scratch: Vec<f32> = Vec::new();
            let mut clip_row: Vec<f32> = if any_clipping {
                vec![0.0f32; tile_stride]
            } else {
                Vec::new()
            };
            for (key, tile) in chunk.iter_mut() {
                let Some(&(ix0, iy0, rw, rh)) = rects.get(key) else {
                    continue;
                };
                let Some(tile_entry) = stack_ref.tiles.get(key) else {
                    continue;
                };
                let sub_stride = (rw as usize) * 4;
                let total = sub_stride * (rh as usize);
                scratch.resize(total, 0.0);
                if bg_linear == [0.0; 4] {
                    scratch.fill(0.0);
                } else {
                    for px in scratch.chunks_exact_mut(4) {
                        px.copy_from_slice(&bg_linear);
                    }
                }
                for &(lid, mode, opacity, clipping_mask) in &layer_params {
                    let Some(Some((buf, (lrx, lry, lrw, lrh)))) = tile_entry.layers.get(lid) else {
                        continue;
                    };
                    let cx0 = ix0.max(*lrx);
                    let cy0 = iy0.max(*lry);
                    let cx1 = (ix0 + rw).min(lrx + lrw);
                    let cy1 = (iy0 + rh).min(lry + lrh);
                    if cx1 <= cx0 || cy1 <= cy0 {
                        continue;
                    }
                    let src_px = buf.pixels();
                    let span_len = ((cx1 - cx0) as usize) * 4;
                    for y in cy0..cy1 {
                        let s_off = (y as usize) * tile_stride + (cx0 as usize) * 4;
                        let d_off = ((y - iy0) as usize) * sub_stride + ((cx0 - ix0) as usize) * 4;
                        let src_row = &src_px[s_off..s_off + span_len];
                        let dst_row = &mut scratch[d_off..d_off + span_len];
                        if clipping_mask {
                            clip_row[..span_len].copy_from_slice(src_row);
                            crate::simd::multiply_alpha_row(&mut clip_row[..span_len], dst_row);
                            crate::simd::composite_blend_row(
                                dst_row,
                                &clip_row[..span_len],
                                opacity,
                                mode,
                            );
                        } else if mode == BlendMode::Normal {
                            crate::simd::composite_normal_row(dst_row, src_row, opacity);
                        } else {
                            crate::simd::composite_blend_row(dst_row, src_row, opacity, mode);
                        }
                    }
                }
                tile.patch_rect_f32(ix0, iy0, rw, rh, &scratch);
            }
        });

        self.layer_stack_split_cache = Some(stack_cache);
        self.advance_incremental_eligibility_version(prev_version, state_version);
        Ok(true)
    }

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
    fn other_visible_layers_have_style_or_transform(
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
    fn stroke_stamps_bbox(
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
    fn ensure_layer_split_tiles_parallel(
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
    fn stroke_stamps_bboxes(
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
    fn keys_for_bboxes(&self, bboxes: &[Bbox]) -> Vec<TileKey> {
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
    fn tile_subrect_for_bboxes(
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
    fn build_object_drag_split_tile(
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
    fn composite_split_subrect_with_active(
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
    fn object_drag_tail_eligible(obj: &yanshi_core::Object) -> bool {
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
    fn preview_symmetry_passes(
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
