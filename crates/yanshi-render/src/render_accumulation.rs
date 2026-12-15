//! `Renderer` 图层循环与区域积累核心（由 `render.rs` 拆分）。

use super::*;

impl Renderer {
    /// **区域渲染的公共内核**：在「区域 + 外扩」的缓冲上跑完整的图层循环，返回该缓冲（不裁剪）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_accumulation<'a>(
        &self,
        state: &'a DocumentState,
        store: &dyn BlobStore,
        region: &Bbox,
        padding: u32,
        background: Option<[u8; 4]>,
        stats: &mut RenderStats,
        track: &mut ObjectTrack<'a>,
        probe: &mut RenderProbe,
        bitmaps: &BitmapCache,
        below: &std::sync::RwLock<Option<BelowTiles>>,
        step: u32,
        prepared: Option<&PreparedScene<'a>>,
    ) -> Result<Buffer> {
        struct AccTimer {
            started: crate::probe::ProbeClock,
            label: String,
            on: bool,
            setup: Option<std::time::Duration>,
            after_loop: Option<std::time::Duration>,
            after_cache: Option<std::time::Duration>,
        }
        impl Drop for AccTimer {
            fn drop(&mut self) {
                if self.on {
                    let total = self.started.elapsed();
                    eprintln!("PROBE 累计 区域={} 总={:?}", self.label, total);
                    if let (Some(setup), Some(after_loop)) = (self.setup, self.after_loop) {
                        let tail = total.saturating_sub(after_loop);
                        eprintln!(
                            "PROBE 每带分段 区域={} 建立={setup:?}（**循环之前 ✓）｜循环={after_loop:?}｜收尾={tail:?}｜合计={total:?}",
                            self.label
                        );
                        if let Some(after_cache) = self.after_cache {
                            let cache = after_cache.saturating_sub(after_loop);
                            let rest = total.saturating_sub(after_cache);
                            eprintln!(
                                "PROBE 收尾细分 区域={} ★below缓存写={cache:?}★｜其余={rest:?}",
                                self.label
                            );
                        }
                    }
                }
            }
        }
        let acc_probe_on = env_render_probe();
        let mut _acc_timer = AccTimer {
            started: crate::probe::ProbeClock::now(),
            label: if acc_probe_on {
                format!("{}x{}", region.w as u32, region.h as u32)
            } else {
                String::new()
            },
            on: acc_probe_on,
            setup: None,
            after_loop: None,
            after_cache: None,
        };
        let padded = Bbox::new(
            region.x - padding as f64,
            region.y - padding as f64,
            region.w + padding as f64 * 2.0,
            region.h + padding as f64 * 2.0,
        );
        let origin_x = padded.x.floor() as i64;
        let origin_y = padded.y.floor() as i64;
        let step_i = step as i64;
        let width = (crate::buffer::div_ceil_i64(
            ((padded.x + padded.w).ceil() as i64 - origin_x).max(0),
            step_i,
        )) as u32;
        let height = (crate::buffer::div_ceil_i64(
            ((padded.y + padded.h).ceil() as i64 - origin_y).max(0),
            step_i,
        )) as u32;

        let mut probe_fill_stage = stage_probe::Stage::start();
        let mut accumulation = match background {
            Some(color) if color[3] > 0 => Buffer::filled_stepped(
                origin_x,
                origin_y,
                width,
                height,
                u8x4_to_linear_premul(color),
                step,
            ),
            _ => Buffer::new_stepped(origin_x, origin_y, width, height, step),
        };
        probe.fill += probe_fill_stage.stop();

        let owned_scene = if prepared.is_none() {
            Some(PreparedScene::build(self, state))
        } else {
            None
        };
        let scene: &PreparedScene<'_> = prepared.unwrap_or_else(|| owned_scene.as_ref().unwrap());
        let alive_layers = scene.alive_layers.as_slice();
        let mut visible_layers: Vec<&yanshi_core::Layer> = Vec::with_capacity(alive_layers.len());
        let mut except_seen = false;
        let need_except_check = step == 1 && self.only_layer.is_none() && alive_layers.len() > 1;
        let smudge_region = Bbox::new(
            origin_x as f64 - 1.0,
            origin_y as f64 - 1.0,
            (width as f64) * (step as f64) + 2.0,
            (height as f64) * (step as f64) + 2.0,
        );
        {
            let mut prep_cache_guard = None;
            for &layer in alive_layers {
                if let Some(only) = self.only_layer.as_deref() {
                    if layer.id != only {
                        continue;
                    }
                } else if !layer.visible && !self.options.include_hidden_layers {
                    continue;
                }
                if layer.clipping_mask {
                    except_seen = true;
                }
                if scene.layer_is_adjustment_only(layer.id.as_str()) {
                    except_seen = true;
                }
                let mask_is_path_ref = layer
                    .mask_id
                    .as_deref()
                    .and_then(|m| state.masks.get(m))
                    .map(|mask| mask_shape_is_path_reference(&mask.shape))
                    .unwrap_or(false);
                if mask_is_path_ref {
                    except_seen = true;
                }
                if layer.blend_mode.eq_ignore_ascii_case("behind")
                    || layer.blend_mode.eq_ignore_ascii_case("erase")
                {
                    except_seen = true;
                }
                let is_group = matches!(layer.layer_type, yanshi_core::LayerType::LayerGroup);
                if layer.parent_id.is_some() || is_group {
                    except_seen = true;
                }
                if is_group && (layer.opacity - 1.0).abs() > f64::EPSILON {
                    except_seen = true;
                }
                if let Some(spatial) = scene.layer_spatial(layer.id.as_str()) {
                    let layer_objs_opt = scene.layer_objects_opt(layer.id.as_str());
                    let mut check_idx = |idx: usize| {
                        let plan = spatial.entries[idx].plan;
                        let outside = !plan.whole_layer
                            && !plan.live
                            && plan.bbox.is_some_and(|bbox| {
                                !(bbox.w > 0.0 && bbox.h > 0.0 && bbox.intersects(&smudge_region))
                            });
                        if outside {
                            return;
                        }
                        let obj = match layer_objs_opt {
                            Some(objs) => objs[idx],
                            None => match state.objects.get(&spatial.entries[idx].id) {
                                Some(o) => o,
                                None => return,
                            },
                        };
                        if obj.object_type == yanshi_core::ObjectType::RasterPatch {
                            return;
                        }
                        stats.objects_smudge_scanned += 1;
                        if need_except_check
                            && !except_seen
                            && (value_mentions_canvas_brush(&obj.data)
                                || value_mentions_canvas_brush(&obj.metadata))
                        {
                            except_seen = true;
                        }
                    };
                    match spatial.query_candidates(&smudge_region) {
                        SpatialCandidates::All => {
                            for idx in 0..spatial.entries.len() {
                                check_idx(idx);
                            }
                        }
                        SpatialCandidates::Slice(indices) => {
                            for &idx in indices {
                                check_idx(idx as usize);
                            }
                        }
                        SpatialCandidates::Owned(indices) => {
                            for idx in indices {
                                check_idx(idx as usize);
                            }
                        }
                    }
                } else {
                    if self.prep_cache_enabled && prep_cache_guard.is_none() {
                        prep_cache_guard = self.prep_cache.lock().ok();
                    }
                    let layer_objs = scene.layer_objects_or_collect(state, layer.id.as_str());
                    for &obj in layer_objs.as_ref() {
                        if obj.object_type == yanshi_core::ObjectType::RasterPatch {
                            continue;
                        }
                        let outside = Self::early_bbox_with_cache(
                            prep_cache_guard.as_deref_mut(),
                            state,
                            obj,
                        )
                        .is_some_and(|bbox| {
                            !(bbox.w > 0.0 && bbox.h > 0.0 && bbox.intersects(&smudge_region))
                        });
                        if outside {
                            continue;
                        }
                        stats.objects_smudge_scanned += 1;
                        if need_except_check
                            && !except_seen
                            && (value_mentions_canvas_brush(&obj.data)
                                || value_mentions_canvas_brush(&obj.metadata))
                        {
                            except_seen = true;
                        }
                    }
                }
                visible_layers.push(layer);
            }
        }
        let split = match self.options.active_layer.as_ref() {
            Some(active) => visible_layers
                .iter()
                .position(|layer| layer.id == *active)
                .unwrap_or(visible_layers.len().saturating_sub(1)),
            None => visible_layers.len().saturating_sub(1),
        };
        let below_has_content = visible_layers
            .iter()
            .take(split)
            .any(|layer| !scene.layer_is_empty(layer.id.as_str()));
        let probe_path = env_below_probe();
        let cacheable = step == 1 && split > 0 && !except_seen;
        let above_wanted = cacheable
            && visible_layers
                .get(split)
                .is_some_and(|layer| layer.opacity < 1.0);
        // 仅当真正需要 below/above 缓存签名（或探针开启）时才加锁并生成对象指纹，
        // 单层文档、降采样预览（step > 1）、active_layer 本体及非半透明上层完全零开销跳过。
        let need_below_sig = split > 0 && (cacheable || probe_path.is_some());
        let need_above_sig = above_wanted && split + 1 < visible_layers.len();
        let (sig, above_sig) = if need_below_sig || need_above_sig {
            let below_objs: Vec<_> = if need_below_sig {
                visible_layers[..split]
                    .iter()
                    .map(|&layer| scene.layer_objects_or_collect(state, layer.id.as_str()))
                    .collect()
            } else {
                Vec::new()
            };
            let above_objs: Vec<_> = if need_above_sig {
                visible_layers[split + 1..]
                    .iter()
                    .map(|&layer| scene.layer_objects_or_collect(state, layer.id.as_str()))
                    .collect()
            } else {
                Vec::new()
            };
            let all_slices: Vec<&[&Object]> = below_objs
                .iter()
                .chain(above_objs.iter())
                .map(|objs| objs.as_ref())
                .collect();
            self.ensure_fp_cache_populated(&all_slices);
            let fp_cache_guard = self.fp_cache.read().ok();
            let sig = if need_below_sig {
                visible_layers[..split]
                    .iter()
                    .zip(below_objs.iter())
                    .map(|(&layer, objs)| {
                        Self::build_layer_sig(
                            layer,
                            objs.as_ref(),
                            state,
                            fp_cache_guard.as_deref(),
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let above_sig = if need_above_sig {
                visible_layers[split + 1..]
                    .iter()
                    .zip(above_objs.iter())
                    .map(|(&layer, objs)| {
                        Self::build_layer_sig(
                            layer,
                            objs.as_ref(),
                            state,
                            fp_cache_guard.as_deref(),
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };
            (sig, above_sig)
        } else {
            (Vec::new(), Vec::new())
        };
        if let Some(probe) = probe_path {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(probe)
            {
                let mut sig_hash: u64 = 0xcbf2_9ce4_8422_2325;
                for item in &sig {
                    for byte in item.as_bytes() {
                        sig_hash ^= *byte as u64;
                        sig_hash = sig_hash.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                    sig_hash ^= 0xff;
                    sig_hash = sig_hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
                let visible_layer_ids: Vec<&str> =
                    visible_layers.iter().map(|l| l.id.as_str()).collect();
                let line = format!(
                    "split_ids len={} active={:?} ids={:?} split={} sig_len={} sig_fnv={:016x}\n",
                    visible_layer_ids.len(),
                    self.options.active_layer,
                    visible_layer_ids,
                    split,
                    sig.len(),
                    sig_hash
                );
                let _ = f.write_all(line.as_bytes());
            }
        }
        let req_id = RENDER_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut above_acc: Option<crate::buffer::Buffer> = None;
        let mut above_ready = false;
        let mut want_tiles: Vec<(i64, i64)> = Vec::new();
        let mut reused = false;
        let probe_below_on = env_render_probe();
        let t_below = crate::probe::ProbeClock::now();
        let mut partial_below: Option<yanshi_core::Bbox> = None;
        let mut partial_below_regions: Vec<yanshi_core::Bbox> = Vec::new();
        let want = accumulation.bbox();
        if cacheable {
            want_tiles.clear();
            {
                let x0 = (want.x.floor() as i64).div_euclid(BELOW_TILE);
                let y0 = (want.y.floor() as i64).div_euclid(BELOW_TILE);
                let x1 = ((want.x + want.w).ceil() as i64 - 1).div_euclid(BELOW_TILE);
                let y1 = ((want.y + want.h).ceil() as i64 - 1).div_euclid(BELOW_TILE);
                for ty in y0..=y1 {
                    for tx in x0..=x1 {
                        want_tiles.push((tx * BELOW_TILE, ty * BELOW_TILE));
                    }
                }
            }
            let partial_enabled = !env_no_partial_below();
            let mut available = 0usize;
            let mut missing_tiles: Vec<(i64, i64)> = Vec::new();
            let mut copied_full_in_place = false;
            let ready = match below.write() {
                Ok(mut guard) => match guard.as_mut() {
                    Some(c) => {
                        let (is_ready, did_full) = match tiles_for_sig(c, &sig) {
                            Some((tiles, empty)) => {
                                let mut covered_indices: Vec<usize> =
                                    Vec::with_capacity(want_tiles.len());
                                for k in &want_tiles {
                                    match tiles.iter().position(|(t, _)| t == k) {
                                        Some(idx) => {
                                            let b = &tiles[idx].1;
                                            let cell_x0 = k.0 as f64;
                                            let cell_y0 = k.1 as f64;
                                            let cell_x1 = cell_x0 + BELOW_TILE as f64;
                                            let cell_y1 = cell_y0 + BELOW_TILE as f64;
                                            let need_x0 = cell_x0.max(want.x);
                                            let need_y0 = cell_y0.max(want.y);
                                            let need_x1 = cell_x1.min(want.x + want.w);
                                            let need_y1 = cell_y1.min(want.y + want.h);
                                            let bb = b.bbox();
                                            if let Some(path) = probe_path {
                                                use std::io::Write;
                                                if let Ok(mut f) = std::fs::OpenOptions::new()
                                                    .create(true)
                                                    .append(true)
                                                    .open(path)
                                                {
                                                    let line = format!(
                                                        "READPICK key={k:?} bw={} bh={} need=({need_x0},{need_y0},{need_x1},{need_y1})
",
                                                        bb.w, bb.h
                                                    );
                                                    let _ = f.write_all(line.as_bytes());
                                                }
                                            }
                                            let covers = need_x1 > need_x0
                                                && need_y1 > need_y0
                                                && bb.x <= need_x0 + 1.0
                                                && bb.y <= need_y0 + 1.0
                                                && bb.x + bb.w >= need_x1 - 1.0
                                                && bb.y + bb.h >= need_y1 - 1.0;
                                            if covers {
                                                available += 1;
                                                covered_indices.push(idx);
                                            } else {
                                                missing_tiles.push(*k);
                                            }
                                        }
                                        None => {
                                            if empty.contains(k) {
                                                available += 1;
                                            } else {
                                                missing_tiles.push(*k);
                                            }
                                        }
                                    }
                                }
                                let is_ready = available == want_tiles.len();
                                if is_ready {
                                    // 全命中：原地直接从借用 tile 拷贝进 accumulation，零 Buffer 克隆、零二次加锁。
                                    let ob = accumulation.bbox();
                                    let ow = ob.w as i64;
                                    let oh = ob.h as i64;
                                    let dst = accumulation.pixels_mut();
                                    for &idx in &covered_indices {
                                        let buf = &tiles[idx].1;
                                        let bb = buf.bbox();
                                        let ox = bb.x as i64 - ob.x as i64;
                                        let oy = bb.y as i64 - ob.y as i64;
                                        let bw = bb.w as i64;
                                        let bh = bb.h as i64;
                                        let src = buf.as_f32();
                                        let y_start = (-oy).max(0).min(bh);
                                        let y_end = (oh - oy).max(0).min(bh);
                                        let x_start = (-ox).max(0).min(bw);
                                        let x_end = (ow - ox).max(0).min(bw);
                                        if y_start < y_end && x_start < x_end {
                                            let len = ((x_end - x_start) * 4) as usize;
                                            for row in y_start..y_end {
                                                let si = ((row * bw + x_start) * 4) as usize;
                                                let di =
                                                    (((oy + row) * ow + ox + x_start) * 4) as usize;
                                                dst[di..di + len]
                                                    .copy_from_slice(&src[si..si + len]);
                                            }
                                        }
                                    }
                                    (true, true)
                                } else {
                                    if partial_enabled && available > 0 && !missing_tiles.is_empty()
                                    {
                                        // 部分命中：同样原地从借用 tile 拷贝进 accumulation，免除 tile Buffer 克隆。
                                        let acc_box = accumulation.bbox();
                                        let acc_box_w = acc_box.w as usize;
                                        let acc_box_h = acc_box.h as usize;
                                        let acc_pixels = accumulation.pixels_mut();
                                        for &idx in &covered_indices {
                                            let tile = &tiles[idx].1;
                                            let tb = tile.bbox();
                                            let tw = tb.w as usize;
                                            let th = tb.h as usize;
                                            let off_x = tb.x as i64 - acc_box.x as i64;
                                            let off_y = tb.y as i64 - acc_box.y as i64;
                                            let src_x0 = (-off_x).max(0) as usize;
                                            let src_y0 = (-off_y).max(0) as usize;
                                            let dst_x0 = off_x.max(0) as usize;
                                            let dst_y0 = off_y.max(0) as usize;
                                            if src_x0 >= tw || src_y0 >= th {
                                                continue;
                                            }
                                            let cols =
                                                (tw - src_x0).min(acc_box_w.saturating_sub(dst_x0));
                                            let rows =
                                                (th - src_y0).min(acc_box_h.saturating_sub(dst_y0));
                                            if cols == 0 || rows == 0 {
                                                continue;
                                            }
                                            let tile_pixels = tile.as_f32();
                                            for y in 0..rows {
                                                let d0 = ((dst_y0 + y) * acc_box_w + dst_x0) * 4;
                                                let s0 = ((src_y0 + y) * tw + src_x0) * 4;
                                                if d0 + cols * 4 <= acc_pixels.len()
                                                    && s0 + cols * 4 <= tile_pixels.len()
                                                {
                                                    acc_pixels[d0..d0 + cols * 4].copy_from_slice(
                                                        &tile_pixels[s0..s0 + cols * 4],
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    (false, false)
                                }
                            }
                            None => {
                                missing_tiles = want_tiles.clone();
                                (false, false)
                            }
                        };
                        if did_full {
                            for key in &want_tiles {
                                c.touch(*key);
                            }
                            copied_full_in_place = true;
                        }
                        is_ready
                    }
                    _ => {
                        missing_tiles = want_tiles.clone();
                        false
                    }
                },
                Err(_) => {
                    missing_tiles = want_tiles.clone();
                    false
                }
            };
            stats.below_tiles_wanted = want_tiles.len();
            stats.below_tiles_available = available;
            note_below_wanted(want_tiles.len());
            note_below_missing(missing_tiles.len());
            stats.below_tiles_measured = true;
            stats.below_tiles_missing = missing_tiles.len();
            stats.below_recompute_bbox = if missing_tiles.is_empty() {
                None
            } else {
                let x0 = missing_tiles.iter().map(|(x, _)| *x).min().unwrap_or(0);
                let y0 = missing_tiles.iter().map(|(_, y)| *y).min().unwrap_or(0);
                let x1 = missing_tiles.iter().map(|(x, _)| *x).max().unwrap_or(0) + BELOW_TILE;
                let y1 = missing_tiles.iter().map(|(_, y)| *y).max().unwrap_or(0) + BELOW_TILE;
                Some((x0, y0, x1 - x0, y1 - y0))
            };
            if probe_below_on {
                eprintln!("PROBE below 判定＋取用 总={:?}", t_below.elapsed());
            }
            stats.below_want_bbox = (
                want.x.floor() as i64,
                want.y.floor() as i64,
                want.w.ceil() as i64,
                want.h.ceil() as i64,
            );
            partial_below = if partial_enabled && cacheable && !ready && available > 0 {
                stats.below_recompute_bbox.map(|(x, y, w, h)| {
                    yanshi_core::Bbox::new(x as f64, y as f64, w as f64, h as f64)
                })
            } else {
                None
            };
            if partial_below.is_some() {
                partial_below_regions = missing_tiles
                    .iter()
                    .map(|(x, y)| {
                        yanshi_core::Bbox::new(
                            *x as f64,
                            *y as f64,
                            BELOW_TILE as f64,
                            BELOW_TILE as f64,
                        )
                    })
                    .collect();
                stats.below_tiles_reused = available;
            }
            if let Some(path) = probe_path {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                {
                    let (sig_eq, tiles_ok, n_cached, n_empty) = match below.read() {
                        Ok(g) => match g.as_ref() {
                            Some(c) => match tiles_for_sig(c, &sig) {
                                Some((tiles, empty)) => (
                                    true,
                                    want_tiles.iter().all(|t| {
                                        tiles.iter().any(|(k, _)| *k == *t) || empty.contains(t)
                                    }),
                                    tiles.len(),
                                    empty.len(),
                                ),
                                None => (false, false, 0, 0),
                            },
                            None => (false, false, 0, 0),
                        },
                        Err(_) => (false, false, 0, 0),
                    };
                    eprintln!(
                        "PROBE_READ ready={} sig_eq={} tiles_ok={} n={}",
                        ready,
                        sig_eq,
                        tiles_ok,
                        want_tiles.len()
                    );
                    let line = format!(
                        "READ req={} ready={} sig_eq={} tiles_ok={} n_tiles={} cached={} emptyk={} src={}\n",
                        req_id,
                        ready,
                        sig_eq,
                        tiles_ok,
                        want_tiles.len(),
                        n_cached,
                        n_empty,
                        below
                            .read()
                            .ok()
                            .and_then(|g| {
                                g.as_ref().map(|c| {
                                    if c.by_sig.contains_key(&sig) {
                                        "by_sig"
                                    } else if c.sig == sig {
                                        "legacy"
                                    } else {
                                        "none"
                                    }
                                })
                            })
                            .unwrap_or("none"),
                    );
                    let _ = f.write_all(line.as_bytes()); // ★ 行原子 ⇒ 不再交错 ★
                }
            }
            above_ready = above_wanted
                && match self.above.read() {
                    Ok(guard) => match guard.as_ref() {
                        Some(c) => {
                            c.sig == above_sig
                                && want_tiles
                                    .iter()
                                    .all(|t| c.tiles.iter().any(|(k, _)| *k == *t))
                        }
                        None => false,
                    },
                    Err(_) => false,
                };
            if let Some(path) = probe_path {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                {
                    let (_have, missing) = match below.read() {
                        Ok(g) => match g.as_ref() {
                            Some(c) => match tiles_for_sig(c, &sig) {
                                Some((tiles, empty)) => {
                                    let have = want_tiles
                                        .iter()
                                        .filter(|k| tiles.iter().any(|(t, _)| *t == **k))
                                        .count();
                                    let missing: Vec<String> = want_tiles
                                        .iter()
                                        .filter(|k| {
                                            !tiles.iter().any(|(t, _)| *t == **k)
                                                && !empty.contains(*k)
                                        })
                                        .map(|k| format!("{k:?}"))
                                        .collect();
                                    (have, missing)
                                }
                                None => (0, vec!["no-group".to_owned()]),
                            },
                            None => (0, vec!["empty".to_owned()]),
                        },
                        Err(_) => (0, vec!["lock-poisoned".to_owned()]),
                    };
                    let line = format!(
                        "want={} have={} missing={:?} groups={} want_tiles={:?}\n",
                        want_tiles.len(),
                        want_tiles.len().saturating_sub(missing.len()),
                        missing,
                        below
                            .read()
                            .ok()
                            .and_then(|g| g.as_ref().map(|c| c.by_sig.len()))
                            .unwrap_or(0),
                        want_tiles
                    );
                    let _ = f.write_all(line.as_bytes()); // ★ 行原子 ⇒ 不再交错 ★
                }
            }
            if copied_full_in_place {
                note_below_reuse();
                reused = true;
                stats.below_tiles_reused = stats.below_tiles_wanted;
            }
            if let Some(path) = probe_path {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                {
                    let line = format!(
                        "req={} cacheable=1 split={} sig={} sigfull={} bbox=({},{},{},{}) hit={} reused={}\n",
                        req_id,
                        split,
                        sig.len(),
                        sig.join(" ## "),
                        want.x,
                        want.y,
                        want.w,
                        want.h,
                        ready,
                        reused,
                    );
                    let _ = f.write_all(line.as_bytes()); // ★ 行原子：一次 write_all ⇒ 不再交错 ★
                }
            }
        } else if let Some(path) = probe_path {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let line = format!(
                    "cacheable=0 split={} clipping_or_single=1 bbox=({},{},{},{})\n",
                    split, want.x, want.y, want.w, want.h
                );
                let _ = f.write_all(line.as_bytes()); // ★ 行原子 ⇒ 不再交错 ★
            }
        }

        let mut visited: usize = 0;
        let mut below_snapshot: Option<Buffer> = None;
        _acc_timer.setup = Some(crate::probe::ProbeClock::now().duration_since(_acc_timer.started));
        for &layer in alive_layers {
            if let Some(only) = self.only_layer.as_deref() {
                if layer.id != only {
                    continue;
                }
            } else {
                let (inherited_visible, _) = if self.only_layer.is_some() {
                    (layer.visible, layer.opacity)
                } else {
                    effective_layer_factors(state, layer)
                };
                if !inherited_visible && !self.options.include_hidden_layers {
                    continue;
                }
            }
            let index_here = visited;
            visited += 1;
            if above_ready && index_here > split {
                continue;
            }
            if reused && index_here < split {
                continue; // **∴ 复用了下方 ⇒ 这些层不算已渲染 ✓**
            }
            let layer_objs_opt = scene.layer_objects_opt(layer.id.as_str());
            let layer_empty = scene.layer_is_empty(layer.id.as_str());
            stats.layers += 1;
            let mut probe_stage = stage_probe::Stage::start();
            let t_layer = crate::probe::ProbeClock::now();
            let empty_in_region = partial_below.is_none()
                && !env_trace_composite()
                && layer.mask_id.is_none()
                && layer.style.is_none()
                && !layer.clipping_mask
                && BlendMode::from_name(&layer.blend_mode) == BlendMode::Normal
                && (layer_empty
                    || scene
                        .layer_spatial(layer.id.as_str())
                        .is_some_and(|s| !s.has_active_candidate_in(&accumulation.bbox())));
            if empty_in_region {
                let lb = self
                    .buffer_pool
                    .acquire_stepped(origin_x, origin_y, 0, 0, step);
                if lb.was_reused() {
                    stats.layer_buffers_reused += 1;
                } else {
                    stats.layer_buffers_allocated += 1;
                }
                let active_count = scene
                    .layer_spatial(layer.id.as_str())
                    .map(|s| s.active_count)
                    .unwrap_or(0);
                track.visited_layers.insert(layer.id.as_str(), active_count);
                if cacheable
                    && below_snapshot.is_none()
                    && below_has_content
                    && index_here + 1 == split
                {
                    below_snapshot = Some(accumulation.clone());
                }
                continue;
            }
            let (lb_ox, lb_oy, lb_w, lb_h) = if partial_below.is_none()
                && !env_trace_composite()
                && (width as usize).saturating_mul(height as usize) >= 1024 * 1024
            {
                let collected = scene.layer_objects_or_collect(state, layer.id.as_str());
                match self.tight_layer_bounds(
                    state,
                    layer,
                    collected.as_ref(),
                    origin_x,
                    origin_y,
                    width,
                    height,
                    step,
                ) {
                    Some(None) => {
                        let lb = self
                            .buffer_pool
                            .acquire_stepped(origin_x, origin_y, 0, 0, step);
                        if lb.was_reused() {
                            stats.layer_buffers_reused += 1;
                        } else {
                            stats.layer_buffers_allocated += 1;
                        }
                        let active_count = scene
                            .layer_spatial(layer.id.as_str())
                            .map(|s| s.active_count)
                            .unwrap_or_else(|| {
                                collected.iter().filter(|o| o.visible && o.enabled).count()
                            });
                        track.visited_layers.insert(layer.id.as_str(), active_count);
                        if cacheable
                            && below_snapshot.is_none()
                            && below_has_content
                            && index_here + 1 == split
                        {
                            below_snapshot = Some(accumulation.clone());
                        }
                        continue;
                    }
                    Some(Some(tight)) => tight,
                    None => (origin_x, origin_y, width, height),
                }
            } else {
                (origin_x, origin_y, width, height)
            };
            let mut layer_buffer = self
                .buffer_pool
                .acquire_stepped(lb_ox, lb_oy, lb_w, lb_h, step);
            let pass_no = PASS_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let d_acquire = t_layer.elapsed();
            let t_objects = crate::probe::ProbeClock::now();
            if layer_buffer.was_reused() {
                stats.layer_buffers_reused += 1;
            } else {
                stats.layer_buffers_allocated += 1;
            }
            if self.only_layer.is_none()
                && !layer.clipping_mask
                && scene.layer_is_adjustment_only(layer.id.as_str())
            {
                layer_buffer
                    .pixels_mut()
                    .copy_from_slice(accumulation.pixels());
            }
            self.render_layer_objects_with(
                state,
                store,
                layer,
                layer_objs_opt,
                scene.layer_spatial(layer.id.as_str()),
                &mut layer_buffer,
                track,
                bitmaps,
            )?;

            let d_objects = t_objects.elapsed();
            let t_mask = crate::probe::ProbeClock::now();
            apply_layer_mask_warn(
                state,
                layer,
                &mut layer_buffer,
                &mut track.unsupported,
                store,
                &self.masks,
            );

            let d_mask = t_mask.elapsed();
            if env_render_probe() {
                eprintln!(
                    "PROBE 每层 acquire={:?} 对象={:?} 蒙版={:?} 复用={}",
                    d_acquire,
                    d_objects,
                    d_mask,
                    layer_buffer.was_reused()
                );
            }
            probe.render += probe_stage.stop();
            if layer.clipping_mask {
                layer_buffer.multiply_alpha_by(&accumulation);
            }
            let opacity = if self.only_layer.is_some() {
                layer.opacity.clamp(0.0, 1.0) as f32
            } else {
                effective_layer_factors(state, layer).1 as f32
            };
            let mode = BlendMode::from_name(&layer.blend_mode);
            let mut probe_stage = stage_probe::Stage::start();
            if env_trace_composite() {
                let (sx, sy) = (277i64, 325i64); // 虹膜中心（画布坐标 ✓）
                let b = accumulation.bbox();
                let before = if sx >= b.x as i64
                    && sx < (b.x + b.w) as i64
                    && sy >= b.y as i64
                    && sy < (b.y + b.h) as i64
                {
                    let px = accumulation.pixel((sx - b.x as i64) as u32, (sy - b.y as i64) as u32);
                    Some((px[0], px[1], px[2], px[3]))
                } else {
                    None
                };
                eprintln!(
                    "COMPOSITE pass={pass_no} buf={:?} layer={} acc_bbox=({},{},{},{}) before={:?} layer_mid={:?}",
                    layer_buffer.pixels().as_ptr() as usize,
                    layer.id,
                    b.x,
                    b.y,
                    b.w,
                    b.h,
                    before,
                    {
                        let lb = layer_buffer.bbox();
                        if sx >= lb.x as i64
                            && sx < (lb.x + lb.w) as i64
                            && sy >= lb.y as i64
                            && sy < (lb.y + lb.h) as i64
                        {
                            let px = layer_buffer
                                .pixel((sx - lb.x as i64) as u32, (sy - lb.y as i64) as u32);
                            Some((px[0], px[1], px[2], px[3]))
                        } else {
                            None
                        }
                    }
                );
            }
            match partial_below.as_ref().filter(|_| index_here < split) {
                Some(_) => {
                    for area in &partial_below_regions {
                        composite_within(&mut accumulation, &layer_buffer, mode, opacity, area);
                    }
                }
                None => accumulation.composite_with_layer(&layer_buffer, mode, opacity),
            }
            if env_trace_composite() {
                let (sx, sy) = (277i64, 325i64);
                let b = accumulation.bbox();
                let px = if sx >= b.x as i64
                    && sx < (b.x + b.w) as i64
                    && sy >= b.y as i64
                    && sy < (b.y + b.h) as i64
                {
                    let p = accumulation.pixel((sx - b.x as i64) as u32, (sy - b.y as i64) as u32);
                    Some((p[0], p[1], p[2], p[3]))
                } else {
                    None
                };
                eprintln!(
                    "COMPOSITE_AFTER layer={} acc_bbox=({},{},{},{}) after={:?}",
                    layer.id, b.x, b.y, b.w, b.h, px
                );
            }
            if cacheable && below_snapshot.is_none() && below_has_content && index_here + 1 == split
            {
                below_snapshot = Some(accumulation.clone());
            }
            if above_wanted && index_here > split {
                match above_acc.as_mut() {
                    Some(acc) => acc.composite_with_layer(&layer_buffer, mode, opacity),
                    None => {
                        let mut b = crate::buffer::Buffer::new_stepped(
                            origin_x, origin_y, width, height, step,
                        );
                        b.composite_with_layer(&layer_buffer, mode, opacity);
                        above_acc = Some(b);
                    }
                }
            }
            probe.composite += probe_stage.stop();
        }
        _acc_timer.after_loop =
            Some(crate::probe::ProbeClock::now().duration_since(_acc_timer.started));
        if cacheable && !reused {
            if let Some(accumulation) = below_snapshot.as_ref() {
                let ob = accumulation.bbox();
                let btx = ((ob.x + ob.w).ceil() as i64 - 1).div_euclid(BELOW_TILE)
                    - (ob.x.floor() as i64).div_euclid(BELOW_TILE)
                    + 1;
                let bty = ((ob.y + ob.h).ceil() as i64 - 1).div_euclid(BELOW_TILE)
                    - (ob.y.floor() as i64).div_euclid(BELOW_TILE)
                    + 1;
                let budget_ok = btx * bty <= BELOW_TILE_BUDGET as i64;
                if let Some(probe) = env_below_probe() {
                    use std::io::Write;
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(probe)
                    {
                        let line = format!(
                        "WRITE req={} below btx={} bty={} budget_ok={} ob=({},{},{},{}) sig_len={} inst={:x}\n",
                        req_id,
                        btx,
                        bty,
                        budget_ok,
                        ob.x,
                        ob.y,
                        ob.w,
                        ob.h,
                        sig.len(),
                        self as *const Self as usize,
                    );
                        let _ = f.write_all(line.as_bytes()); // ★ 行原子 ⇒ 不再交错 ★
                    }
                }
                if budget_ok {
                    if let Ok(mut guard) = below.write() {
                        let origin = accumulation.bbox();
                        let x0 = (origin.x.floor() as i64).div_euclid(BELOW_TILE);
                        let y0 = (origin.y.floor() as i64).div_euclid(BELOW_TILE);
                        let x1 = ((origin.x + origin.w).ceil() as i64 - 1).div_euclid(BELOW_TILE);
                        let y1 = ((origin.y + origin.h).ceil() as i64 - 1).div_euclid(BELOW_TILE);
                        let mut fresh_empty: std::collections::HashSet<(i64, i64)> =
                            std::collections::HashSet::new();
                        let fresh: Vec<((i64, i64), crate::buffer::Buffer)> = {
                            let mut v = Vec::new();
                            for ty in y0..=y1 {
                                for tx in x0..=x1 {
                                    let key = (tx * BELOW_TILE, ty * BELOW_TILE);
                                    let tile_bbox = yanshi_core::Bbox::new(
                                        key.0 as f64,
                                        key.1 as f64,
                                        BELOW_TILE as f64,
                                        BELOW_TILE as f64,
                                    );
                                    let Some(bbox) = owned_tile_bbox(&tile_bbox, region) else {
                                        continue;
                                    };
                                    let piece = accumulation.crop(&bbox);
                                    let pb = piece.bbox();
                                    if pb.w > 0.0 && pb.h > 0.0 {
                                        v.push((key, piece));
                                    } else {
                                        fresh_empty.insert(key);
                                    }
                                }
                            }
                            v
                        };
                        let by_sig_entry_removed = if guard.as_ref().is_some_and(|c| c.sig == sig) {
                            if let Some(c) = guard.as_mut() {
                                c.by_sig.remove(&sig);
                            }
                            true
                        } else {
                            false
                        };
                        let _ = by_sig_entry_removed;
                        let mut merged_from_by_sig = false;
                        let keep = match guard.as_mut() {
                            Some(c) if c.sig == sig => take_tiles_dropping_sig(c, &sig),
                            Some(c) => {
                                let previous = c.by_sig.remove(&sig);
                                merged_from_by_sig = previous.is_some();
                                c.tiles = std::sync::Arc::new(Vec::new());
                                c.sig = sig.clone();
                                previous
                                    .map(|(tiles, _)| {
                                        std::sync::Arc::try_unwrap(tiles)
                                            .unwrap_or_else(|shared| (*shared).clone())
                                    })
                                    .unwrap_or_default()
                            }
                            None => Vec::new(),
                        };
                        let mut fresh_vec: Vec<((i64, i64), crate::buffer::Buffer)> = Vec::new();
                        for (k, piece) in fresh {
                            let mut acc = piece;
                            for (_, old_piece) in keep.iter().filter(|(ok, _)| *ok == k) {
                                if acc.bbox() != old_piece.bbox() {
                                    acc = merge_cached_piece(old_piece, &acc);
                                }
                            }
                            fresh_vec.push((k, acc));
                        }
                        let fresh_keys: std::collections::HashSet<(i64, i64)> =
                            fresh_vec.iter().map(|(k, _)| *k).collect();
                        let keep_vec: Vec<((i64, i64), crate::buffer::Buffer)> = keep
                            .into_iter()
                            .filter(|(k, _)| !fresh_keys.contains(k))
                            .collect();
                        let old_recency = guard
                            .as_ref()
                            .map(|c| c.recency.clone())
                            .unwrap_or_default();
                        let (merged, new_recency) =
                            plan_below_write(keep_vec, fresh_vec, &old_recency, BELOW_TILE_BUDGET);
                        if let Some(path) = probe_path {
                            use std::io::Write;
                            if let Ok(mut f) = std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(path)
                            {
                                let keys: Vec<String> =
                                    merged.iter().map(|(k, _)| format!("{k:?}")).collect();
                                let ekeys: Vec<String> =
                                    fresh_empty.iter().map(|k| format!("{k:?}")).collect();
                                let sizes: Vec<String> = merged
                                    .iter()
                                    .map(|(_, b)| {
                                        let bb = b.bbox();
                                        format!("{}x{}", bb.w as i64, bb.h as i64)
                                    })
                                    .collect();
                                let line = format!(
                                    "STORE keys={} empty={} sig_len={} sizes={}\n",
                                    keys.join(","),
                                    ekeys.join(","),
                                    sig.len(),
                                    sizes.join(",")
                                );
                                let _ = f.write_all(line.as_bytes());
                            }
                        }
                        let mut carried = guard.take().map(|c| c.by_sig).unwrap_or_default();
                        evict_one_sig_group(&mut carried, &sig);
                        {
                            use std::sync::atomic::Ordering;
                            let now = carried.len();
                            BELOW_GROUPS.store(now, Ordering::Relaxed);
                            if now > BELOW_GROUPS_PEAK.load(Ordering::Relaxed) {
                                BELOW_GROUPS_PEAK.store(now, Ordering::Relaxed);
                            }
                        }
                        let needs_write = merged_from_by_sig
                            || carried.get(&sig).is_none_or(|(tiles, _)| tiles.is_empty());
                        let shared = std::sync::Arc::new(merged);
                        if needs_write {
                            BELOW_CACHE_TILES_CLONED
                                .fetch_add(shared.len(), std::sync::atomic::Ordering::Relaxed);
                            carried.insert(
                                sig.clone(),
                                (std::sync::Arc::clone(&shared), fresh_empty.clone()),
                            );
                        }
                        *guard = Some(BelowTiles {
                            sig,
                            recency: new_recency,
                            tiles: shared,
                            empty: fresh_empty,
                            by_sig: carried,
                        });
                    }
                }
            }
        }

        _acc_timer.after_cache =
            Some(crate::probe::ProbeClock::now().duration_since(_acc_timer.started));
        if above_wanted {
            if let Some(above_acc) = above_acc.as_ref() {
                let ob = above_acc.bbox();
                let btx = ((ob.x + ob.w).ceil() as i64 - 1).div_euclid(BELOW_TILE)
                    - (ob.x.floor() as i64).div_euclid(BELOW_TILE)
                    + 1;
                let bty = ((ob.y + ob.h).ceil() as i64 - 1).div_euclid(BELOW_TILE)
                    - (ob.y.floor() as i64).div_euclid(BELOW_TILE)
                    + 1;
                let budget_ok = btx * bty <= BELOW_TILE_BUDGET as i64;
                if budget_ok {
                    if let Ok(mut guard) = self.above.write() {
                        let origin = above_acc.bbox();
                        let x0 = (origin.x.floor() as i64).div_euclid(BELOW_TILE);
                        let y0 = (origin.y.floor() as i64).div_euclid(BELOW_TILE);
                        let x1 = ((origin.x + origin.w).ceil() as i64 - 1).div_euclid(BELOW_TILE);
                        let y1 = ((origin.y + origin.h).ceil() as i64 - 1).div_euclid(BELOW_TILE);
                        let mut fresh_empty: std::collections::HashSet<(i64, i64)> =
                            std::collections::HashSet::new();
                        let fresh: Vec<((i64, i64), crate::buffer::Buffer)> = {
                            let mut v = Vec::new();
                            for ty in y0..=y1 {
                                for tx in x0..=x1 {
                                    let key = (tx * BELOW_TILE, ty * BELOW_TILE);
                                    let tile_bbox = yanshi_core::Bbox::new(
                                        key.0 as f64,
                                        key.1 as f64,
                                        BELOW_TILE as f64,
                                        BELOW_TILE as f64,
                                    );
                                    let Some(bbox) = owned_tile_bbox(&tile_bbox, region) else {
                                        continue;
                                    };
                                    let piece = above_acc.crop(&bbox);
                                    let pb = piece.bbox();
                                    if pb.w > 0.0 && pb.h > 0.0 {
                                        v.push((key, piece));
                                    } else {
                                        fresh_empty.insert(key);
                                    }
                                }
                            }
                            v
                        };
                        let keep = match guard.as_mut() {
                            Some(c) if c.sig == above_sig => take_tiles_dropping_sig(c, &above_sig),
                            Some(c) => {
                                c.tiles = std::sync::Arc::new(Vec::new());
                                c.sig = above_sig.clone();
                                Vec::new()
                            }
                            None => Vec::new(),
                        };
                        let mut merged: Vec<((i64, i64), crate::buffer::Buffer)> = Vec::new();
                        for (k, piece) in fresh {
                            let mut acc = piece;
                            for (_, old_piece) in keep.iter().filter(|(ok, _)| *ok == k) {
                                if acc.bbox() != old_piece.bbox() {
                                    acc = merge_cached_piece(old_piece, &acc);
                                }
                            }
                            merged.push((k, acc));
                        }
                        for old in keep {
                            if !merged.iter().any(|(k, _)| *k == old.0) {
                                merged.push(old);
                            }
                        }
                        if merged.len() > BELOW_TILE_BUDGET {
                            let drop = merged.len() - BELOW_TILE_BUDGET;
                            let mut order = std::collections::VecDeque::new();
                            for (key, _) in merged.iter() {
                                if !order.contains(key) {
                                    order.push_back(*key);
                                }
                            }
                            let evict = keys_to_evict(&order, drop);
                            merged.retain(|(key, _)| !evict.contains(key));
                            if merged.len() > BELOW_TILE_BUDGET {
                                let extra = merged.len() - BELOW_TILE_BUDGET;
                                merged.drain(0..extra);
                            }
                        }
                        let shared = std::sync::Arc::new(merged);
                        *guard = Some(BelowTiles {
                            sig: above_sig,
                            recency: std::collections::VecDeque::new(),
                            tiles: shared,
                            empty: fresh_empty,
                            by_sig: std::collections::HashMap::new(),
                        });
                    }
                }
            }
        }
        if above_ready {
            if let Ok(guard) = self.above.read() {
                if let Some(c) = guard.as_ref() {
                    for t in &want_tiles {
                        if let Some((_, buf)) = c.tiles.iter().find(|(k, _)| k == t) {
                            let ob = accumulation.bbox();
                            let bb = buf.bbox();
                            let (ox, oy) = (bb.x as i64 - ob.x as i64, bb.y as i64 - ob.y as i64);
                            let (ow, oh) = (ob.w as i64, ob.h as i64);
                            let (bw, bh) = (bb.w as i64, bb.h as i64);
                            let dst = accumulation.pixels_mut();
                            let src = buf.as_f32();
                            let y_start = (-oy).max(0).min(bh);
                            let y_end = (oh - oy).max(0).min(bh);
                            let x_start = (-ox).max(0).min(bw);
                            let x_end = (ow - ox).max(0).min(bw);
                            if y_start < y_end && x_start < x_end {
                                let _ = (&dst, &src); // 旧绑定仍在作用域（下面走 Buffer 合成）
                                let piece = buf.clone();
                                accumulation.composite_with_layer(
                                    &piece,
                                    crate::BlendMode::Normal,
                                    1.0,
                                );
                            }
                        }
                    }
                    Renderer::note_above_reuse(); // ★ 关联函数 ⇒ 要全路径 ★
                }
            }
        }
        if let Some(path) = env_below_probe() {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let line = format!(
                    "PARALLEL workers={} chunks={} inst={:x}\n",
                    stats.parallel_workers, stats.parallel_chunks, self as *const Self as usize
                );
                let _ = f.write_all(line.as_bytes());
            }
        }
        Ok(accumulation)
    }
}
