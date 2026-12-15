//! 场景预索引（`PreparedScene`）、并行分带渲染管线与阶段探针。

use super::*;

/// 预分组的场景图层与对象索引：并行分带渲染时只构建一次并在所有工作线程间共享，
/// 消除每个分带重复扫描全量 `state.objects` 与重复排序的开销。
/// 同一 `DocumentState` 的单遍预建场景快照，可跨多张瓦片渲染复用。
pub struct PreparedScene<'a> {
    pub(super) alive_layers: Vec<&'a yanshi_core::Layer>,
    pub(super) alive_by_layer: Option<std::collections::HashMap<&'a str, Vec<&'a Object>>>,
    pub(super) layer_spatials:
        std::collections::HashMap<&'a str, std::sync::Arc<LayerSpatialIndex>>,
    pub(super) layer_is_empty: std::collections::HashMap<&'a str, bool>,
    pub(super) layer_is_adjustment_only: std::collections::HashMap<&'a str, bool>,
    pub(super) global_padding: u32,
    pub(super) has_local_padding: bool,
}

impl<'a> PreparedScene<'a> {
    pub(crate) fn build(renderer: &Renderer, state: &'a DocumentState) -> Self {
        let alive_layers = state.alive_layers();
        let mut global_padding = 0u32;
        for &layer in &alive_layers {
            let Some(mask_id) = &layer.mask_id else {
                continue;
            };
            let Some(mask) = state.masks.get(mask_id) else {
                continue;
            };
            if mask.is_deleted() || mask.feather <= 0.0 {
                continue;
            }
            let radius = (mask.feather / 2.0).round().max(1.0) as u32;
            global_padding = global_padding.max(radius + 1);
        }
        let mut alive_by_layer: std::collections::HashMap<&'a str, Vec<&'a Object>> =
            std::collections::HashMap::with_capacity(alive_layers.len());
        let single_layer_id = if alive_layers.len() == 1 {
            Some(alive_layers[0].id.as_str())
        } else {
            None
        };
        let mut single_layer_objs: Vec<&'a Object> = if single_layer_id.is_some() {
            Vec::with_capacity(state.objects.len())
        } else {
            Vec::new()
        };
        let mut has_local_padding = false;
        let null_value = Value::Null;
        for obj in state.objects.values() {
            if obj.deleted_by.is_some() {
                continue;
            }
            let (pad, _is_blocking, local_pad) = Renderer::classify_object_padding(
                obj,
                (state.width as f64, state.height as f64),
                &null_value,
            );
            if local_pad {
                has_local_padding = true;
            }
            global_padding = global_padding.max(pad);
            if single_layer_id == Some(obj.layer_id.as_str()) {
                single_layer_objs.push(obj);
            } else {
                alive_by_layer
                    .entry(obj.layer_id.as_str())
                    .or_default()
                    .push(obj);
            }
        }
        if let Some(id) = single_layer_id {
            if !single_layer_objs.is_empty() {
                alive_by_layer.insert(id, single_layer_objs);
            }
        }
        for objs in alive_by_layer.values_mut() {
            if !objs.is_sorted_by(|a, b| {
                (a.z_index, a.seq, a.id.as_str()) <= (b.z_index, b.seq, b.id.as_str())
            }) {
                objs.sort_unstable_by(|a, b| {
                    a.z_index
                        .cmp(&b.z_index)
                        .then_with(|| a.seq.cmp(&b.seq))
                        .then_with(|| a.id.cmp(&b.id))
                });
            }
        }
        let mut layer_spatials = std::collections::HashMap::new();
        if !env_no_layer_index() {
            layer_spatials.reserve(alive_layers.len());
            let mut stale_layers: Vec<(&str, &[&Object])> = Vec::new();
            if let Ok(guard) = renderer.layer_index.read() {
                for &layer in &alive_layers {
                    if let Some(only) = renderer.only_layer.as_deref() {
                        if layer.id != only {
                            continue;
                        }
                    } else if !layer.visible && !renderer.options.include_hidden_layers {
                        continue;
                    }
                    let objs = alive_by_layer
                        .get(layer.id.as_str())
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    if let Some(existing) = guard.get(layer.id.as_str()) {
                        if Renderer::layer_spatial_exact_match(existing, objs) {
                            layer_spatials
                                .insert(layer.id.as_str(), std::sync::Arc::clone(existing));
                            continue;
                        }
                    }
                    stale_layers.push((layer.id.as_str(), objs));
                }
            }
            if !stale_layers.is_empty() {
                if let Ok(mut guard) = renderer.layer_index.write() {
                    for (layer_id, objs) in stale_layers {
                        let spatial =
                            renderer.update_layer_spatial_locked(&mut guard, state, layer_id, objs);
                        layer_spatials.insert(layer_id, spatial);
                    }
                }
            }
        }
        let mut layer_is_empty = std::collections::HashMap::with_capacity(alive_layers.len());
        let mut layer_is_adjustment_only =
            std::collections::HashMap::with_capacity(alive_layers.len());
        for &layer in &alive_layers {
            let objs = alive_by_layer
                .get(layer.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            layer_is_empty.insert(layer.id.as_str(), objs.is_empty());
            layer_is_adjustment_only.insert(
                layer.id.as_str(),
                Renderer::layer_is_adjustment_only_for(objs),
            );
        }
        Self {
            alive_layers,
            alive_by_layer: Some(alive_by_layer),
            layer_spatials,
            layer_is_empty,
            layer_is_adjustment_only,
            global_padding,
            has_local_padding,
        }
    }

    pub(crate) fn build_cached(
        renderer: &Renderer,
        state: &'a DocumentState,
        state_version: u64,
    ) -> Self {
        if state_version != 0 && !env_no_layer_index() {
            if let Ok(guard) = renderer.scene_cache.read() {
                if let Some(cached) = guard.as_ref() {
                    if cached.state_version == state_version
                        && cached.only_layer == renderer.only_layer
                        && cached.include_hidden_layers == renderer.options.include_hidden_layers
                    {
                        let mut alive_layers = Vec::with_capacity(cached.alive_layer_ids.len());
                        let mut all_found = true;
                        for id in &cached.alive_layer_ids {
                            if let Some(layer) = state.layers.get(id) {
                                alive_layers.push(layer);
                            } else {
                                all_found = false;
                                break;
                            }
                        }
                        if all_found {
                            let mut layer_spatials =
                                std::collections::HashMap::with_capacity(alive_layers.len());
                            let mut layer_is_empty =
                                std::collections::HashMap::with_capacity(alive_layers.len());
                            let mut layer_is_adjustment_only =
                                std::collections::HashMap::with_capacity(alive_layers.len());
                            for &layer in &alive_layers {
                                let key = layer.id.as_str();
                                if let Some(sp) = cached.layer_spatials.get(key) {
                                    layer_spatials.insert(key, std::sync::Arc::clone(sp));
                                }
                                layer_is_empty.insert(
                                    key,
                                    cached.layer_is_empty.get(key).copied().unwrap_or(true),
                                );
                                layer_is_adjustment_only.insert(
                                    key,
                                    cached
                                        .layer_is_adjustment_only
                                        .get(key)
                                        .copied()
                                        .unwrap_or(false),
                                );
                            }
                            return Self {
                                alive_layers,
                                alive_by_layer: None,
                                layer_spatials,
                                layer_is_empty,
                                layer_is_adjustment_only,
                                global_padding: cached.global_padding,
                                has_local_padding: cached.has_local_padding,
                            };
                        }
                    }
                }
            }
        }
        let built = Self::build(renderer, state);
        if state_version != 0 && !env_no_layer_index() {
            let cached = CachedScene {
                state_version,
                only_layer: renderer.only_layer.clone(),
                include_hidden_layers: renderer.options.include_hidden_layers,
                alive_layer_ids: built.alive_layers.iter().map(|l| l.id.clone()).collect(),
                layer_spatials: built
                    .layer_spatials
                    .iter()
                    .map(|(&k, v)| (k.to_owned(), std::sync::Arc::clone(v)))
                    .collect(),
                layer_is_empty: built
                    .layer_is_empty
                    .iter()
                    .map(|(&k, &v)| (k.to_owned(), v))
                    .collect(),
                layer_is_adjustment_only: built
                    .layer_is_adjustment_only
                    .iter()
                    .map(|(&k, &v)| (k.to_owned(), v))
                    .collect(),
                global_padding: built.global_padding,
                has_local_padding: built.has_local_padding,
            };
            if let Ok(mut guard) = renderer.scene_cache.write() {
                *guard = Some(std::sync::Arc::new(cached));
            }
        }
        built
    }

    #[inline]
    pub(super) fn layer_objects_opt(&self, layer_id: &str) -> Option<&[&'a Object]> {
        self.alive_by_layer
            .as_ref()
            .map(|m| m.get(layer_id).map(Vec::as_slice).unwrap_or(&[]))
    }

    pub(super) fn layer_objects_or_collect(
        &self,
        state: &'a DocumentState,
        layer_id: &str,
    ) -> std::borrow::Cow<'_, [&'a Object]> {
        if let Some(objs) = self.layer_objects_opt(layer_id) {
            return std::borrow::Cow::Borrowed(objs);
        }
        if let Some(spatial) = self.layer_spatials.get(layer_id) {
            let mut out = Vec::with_capacity(spatial.entries.len());
            for entry in &spatial.entries {
                if let Some(obj) = state.objects.get(&entry.id) {
                    out.push(obj);
                }
            }
            return std::borrow::Cow::Owned(out);
        }
        std::borrow::Cow::Owned(Vec::new())
    }

    #[inline]
    pub(super) fn layer_is_empty(&self, layer_id: &str) -> bool {
        self.layer_is_empty.get(layer_id).copied().unwrap_or(true)
    }

    #[inline]
    pub(super) fn layer_is_adjustment_only(&self, layer_id: &str) -> bool {
        self.layer_is_adjustment_only
            .get(layer_id)
            .copied()
            .unwrap_or(false)
    }

    #[inline]
    pub(super) fn layer_spatial(&self, layer_id: &str) -> Option<&LayerSpatialIndex> {
        self.layer_spatials
            .get(layer_id)
            .map(std::sync::Arc::as_ref)
    }

    /// 整篇文档的全局滤镜外扩半径（与 `Renderer::filter_padding` 同口径）。
    #[inline]
    pub fn global_padding(&self) -> u32 {
        self.global_padding
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod parallel_impl {
    use super::*;
    use crate::rows::{split_bands, MAX_WORKERS, MIN_BAND_ROWS};

    /// **★★★ 输出量化的**带数**✗ 默认**与渲染分带一致**✗ 可用诊断开关单独放大** ★★★**
    pub fn quantize_workers(explicit: Option<usize>) -> usize {
        if let Some(bands) = std::env::var("YANSHI_QUANTIZE_BANDS")
            .ok()
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .filter(|value| *value >= 1)
        {
            return bands.clamp(1, MAX_WORKERS);
        }
        workers(explicit)
    }

    /// 本次可用的 worker 上限（显式覆盖优先，其次可用核数）。
    pub fn workers(explicit: Option<usize>) -> usize {
        explicit
            .unwrap_or_else(|| {
                let cap = std::env::var("YANSHI_BAND_CAP")
                    .ok()
                    .and_then(|raw| raw.trim().parse::<usize>().ok())
                    .filter(|value| *value >= 1)
                    .unwrap_or(DEFAULT_BAND_CAP);
                std::thread::available_parallelism()
                    .map(|value| value.get())
                    .unwrap_or(1)
                    .min(cap)
            })
            .max(1)
    }

    /// 并行渲染 `region`：返回**恰好覆盖 `region`** 的缓冲、合并后的统计、各阶段耗时、实际块数。
    #[allow(clippy::too_many_arguments)]
    pub fn render_region<'a>(
        renderer: &Renderer,
        state: &'a DocumentState,
        store: &dyn BlobStore,
        region: &Bbox,
        padding: u32,
        band_padding: u32,
        background: Option<[u8; 4]>,
        workers: usize,
        step: u32,
        prepared: &PreparedScene<'a>,
    ) -> Result<(Buffer, RenderStats, RenderProbe, usize)> {
        let rx = region.x.floor() as i64;
        let ry = region.y.floor() as i64;
        let step_i = step as i64;
        let rw = ((region.x + region.w).ceil() as i64 - rx).max(0) as u32;
        let rh = ((region.y + region.h).ceil() as i64 - ry).max(0) as u32;
        let empty_stats = RenderStats {
            filter_padding: padding,
            ..RenderStats::default()
        };
        if rw == 0 || rh == 0 {
            return Ok((
                Buffer::new_stepped(rx, ry, 0, 0, step),
                empty_stats,
                RenderProbe::default(),
                0,
            ));
        }
        let lw = rw.div_ceil(step);
        let lh = rh.div_ceil(step);
        let wanted = workers.min(MAX_WORKERS);
        let by_rows = (lh / MIN_BAND_ROWS).max(1) as usize;
        let bands = split_bands(lh, wanted.min(by_rows));
        let chunks = bands.len();
        let probe_on_par = env_render_probe();
        let t_pool = crate::probe::ProbeClock::now();
        renderer.buffer_pool.begin_render_with(chunks, 2);
        if probe_on_par {
            eprintln!(
                "PROBE 缓冲池 区域={}x{} chunks={} 总={:?}",
                rw,
                rh,
                chunks,
                t_pool.elapsed()
            );
        }

        let t_alloc = crate::probe::ProbeClock::now();
        let mut out = Buffer::new_stepped(rx, ry, lw, lh, step);
        if probe_on_par {
            eprintln!(
                "PROBE 输出分配 区域={}x{} 总={:?}",
                rw,
                rh,
                t_alloc.elapsed()
            );
        }
        let stride = lw as usize * 4;
        let mut slices: Vec<(&mut [f32], (u32, u32))> = Vec::with_capacity(chunks);
        {
            let mut rest: &mut [f32] = out.pixels_mut();
            for &band in &bands {
                let len = band.1 as usize * stride;
                let (head, tail) = rest.split_at_mut(len);
                slices.push((head, band));
                rest = tail;
            }
        }

        let bitmaps = &renderer.bitmaps;
        let prepared_ref = prepared;
        let t_scope = crate::probe::ProbeClock::now();
        let results: Vec<Result<(RenderStats, ObjectTrack<'a>, RenderProbe)>> = std::thread::scope(
            |scope| {
                let bitmaps_ref = bitmaps;
                let run_band = move |destination: &mut [f32],
                                     row_start: u32,
                                     rows: u32|
                      -> Result<(RenderStats, ObjectTrack<'a>, RenderProbe)> {
                    let band = Bbox::new(
                        rx as f64,
                        (ry + row_start as i64 * step_i) as f64,
                        rw as f64,
                        rows as f64 * step as f64,
                    );
                    if let Some(path) = env_below_probe() {
                        use std::io::Write;
                        if let Ok(mut f) = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(path)
                        {
                            let line = format!(
                                "BAND_START thread={:?} y={} rows={} t_ns={} region=({},{},{},{})\n",
                                std::thread::current().id(),
                                ry + row_start as i64,
                                rows,
                                std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_nanos())
                                    .unwrap_or(0),
                                rx, ry, rw, rh,
                            );
                            let _ = f.write_all(line.as_bytes());
                        }
                    }
                    let mut stats = RenderStats {
                        filter_padding: padding,
                        ..RenderStats::default()
                    };
                    stats.parallel_workers = chunks;
                    stats.parallel_chunks = chunks;
                    let mut track = ObjectTrack::default();
                    let mut probe = RenderProbe::default();
                    let buffer = renderer.render_accumulation(
                        state,
                        store,
                        &band,
                        band_padding,
                        background,
                        &mut stats,
                        &mut track,
                        &mut probe,
                        bitmaps_ref,
                        &renderer.below,
                        step,
                        Some(prepared_ref),
                    )?;
                    stats.absorb(&track);
                    let (origin_x, origin_y) = buffer.origin();
                    let source_x = ((rx - origin_x) / step_i) as usize;
                    let source_y = ((band.y as i64 - origin_y) / step_i) as usize;
                    let source_width = buffer.width() as usize;
                    let source = buffer.as_f32();
                    for row in 0..rows as usize {
                        let from = ((source_y + row) * source_width + source_x) * 4;
                        let to = row * stride;
                        destination[to..to + stride]
                            .copy_from_slice(&source[from..from + stride]);
                    }
                    Ok((stats, track, probe))
                };
                let mut iter = slices.into_iter();
                let first_band = iter.next();
                let mut handles = Vec::with_capacity(chunks.saturating_sub(1));
                for (destination, (row_start, rows)) in iter {
                    if probe_on_par {
                        eprintln!(
                            "PROBE 线程段 区域={}x{} chunks={} 总={:?}",
                            rw,
                            rh,
                            chunks,
                            t_scope.elapsed()
                        );
                    }
                    handles.push(scope.spawn(move || run_band(destination, row_start, rows)));
                }
                let mut out_results = Vec::with_capacity(chunks);
                if let Some((destination, (row_start, rows))) = first_band {
                    crate::brush::reset_dab_cache_stroke();
                    out_results.push(run_band(destination, row_start, rows));
                }
                for handle in handles {
                    out_results.push(match handle.join() {
                        Ok(result) => result,
                        Err(_) => Err(YanshiError::new(
                            yanshi_core::ErrorCode::Degraded,
                            yanshi_core::ErrorContext::detail(
                                "并行渲染的 worker 线程 panic；本次渲染未完成",
                            ),
                        )),
                    });
                }
                out_results
            },
        );

        let mut merged_track = ObjectTrack::default();
        let mut merged_stats = empty_stats;
        let mut merged_probe = RenderProbe::default();
        for result in results {
            let (stats, track, probe) = result?;
            merged_stats.layers = merged_stats.layers.max(stats.layers);
            merged_stats.layer_buffers_allocated += stats.layer_buffers_allocated;
            merged_stats.layer_buffers_reused += stats.layer_buffers_reused;
            merged_stats.below_tiles_measured |= stats.below_tiles_measured;
            if stats.below_tiles_measured {
                merged_stats.below_want_bbox = stats.below_want_bbox;
            }
            merged_stats.below_tiles_wanted += stats.below_tiles_wanted;
            merged_stats.below_tiles_available += stats.below_tiles_available;
            merged_stats.below_tiles_reused += stats.below_tiles_reused;
            merged_stats.below_tiles_missing += stats.below_tiles_missing;
            if let Some(b) = stats.below_recompute_bbox {
                merged_stats.below_recompute_bbox = Some(match merged_stats.below_recompute_bbox {
                    None => b,
                    Some(m) => {
                        let x0 = m.0.min(b.0);
                        let y0 = m.1.min(b.1);
                        let x1 = (m.0 + m.2).max(b.0 + b.2);
                        let y1 = (m.1 + m.3).max(b.1 + b.3);
                        (x0, y0, x1 - x0, y1 - y0)
                    }
                });
            }
            merged_track.merge(track);
            merged_probe.fill += probe.fill;
            merged_probe.render += probe.render;
            merged_probe.composite += probe.composite;
        }
        merged_stats.absorb(&merged_track);
        Ok((out, merged_stats, merged_probe, chunks))
    }

    /// **输出量化 + sRGB 编码**（按行并行）。
    pub fn quantize_to_rgba8(
        buffer: &Buffer,
        background: Option<[u8; 4]>,
        workers: usize,
    ) -> Vec<u8> {
        let width = buffer.width() as usize;
        let height = buffer.height() as usize;
        if width == 0 || height == 0 || workers <= 1 || width * height < PARALLEL_MIN_PIXELS {
            return buffer.to_rgba8_quantized(background);
        }
        #[cfg(feature = "gpu")]
        {
            if let Some(gpu) = // **∴ 这里**拿不到 blob 哈希**✗（**第 475 轮查明 ✓）：
                buffer.try_quantize_on_gpu_keyed(width * height, background, None)
            {
                return gpu;
            }
        }
        let mut out = vec![0u8; width * height * 4];
        let source = buffer.as_f32();
        let bg_linear = background.map(crate::color::background_linear_premul);
        let bands = split_bands(height as u32, workers.clamp(1, MAX_WORKERS));
        let mut jobs: Vec<(&mut [u8], usize, usize)> = Vec::with_capacity(bands.len());
        let mut rest: &mut [u8] = &mut out;
        for (row_start, rows) in bands {
            let len = rows as usize * width * 4;
            let (head, tail) = rest.split_at_mut(len);
            jobs.push((head, row_start as usize, rows as usize));
            rest = tail;
        }
        std::thread::scope(|scope| {
            for (destination, row_start, rows) in jobs {
                scope.spawn(move || {
                    crate::rows::encode_quantized_rows(
                        source,
                        destination,
                        row_start,
                        rows,
                        width,
                        bg_linear,
                    );
                });
            }
        });
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn composite_within_bands(
        dst_pixels: &mut [f32],
        dst_y0: usize,
        dst_x0: usize,
        dst_row_len: usize,
        src_pixels: &[f32],
        src_y0: usize,
        src_x0: usize,
        src_row_len: usize,
        rows: usize,
        cols: usize,
        factor: f32,
        mode: BlendMode,
    ) -> bool {
        let workers = workers(None).min(MAX_WORKERS);
        if workers <= 1 || cols * rows < crate::rows::PARALLEL_MIN_PIXELS {
            return false;
        }
        let bands = split_bands(rows as u32, workers);
        if bands.len() <= 1 {
            return false;
        }
        let row_floats = cols * 4;
        let mut rest = &mut dst_pixels[dst_y0 * dst_row_len..(dst_y0 + rows) * dst_row_len];
        let mut jobs: Vec<(usize, &mut [f32])> = Vec::with_capacity(bands.len());
        for (rel_y, band_rows) in &bands {
            let (head, tail) = rest.split_at_mut(*band_rows as usize * dst_row_len);
            jobs.push((*rel_y as usize, head));
            rest = tail;
        }
        std::thread::scope(|scope| {
            for (rel_y, dst_band) in jobs {
                scope.spawn(move || {
                    let band_rows = dst_band.len() / dst_row_len;
                    for r in 0..band_rows {
                        let sy = src_y0 + rel_y + r;
                        let s_off = sy * src_row_len + src_x0 * 4;
                        let d_off = r * dst_row_len + dst_x0 * 4;
                        crate::simd::composite_blend_row(
                            &mut dst_band[d_off..d_off + row_floats],
                            &src_pixels[s_off..s_off + row_floats],
                            factor,
                            mode,
                        );
                    }
                });
            }
        });
        true
    }

    /// 跨多张未缓存瓦片的线程级工作窃取批量渲染（单次 `thread::scope`、主线程复用、并行预热 RGBA8）。
    pub fn render_tiles_batch<'a>(
        renderer: &Renderer,
        state: &'a DocumentState,
        store: &dyn BlobStore,
        keys: &[TileKey],
        scene: &PreparedScene<'a>,
        background: Option<[u8; 4]>,
        background_for_rgba8: Option<[u8; 4]>,
    ) -> Result<Vec<Tile>> {
        let count = keys.len();
        let worker_count = workers(renderer.max_workers).min(count).max(1);
        renderer.buffer_pool.begin_render_with(worker_count, 2);
        if worker_count == 1 {
            let mut out = Vec::with_capacity(count);
            for &key in keys {
                crate::brush::reset_dab_cache_stroke();
                out.push(renderer.render_single_tile_direct(
                    state,
                    store,
                    key,
                    scene,
                    background,
                    background_for_rgba8,
                )?);
            }
            return Ok(out);
        }
        let next_idx = std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<std::sync::Mutex<Option<Result<Tile>>>> =
            (0..count).map(|_| std::sync::Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            let run_worker = || loop {
                let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if idx >= count {
                    break;
                }
                crate::brush::reset_dab_cache_stroke();
                let res = renderer.render_single_tile_direct(
                    state,
                    store,
                    keys[idx],
                    scene,
                    background,
                    background_for_rgba8,
                );
                if let Ok(mut guard) = slots[idx].lock() {
                    *guard = Some(res);
                }
            };
            let mut handles = Vec::with_capacity(worker_count - 1);
            for _ in 1..worker_count {
                handles.push(scope.spawn(run_worker));
            }
            run_worker();
            for handle in handles {
                let _ = handle.join();
            }
        });
        let mut out = Vec::with_capacity(count);
        for slot in slots {
            let res = slot
                .into_inner()
                .ok()
                .and_then(|opt| opt)
                .unwrap_or_else(|| {
                    Err(YanshiError::new(
                        yanshi_core::ErrorCode::Degraded,
                        yanshi_core::ErrorContext::detail("并行瓦片渲染工作线程异常中止"),
                    ))
                })?;
            out.push(res);
        }
        Ok(out)
    }

    /// 按线程数切分可变切片并行执行（每个工作线程处理一块，便于复用线程局部暂存缓冲）。
    pub fn parallel_for_chunks_mut<T: Send, F: Fn(&mut [T]) + Sync>(
        items: &mut [T],
        max_workers: Option<usize>,
        f: F,
    ) {
        let worker_count = workers(max_workers).min(items.len());
        if worker_count <= 1 {
            if !items.is_empty() {
                f(items);
            }
            return;
        }
        let chunk_size = items.len().div_ceil(worker_count);
        std::thread::scope(|scope| {
            let mut chunks = items.chunks_mut(chunk_size);
            let first = chunks.next();
            let mut handles = Vec::with_capacity(worker_count.saturating_sub(1));
            for chunk in chunks {
                let f_ref = &f;
                handles.push(scope.spawn(move || f_ref(chunk)));
            }
            if let Some(chunk) = first {
                f(chunk);
            }
            for h in handles {
                let _ = h.join();
            }
        });
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) mod parallel_impl {
    use super::*;

    /// wasm：永远串行。
    pub const fn workers(_explicit: Option<usize>) -> usize {
        1
    }

    /// **★ wasm：输出量化也**永远串行**✗ ★**（**第 247 轮 ✓）
    pub const fn quantize_workers(_explicit: Option<usize>) -> usize {
        1
    }

    /// 串行回退（本目标上 `workers()` 恒为 1，因此调用点不会走到这里；保留它是为了让
    #[allow(clippy::too_many_arguments)]
    pub fn render_region<'a>(
        renderer: &Renderer,
        state: &'a DocumentState,
        store: &dyn BlobStore,
        region: &Bbox,
        padding: u32,
        _band_padding: u32,
        background: Option<[u8; 4]>,
        _workers: usize,
        step: u32,
        prepared: &PreparedScene<'a>,
    ) -> Result<(Buffer, RenderStats, RenderProbe, usize)> {
        let mut stats = RenderStats {
            filter_padding: padding,
            ..RenderStats::default()
        };
        let mut track = ObjectTrack::default();
        let mut probe = RenderProbe::default();
        renderer.buffer_pool.begin_render(1);
        let buffer = renderer.render_accumulation(
            state,
            store,
            region,
            padding,
            background,
            &mut stats,
            &mut track,
            &mut probe,
            &renderer.bitmaps,
            &renderer.below,
            step,
            Some(prepared),
        )?;
        stats.absorb(&track);
        Ok((buffer.crop(region), stats, probe, 1))
    }

    /// wasm 串行回退：单块直接执行。
    pub fn parallel_for_chunks_mut<T: Send, F: Fn(&mut [T]) + Sync>(
        items: &mut [T],
        _max_workers: Option<usize>,
        f: F,
    ) {
        if !items.is_empty() {
            f(items);
        }
    }

    /// **串行**输出量化 + sRGB 编码（wasm 上没有线程 ⇒ 逐行顺序处理）。
    pub fn quantize_to_rgba8(
        buffer: &Buffer,
        background: Option<[u8; 4]>,
        _workers: usize,
    ) -> Vec<u8> {
        buffer.to_rgba8_quantized(background)
    }

    #[allow(clippy::too_many_arguments)]
    pub const fn composite_within_bands(
        _dst_pixels: &mut [f32],
        _dst_y0: usize,
        _dst_x0: usize,
        _dst_row_len: usize,
        _src_pixels: &[f32],
        _src_y0: usize,
        _src_x0: usize,
        _src_row_len: usize,
        _rows: usize,
        _cols: usize,
        _factor: f32,
        _mode: BlendMode,
    ) -> bool {
        false
    }

    pub fn render_tiles_batch<'a>(
        renderer: &Renderer,
        state: &'a DocumentState,
        store: &dyn BlobStore,
        keys: &[TileKey],
        scene: &PreparedScene<'a>,
        background: Option<[u8; 4]>,
        background_for_rgba8: Option<[u8; 4]>,
    ) -> Result<Vec<Tile>> {
        renderer.buffer_pool.begin_render(1);
        let mut out = Vec::with_capacity(keys.len());
        for &key in keys {
            crate::brush::reset_dab_cache_stroke();
            out.push(renderer.render_single_tile_direct(
                state,
                store,
                key,
                scene,
                background,
                background_for_rgba8,
            )?);
        }
        Ok(out)
    }
}

/// **worker 上限策略的单一入口**：显式覆盖优先，其次可用核数；wasm 上恒为 1。
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use parallel_impl::workers;

#[cfg(not(target_arch = "wasm32"))]
pub(super) mod stage_probe {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    /// 是否启用（环境变量只读一次）。
    pub fn enabled() -> bool {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        *ENABLED.get_or_init(super::env_render_probe)
    }

    /// **入口记录**（第 835 轮 ✓）：`report` 只有一处调用 ✓ ⇒ 分不开"一次请求两条渲染" ✗
    pub fn enter(region: (i64, i64, u32, u32)) {
        if enabled() {
            let mut frames = Vec::new();
            let bt = std::backtrace::Backtrace::force_capture();
            for line in format!("{bt}").lines().skip(1).take(14) {
                let line = line.trim();
                if line.starts_with("at ") || line.contains("yanshi") {
                    frames.push(line.to_owned());
                }
            }
            eprintln!(
                "PROBE 进入 区域={}x{}@{},{} 调用点: {}",
                region.2,
                region.3,
                region.0,
                region.1,
                frames.join(" ← ")
            );
        }
    }

    /// 一个计时点；未启用时不取时间。
    pub struct Stage(Option<Instant>);

    impl Stage {
        pub fn start() -> Self {
            Stage(if enabled() {
                Some(Instant::now())
            } else {
                None
            })
        }
        pub fn stop(&mut self) -> Duration {
            match self.0.take() {
                Some(started) => started.elapsed(),
                None => Duration::ZERO,
            }
        }
    }

    /// 按对象累计耗时（诊断用）。
    #[derive(Default)]
    pub struct ObjectTimings {
        entries: Vec<(String, Duration, u32)>,
    }

    impl ObjectTimings {
        /// 记录一次对象渲染耗时。
        pub fn record(&mut self, label: &str, elapsed: Duration) {
            if !enabled() {
                return;
            }
            match self.entries.iter_mut().find(|entry| entry.0 == label) {
                Some(entry) => {
                    entry.1 += elapsed;
                    entry.2 += 1;
                }
                None => self.entries.push((label.to_owned(), elapsed, 1)),
            }
        }

        /// 按总耗时降序打印（最多 8 项）。
        pub fn report(&self) {
            if !enabled() || self.entries.is_empty() {
                return;
            }
            let mut entries = self.entries.clone();
            entries.sort_by_key(|entry| std::cmp::Reverse(entry.1));
            let mut line = String::from("  对象耗时:");
            for (label, total, count) in entries.iter().take(16) {
                line.push_str(&format!(" {label}={total:?}×{count}"));
            }
            eprintln!("{line}");
        }
    }

    /// 打印各阶段耗时。
    pub fn report(
        has_background: bool,
        fill: Duration,
        layers: Duration,
        composite: Duration,
        crop: Duration,
        quantize: Duration,
        scope: (i64, i64, u32, u32, usize, usize),
    ) {
        if enabled() {
            eprintln!(
                "PROBE 区域={}x{}@{},{} 对象={} 裁掉={} 有背景={has_background} \
                 填充={fill:?} 图层={layers:?} 合成={composite:?} 裁剪+存tile={crop:?} 量化={quantize:?} \
                 印章累计={} ★印章耗时={:.1}ms★",
                scope.2, scope.3, scope.0, scope.1, scope.4, scope.5,
                crate::render::stamps_done(),
                crate::brush::stamps_ns() as f64 / 1e6
            );
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) mod stage_probe {
    use std::time::Duration;

    /// 空计时点。
    pub struct Stage;

    impl Stage {
        pub const fn start() -> Self {
            Stage
        }
        pub const fn stop(&mut self) -> Duration {
            Duration::ZERO
        }
    }

    /// wasm32 上探针恒关。
    pub const fn enabled() -> bool {
        false
    }

    /// wasm32 上不记录对象耗时。
    #[derive(Default)]
    pub struct ObjectTimings;

    impl ObjectTimings {
        pub const fn record(&mut self, _label: &str, _elapsed: Duration) {}
        pub const fn report(&self) {}
    }

    /// **入口记录（wasm32 上是空操作 ✓）** ✓：真实现会打区域与调用点 ✓。
    pub const fn enter(_region: (i64, i64, u32, u32)) {}

    /// 空报告。
    pub fn report(
        _has_background: bool,
        _fill: Duration,
        _layers: Duration,
        _composite: Duration,
        _crop: Duration,
        _quantize: Duration,
        _scope: (i64, i64, u32, u32, usize, usize),
    ) {
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn object_probe_label(object: &Object, primitive: &Primitive) -> String {
    let kind = object.data.get("kind").and_then(Value::as_str);
    let label = match primitive {
        Primitive::Filter { name, .. } => format!("filter:{name}"),
        Primitive::Adjustment { kind, .. } => format!("adjustment:{}", kind.as_str()),
        Primitive::Liquify { mode, .. } => format!("liquify:{mode}"),
        Primitive::Retouch { kind, .. } => format!("retouch:{kind}"),
        Primitive::Stroke { .. } => "stroke".to_owned(),
        Primitive::RasterPatch { .. } => "raster_patch".to_owned(),
        Primitive::Unsupported { reason } => {
            format!(
                "unsupported:{}",
                reason.split('：').next().unwrap_or(reason).trim()
            )
        }
        other => {
            let name = format!("{other:?}");
            let short = name
                .split([' ', '{'])
                .next()
                .unwrap_or(name.as_str())
                .to_owned();
            format!("primitive:{short}")
        }
    };
    match kind {
        Some(kind) => kind.to_owned(),
        None => label,
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn object_probe_label(_object: &Object, _primitive: &Primitive) -> String {
    String::new()
}
