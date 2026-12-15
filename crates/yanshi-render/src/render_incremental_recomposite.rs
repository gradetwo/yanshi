//! `Renderer` 图层属性/堆叠/重排/蒙版/跨层移动的局部重合成路径（由 `render_incremental.rs` 拆分）。

use super::*;

impl Renderer {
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
}
