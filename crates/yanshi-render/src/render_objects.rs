//! `Renderer` 单图层对象光栅化分派路径（由 `render.rs` 拆分）。

use super::*;

impl Renderer {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn render_layer_objects<'a>(
        &self,
        state: &'a DocumentState,
        store: &dyn BlobStore,
        layer: &'a Layer,
        layer_buffer: &mut Buffer,
        track: &mut ObjectTrack<'a>,
        bitmaps: &BitmapCache,
    ) -> Result<()> {
        let order = state.objects_in_layer(&layer.id);
        let spatial = self.layer_spatial_index(state, &layer.id, &order);
        self.render_layer_objects_with(
            state,
            store,
            layer,
            Some(&order),
            spatial.as_deref(),
            layer_buffer,
            track,
            bitmaps,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_layer_objects_with<'a>(
        &self,
        state: &'a DocumentState,
        store: &dyn BlobStore,
        layer: &'a Layer,
        order: Option<&[&'a Object]>,
        spatial: Option<&LayerSpatialIndex>,
        layer_buffer: &mut Buffer,
        track: &mut ObjectTrack<'a>,
        bitmaps: &BitmapCache,
    ) -> Result<()> {
        let mut probe_objects = stage_probe::ObjectTimings::default();
        if env_trace_object_order() {
            if let Some(objs) = order {
                for (i, o) in objs.iter().enumerate() {
                    eprintln!(
                        "OBJ_ORDER layer={} #{i} id={} z={} type={:?} created_by={:?} meta_keys={:?}",
                        layer.id,
                        o.id,
                        o.z_index,
                        o.object_type,
                        o.metadata.get("created_by").and_then(Value::as_str),
                        o.metadata
                            .as_object()
                            .map(|m| m.keys().take(6).cloned().collect::<Vec<_>>())
                    );
                }
            } else if let Some(s) = spatial {
                for (i, e) in s.entries.iter().enumerate() {
                    if let Some(o) = state.objects.get(&e.id) {
                        eprintln!(
                            "OBJ_ORDER layer={} #{i} id={} z={} type={:?} created_by={:?} meta_keys={:?}",
                            layer.id,
                            o.id,
                            o.z_index,
                            o.object_type,
                            o.metadata.get("created_by").and_then(Value::as_str),
                            o.metadata
                                .as_object()
                                .map(|m| m.keys().take(6).cloned().collect::<Vec<_>>())
                        );
                    }
                }
            }
        }
        let active_count = spatial.map(|s| s.active_count).unwrap_or_else(|| {
            order
                .map(|objs| objs.iter().filter(|o| o.visible && o.enabled).count())
                .unwrap_or(0)
        });
        track.visited_layers.insert(layer.id.as_str(), active_count);
        let probe_on = stage_probe::enabled();
        let layer_sels = if state.selections.is_empty() {
            Vec::new()
        } else {
            layer_selections(state, &layer.id)
        };
        let layer_bb = layer_buffer.bbox();
        let owned_candidates;
        let candidate_slice: Option<&[u32]> = match spatial {
            Some(s) => match s.query_candidates(&layer_bb) {
                SpatialCandidates::All => None,
                SpatialCandidates::Slice(sl) => Some(sl),
                SpatialCandidates::Owned(v) => {
                    owned_candidates = v;
                    Some(owned_candidates.as_slice())
                }
            },
            None => None,
        };
        let total_candidates = candidate_slice.map_or_else(
            || {
                order
                    .map(<[&Object]>::len)
                    .or_else(|| spatial.map(|s| s.entries.len()))
                    .unwrap_or(0)
            },
            <[u32]>::len,
        );
        let mut active_objects: Vec<&'a Object> = Vec::with_capacity(total_candidates.min(256));
        for pos in 0..total_candidates {
            let idx = match candidate_slice {
                Some(sl) => sl[pos] as usize,
                None => pos,
            };
            let plan = if let Some(s) = spatial {
                let entry = &s.entries[idx];
                if !entry.visible || !entry.enabled {
                    continue;
                }
                let plan = entry.plan;
                if !plan.whole_layer && !plan.live {
                    let intersects = plan
                        .bbox
                        .map(|bbox| bbox.w > 0.0 && bbox.h > 0.0 && bbox.intersects(&layer_bb))
                        .unwrap_or(false);
                    if !intersects {
                        continue;
                    }
                }
                plan
            } else {
                CullPlan {
                    whole_layer: false,
                    live: true,
                    bbox: None,
                }
            };
            let object = match order {
                Some(objs) => objs[idx],
                None => {
                    let Some(s) = spatial else { continue };
                    let Some(obj) = state.objects.get(&s.entries[idx].id) else {
                        continue;
                    };
                    obj
                }
            };
            if spatial.is_none() && (!object.visible || !object.enabled) {
                continue;
            }
            if plan.live {
                let outside = self.early_bbox(state, object).is_some_and(|bbox| {
                    !(bbox.w > 0.0 && bbox.h > 0.0 && bbox.intersects(&layer_bb))
                });
                if outside {
                    continue;
                }
            }
            active_objects.push(object);
        }
        let mut resolved_entries: Vec<Option<std::sync::Arc<crate::prep_cache::PrepEntry>>> =
            Vec::with_capacity(active_objects.len());
        if !active_objects.is_empty() {
            let mut probe_prep = stage_probe::Stage::start();
            if self.prep_cache_enabled {
                if let Ok(mut cache) = self.prep_cache.lock() {
                    for &object in &active_objects {
                        if object.current_version.is_some()
                            && object.object_type != yanshi_core::ObjectType::Instance
                        {
                            resolved_entries.push(cache.lookup_plain_arc(object));
                        } else {
                            resolved_entries.push(None);
                        }
                    }
                } else {
                    resolved_entries.resize(active_objects.len(), None);
                }
                let mut plain_misses: Vec<(usize, std::sync::Arc<crate::prep_cache::PrepEntry>)> =
                    Vec::new();
                for (i, &object) in active_objects.iter().enumerate() {
                    if resolved_entries[i].is_some() {
                        continue;
                    }
                    if object.current_version.is_some()
                        && object.object_type != yanshi_core::ObjectType::Instance
                    {
                        let entry = std::sync::Arc::new(crate::prep_cache::compute_prep_entry(
                            state, object,
                        ));
                        plain_misses.push((i, std::sync::Arc::clone(&entry)));
                        resolved_entries[i] = Some(entry);
                    } else {
                        resolved_entries[i] = Some(self.prep_entry_arc(state, object));
                    }
                }
                if !plain_misses.is_empty() {
                    if let Ok(mut cache) = self.prep_cache.lock() {
                        for (i, entry) in plain_misses {
                            cache.insert_plain_arc(active_objects[i], entry);
                        }
                    }
                }
            } else {
                for &object in &active_objects {
                    resolved_entries.push(Some(std::sync::Arc::new(
                        crate::prep_cache::compute_prep_entry(state, object),
                    )));
                }
            }
            probe_objects.record("prep:parse+transform", probe_prep.stop());
        }
        let mut obj_idx = 0usize;
        while obj_idx < active_objects.len() {
            let object = active_objects[obj_idx];
            let entry = resolved_entries[obj_idx]
                .as_ref()
                .expect("batch prep_entry_arc populated every active candidate");
            #[cfg(feature = "gpu")]
            if matches!(
                entry.primitive,
                Primitive::Filter { .. } | Primitive::Adjustment { .. }
            ) {
                let canvas_dims = (state.width as f64, state.height as f64);
                let mut chain_ops = Vec::new();
                let mut end_idx = obj_idx;
                while end_idx < active_objects.len() {
                    let cand_obj = active_objects[end_idx];
                    let cand_entry = resolved_entries[end_idx]
                        .as_ref()
                        .expect("batch prep_entry_arc populated every active candidate");
                    let cand_opac = cand_obj
                        .data
                        .get("opacity")
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0) as f32;
                    let maybe_op = match cand_entry.primitive {
                        Primitive::Filter {
                            ref name,
                            ref params,
                        } => crate::filter::extract_gpu_chain_op(
                            layer_buffer,
                            name,
                            params,
                            cand_opac,
                            canvas_dims,
                        ),
                        Primitive::Adjustment {
                            ref kind,
                            ref params,
                        } => crate::filter::extract_gpu_adjustment_chain_op(
                            layer_buffer,
                            kind,
                            params,
                            cand_opac,
                            canvas_dims,
                        ),
                        _ => None,
                    };
                    if let Some(op) = maybe_op {
                        chain_ops.push(op);
                        end_idx += 1;
                        continue;
                    }
                    break;
                }
                if chain_ops.len() >= 2
                    && crate::filter::try_apply_filter_chain_gpu(layer_buffer, &chain_ops)
                {
                    for fused_obj in &active_objects[obj_idx..end_idx] {
                        track.rendered.insert(fused_obj.id.as_str());
                    }
                    obj_idx = end_idx;
                    continue;
                }
            }
            obj_idx += 1;
            let affects_whole_layer = matches!(
                entry.primitive,
                Primitive::Adjustment { .. }
                    | Primitive::Filter { .. }
                    | Primitive::Unsupported { .. }
            );
            let mut probe_bbox = stage_probe::Stage::start();
            if !affects_whole_layer {
                let intersects = entry
                    .bbox
                    .map(|bbox| bbox.w > 0.0 && bbox.h > 0.0 && bbox.intersects(&layer_bb))
                    .unwrap_or(false);
                probe_objects.record("prep:bbox", probe_bbox.stop());
                if !intersects {
                    continue;
                }
            }
            track.rendered.insert(object.id.as_str());
            let primitive = &entry.primitive;
            let opacity = if matches!(primitive, Primitive::Stroke { .. }) {
                1.0f32
            } else {
                object
                    .data
                    .get("opacity")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0) as f32
            };
            let probe_label = if probe_on {
                object_probe_label(object, primitive)
            } else {
                String::new()
            };
            let mut probe_object_stage = stage_probe::Stage::start();
            match *primitive {
                Primitive::Stroke {
                    ref geometry,
                    ref brush,
                } => {
                    let appearance = entry.appearance.as_ref();
                    let clip = if layer_sels.is_empty() {
                        None
                    } else {
                        object_clip_from_selections(&layer_sels, object)
                    };
                    let coverage = clip.as_ref().map(|clip| {
                        let clip = clip.clone();
                        move |x: f64, y: f64| clip.coverage(x, y)
                    });
                    let coverage_ref = coverage
                        .as_ref()
                        .map(|closure| closure as &dyn Fn(f64, f64) -> f32);
                    let via_cache = layer_buffer.step() == 1
                        && layer.layer_type == yanshi_core::LayerType::Vector
                        && object.object_type == yanshi_core::ObjectType::Stroke
                        && brush.blend_mode == BlendMode::Normal
                        && appearance.is_none()
                        && coverage_ref.is_none();
                    let drawn = if via_cache {
                        self.stamp_stroke_via_cache(
                            &layer.id,
                            object,
                            brush,
                            geometry,
                            appearance,
                            layer_buffer,
                        )
                    } else {
                        crate::brush::stamp_stroke_configured_on(
                            layer_buffer,
                            brush,
                            geometry,
                            appearance,
                            coverage_ref,
                            (self.grid.width(), self.grid.height()),
                        )
                    };
                    note_stamps(drawn);
                }
                Primitive::Shape {
                    kind,
                    bbox,
                    ref points,
                    ref subpaths,
                    fill_rule,
                    has_fill,
                    color,
                    stroke_width,
                    stroke_color,
                    feather,
                    ref texture,
                } => {
                    let grow = if feather > 0.0 {
                        2.0 * feather.round().max(1.0)
                    } else {
                        0.0
                    };
                    let mut sx0 = bbox.x;
                    let mut sy0 = bbox.y;
                    let mut sx1 = bbox.x + bbox.w;
                    let mut sy1 = bbox.y + bbox.h;
                    for (px, py) in points {
                        sx0 = sx0.min(*px);
                        sy0 = sy0.min(*py);
                        sx1 = sx1.max(*px);
                        sy1 = sy1.max(*py);
                    }
                    let scope = Bbox {
                        x: sx0 - grow,
                        y: sy0 - grow,
                        w: (sx1 - sx0) + 2.0 * grow,
                        h: (sy1 - sy0) + 2.0 * grow,
                    };
                    let layer_bb = layer_buffer.bbox();
                    let cx0 = scope.x.max(layer_bb.x);
                    let cy0 = scope.y.max(layer_bb.y);
                    let cx1 = (scope.x + scope.w).min(layer_bb.x + layer_bb.w);
                    let cy1 = (scope.y + scope.h).min(layer_bb.y + layer_bb.h);
                    let clip = Bbox {
                        x: cx0,
                        y: cy0,
                        w: (cx1 - cx0).max(0.0),
                        h: (cy1 - cy0).max(0.0),
                    };
                    let clip = if env_shape_full_scope() {
                        layer_bb
                    } else if feather > 0.0 {
                        let canvas = Bbox::new(0.0, 0.0, state.width as f64, state.height as f64);
                        let fx0 = scope.x.max(canvas.x);
                        let fy0 = scope.y.max(canvas.y);
                        let fx1 = (scope.x + scope.w).min(canvas.x + canvas.w);
                        let fy1 = (scope.y + scope.h).min(canvas.y + canvas.h);
                        Bbox {
                            x: fx0,
                            y: fy0,
                            w: (fx1 - fx0).max(0.0),
                            h: (fy1 - fy0).max(0.0),
                        }
                    } else {
                        clip
                    };
                    let mut t_shape_cov = stage_probe::Stage::start();
                    let mut coverage = if kind == ShapeKind::Path {
                        if has_fill {
                            crate::geometry::path_coverage_clipped(subpaths, 4, &clip, fill_rule)
                        } else {
                            Coverage::empty()
                        }
                    } else {
                        shape_coverage_in(kind, bbox, points, &clip)
                    };
                    let d_shape_cov = t_shape_cov.stop();
                    if feather > 0.0 {
                        coverage = crate::geometry::feather_coverage(&coverage, feather);
                    }
                    let mut t_shape_clip = stage_probe::Stage::start();
                    let shape_clip = if layer_sels.is_empty() {
                        None
                    } else {
                        object_clip_from_selections(&layer_sels, object)
                    };
                    if let Some(clip) = &shape_clip {
                        clip_coverage(&mut coverage, clip);
                    }
                    probe_objects.record("shape:clip", t_shape_clip.stop());
                    probe_objects.record("shape:coverage", d_shape_cov);
                    let mut t_shape_fill = stage_probe::Stage::start();
                    match texture {
                        None => {
                            layer_buffer.fill_coverage(&coverage, color, BlendMode::Normal, opacity)
                        }
                        Some(spec) => {
                            let cache_key = format!(
                                "{}|{}x{}|{}",
                                spec.blob, spec.width, spec.height, spec.mime_type
                            );
                            let Some(entry) = bitmaps.get_or_decode(&cache_key, || {
                                fetch_raster_patch(
                                    store,
                                    &spec.blob,
                                    &spec.mime_type,
                                    spec.width,
                                    spec.height,
                                    &object.id,
                                    None,
                                    &mut track.unsupported,
                                    &mut track.missing_blobs,
                                )
                            })?
                            else {
                                continue;
                            };
                            let (dec_w, dec_h) = match &*entry {
                                DecodedPixels::Rgba8(w, h, _) => (*w, *h),
                                #[cfg(feature = "raw")]
                                DecodedPixels::Linear(w, h, _) => (*w, *h),
                            };
                            if dec_w != spec.width || dec_h != spec.height {
                                track.unsupported.push(format!(
                                    "纹理声明尺寸 {wx}x{wy} 与解码后 {dw}x{dh} 不符（对象 {obj}，blob {blob_id}）\
                                     ⇒ 已按解码尺寸换算，导入时应核对源文件",
                                    wx = spec.width,
                                    wy = spec.height,
                                    dw = dec_w,
                                    dh = dec_h,
                                    obj = object.id,
                                    blob_id = spec.blob,
                                ));
                            }
                            let sx_scale = f64::from(dec_w) / spec.source.w.max(f64::MIN_POSITIVE);
                            let sy_scale = f64::from(dec_h) / spec.source.h.max(f64::MIN_POSITIVE);
                            let (ox, oy) = (bbox.x, bbox.y);
                            let (sw, sh) = (spec.source.w.max(1.0), spec.source.h.max(1.0));
                            let lut = crate::color::srgb_decode_table();
                            let jitter = spec.jitter.clamp(0.0, 1.0);
                            let tile_shift = |x: i32, y: i32| -> (f64, f64) {
                                if jitter <= 0.0 {
                                    return (0.0, 0.0);
                                }
                                let cell_x = ((x as f64 + 0.5 - ox) / sw).floor() as i64;
                                let cell_y = ((y as f64 + 0.5 - oy) / sh).floor() as i64;
                                let hash = |a: i64, b: i64| -> u64 {
                                    let mut z = (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                                        ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
                                    z ^= z >> 30;
                                    z = z.wrapping_mul(0xBF58_476D_1CE4_E5B9);
                                    z ^= z >> 27;
                                    z = z.wrapping_mul(0x94D0_49BB_1331_11EB);
                                    z ^ (z >> 31)
                                };
                                let unit = |bits: u64| (bits >> 11) as f64 / (1u64 << 53) as f64;
                                let hx = unit(hash(cell_x, cell_y));
                                let hy =
                                    unit(hash(cell_y ^ 0x5DEE_CE66_1F3A_9B21u64 as i64, cell_x));
                                ((hx - 0.5) * jitter * sw, (hy - 0.5) * jitter * sh)
                            };
                            match &*entry {
                                DecodedPixels::Rgba8(w, h, bytes) => {
                                    let (w, h) = (*w as i64, *h as i64);
                                    let patch_seed = {
                                        let mut seed = 0u64;
                                        for byte in spec.blob.to_string().bytes() {
                                            seed = seed
                                                .wrapping_mul(131)
                                                .wrapping_add(u64::from(byte));
                                        }
                                        for value in [
                                            spec.source.x,
                                            spec.source.y,
                                            spec.source.w,
                                            spec.source.h,
                                            spec.patch as f64,
                                        ] {
                                            seed =
                                                seed.wrapping_mul(31).wrapping_add(value.to_bits());
                                        }
                                        seed
                                    };
                                    let patch_dims = (
                                        (bbox.w.max(1.0).round() as usize).min(2048),
                                        (bbox.h.max(1.0).round() as usize).min(2048),
                                    );
                                    let reference: Option<Vec<f32>> = if let Some((
                                        axis,
                                        at_start,
                                        at_end,
                                    )) =
                                        spec.brightness_ramp.clone()
                                    {
                                        let (bw, bh) = patch_dims;
                                        let mut field = vec![0.0f32; bw * bh];
                                        for row in 0..bh {
                                            for col in 0..bw {
                                                let t = if axis == "x" {
                                                    if bw > 1 {
                                                        col as f32 / (bw - 1) as f32
                                                    } else {
                                                        0.0
                                                    }
                                                } else if bh > 1 {
                                                    row as f32 / (bh - 1) as f32
                                                } else {
                                                    0.0
                                                };
                                                field[row * bw + col] =
                                                    at_start + (at_end - at_start) * t;
                                            }
                                        }
                                        Some(field)
                                    } else if spec.brightness_match {
                                        let origin = layer_buffer.bbox();
                                        let (bw, bh) = patch_dims;
                                        let mut field = vec![0.0f32; bw * bh];
                                        let mut covered = 0usize;
                                        for row in 0..bh {
                                            for col in 0..bw {
                                                let local_x =
                                                    (ox - origin.x).round() as i64 + col as i64;
                                                let local_y =
                                                    (oy - origin.y).round() as i64 + row as i64;
                                                if local_x < 0 || local_y < 0 {
                                                    continue;
                                                }
                                                let pixel = layer_buffer
                                                    .pixel(local_x as u32, local_y as u32);
                                                let alpha = pixel[3];
                                                if alpha <= 0.0 {
                                                    continue;
                                                }
                                                let r = pixel[0] / alpha;
                                                let g = pixel[1] / alpha;
                                                let b = pixel[2] / alpha;
                                                field[row * bw + col] =
                                                    (r * 0.299 + g * 0.587 + b * 0.114) * alpha;
                                                covered += 1;
                                            }
                                        }
                                        if covered * 10 >= bw * bh {
                                            Some(field)
                                        } else {
                                            track.unsupported.push(format!(
                                                    "brightness_match 需要目标区域下方的已有内容作参考，\
                                                     但图层内容覆盖只有 {covered}/{} 像素（<10% ⇒ 视为无参考）\
                                                     ⇒ 本次**未做亮度匹配**（对象 {}）",
                                                    bw * bh,
                                                    object.id
                                                ));
                                            None
                                        }
                                    } else {
                                        None
                                    };
                                    let patch_buf: Option<Vec<u8>> = if spec.mode == "patch" {
                                        Some(quilt_patches(
                                            bytes,
                                            w as usize,
                                            h as usize,
                                            patch_dims,
                                            spec.patch as usize,
                                            spec.overlap as usize,
                                            spec.candidates as usize,
                                            patch_seed,
                                            spec.seam == "min_error",
                                            reference.as_deref(),
                                        ))
                                    } else {
                                        None
                                    };
                                    let sample = |x: i32, y: i32| -> LinearRgba {
                                        if let Some(buf) = &patch_buf {
                                            let px = (x as f64 - ox).floor() as i64;
                                            let py = (y as f64 - oy).floor() as i64;
                                            let px = px
                                                .clamp(0, patch_dims.0.saturating_sub(1) as i64)
                                                as usize;
                                            let py = py
                                                .clamp(0, patch_dims.1.saturating_sub(1) as i64)
                                                as usize;
                                            let index = (py * patch_dims.0 + px) * 4;
                                            let Some(&[r, g, b, a]) = buf.get(index..index + 4)
                                            else {
                                                return [0.0, 0.0, 0.0, 0.0];
                                            };
                                            return [
                                                lut[r as usize],
                                                lut[g as usize],
                                                lut[b as usize],
                                                f32::from(a) / 255.0,
                                            ];
                                        }
                                        let (jx, jy) = tile_shift(x, y);
                                        let dx = (x as f64 + 0.5 - ox + jx).rem_euclid(sw);
                                        let dy = (y as f64 + 0.5 - oy + jy).rem_euclid(sh);
                                        let px = ((dx * sx_scale) as i64).clamp(0, w - 1);
                                        let py = ((dy * sy_scale) as i64).clamp(0, h - 1);
                                        let index = ((py * w + px) * 4) as usize;
                                        if let Some(&[r, g, b, a]) = bytes.get(index..index + 4) {
                                            [
                                                lut[r as usize],
                                                lut[g as usize],
                                                lut[b as usize],
                                                f32::from(a) / 255.0,
                                            ]
                                        } else {
                                            [0.0, 0.0, 0.0, 0.0]
                                        }
                                    };
                                    layer_buffer.fill_coverage_sampled(
                                        &coverage,
                                        sample,
                                        BlendMode::Normal,
                                        opacity,
                                    );
                                }
                                #[cfg(feature = "raw")]
                                DecodedPixels::Linear(w, h, values) => {
                                    for ignored in raw_texture_ignored_params(
                                        &spec.mode,
                                        spec.brightness_match,
                                        spec.brightness_ramp.is_some(),
                                    ) {
                                        track.unsupported.push(format!(
                                            "RAW 源纹理暂不支持 {ignored} ⇒ 本次**未生效**（对象 {}）",
                                            object.id
                                        ));
                                    }
                                    let (w, h) = (*w as i64, *h as i64);
                                    let sample = |x: i32, y: i32| -> LinearRgba {
                                        let (jx, jy) = tile_shift(x, y);
                                        let dx = (x as f64 + 0.5 - ox + jx).rem_euclid(sw);
                                        let dy = (y as f64 + 0.5 - oy + jy).rem_euclid(sh);
                                        let px = ((dx * sx_scale) as i64).clamp(0, w - 1);
                                        let py = ((dy * sy_scale) as i64).clamp(0, h - 1);
                                        let index = ((py * w + px) * 3) as usize;
                                        if let Some(&[r, g, b]) = values.get(index..index + 3) {
                                            [r, g, b, 1.0]
                                        } else {
                                            [0.0, 0.0, 0.0, 0.0]
                                        }
                                    };
                                    layer_buffer.fill_coverage_sampled(
                                        &coverage,
                                        sample,
                                        BlendMode::Normal,
                                        opacity,
                                    );
                                }
                            }
                        }
                    }
                    probe_objects.record("shape:fill", t_shape_fill.stop());
                    if stroke_width > 0.0 {
                        let outlines: Vec<Vec<(f64, f64)>> = if kind == ShapeKind::Path {
                            subpaths
                                .iter()
                                .map(|sub| {
                                    crate::path::flatten_subpath(sub, crate::path::FLATTEN_TOL)
                                })
                                .collect()
                        } else {
                            vec![shape_outline(kind, bbox, points)]
                        };
                        for outline in &outlines {
                            if outline.len() >= 2 {
                                let brush = BrushSpec {
                                    size: stroke_width,
                                    color: stroke_color.unwrap_or(color),
                                    opacity: f64::from(opacity),
                                    seed: object
                                        .data
                                        .get("seed")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(0),
                                    ..BrushSpec::default()
                                };
                                let geometry = StrokeGeometry {
                                    points: outline
                                        .iter()
                                        .map(|(x, y)| StrokePoint {
                                            x: *x,
                                            y: *y,
                                            pressure: 1.0,
                                        })
                                        .collect(),
                                    smooth: false,
                                };
                                match &shape_clip {
                                    Some(clip) => {
                                        let samples: Vec<(f64, f64, f64)> = geometry
                                            .points
                                            .iter()
                                            .map(|point| (point.x, point.y, point.pressure))
                                            .collect();
                                        let stamps = crate::geometry::dashed_line(
                                            &samples,
                                            brush.spacing_pixels(),
                                            brush.dash,
                                        );
                                        crate::brush::stamp_samples_clipped(
                                            layer_buffer,
                                            &brush,
                                            &stamps,
                                            &|x, y| clip.coverage(x, y),
                                        );
                                    }
                                    None => {
                                        let drawn = crate::brush::stamp_stroke_on(
                                            layer_buffer,
                                            &brush,
                                            &geometry,
                                            (self.grid.width(), self.grid.height()),
                                        );
                                        note_stamps(drawn);
                                    }
                                }
                            }
                        }
                    }
                }
                Primitive::Adjustment {
                    ref kind,
                    ref params,
                } => {
                    if !apply_adjustment(
                        layer_buffer,
                        kind,
                        params,
                        opacity,
                        (state.width as f64, state.height as f64),
                    ) {
                        track
                            .unsupported
                            .push(format!("调整类型未实现: {kind}（对象 {}）", object.id));
                    }
                }
                Primitive::Filter {
                    ref name,
                    ref params,
                } => {
                    if !apply_filter(
                        layer_buffer,
                        name,
                        params,
                        opacity,
                        (state.width as f64, state.height as f64),
                    ) {
                        track
                            .unsupported
                            .push(format!("滤镜未实现: {name}（对象 {}）", object.id));
                    }
                }
                Primitive::RasterPatch {
                    ref blob,
                    width,
                    height,
                    offset,
                    transform,
                    ref mime_type,
                    ref tiles, // **分块路下一步接 ✓**（本轮惰性 ✓）
                    ref raw_develop,
                    blend,
                } => {
                    let mut tile_fallback_note: Option<String> = None;
                    if transform.is_identity() {
                        let d = layer_buffer.bbox();
                        let x0 = (offset.0 as i64).max(d.x as i64);
                        let y0 = (offset.1 as i64).max(d.y as i64);
                        let x1 = ((offset.0 as i64) + i64::from(width)).min((d.x + d.w) as i64);
                        let y1 = ((offset.1 as i64) + i64::from(height)).min((d.y + d.h) as i64);
                        if x0 < x1 && y0 < y1 {
                            let (rw, rh) = ((x1 - x0) as u32, (y1 - y0) as u32);
                            let (src_x, src_y) = (x0 - offset.0 as i64, y0 - offset.1 as i64);
                            let stitched = (|| -> Option<Vec<u8>> {
                                let hash: yanshi_core::atom::BlobHash =
                                    tiles.as_deref()?.parse().ok()?;
                                if env_trace_cache_key() {
                                    eprintln!("TILE_PATH {hash}");
                                }
                                let mut t_index = stage_probe::Stage::start();
                                let index: crate::bitmap_tiles::BitmapIndex =
                                    serde_json::from_slice(&store.get(&hash).ok()?).ok()?;
                                if !index.is_consistent() {
                                    return None;
                                }
                                {
                                    let __d = t_index.stop();
                                    if env_render_probe() {
                                        eprintln!("PROBE raster tile-index={:?}", __d);
                                    }
                                }
                                let mut t_parts = stage_probe::Stage::start();
                                let slots = index.tiles_for_rect(src_x, src_y, rw, rh);
                                let mut parts = Vec::with_capacity(slots.len());
                                for slot in &slots {
                                    let text = index.tiles.get(*slot)?;
                                    let th: yanshi_core::atom::BlobHash = text.parse().ok()?;
                                    parts.push(store.get(&th).ok()?);
                                }
                                if env_render_probe() {
                                    let mut seen: std::collections::HashMap<&str, u32> =
                                        std::collections::HashMap::new();
                                    for slot in &slots {
                                        if let Some(text) = index.tiles.get(*slot) {
                                            *seen.entry(text.as_str()).or_insert(0) += 1;
                                        }
                                    }
                                    let hot = seen.values().copied().max().unwrap_or(0);
                                    eprintln!(
                                        "PROBE raster parts 块数={} 去重={} 最热={}",
                                        slots.len(),
                                        seen.len(),
                                        hot
                                    );
                                }
                                {
                                    let __d = t_parts.stop();
                                    if env_render_probe() {
                                        eprintln!("PROBE raster parts={:?}", __d);
                                    }
                                }
                                let mut t_asm = stage_probe::Stage::start();
                                let stitched = crate::bitmap_tiles::assemble_region_sparse(
                                    index.width,
                                    index.height,
                                    &slots,
                                    &parts,
                                    (src_x, src_y, rw, rh),
                                );
                                {
                                    let __d = t_asm.stop();
                                    if env_render_probe() {
                                        eprintln!("PROBE raster assemble={:?}", __d);
                                    }
                                }
                                if env_trace_tile_stitch() {
                                    let part_info: Vec<String> = parts
                                        .iter()
                                        .map(|b| {
                                            let nz = b.iter().filter(|v| **v != 0).count();
                                            format!("{}B/nz{}", b.len(), nz)
                                        })
                                        .collect();
                                    let out_info = stitched.as_ref().map(|o| {
                                        (
                                            o.len(),
                                            o.iter().filter(|v| **v != 0).count(),
                                            o.chunks_exact(4).filter(|px| px[3] > 0).count(),
                                        )
                                    });
                                    eprintln!(
                                        "TILE_STITCH bitmap={}x{} rect=({src_x},{src_y},{rw},{rh}) \
                                         slots={:?} parts=[{}] out={out_info:?}",
                                        index.width,
                                        index.height,
                                        slots,
                                        part_info.join(" ")
                                    );
                                }
                                stitched
                            })();
                            if let Some(rgba) = stitched {
                                if rgba.chunks_exact(4).any(|pixel| pixel[3] > 0) {
                                    match blend {
                                        PatchBlend::Erase => {
                                            layer_buffer
                                                .erase_rgba8(x0, y0, rw, rh, &rgba, opacity);
                                        }
                                        PatchBlend::InkMultiply => {
                                            layer_buffer
                                                .ink_multiply_rgba8(x0, y0, rw, rh, &rgba, opacity);
                                        }
                                        PatchBlend::InkWetMerge => {
                                            layer_buffer.ink_wet_merge_rgba8(
                                                x0, y0, rw, rh, &rgba, opacity,
                                            );
                                        }
                                        PatchBlend::SourceOver => {
                                            layer_buffer.blit_rgba8(x0, y0, rw, rh, &rgba, opacity);
                                        }
                                    }
                                    if env_trace_blit_join() {
                                        let (cx, cy) = (x0 + (rw / 2) as i64, y0 + (rh / 2) as i64);
                                        let mid = (((rh / 2) as usize) * (rw as usize)
                                            + (rw / 2) as usize)
                                            * 4;
                                        let src = rgba
                                            .get(mid..mid + 4)
                                            .map(|p| (p[0], p[1], p[2], p[3]));
                                        let b = layer_buffer.bbox();
                                        let local_ok = cx >= b.x as i64
                                            && cx < (b.x + b.w) as i64
                                            && cy >= b.y as i64
                                            && cy < (b.y + b.h) as i64;
                                        let got = if local_ok {
                                            let px = layer_buffer.pixel(
                                                (cx - b.x as i64) as u32,
                                                (cy - b.y as i64) as u32,
                                            );
                                            Some((px[0], px[1], px[2], px[3]))
                                        } else {
                                            None
                                        };
                                        let buf = layer_buffer.pixels().as_ptr() as usize;
                                        eprintln!(
                                            "BLIT_JOIN_AFTER pass={} dst=({x0},{y0},{rw},{rh}) centre=({cx},{cy}) \
                                             band=({},{},{},{}) in_band={local_ok} \
                                             stitched_centre={src:?} band_after={got:?} buf={buf:?}",
                                            PASS_SEQ.load(std::sync::atomic::Ordering::Relaxed),
                                            b.x,
                                            b.y,
                                            b.w,
                                            b.h
                                        );
                                    }
                                    continue;
                                }
                                tile_fallback_note = Some(format!(
                                    "位图补丁的**分块索引拼出了一张全透明缓冲**（对象 {}，blob {blob}）\
                                     ⇒ **落回整幅路**后仍未画出像素（索引可能过期，或块内容为空 ✓）",
                                    object.id
                                ));
                            }
                        }
                    }

                    if env_trace_cache_key() {
                        eprintln!("CACHE_KEY {blob}|{width}x{height}|{mime_type}");
                    }
                    let cache_key = match &raw_develop {
                        Some(record) => {
                            let preview_suffix = record
                                .get("developed_max_edge")
                                .and_then(serde_json::Value::as_u64)
                                .map(|edge| format!("|preview{edge}"))
                                .unwrap_or_default();
                            format!(
                                "{blob}|{width}x{height}|{mime_type}|raw={}{preview_suffix}",
                                serde_json::to_string(record).unwrap_or_default()
                            )
                        }
                        None => format!("{blob}|{width}x{height}|{mime_type}"),
                    };
                    let mut t_decode = stage_probe::Stage::start();
                    let Some(entry) = bitmaps.get_or_decode(&cache_key, || {
                        fetch_raster_patch(
                            store,
                            blob,
                            mime_type,
                            width,
                            height,
                            &object.id,
                            raw_develop.as_ref(),
                            &mut track.unsupported,
                            &mut track.missing_blobs,
                        )
                    })?
                    else {
                        if let Some(note) = tile_fallback_note.take() {
                            track.unsupported.push(note);
                        }
                        continue;
                    };
                    {
                        let __d = t_decode.stop();
                        if env_render_probe() {
                            eprintln!("PROBE raster decode={:?}", __d);
                        }
                    }
                    let mut t_blit = stage_probe::Stage::start();
                    if !transform.is_identity() {
                        let placed = yanshi_core::bake::Affine2D::compose(
                            transform,
                            yanshi_core::bake::Affine2D([1.0, 0.0, 0.0, 1.0, offset.0, offset.1]),
                        );
                        let (ox, oy) = layer_buffer.origin();
                        let bw = layer_buffer.width();
                        let bh = layer_buffer.height();
                        let step = layer_buffer.step();
                        let dest = crate::object::AffineSampleDest {
                            origin: (ox, oy),
                            width: bw,
                            height: bh,
                            step,
                        };
                        match &*entry {
                            DecodedPixels::Rgba8(w, h, bytes) => {
                                let sampled = crate::object::sample_affine_rgba8(
                                    bytes, *w, *h, placed, dest,
                                )?;
                                for ly in 0..bh {
                                    for lx in 0..bw {
                                        let idx = ((ly * bw + lx) * 4) as usize;
                                        let bytes4 = [
                                            sampled[idx],
                                            sampled[idx + 1],
                                            sampled[idx + 2],
                                            sampled[idx + 3],
                                        ];
                                        if bytes4[3] == 0 {
                                            continue;
                                        }
                                        let mut pixel = crate::color::u8x4_to_linear_premul(bytes4);
                                        for value in pixel.iter_mut() {
                                            *value *= opacity;
                                        }
                                        match blend {
                                            PatchBlend::Erase => {
                                                layer_buffer.erase_at(lx, ly, pixel[3]);
                                            }
                                            PatchBlend::InkMultiply => {
                                                layer_buffer.ink_multiply_at(lx, ly, pixel);
                                            }
                                            PatchBlend::InkWetMerge => {
                                                layer_buffer.ink_wet_merge_at(lx, ly, pixel);
                                            }
                                            PatchBlend::SourceOver => {
                                                layer_buffer.blend(lx, ly, pixel);
                                            }
                                        }
                                    }
                                }
                            }
                            #[cfg(feature = "raw")]
                            DecodedPixels::Linear(w, h, values) => {
                                let Some(inv) = placed.inverse() else {
                                    track.unsupported.push(format!(
                                        "位图补丁 {} 的仿射奇异，无法采样，跳过",
                                        object.id
                                    ));
                                    continue;
                                };
                                let sampled = crate::object::sample_affine_linear(
                                    values, *w, *h, placed, dest,
                                );
                                let [ia, ib, ic, id, ie, inf] = inv.0;
                                let stepf = step.max(1) as f64;
                                for ly in 0..bh {
                                    for lx in 0..bw {
                                        let cx = ox as f64 + lx as f64 * stepf + stepf / 2.0;
                                        let cy = oy as f64 + ly as f64 * stepf + stepf / 2.0;
                                        let sx = ia * cx + ic * cy + ie - 0.5;
                                        let sy = ib * cx + id * cy + inf - 0.5;
                                        if sx + 1.0 < 0.0
                                            || sx >= *w as f64
                                            || sy + 1.0 < 0.0
                                            || sy >= *h as f64
                                        {
                                            continue;
                                        }
                                        let idx = ((ly * bw + lx) * 3) as usize;
                                        let pixel = [
                                            sampled[idx] * opacity,
                                            sampled[idx + 1] * opacity,
                                            sampled[idx + 2] * opacity,
                                            opacity,
                                        ];
                                        layer_buffer.blend(lx, ly, pixel);
                                    }
                                }
                            }
                        }
                    } else {
                        match &*entry {
                            DecodedPixels::Rgba8(w, h, bytes) => match blend {
                                PatchBlend::Erase => {
                                    layer_buffer.erase_rgba8(
                                        offset.0 as i64,
                                        offset.1 as i64,
                                        *w,
                                        *h,
                                        bytes,
                                        opacity,
                                    );
                                }
                                PatchBlend::InkMultiply => {
                                    layer_buffer.ink_multiply_rgba8(
                                        offset.0 as i64,
                                        offset.1 as i64,
                                        *w,
                                        *h,
                                        bytes,
                                        opacity,
                                    );
                                }
                                PatchBlend::InkWetMerge => {
                                    layer_buffer.ink_wet_merge_rgba8(
                                        offset.0 as i64,
                                        offset.1 as i64,
                                        *w,
                                        *h,
                                        bytes,
                                        opacity,
                                    );
                                }
                                PatchBlend::SourceOver => {
                                    layer_buffer.blit_rgba8(
                                        offset.0 as i64,
                                        offset.1 as i64,
                                        *w,
                                        *h,
                                        bytes,
                                        opacity,
                                    );
                                }
                            },
                            #[cfg(feature = "raw")]
                            DecodedPixels::Linear(w, h, values) => {
                                layer_buffer.blit_linear(
                                    offset.0 as i64,
                                    offset.1 as i64,
                                    *w,
                                    *h,
                                    values,
                                    opacity,
                                );
                            }
                        }
                    }
                    {
                        let __d = t_blit.stop();
                        if env_render_probe() {
                            eprintln!("PROBE raster blit={:?}", __d);
                        }
                    }
                    if let Some(note) = tile_fallback_note.take() {
                        if env_trace_tile_stitch() {
                            eprintln!("TILE_FALLBACK_OK {note}");
                        }
                    }
                }
                Primitive::BakedBase {
                    ref blob,
                    width,
                    height,
                    bake_seq,
                    source_up_to_seq: _,
                    transform,
                } => {
                    let cache_key = format!("{blob}|{width}x{height}|{PNG_MIME}");
                    let Some(entry) = bitmaps.get_or_decode(&cache_key, || {
                        let bytes = match store.get(blob) {
                            Ok(bytes) => bytes,
                            Err(_) => {
                                return Err(yanshi_core::bake::missing_baked_blob_error(
                                    &layer.id,
                                    blob.as_str(),
                                    bake_seq,
                                ));
                            }
                        };
                        let (dw, dh, rgba8) = crate::png::decode_png(&bytes).ok_or_else(|| {
                            YanshiError::new(
                                yanshi_core::ErrorCode::InvalidArgument,
                                yanshi_core::ErrorContext::detail(format!(
                                    "压平基底 PNG 解码失败（对象 {}，blob {blob}）",
                                    object.id
                                )),
                            )
                            .with_object(object.id.clone())
                            .with_blob(blob.to_string())
                        })?;
                        Ok(Some(DecodedPixels::Rgba8(dw, dh, rgba8)))
                    })?
                    else {
                        return Err(yanshi_core::bake::missing_baked_blob_error(
                            &layer.id,
                            blob.as_str(),
                            bake_seq,
                        ));
                    };
                    let (dw, dh, rgba8) = match &*entry {
                        DecodedPixels::Rgba8(w, h, bytes) => (*w, *h, bytes.as_slice()),
                        #[cfg(feature = "raw")]
                        DecodedPixels::Linear(..) => {
                            return Err(YanshiError::new(
                                yanshi_core::ErrorCode::InvalidArgument,
                                yanshi_core::ErrorContext::detail(format!(
                                    "压平基底缓存条目非 RGBA8（对象 {}，blob {blob}）",
                                    object.id
                                )),
                            )
                            .with_object(object.id.clone())
                            .with_blob(blob.to_string()));
                        }
                    };
                    if dw != width || dh != height {
                        track.unsupported.push(format!(
                            "压平基底尺寸与声明不一致（对象 {}，声明 {}x{}，实际 {}x{}）：按实际尺寸渲染",
                            object.id, width, height, dw, dh
                        ));
                    }
                    if transform.is_identity() {
                        layer_buffer.blit_rgba8(0, 0, dw, dh, rgba8, opacity);
                    } else {
                        let (ox, oy) = layer_buffer.origin();
                        let bw = layer_buffer.width();
                        let bh = layer_buffer.height();
                        let step = layer_buffer.step();
                        let sampled = crate::object::sample_affine_rgba8(
                            rgba8,
                            dw,
                            dh,
                            transform,
                            crate::object::AffineSampleDest {
                                origin: (ox, oy),
                                width: bw,
                                height: bh,
                                step,
                            },
                        )?;
                        for ly in 0..bh {
                            for lx in 0..bw {
                                let idx = ((ly * bw + lx) * 4) as usize;
                                let bytes4 = [
                                    sampled[idx],
                                    sampled[idx + 1],
                                    sampled[idx + 2],
                                    sampled[idx + 3],
                                ];
                                if bytes4[3] == 0 {
                                    continue;
                                }
                                let mut pixel = crate::color::u8x4_to_linear_premul(bytes4);
                                for value in pixel.iter_mut() {
                                    *value *= opacity;
                                }
                                layer_buffer.blend(lx, ly, pixel);
                            }
                        }
                    }
                }
                Primitive::Text {
                    ref text,
                    size,
                    color,
                    ref align,
                    position,
                    ..
                } => {
                    let text_clip = object_clip(state, &layer.id, object);
                    let coverage = |x: f64, y: f64| match &text_clip {
                        Some(clip) => clip.coverage(x, y),
                        None => 1.0,
                    };
                    let drawn = crate::font::draw_text_sized(
                        layer_buffer,
                        text.as_str(),
                        position.0,
                        position.1,
                        size,
                        color,
                        align.as_str(),
                        0.0,
                        &coverage,
                    );
                    if drawn == 0 {
                        track.unsupported.push(format!(
                            "文本未绘制出像素（对象 {}，文本 {:?}）",
                            object.id, text
                        ));
                    }
                }
                Primitive::Retouch {
                    ref kind,
                    ref points,
                    offset,
                    size,
                    hardness,
                    opacity,
                    jitter,
                    smudge_length,
                    deposit,
                } => {
                    if !crate::object::RETOUCH_KINDS.contains(&kind.as_str()) {
                        track
                            .unsupported
                            .push(format!("修图类型未实现: {kind}（对象 {}）", object.id));
                        continue;
                    }
                    if kind == "erase" {
                        let brush_radius = size.max(1.0) / 2.0;
                        let erase_hardness = hardness.clamp(0.0, 1.0);
                        let strength = opacity.clamp(0.0, 1.0);
                        let spacing = (size.max(1.0) * 0.15).max(1.0);
                        let pressures: Vec<f64> = object
                            .data
                            .get("points")
                            .and_then(Value::as_array)
                            .map(|list| {
                                list.iter()
                                    .map(|point| {
                                        point.get(2).and_then(Value::as_f64).unwrap_or(1.0)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let pressure_at = |index: usize| -> f64 {
                            pressures.get(index).copied().unwrap_or(1.0).clamp(0.0, 1.0)
                        };
                        let samples: Vec<(f64, f64, f64)> = points
                            .iter()
                            .enumerate()
                            .map(|(index, (x, y))| (*x, *y, strength * pressure_at(index)))
                            .collect();
                        let clip = object_clip(state, &layer.id, object);
                        crate::brush::reset_dab_cache_stroke();
                        for stamp in crate::geometry::dashed_line(&samples, spacing, None) {
                            if let Some(clip) = &clip {
                                crate::brush::erase_stamp_clipped(
                                    layer_buffer,
                                    stamp.0,
                                    stamp.1,
                                    brush_radius,
                                    erase_hardness,
                                    stamp.2,
                                    &|x, y| clip.coverage(x, y),
                                );
                            } else {
                                crate::brush::erase_stamp(
                                    layer_buffer,
                                    stamp.0,
                                    stamp.1,
                                    brush_radius,
                                    erase_hardness,
                                    stamp.2,
                                );
                            }
                        }
                        continue;
                    }
                    let retouch_clip = object_clip(state, &layer.id, object);
                    let healing = kind == "heal";
                    let smudging = kind == "smudge";
                    let source = layer_buffer.clone();
                    let brush = crate::brush::BrushSpec {
                        size: size.max(1.0),
                        hardness: hardness.clamp(0.0, 1.0),
                        color: [0.0, 0.0, 0.0, 1.0],
                        opacity: opacity.clamp(0.0, 1.0),
                        flow: 1.0,
                        spacing: 0.15,
                        jitter: jitter.max(0.0),
                        ..Default::default()
                    };
                    let samples: Vec<(f64, f64, f64)> =
                        points.iter().map(|(x, y)| (*x, *y, 1.0)).collect();
                    let stamps =
                        crate::geometry::dashed_line(&samples, brush.spacing_pixels(), None);
                    let radius = brush.size / 2.0;
                    let origin = layer_buffer.origin();
                    for (stamp_index, stamp) in stamps.iter().enumerate() {
                        let (cx, cy) = (stamp.0, stamp.1);
                        let stamp_offset = if smudging {
                            let (dx, dy) = if stamp_index == 0 {
                                if stamps.len() < 2 {
                                    continue;
                                }
                                (stamps[1].0 - cx, stamps[1].1 - cy)
                            } else {
                                (
                                    cx - stamps[stamp_index - 1].0,
                                    cy - stamps[stamp_index - 1].1,
                                )
                            };
                            let length = (dx * dx + dy * dy).sqrt();
                            if length <= 1e-9 {
                                continue;
                            }
                            let back = smudge_length.max(1.0);
                            (-dx / length * back, -dy / length * back)
                        } else {
                            offset
                        };
                        let inv_step = 1.0 / (layer_buffer.step().max(1) as f64);
                        let sx = (cx + stamp_offset.0 - origin.0 as f64) * inv_step;
                        let sy = (cy + stamp_offset.1 - origin.1 as f64) * inv_step;
                        let sampled = if smudging {
                            match sample_smudge_neighbourhood(&source, sx, sy) {
                                Some(pixel) => pixel,
                                None => continue,
                            }
                        } else {
                            if sx < 0.0 || sy < 0.0 {
                                continue;
                            }
                            let (ix, iy) = (sx.round() as u32, sy.round() as u32);
                            if ix >= source.width() || iy >= source.height() {
                                continue;
                            }
                            source.pixel(ix, iy)
                        };
                        if sampled[3] <= 0.0 {
                            continue;
                        }
                        let mut straight = [
                            sampled[0] / sampled[3],
                            sampled[1] / sampled[3],
                            sampled[2] / sampled[3],
                        ];
                        if healing {
                            let dest_x = (cx - origin.0 as f64).max(0.0) as u32;
                            let dest_y = (cy - origin.1 as f64).max(0.0) as u32;
                            let radius_u32 = radius.max(1.0) as u32;
                            let mut source_mean = [0.0f32; 3];
                            let mut dest_mean = [0.0f32; 3];
                            let mut samples_count = 0.0f32;
                            for step in 0..8 {
                                let angle = std::f32::consts::TAU * (step as f32) / 8.0;
                                let ox =
                                    (libm::cosf(angle) * (radius_u32 as f32 * 0.5)).round() as i64;
                                let oy =
                                    (libm::sinf(angle) * (radius_u32 as f32 * 0.5)).round() as i64;
                                let source_x =
                                    (sx as i64 + ox).clamp(0, source.width() as i64 - 1) as u32;
                                let source_y =
                                    (sy as i64 + oy).clamp(0, source.height() as i64 - 1) as u32;
                                let dest_x =
                                    (dest_x as i64 + ox).clamp(0, source.width() as i64 - 1) as u32;
                                let dest_y = (dest_y as i64 + oy)
                                    .clamp(0, source.height() as i64 - 1)
                                    as u32;
                                let a = source.pixel(source_x, source_y);
                                let b = source.pixel(dest_x, dest_y);
                                if a[3] <= 0.0 || b[3] <= 0.0 {
                                    continue;
                                }
                                for channel in 0..3 {
                                    source_mean[channel] += a[channel] / a[3];
                                    dest_mean[channel] += b[channel] / b[3];
                                }
                                samples_count += 1.0;
                            }
                            if samples_count > 0.0 {
                                for channel in 0..3 {
                                    let delta =
                                        (dest_mean[channel] - source_mean[channel]) / samples_count;
                                    straight[channel] = (straight[channel] + delta).clamp(0.0, 1.0);
                                }
                            }
                        }
                        let shaded = retouch_color(straight, deposit as f32);
                        let color = [
                            shaded[0],
                            shaded[1],
                            shaded[2],
                            (brush.opacity as f32 * sampled[3]).clamp(0.0, 1.0),
                        ];
                        match &retouch_clip {
                            Some(clip) => crate::brush::draw_stamp_clipped(
                                layer_buffer,
                                cx,
                                cy,
                                radius,
                                brush.hardness,
                                color,
                                BlendMode::Normal,
                                &|x, y| clip.coverage(x, y),
                            ),
                            None => crate::brush::draw_stamp(
                                layer_buffer,
                                cx,
                                cy,
                                radius,
                                brush.hardness,
                                color,
                                BlendMode::Normal,
                            ),
                        }
                    }
                    continue;
                }
                Primitive::Liquify {
                    ref mode,
                    ref points,
                    size,
                    strength,
                    direction,
                } => {
                    let radius = (size.max(2.0)) / 2.0;
                    let liquify_clip = object_clip(state, &layer.id, object);
                    let length = (direction.0 * direction.0 + direction.1 * direction.1)
                        .sqrt()
                        .max(1e-9);
                    let (ux, uy) = (direction.0 / length, direction.1 / length);
                    let max_shift = (strength.clamp(-2.0, 2.0)) * size;
                    let origin = layer_buffer.origin();
                    let margin = max_shift.abs().ceil() + 2.0;
                    let mut snapshot_min_x = f64::INFINITY;
                    let mut snapshot_min_y = f64::INFINITY;
                    let mut snapshot_max_x = f64::NEG_INFINITY;
                    let mut snapshot_max_y = f64::NEG_INFINITY;
                    for (px, py) in points {
                        snapshot_min_x = snapshot_min_x.min(px - radius - margin);
                        snapshot_min_y = snapshot_min_y.min(py - radius - margin);
                        snapshot_max_x = snapshot_max_x.max(px + radius + margin);
                        snapshot_max_y = snapshot_max_y.max(py + radius + margin);
                    }
                    let step_i = layer_buffer.step() as i64;
                    let sx_clamped0 = (snapshot_min_x.floor() as i64).max(origin.0);
                    let sy_clamped0 = (snapshot_min_y.floor() as i64).max(origin.1);
                    let sx_clamped1 = (snapshot_max_x.ceil() as i64)
                        .min(origin.0 + layer_buffer.doc_width() as i64);
                    let sy_clamped1 = (snapshot_max_y.ceil() as i64)
                        .min(origin.1 + layer_buffer.doc_height() as i64);
                    if sx_clamped1 <= sx_clamped0 || sy_clamped1 <= sy_clamped0 {
                        continue;
                    }
                    let first_sx = (sx_clamped0 - origin.0 + step_i - 1).div_euclid(step_i);
                    let first_sy = (sy_clamped0 - origin.1 + step_i - 1).div_euclid(step_i);
                    let source_width =
                        ((sx_clamped1 - 1 - origin.0) / step_i - first_sx + 1) as u32;
                    let source_height =
                        ((sy_clamped1 - 1 - origin.1) / step_i - first_sy + 1) as u32;
                    let source_origin =
                        (origin.0 + first_sx * step_i, origin.1 + first_sy * step_i);
                    thread_local! {
                        static LIQUIFY_SRC_SCRATCH: std::cell::RefCell<Vec<f32>> =
                            const { std::cell::RefCell::new(Vec::new()) };
                    }
                    let width = layer_buffer.width();
                    let height = layer_buffer.height();
                    let mut affected_min_x = f64::INFINITY;
                    let mut affected_min_y = f64::INFINITY;
                    let mut affected_max_x = f64::NEG_INFINITY;
                    let mut affected_max_y = f64::NEG_INFINITY;
                    for (px, py) in points {
                        affected_min_x = affected_min_x.min(px - radius);
                        affected_min_y = affected_min_y.min(py - radius);
                        affected_max_x = affected_max_x.max(px + radius);
                        affected_max_y = affected_max_y.max(py + radius);
                    }
                    let step_f = layer_buffer.step() as f64;
                    let start_x = (((affected_min_x - origin.0 as f64) / step_f)
                        .floor()
                        .max(0.0) as u32)
                        .min(width);
                    let start_y = (((affected_min_y - origin.1 as f64) / step_f)
                        .floor()
                        .max(0.0) as u32)
                        .min(height);
                    let end_x = (((affected_max_x - origin.0 as f64) / step_f)
                        .ceil()
                        .max(0.0) as u32
                        + 1)
                    .min(width);
                    let end_y = (((affected_max_y - origin.1 as f64) / step_f)
                        .ceil()
                        .max(0.0) as u32
                        + 1)
                    .min(height);
                    let span_w = (end_x - start_x) as usize;
                    let span_h = (end_y - start_y) as usize;
                    if span_w == 0 || span_h == 0 || source_width == 0 || source_height == 0 {
                        continue;
                    }
                    let pre_targets: Option<Vec<LinearRgba>> = liquify_clip.as_ref().map(|_| {
                        let mut values = Vec::with_capacity(span_w * span_h);
                        let buf_w = width as usize;
                        let buf_px = layer_buffer.pixels();
                        for y in start_y..end_y {
                            let base = (y as usize * buf_w + start_x as usize) * 4;
                            for px in buf_px[base..base + span_w * 4].chunks_exact(4) {
                                values.push([px[0], px[1], px[2], px[3]]);
                            }
                        }
                        values
                    });
                    #[derive(Clone, Copy)]
                    enum LiquifyKind {
                        Twirl,
                        Pinch,
                        Push,
                    }
                    let kind = match mode.as_str() {
                        "twirl" => LiquifyKind::Twirl,
                        "pinch" => LiquifyKind::Pinch,
                        _ => LiquifyKind::Push,
                    };
                    let r2 = radius * radius;
                    let inv_r = 1.0 / radius;
                    let clamped_strength = strength.clamp(-2.0, 2.0);
                    let push_x = ux * max_shift;
                    let push_y = uy * max_shift;
                    let inv_step = 1.0 / step_f;
                    let origin_x_f = origin.0 as f64;
                    let origin_y_f = origin.1 as f64;
                    let src_origin_x_f = source_origin.0 as f64;
                    let src_origin_y_f = source_origin.1 as f64;
                    let width_f = width as f64;
                    let height_f = height as f64;
                    let src_w_usize = source_width as usize;
                    let dst_row_len = width as usize * 4;
                    let points_ref = points.as_slice();
                    let clip_ref = liquify_clip.as_ref();
                    let pre_ref = pre_targets.as_deref();

                    LIQUIFY_SRC_SCRATCH.with(|cell| {
                        let mut scratch = cell.borrow_mut();
                        let row_floats = src_w_usize * 4;
                        let need = row_floats * source_height as usize;
                        if scratch.len() < need {
                            scratch.resize(need, 0.0);
                        }
                        let src_pixels: &[f32] = {
                            let buf_px = layer_buffer.pixels();
                            let sx0_f = first_sx as usize * 4;
                            let sy0_u = first_sy as usize;
                            for ry in 0..source_height as usize {
                                let s_off = (sy0_u + ry) * dst_row_len + sx0_f;
                                let d_off = ry * row_floats;
                                scratch[d_off..d_off + row_floats]
                                    .copy_from_slice(&buf_px[s_off..s_off + row_floats]);
                            }
                            &scratch[..need]
                        };

                        let process_band =
                            |rel_y_start: usize, band_rows: usize, dst_band: &mut [f32]| {
                                let mut row_pts: Vec<(f64, f64, f64)> =
                                    Vec::with_capacity(points_ref.len());
                                for ry in 0..band_rows {
                                    let y = start_y + (rel_y_start + ry) as u32;
                                    let document_y = origin_y_f + y as f64 * step_f;
                                    row_pts.clear();
                                    let mut row_min_x = f64::INFINITY;
                                    let mut row_max_x = f64::NEG_INFINITY;
                                    for &(px, py) in points_ref {
                                        let dy = document_y - py;
                                        let dy2 = dy * dy;
                                        if dy2 < r2 {
                                            let half_w = (r2 - dy2).sqrt();
                                            row_min_x = row_min_x.min(px - half_w);
                                            row_max_x = row_max_x.max(px + half_w);
                                            row_pts.push((px, dy, dy2));
                                        }
                                    }
                                    if row_pts.is_empty() {
                                        continue;
                                    }
                                    let x_lo =
                                        (((row_min_x - origin_x_f) * inv_step).floor().max(0.0)
                                            as u32)
                                            .max(start_x)
                                            .min(end_x);
                                    let x_hi =
                                        (((row_max_x - origin_x_f) * inv_step).ceil().max(0.0)
                                            as u32
                                            + 1)
                                        .max(x_lo)
                                        .min(end_x);
                                    let dst_row =
                                        &mut dst_band[ry * dst_row_len..(ry + 1) * dst_row_len];
                                    if clip_ref.is_none() {
                                        let mode_u8 = match kind {
                                            LiquifyKind::Push => 0,
                                            LiquifyKind::Pinch => 1,
                                            LiquifyKind::Twirl => 2,
                                        };
                                        let params = crate::simd::LiquifyRowParams {
                                            mode: mode_u8,
                                            x_lo: x_lo as usize,
                                            x_hi: x_hi as usize,
                                            origin_x_f,
                                            step_f,
                                            inv_step,
                                            document_y,
                                            r2,
                                            inv_r,
                                            clamped_strength,
                                            push_x,
                                            push_y,
                                            src_origin_x_f,
                                            src_origin_y_f,
                                            width_f,
                                            height_f,
                                            src_w: src_w_usize,
                                            src_h: source_height as usize,
                                        };
                                        crate::simd::liquify_row_unclipped(
                                            dst_row, src_pixels, &row_pts, &params,
                                        );
                                        continue;
                                    }
                                    let pre_row_off = (rel_y_start + ry) * span_w;
                                    for x in x_lo..x_hi {
                                        let document_x = origin_x_f + x as f64 * step_f;
                                        let mut shift_x = 0.0f64;
                                        let mut shift_y = 0.0f64;
                                        for &(px, dy, dy2) in &row_pts {
                                            let dx = document_x - px;
                                            let d2 = dx * dx + dy2;
                                            if d2 >= r2 {
                                                continue;
                                            }
                                            let distance = d2.sqrt();
                                            let t = 1.0 - distance * inv_r;
                                            let falloff = t * t * (3.0 - 2.0 * t);
                                            match kind {
                                                LiquifyKind::Twirl => {
                                                    let angle = clamped_strength * falloff;
                                                    let (sin, cos) = libm::sincos(angle);
                                                    let rotated_x = dx * cos - dy * sin;
                                                    let rotated_y = dx * sin + dy * cos;
                                                    shift_x += dx - rotated_x;
                                                    shift_y += dy - rotated_y;
                                                }
                                                LiquifyKind::Pinch => {
                                                    let scale = clamped_strength * falloff;
                                                    shift_x -= dx * scale;
                                                    shift_y -= dy * scale;
                                                }
                                                LiquifyKind::Push => {
                                                    shift_x += push_x * falloff;
                                                    shift_y += push_y * falloff;
                                                }
                                            }
                                        }
                                        if shift_x == 0.0 && shift_y == 0.0 {
                                            continue;
                                        }
                                        let sample_x =
                                            (document_x - shift_x - src_origin_x_f) * inv_step;
                                        let sample_y =
                                            (document_y - shift_y - src_origin_y_f) * inv_step;
                                        if sample_x < -1.0
                                            || sample_y < -1.0
                                            || sample_x > width_f
                                            || sample_y > height_f
                                        {
                                            continue;
                                        }
                                        let mut out = crate::simd::sample_bilinear_rgba(
                                            src_pixels,
                                            src_w_usize,
                                            source_height as usize,
                                            sample_x,
                                            sample_y,
                                        );
                                        if let (Some(clip), Some(pre)) = (clip_ref, pre_ref) {
                                            let coverage = clip
                                                .coverage(document_x + 0.5, document_y + 0.5)
                                                .clamp(0.0, 1.0);
                                            if coverage < 1.0 {
                                                let previous =
                                                    pre[pre_row_off + (x - start_x) as usize];
                                                for c in 0..4 {
                                                    out[c] = previous[c]
                                                        + (out[c] - previous[c]) * coverage;
                                                }
                                            }
                                        }
                                        let di = x as usize * 4;
                                        dst_row[di..di + 4].copy_from_slice(&out);
                                    }
                                }
                            };

                        let dst_slice = &mut layer_buffer.pixels_mut()
                            [start_y as usize * dst_row_len..end_y as usize * dst_row_len];
                        process_band(0, span_h, dst_slice);
                    });
                    continue;
                }
                Primitive::Unsupported { ref reason } => {
                    track
                        .unsupported
                        .push(format!("{reason}（对象 {}）", object.id));
                }
            }
            probe_objects.record(&probe_label, probe_object_stage.stop());
            probe_objects.report();
        }
        Ok(())
    }
}

/// Average a small neighbourhood around a smudge sample so a single pixel
/// cannot stamp a hard scalloped blotch across a colour boundary.
fn sample_smudge_neighbourhood(
    source: &crate::buffer::Buffer,
    sx: f64,
    sy: f64,
) -> Option<[f32; 4]> {
    if !sx.is_finite() || !sy.is_finite() {
        return None;
    }
    let cx = sx.round() as i32;
    let cy = sy.round() as i32;
    let mut sum = [0.0f32; 4];
    let mut weight = 0.0f32;
    for dy in -2..=2 {
        for dx in -2..=2 {
            let x = cx + dx;
            let y = cy + dy;
            if x < 0 || y < 0 {
                continue;
            }
            let pixel = source.pixel(x as u32, y as u32);
            if pixel[3] <= 0.0 {
                continue;
            }
            let w = 1.0 / (1.0 + (dx * dx + dy * dy) as f32);
            for channel in 0..4 {
                sum[channel] += pixel[channel] * w;
            }
            weight += w;
        }
    }
    if weight <= 0.0 {
        None
    } else {
        Some([
            sum[0] / weight,
            sum[1] / weight,
            sum[2] / weight,
            sum[3] / weight,
        ])
    }
}
