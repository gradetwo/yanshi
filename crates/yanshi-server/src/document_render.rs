//! `Document` 增量渲染、瓦片/区域块缓存、预览与缩略图生成路径（由 `document.rs` 拆分）。

use super::*;

impl Document {
    pub(super) fn apply_dirty_or_incremental(
        &mut self,
        seq: Seq,
        dirty: &DirtySet,
        prev_version: u64,
    ) -> Result<Vec<TileKey>> {
        if !self.complete_tiles.is_empty() {
            let appended = self
                .log
                .by_seq(seq)
                .ok_or_else(|| internal("刚追加的原子不在日志中"))?;
            if dirty.kind == DirtyKind::Geometry && appended.kind == AtomKind::DrawStroke {
                if let Some(oid) = appended.object_id() {
                    if let Some(obj) = self.state.objects.get(oid) {
                        if obj.visible
                            && obj.enabled
                            && obj.deleted_by.is_none()
                            && obj.style.is_none()
                            && obj.object_type == yanshi_core::ObjectType::Stroke
                            && obj.transform == yanshi_core::Transform::IDENTITY
                        {
                            if let Some(geom) =
                                yanshi_render::brush::StrokeGeometry::from_value(&obj.data)
                            {
                                let brush = yanshi_render::brush::BrushSpec::from_value(&obj.data);
                                let appearance =
                                    yanshi_render::brush::StrokeAppearance::from_data_if_active(
                                        &obj.data,
                                    );
                                let can_top_direct = brush.blend_mode
                                    == yanshi_render::blend::BlendMode::Normal
                                    && !appearance.as_ref().is_some_and(|a| a.paint.mixing > 0.0);
                                let layer_id = obj.layer_id.clone();
                                let z_index = obj.z_index;
                                let mode = self.renderer.incremental_stamp_mode_for_brush(
                                    &self.state,
                                    &layer_id,
                                    z_index,
                                    prev_version,
                                    can_top_direct,
                                );
                                match mode {
                                    yanshi_render::render::IncrementalStampMode::TopDirect => {
                                        let _ =
                                            self.renderer.stamp_stroke_into_cached_tiles_subrect(
                                                &layer_id,
                                                &brush,
                                                &geom,
                                                appearance.as_ref(),
                                            );
                                        self.renderer.advance_incremental_eligibility(
                                            prev_version,
                                            self.state_version,
                                            &layer_id,
                                            z_index,
                                        );
                                        return Ok(yanshi_render::dirty::invalidated_tiles(
                                            self.renderer.grid(),
                                            &self.state,
                                            dirty,
                                        ));
                                    }
                                    yanshi_render::render::IncrementalStampMode::LayerSplit => {
                                        let _ = self
                                            .renderer
                                            .stamp_stroke_into_cached_tiles_split_subrect(
                                                &self.state,
                                                &*self.store,
                                                &layer_id,
                                                oid,
                                                &brush,
                                                &geom,
                                                appearance.as_ref(),
                                                self.state_version,
                                            )?;
                                        self.renderer.advance_incremental_eligibility(
                                            prev_version,
                                            self.state_version,
                                            &layer_id,
                                            z_index,
                                        );
                                        return Ok(yanshi_render::dirty::invalidated_tiles(
                                            self.renderer.grid(),
                                            &self.state,
                                            dirty,
                                        ));
                                    }
                                    yanshi_render::render::IncrementalStampMode::None => {}
                                }
                            }
                        }
                    }
                }
            } else if dirty.kind == DirtyKind::Geometry
                && matches!(
                    appended.kind,
                    AtomKind::Move | AtomKind::Transform | AtomKind::Supersede
                )
            {
                if let (Some(oid), Some(bbox)) = (appended.object_id(), dirty.bbox) {
                    if let Some(layer_id) = self.state.objects.get(oid).map(|o| o.layer_id.clone())
                    {
                        let padded = Bbox::new(
                            (bbox.x - 1.0).max(0.0),
                            (bbox.y - 1.0).max(0.0),
                            bbox.w + 2.0,
                            bbox.h + 2.0,
                        );
                        if self.renderer.recomposite_cached_tiles_for_object_drag(
                            &self.state,
                            &*self.store,
                            &layer_id,
                            oid,
                            padded,
                            prev_version,
                            self.state_version,
                        )? {
                            return Ok(yanshi_render::dirty::invalidated_tiles(
                                self.renderer.grid(),
                                &self.state,
                                dirty,
                            ));
                        }
                    }
                }
            } else if appended.kind == AtomKind::SetProperty
                && appended.payload.get("object_id").is_none()
            {
                if let (Some(lid), Some(key)) = (
                    appended.payload.get("layer_id").and_then(Value::as_str),
                    appended.payload.get("key").and_then(Value::as_str),
                ) {
                    if matches!(key, "visible" | "opacity" | "blend_mode" | "clipping_mask")
                        && self.renderer.recomposite_cached_tiles_for_layer_property(
                            &self.state,
                            &*self.store,
                            lid,
                            prev_version,
                            self.state_version,
                        )?
                    {
                        return Ok(yanshi_render::dirty::invalidated_tiles(
                            self.renderer.grid(),
                            &self.state,
                            dirty,
                        ));
                    }
                }
            }
        }
        let dirty_tiles = self.renderer.apply_dirty(&self.state, dirty);
        self.invalidate_complete_tiles(dirty, &dirty_tiles);
        Ok(dirty_tiles)
    }

    pub(super) fn try_render_region_from_tile_cache(
        &mut self,
        bbox: Bbox,
    ) -> Option<CachedRegionBlit> {
        if self.complete_tiles.is_empty()
            || self.state.width == 0
            || self.state.height == 0
            || std::env::var_os("YANSHI_RENDER_PROBE").is_some()
            || std::env::var_os("YANSHI_BELOW_PROBE").is_some()
        {
            return None;
        }
        if self
            .renderer
            .cached_filter_padding(&self.state, self.state_version)
            > 0
        {
            return None;
        }
        let w = self.state.width as f64;
        let h = self.state.height as f64;
        let x0 = bbox.x.max(0.0).min(w);
        let y0 = bbox.y.max(0.0).min(h);
        let x1 = (bbox.x + bbox.w).max(0.0).min(w);
        let y1 = (bbox.y + bbox.h).max(0.0).min(h);
        let ox = x0.floor() as i64;
        let oy = y0.floor() as i64;
        let rw = (x1.ceil() as i64 - ox).max(0) as u32;
        let rh = (y1.ceil() as i64 - oy).max(0) as u32;
        if rw == 0 || rh == 0 {
            return None;
        }
        let clamped = Bbox::new(ox as f64, oy as f64, rw as f64, rh as f64);
        let keys = self.renderer.grid().keys_for_bbox(&clamped);
        if keys.is_empty() {
            return None;
        }
        for key in &keys {
            if !self.complete_tiles.contains(key) || !self.renderer.is_tile_cached(*key) {
                return None;
            }
        }
        let background = yanshi_render::render::parse_background(&self.state.background);
        let mut out = vec![0u8; (rw as usize) * (rh as usize) * 4];
        let ox_end = ox + i64::from(rw);
        let oy_end = oy + i64::from(rh);
        for &key in &keys {
            let tile = self
                .renderer
                .render_tile_ref_with_scene(&self.state, &*self.store, key, None)
                .ok()?;
            let tile_rgba = tile.get_or_init_rgba8(background)?;
            let ts = i64::from(tile.size());
            let tx0 = i64::from(key.x) * ts;
            let ty0 = i64::from(key.y) * ts;
            let ix0 = ox.max(tx0);
            let iy0 = oy.max(ty0);
            let ix1 = ox_end.min(tx0 + ts);
            let iy1 = oy_end.min(ty0 + ts);
            if ix1 <= ix0 || iy1 <= iy0 {
                continue;
            }
            let copy_px = (ix1 - ix0) as usize;
            let row_bytes = copy_px * 4;
            let src_x = (ix0 - tx0) as usize;
            let dst_x = (ix0 - ox) as usize;
            let tile_stride = (ts as usize) * 4;
            let dst_stride = (rw as usize) * 4;
            for y in iy0..iy1 {
                let src_y = (y - ty0) as usize;
                let dst_y = (y - oy) as usize;
                let src_off = src_y * tile_stride + src_x * 4;
                let dst_off = dst_y * dst_stride + dst_x * 4;
                out[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&tile_rgba[src_off..src_off + row_bytes]);
            }
        }
        self.last_render_warnings.clear();
        self.last_missing_blobs.clear();
        Some((clamped, rw, rh, out, keys))
    }

    /// 渲染区域并输出 PNG 到 CAS（7.5：返回 URL 而非 base64）。
    pub(super) fn region_block_get(
        &mut self,
        key: yanshi_render::region_block::BlockKey,
        version: u64,
    ) -> Option<(u32, u32, Vec<u8>)> {
        if std::env::var("YANSHI_SKIP_REGION_CACHE").is_ok() {
            return None;
        }
        let found = self
            .region_cache
            .get(key, version)
            .map(|block| (block.key.w, block.key.h, block.data.clone()));
        if found.is_some() {
            self.last_render_warnings.clear();
            self.last_missing_blobs.clear();
        }
        found
    }

    /// **★ 区域字节缓存的**存**✗ ★**（**第 247 轮 ✓）
    pub(super) fn region_block_put(
        &mut self,
        key: yanshi_render::region_block::BlockKey,
        version: u64,
        stats: &yanshi_render::RenderStats,
        data: Vec<u8>,
    ) {
        if std::env::var("YANSHI_SKIP_REGION_CACHE").is_ok() {
            return;
        }
        if !stats.unsupported.is_empty() {
            return;
        }
        let hash = String::new();
        self.region_cache
            .put(yanshi_render::region_block::RegionBlock {
                key,
                hash,
                data,
                version_atom: version,
                layers: self.state.alive_layer_count() as u32,
                objects: self.state.alive_object_count() as u32,
            });
    }

    /// 渲染区域并返回**原始 RGBA8**（sRGB 直通字节），供 `patch` 抓取源像素。
    pub fn render_region_raw(&mut self, bbox: Bbox) -> Result<(u32, u32, Vec<u8>)> {
        self.render_region_raw_with_lod(bbox, 0)
    }

    /// 与 [`Self::render_region_raw`] 相同，但取样步长为 `1 << lod`（期 4 `export_png`
    pub fn render_region_raw_with_lod(
        &mut self,
        bbox: Bbox,
        lod: u32,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.render_region_raw_with_lod_inner(bbox, lod, true)
    }

    pub(super) fn render_region_raw_with_lod_inner(
        &mut self,
        bbox: Bbox,
        lod: u32,
        allow_tile_cache: bool,
    ) -> Result<(u32, u32, Vec<u8>)> {
        if let Ok(path) = std::env::var("YANSHI_REGION_PROBE") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(
                    f,
                    "DOC.render_region_raw bbox=({},{},{},{})",
                    bbox.x, bbox.y, bbox.w, bbox.h
                );
            }
        }
        let version = self.state_version;
        let key = yanshi_render::region_block::BlockKey::from_bbox_lod(
            bbox.x, bbox.y, bbox.w, bbox.h, lod,
        );
        if let Ok(path) = std::env::var("YANSHI_REGION_PROBE") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let line = format!(
                    "REGION key=({},{},{},{}) version={} hit={}\n",
                    key.x,
                    key.y,
                    key.w,
                    key.h,
                    version,
                    self.region_cache.get(key, version).is_some()
                );
                let _ = f.write_all(line.as_bytes());
            }
        }
        if let Some((cached_w, cached_h, cached_data)) = self.region_block_get(key, version) {
            return Ok((cached_w, cached_h, cached_data));
        }
        if allow_tile_cache && lod == 0 {
            if let Some((_clamped, w, h, rgba8, _tiles)) =
                self.try_render_region_from_tile_cache(bbox)
            {
                let empty_stats = RenderStats::default();
                self.region_block_put(key, version, &empty_stats, rgba8.clone());
                return Ok((w, h, rgba8));
            }
        }
        let rendered =
            self.renderer
                .render_region_with_lod(&self.state, &*self.store, bbox, lod)?;
        self.note_render_stats(&rendered.stats);
        if allow_tile_cache && lod == 0 {
            self.record_complete_tiles(&rendered);
        }
        let data = rendered.rgba8.clone();
        self.region_block_put(key, version, &rendered.stats, data);
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// **只渲染某一层** ✓（单图层导出 ✓）—— **刻意绕过区域字节缓存** ✗。
    pub fn render_region_raw_active(
        &mut self,
        bbox: Bbox,
        active_layer: Option<&str>,
    ) -> Result<(u32, u32, Vec<u8>)> {
        if let Ok(probe) = std::env::var("YANSHI_BELOW_PROBE") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&probe)
            {
                let _ = writeln!(f, "active_layer_received={:?}", active_layer);
            }
        }
        let previous = self
            .renderer
            .set_active_layer(active_layer.map(|id| id.to_owned()));
        self.complete_tiles.clear();
        let rendered = self.render_region_raw_with_lod_inner(bbox, 0, false);
        self.renderer.set_active_layer(previous);
        rendered
    }

    /// **只渲染某一层 ✓**（**单图层导出 ✓**）：**临时把渲染器切成"只画一层"✓，
    pub fn render_region_raw_layer(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.render_region_raw_layer_with_lod(bbox, layer_id, 0)
    }

    /// 与 [`Self::render_region_raw_layer`] 相同，但取样步长为 `1 << lod`
    pub fn render_region_raw_layer_with_lod(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
        lod: u32,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let version = self.state_version;
        let key = yanshi_render::region_block::BlockKey::from_bbox_lod(
            bbox.x, bbox.y, bbox.w, bbox.h, lod,
        )
        .with_scope(yanshi_render::region_block::BlockKey::layer_scope(layer_id));
        if let Some((w, h, data)) = self.region_block_get(key, version) {
            return Ok((w, h, data));
        }
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        self.complete_tiles.clear();
        let rendered = self
            .renderer
            .render_region_with_lod(&self.state, &*self.store, bbox, lod);
        self.renderer.set_only_layer(previous);
        let rendered = rendered?;
        if rendered.rgba8.is_empty() {
            return Err(crate::tools::err_detail!(
                ReferenceNotFound,
                format!("图层 {layer_id} 渲染出来是空的 ⇒ 它可能不存在，或它里面什么都没有")
            ));
        }
        self.note_render_stats(&rendered.stats);
        self.region_block_put(key, version, &rendered.stats, rendered.rgba8.clone());
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// **压平渲染（bake_layer 专用）**：只渲染目标层，返回画布 1:1 的
    pub fn render_layer_bake_base(
        &mut self,
        layer_id: &str,
        flatten_mask: bool,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let mut filtered = self.state.clone();
        filtered.background = serde_json::Value::Null;
        if let Some(layer) = filtered.layers.get_mut(layer_id) {
            layer.opacity = 1.0;
            layer.blend_mode = "normal".to_owned();
            layer.clipping_mask = false;
            if !flatten_mask {
                layer.mask_id = None;
            }
        }
        let bbox = yanshi_core::Bbox::new(0.0, 0.0, filtered.width as f64, filtered.height as f64);
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        self.complete_tiles.clear();
        let rendered = self.renderer.render_region(&filtered, &*self.store, bbox);
        self.renderer.set_only_layer(previous);
        let rendered = rendered?;
        self.note_render_stats(&rendered.stats);
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// **只渲染某一层里的一个对象子集** ✓（SVG 导出的位图回退段用 ✓）。
    pub fn render_layer_objects_subset(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
        keep: &std::collections::BTreeSet<yanshi_core::ObjectId>,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let rendered = self.render_layer_objects_subset_rendered(bbox, layer_id, keep)?;
        self.note_render_stats(&rendered.stats);
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// 子集渲染的共用实现（`render_layer_objects_subset` 与下方 alpha 探针共用）。
    pub(super) fn render_layer_objects_subset_rendered(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
        keep: &std::collections::BTreeSet<yanshi_core::ObjectId>,
    ) -> Result<RegionRender> {
        let mut filtered = self.state.clone();
        filtered.background = serde_json::Value::Null;
        for (id, object) in filtered.objects.iter_mut() {
            if object.layer_id == layer_id && !keep.contains(id) {
                object.visible = false;
            }
        }
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        self.complete_tiles.clear();
        let rendered = self.renderer.render_region(&filtered, &*self.store, bbox);
        self.renderer.set_only_layer(previous);
        rendered
    }

    /// **目标层里一个对象子集合成后的 alpha 是否恒定**（impasto/relief 警告探针用）。
    pub fn below_objects_alpha_constant(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
        keep: &std::collections::BTreeSet<yanshi_core::ObjectId>,
    ) -> Result<Option<f32>> {
        let rendered = self.render_layer_objects_subset_rendered(bbox, layer_id, keep)?;
        if let Some(buffer) = rendered.buffer.as_ref() {
            let mut min: Option<f32> = None;
            let mut max: Option<f32> = None;
            for pixel in buffer.pixels().chunks_exact(4) {
                let alpha = pixel[3].clamp(0.0, 1.0);
                if alpha > 0.0 {
                    min = Some(min.map_or(alpha, |m: f32| m.min(alpha)));
                    max = Some(max.map_or(alpha, |m: f32| m.max(alpha)));
                }
            }
            return Ok(match (min, max) {
                (Some(lo), Some(hi)) if lo == hi => Some(lo),
                _ => None,
            });
        }
        let mut min: Option<u8> = None;
        let mut max: Option<u8> = None;
        for pixel in rendered.rgba8.chunks_exact(4) {
            let alpha = pixel[3];
            if alpha > 0 {
                min = Some(min.map_or(alpha, |m: u8| m.min(alpha)));
                max = Some(max.map_or(alpha, |m: u8| m.max(alpha)));
            }
        }
        Ok(match (min, max) {
            (Some(lo), Some(hi)) if lo == hi => Some(lo as f32 / 255.0),
            _ => None,
        })
    }

    /// **最近一次渲染里被跳过的东西** ✓（裸像素出口的告警通道 ✓，见字段说明 ✓）。
    pub(super) fn note_render_stats(&mut self, stats: &RenderStats) {
        self.last_render_warnings = stats.unsupported.clone();
        self.last_missing_blobs = stats.missing_blobs.clone();
        if stats.below_tiles_measured {
            self.last_below_tiles = (
                stats.below_tiles_wanted,
                stats.below_tiles_available,
                stats.below_tiles_reused,
                stats.below_tiles_missing,
            );
        }
    }

    /// **★ 最近一次渲染的 below tile 账目 ✗ ★**：`(想要, 已有, 用上)` ✓。
    pub fn below_tiles(&self) -> (usize, usize, usize, usize) {
        self.last_below_tiles
    }

    /// **最近一次渲染里被跳过的东西** ✓（**裸像素出口的告警通道 ✓，见字段说明 ✓**）。
    pub fn last_render_warnings(&self) -> &[String] {
        &self.last_render_warnings
    }

    /// 最近一次渲染里缺失的本体 blob 哈希（期 2 块 3，P2-11；与告警同一 funnel）。
    pub fn last_missing_blobs(&self) -> &[String] {
        &self.last_missing_blobs
    }

    /// **打开时重放回来的位图数** ✓（0 ＝ 包里本来就都带着 ✓，或没有可重放的配方 ✓）。
    pub const fn replayed_blobs(&self) -> usize {
        self.replayed_blobs
    }

    /// 记下"打开时重放回来几条" ✓（由 `Workspace::open_document` 在补完之后写一次 ✓）。
    pub(crate) fn set_replayed_blobs(&mut self, count: usize) {
        self.replayed_blobs = count;
    }

    /// **"**补不回来**"的位图数 ✓**（第 942 轮 ✓）—— **∴ 必须**如实报出 ✗**
    pub const fn unreplayable_blobs(&self) -> usize {
        self.unreplayable_blobs
    }

    pub(crate) fn set_unreplayable_blobs(&mut self, count: usize) {
        self.unreplayable_blobs = count;
    }

    /// 区域字节缓存的统计 ✓（设计要求可观测 ✓）。
    pub fn region_cache_stats(&self) -> yanshi_render::region_block::RegionBlockStats {
        self.region_cache.stats()
    }

    /// 区域字节缓存当前占的字节 ✓（RSS 修复 paint-rss 的观测口）。
    pub fn region_cache_bytes(&self) -> usize {
        self.region_cache.bytes()
    }

    /// 图层缓冲池的计数快照 ✓（RSS 修复 paint-rss 的观测口：`retained_bytes` /
    pub fn buffer_pool_stats(&self) -> yanshi_render::buffer_pool::BufferPoolStats {
        self.renderer.buffer_pool().stats()
    }

    /// below/above/蒙版/矢量四项缓存各占的字节 ✓（RSS 修复 paint-rss 的
    pub fn cache_breakdown_bytes(&self) -> (usize, usize, usize, usize) {
        (
            self.renderer.below_cache_bytes(),
            self.renderer.above_cache_bytes(),
            self.renderer.mask_cache_bytes(),
            self.renderer.vector_raster_cache_bytes(),
        )
    }

    /// **解码位图缓存的统计** ✓（判据据此断言"同一块补丁没有被重复解码" ✓）。
    pub fn bitmap_cache_stats(&self) -> yanshi_render::render::BitmapCacheStats {
        self.renderer.bitmap_cache_stats()
    }

    /// **本份文档渲染侧常驻缓存保留字节（RSS 修复 paint-rss）**：
    pub fn renderer_retained_bytes(&self) -> usize {
        self.renderer
            .retained_bytes()
            .saturating_add(self.region_cache.bytes())
    }

    /// **收集当前仍被缓存指针引用的 blob** ✓（淘汰时的"保留名单" ✓）。
    pub(super) fn cached_preview_hashes(&self) -> std::collections::BTreeSet<BlobHash> {
        let mut keep = std::collections::BTreeSet::new();
        for slot in [
            self.last_render_blob.as_ref(),
            self.document_thumbnail.as_ref(),
            self.last_thumb_blob.as_ref(),
            self.full_frame_render.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            keep.insert(slot.clone());
        }
        keep
    }

    /// **淘汰被替换掉的预览 blob** ✓（缓存语义 ✓，设计 §6.4"分层缓存" ✓）。
    pub(super) fn evict_replaced_previews(&self, previous: &std::collections::BTreeSet<BlobHash>) {
        let keep = self.cached_preview_hashes();
        for old in previous {
            if keep.contains(old) {
                continue;
            }
            if self.pinned_blobs.contains(old) {
                continue;
            }
            let _ = self.store.remove(old);
        }
    }

    /// **变更后预览：降采样渲染** ✓（P-01 M1 ✓）—— `finish_mutation` 要图的那条路。
    pub fn render_region_preview(&mut self, bbox: Bbox) -> Result<RenderedPreview> {
        yanshi_render::begin_render();
        let region = bbox;
        let lod = preview_lod_for(region);
        let rendered =
            self.renderer
                .render_region_with_lod(&self.state, &*self.store, region, lod)?;
        self.document_preview_renders += 1;
        self.note_render_stats(&rendered.stats);
        let previous = self.cached_preview_hashes();
        let png = encode_png(rendered.width, rendered.height, &rendered.rgba8)
            .ok_or_else(|| internal("PNG 编码失败（尺寸与像素数不匹配）"))?;
        let blob_hash = self.store.put(&png)?;
        self.last_render_blob = Some(blob_hash.clone());
        self.render_watermark = self.log.head_seq();
        self.complete_render_jobs()?;
        self.evict_replaced_previews(&previous);
        Ok(RenderedPreview {
            rgba8: Some(rendered.rgba8),
            bbox: [
                rendered.bbox.x,
                rendered.bbox.y,
                rendered.bbox.w,
                rendered.bbox.h,
            ],
            width: rendered.width,
            height: rendered.height,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: rendered.tiles.len(),
            thumb_kind: None,
            filter_padding: rendered.stats.filter_padding,
            warnings: rendered.stats.unsupported,
        })
    }

    /// 渲染区域并编码为 PNG 写入 CAS（7.2）；整幅覆盖时同时更新文档级缩略图。
    pub fn render_region_complete_jobs(&mut self, bbox: Bbox) -> Result<()> {
        let region = bbox;
        if covers_canvas(region, self.state.width, self.state.height)
            && self.current_full_frame_preview()?.is_some()
        {
            self.complete_render_jobs()?;
            return Ok(());
        }
        let full_canvas = covers_canvas(region, self.state.width, self.state.height);
        let rendered = self
            .renderer
            .render_region(&self.state, &*self.store, region)?;
        if full_canvas {
            self.full_canvas_renders += 1;
        }
        self.note_render_stats(&rendered.stats);
        self.render_watermark = self.log.head_seq();
        self.complete_render_jobs()?;
        Ok(())
    }

    /// 渲染区域、写入渲染缓存并返回可展示的预览（含 PNG blob 与取回地址）。
    pub fn render_region(&mut self, bbox: Bbox) -> Result<RenderedPreview> {
        yanshi_render::begin_render();
        let region = bbox;
        if covers_canvas(region, self.state.width, self.state.height) {
            if let Some(preview) = self.current_full_frame_preview()? {
                self.complete_render_jobs()?;
                return Ok(preview);
            }
        }
        let full_canvas = covers_canvas(region, self.state.width, self.state.height);
        let rendered = if let Some((clamped, width, height, rgba8, tiles)) =
            self.try_render_region_from_tile_cache(region)
        {
            RegionRender {
                bbox: clamped,
                width,
                height,
                rgba8,
                buffer: None,
                tiles,
                stats: RenderStats::default(),
            }
        } else {
            let rendered = self
                .renderer
                .render_region(&self.state, &*self.store, region)?;
            self.record_complete_tiles(&rendered);
            rendered
        };
        if full_canvas {
            self.full_canvas_renders += 1;
        }
        let probe_on = std::env::var_os("YANSHI_RENDER_PROBE").is_some();
        let t_png = std::time::Instant::now();
        let png = encode_png(rendered.width, rendered.height, &rendered.rgba8)
            .ok_or_else(|| internal("PNG 编码失败（尺寸与像素数不匹配）"))?;
        self.note_render_stats(&rendered.stats);
        let t_stats = std::time::Instant::now();
        let previous = self.cached_preview_hashes();
        let t_hashes = std::time::Instant::now();
        let t_put = std::time::Instant::now();
        let blob_hash = self.store.put(&png)?;
        if probe_on {
            eprintln!(
                "PROBE 输出组装 区域={}x{} 编码+统计={:?} 缓存哈希={:?} store.put={:?} 总={:?} 字节={}",
                rendered.width,
                rendered.height,
                t_stats.duration_since(t_png),
                t_hashes.duration_since(t_stats),
                t_put.elapsed(),
                t_png.elapsed(),
                png.len()
            )
        }
        self.render_watermark = self.log.head_seq();
        self.last_render_blob = Some(blob_hash.clone());
        if covers_canvas(region, self.state.width, self.state.height) {
            if self.document_thumbnail_seq != self.render_watermark {
                self.document_thumbnail_renders += 1;
            }
            self.document_thumbnail = Some(blob_hash.clone());
            self.document_thumbnail_seq = self.render_watermark;
            self.full_frame_render = Some(blob_hash.clone());
            self.full_frame_render_seq = self.render_watermark;
        }
        self.complete_render_jobs()?;
        self.evict_replaced_previews(&previous);
        Ok(RenderedPreview {
            rgba8: Some(rendered.rgba8),
            bbox: [
                rendered.bbox.x,
                rendered.bbox.y,
                rendered.bbox.w,
                rendered.bbox.h,
            ],
            width: rendered.width,
            height: rendered.height,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: rendered.tiles.len(),
            thumb_kind: None,
            filter_padding: rendered.stats.filter_padding,
            warnings: rendered.stats.unsupported,
        })
    }

    /// **★ 只渲染**某一层**，返回**裸 RGBA** ✗ ★**（**第 253 轮 ✓；**PSD 分层导出用 ✓）
    pub fn render_region_layer_rgba(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let previous_bg = self.renderer.set_background(Some([0, 0, 0, 0]));
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        let rendered = self.renderer.render_region(&self.state, &*self.store, bbox);
        self.renderer.set_only_layer(previous);
        self.renderer.set_background(previous_bg);
        let rendered = rendered?;
        Ok((rendered.width, rendered.height, rendered.rgba8))
    }

    /// **★ 单层缩略图预览 ✗ ★**（第 185 轮 ✓；**PWA 实测 P1-2 的后端一半 ✓**）。
    pub fn render_region_layer_preview(
        &mut self,
        bbox: Bbox,
        layer_id: &str,
    ) -> Result<RenderedPreview> {
        let previous = self.renderer.set_only_layer(Some(layer_id.to_owned()));
        let rendered = self.renderer.render_region(&self.state, &*self.store, bbox);
        self.renderer.set_only_layer(previous);
        let rendered = rendered?;
        let png = encode_png(rendered.width, rendered.height, &rendered.rgba8)
            .ok_or_else(|| internal("PNG 编码失败（尺寸与像素数不匹配）"))?;
        let blob_hash = self.store.put(&png)?;
        Ok(RenderedPreview {
            rgba8: None,
            bbox: [
                rendered.bbox.x,
                rendered.bbox.y,
                rendered.bbox.w,
                rendered.bbox.h,
            ],
            width: rendered.width,
            height: rendered.height,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: rendered.tiles.len(),
            thumb_kind: None,
            filter_padding: rendered.stats.filter_padding,
            warnings: rendered.stats.unsupported,
        })
    }

    /// **P2-7**：按缩略图块行分带刷新缩略图 —— 首层峰值的修法 ✓。
    pub(super) fn refresh_thumb_banded(
        thumb: &mut Thumb,
        render: &RegionRender,
        region: Bbox,
        doc_size: Bbox,
        blocks: &std::collections::BTreeSet<(u32, u32)>,
    ) -> Result<()> {
        if blocks.is_empty() {
            let content = thumb.content_box(doc_size);
            thumb.stats.blocks_rendered = 0;
            if content.w > 0.0 && content.h > 0.0 {
                thumb.stats.source_pixels = (render.width * render.height) as usize;
            }
            return Ok(());
        }
        let expected = (render.width as usize)
            .saturating_mul(render.height as usize)
            .saturating_mul(4);
        if render.rgba8.len() < expected {
            return Err(internal("预览缓冲区尺寸与像素数不匹配"));
        }
        thumb.update_blocks_from_region_rgba8(
            &render.rgba8,
            render.width,
            render.height,
            region,
            doc_size,
            blocks,
        );
        Ok(())
    }

    /// 从一次区域渲染刷新 256² 文档缩略图并更新文档级预览指针（P-01 M1 抽出）。
    pub(super) fn refresh_thumb_from_render(
        &mut self,
        region: Option<Bbox>,
        render: Option<&RegionRender>,
        doc_size: Bbox,
    ) -> Result<(BlobHash, u32, usize)> {
        let (thumb_size, thumb_rgba) = {
            let thumb = self
                .document_thumb
                .get_or_insert_with(|| Thumb::new(ThumbKind::Doc256));
            if let (Some(region), Some(render)) = (region, render) {
                let blocks = thumb.dirty_blocks_for(&region, doc_size);
                Self::refresh_thumb_banded(thumb, render, region, doc_size, &blocks)?;
            }
            (thumb.size, thumb.rgba8.clone())
        };
        let png = encode_png(thumb_size, thumb_size, &thumb_rgba)
            .ok_or_else(|| internal("PNG 编码失败（缩略图尺寸不匹配）"))?;
        let blob_hash = self.store.put_cache(&png)?;
        self.last_thumb_blob = Some(blob_hash.clone());
        self.broadcaster.publish_thumbnail(ThumbKind::Doc256);
        Ok((blob_hash, thumb_size, png.len()))
    }

    /// 提交收尾用的**文档级预览**：生成 256² 缩略图（小 PNG），并推进渲染水位。
    pub fn render_document_preview(&mut self) -> Result<RenderedPreview> {
        let doc_size = Bbox::new(0.0, 0.0, self.state.width as f64, self.state.height as f64);
        let dirty = self.preview_dirty;
        let region = match (self.document_thumb.is_some(), dirty) {
            (true, PreviewDirty::Clean) => None,
            (true, PreviewDirty::Region(bbox)) => {
                let dirty = clamp_to_document(bbox, doc_size);
                Some(expand_to_thumb_blocks(
                    self.document_thumb.as_ref().expect("上面判过 Some"),
                    dirty,
                    doc_size,
                ))
            }
            _ => Some(doc_size),
        };
        let render = match region {
            Some(region) => {
                let blank_fill = if self.state.objects.is_empty() {
                    yanshi_render::render::parse_background(&self.state.background)
                        .filter(|rgba| rgba[3] == 255)
                } else {
                    None
                };
                match blank_fill {
                    Some(rgba) => {
                        let width = region.w.max(0.0).ceil() as u32;
                        let height = region.h.max(0.0).ceil() as u32;
                        let mut rgba8: Vec<u8> = Vec::with_capacity((width * height) as usize * 4);
                        for _ in 0..(width * height) as usize {
                            rgba8.extend_from_slice(&rgba);
                        }
                        self.last_render_warnings.clear();
                        self.last_missing_blobs.clear();
                        Some(RegionRender {
                            bbox: region,
                            width,
                            height,
                            rgba8,
                            buffer: None,
                            tiles: Vec::new(),
                            stats: RenderStats::default(),
                        })
                    }
                    None => {
                        // LOD 按整幅文档选、不用脏区尺寸：源像素尺度必须与
                        // 整幅缩略图一致，脏区平均才与整幅重算逐字节相同。
                        let rendered = self.renderer.render_region_with_lod(
                            &self.state,
                            &*self.store,
                            region,
                            preview_lod_for(doc_size),
                        )?;
                        self.document_preview_renders += 1;
                        if covers_canvas(region, self.state.width, self.state.height) {
                            self.full_canvas_renders += 1;
                        }
                        self.note_render_stats(&rendered.stats);
                        Some(rendered)
                    }
                }
            }
            None => None,
        };
        self.preview_dirty = PreviewDirty::Clean;
        let previous = self.cached_preview_hashes();
        let (blob_hash, thumb_size, thumb_bytes) =
            self.refresh_thumb_from_render(region, render.as_ref(), doc_size)?;
        self.document_thumbnail = Some(blob_hash.clone());
        self.render_watermark = self.log.head_seq();
        self.document_thumbnail_seq = self.render_watermark;
        self.last_render_blob = Some(blob_hash.clone());
        self.evict_replaced_previews(&previous);
        self.complete_render_jobs()?;
        let render_warnings = render
            .as_ref()
            .map(|rendered| rendered.stats.unsupported.clone())
            .unwrap_or_default();
        Ok(RenderedPreview {
            rgba8: None,
            bbox: [0.0, 0.0, self.state.width as f64, self.state.height as f64],
            width: thumb_size,
            height: thumb_size,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: thumb_bytes,
            tiles: 0,
            thumb_kind: Some(ThumbKind::Doc256),
            filter_padding: 0,
            warnings: render_warnings,
        })
    }

    /// **与 HEAD 一致的持久化整幅渲染** ✓（若存在）—— 可直接当成一次整幅区域渲染的结果 ✓。
    pub(super) fn current_full_frame_preview(&mut self) -> Result<Option<RenderedPreview>> {
        let head = self.log.head_seq();
        let Some(blob) = self.full_frame_render.clone() else {
            return Ok(None);
        };
        if self.full_frame_render_seq != head {
            return Ok(None);
        }
        let Ok(png) = self.store.get(&blob) else {
            return Ok(None);
        };
        self.render_watermark = head;
        self.last_render_blob = Some(blob.clone());
        self.full_frame_hits += 1;
        self.document_thumbnail = Some(blob.clone());
        self.document_thumbnail_seq = head;
        Ok(Some(RenderedPreview {
            rgba8: None,
            bbox: [0.0, 0.0, self.state.width as f64, self.state.height as f64],
            width: self.state.width,
            height: self.state.height,
            blob_hash: blob.clone(),
            url: preview_url(&blob),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: 0,
            thumb_kind: None,
            filter_padding: 0,
            warnings: Vec::new(),
        }))
    }

    /// **恢复"持久化的整幅渲染"** ✓（服务端打开文档时调用；14.5「打开即图片」✓）。
    pub fn restore_persisted_render(&mut self, seq: Seq, blob: BlobHash, png: &[u8]) -> bool {
        let seq = seq.min(self.log.head_seq());
        self.render_watermark = seq;
        self.document_thumbnail = Some(blob.clone());
        self.last_render_blob = Some(blob.clone());
        self.document_thumbnail_seq = seq;
        self.full_frame_render = None;
        self.full_frame_render_seq = 0;
        let Some((width, height)) = png_dimensions(png) else {
            return false;
        };
        if (width, height) != (self.state.width, self.state.height) {
            return false;
        }
        self.full_frame_render = Some(blob);
        self.full_frame_render_seq = seq;
        true
    }

    /// **恢复"持久化的文档预览"** ✓（小的 256² 图；预览像素基座的**唯一**来源 ✓）。
    pub fn restore_persisted_preview(&mut self, seq: Seq, blob: BlobHash, png: &[u8]) -> bool {
        let seq = seq.min(self.log.head_seq());
        let Some((width, height)) = png_dimensions(png) else {
            return false;
        };
        if width != height || width != ThumbKind::Doc256.size() {
            return false;
        }
        let Some((_, _, rgba8)) = yanshi_render::png::decode_png(png) else {
            return false;
        };
        if rgba8.len() != (width * width * 4) as usize {
            return false;
        }
        let mut thumb = Thumb::new(ThumbKind::Doc256);
        thumb.rgba8.copy_from_slice(&rgba8);
        self.document_thumb = Some(thumb);
        if seq >= self.document_thumbnail_seq {
            self.document_thumbnail = Some(blob.clone());
            self.last_render_blob = Some(blob);
            self.document_thumbnail_seq = seq;
            self.render_watermark = seq;
        }
        self.preview_dirty = self.dirty_since(seq);
        true
    }

    /// `(from, HEAD]` 的累积脏区 ✓（冷启动复用：持久化基座 seq → HEAD ✓）。
    pub(super) fn dirty_since(&self, from: Seq) -> PreviewDirty {
        let head = self.log.head_seq();
        if from >= head {
            return PreviewDirty::Clean;
        }
        if head.saturating_sub(from) > DIRTY_SCAN_LIMIT {
            return PreviewDirty::Unknown;
        }
        let mut folder = IncrementalFolder::new();
        let Ok(mut previous) = folder.fold(&self.log, from) else {
            return PreviewDirty::Unknown;
        };
        let mut dirty = PreviewDirty::Clean;
        let trace = std::env::var_os("YANSHI_OPEN_TIMING").is_some();
        let total = head.saturating_sub(from) as usize;
        let mut seen = 0usize;
        for atom in self.log.range_exclusive_inclusive(from, head) {
            #[cfg(test)]
            DIRTY_SCAN_STEPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if trace {
                if total > 0
                    && (seen == 0
                        || seen == total / 4
                        || seen == total / 2
                        || seen == (total * 3) / 4
                        || seen + 1 == total)
                {
                    let epoch_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    eprintln!("dirty_since epoch_ms={epoch_ms} i={seen} of={total}");
                }
                seen += 1;
            }
            let Ok(current) = folder.fold(&self.log, atom.seq) else {
                return PreviewDirty::Unknown;
            };
            dirty = dirty.merged(planned_preview_dirty(&plan_dirty_with_log(
                &current.state,
                Some(&previous.state),
                &self.log,
                atom,
            )));
            previous = current;
        }
        dirty
    }

    /// 真正**整幅**渲染画布的次数 ✓（判据用语义计数 ✓；复用持久化像素就该让它保持 0 ✓）。
    pub const fn full_canvas_render_count(&self) -> usize {
        self.full_canvas_renders
    }

    /// **缩略图渲染**的次数 ✓（第 69 轮 ✓）—— 结构性证据 ✓，与墙钟无关 ✓。
    pub fn thumbnail_render_count(&self) -> usize {
        self.document_thumbnail_renders
    }

    /// **本次打开耗时（毫秒 ✓）** —— 见 `open_ms` 字段的说明 ✓。
    pub const fn open_ms(&self) -> u64 {
        self.open_ms
    }

    /// 由 `Workspace::open_document` 写入 ✓（**唯一写入点** ✓）。
    pub(crate) fn set_open_ms(&mut self, ms: u64) {
        self.open_ms = ms;
    }

    /// **打开时从磁盘读入的原子数** ✓（纯观测 ✓；待办 ① 的判据用它 ✓）。
    pub const fn atoms_read_on_open(&self) -> u64 {
        self.atoms_read_on_open
    }

    /// 由 `Workspace::open_document_inner` 写入 ✓（**唯一写入点** ✓）。
    pub(crate) fn set_atoms_read_on_open(&mut self, atoms: u64) {
        self.atoms_read_on_open = atoms;
    }

    /// **文档级缩略图是否已经是最新** ✓（第 75 轮 ✓）—— 保存点据此**跳过**重复生成 ✓。
    pub fn bitmap_cache_hits_misses(&self) -> (usize, usize) {
        let stats = self.renderer.bitmap_cache_stats();
        (stats.hits, stats.misses)
    }

    /// **位图缓存未命中时解出的明文字节之和** ✓（第 133 轮 ✓，**纯观测** ✓）。
    pub fn bitmap_cache_missed_bytes(&self) -> u64 {
        self.renderer.bitmap_cache_stats().missed_bytes
    }

    /// **仅供探针** ✓（第 86 轮 ✓）：读出当前 `document_thumbnail` 的哈希 ⇒ 量它到底是整幅还是 256² ✓。
    pub fn below_reuse_count(&self) -> usize {
        self.renderer.below_reuse_count()
    }

    /// **below 缓存累计缺了几格**（第 342 轮，纯观测）：只读转发。
    pub fn below_missing_count(&self) -> usize {
        self.renderer.below_missing_count()
    }

    /// **below 缓存累计想要几格**（第 342 轮，纯观测）：只读转发。
    pub fn below_wanted_count(&self) -> usize {
        self.renderer.below_wanted_count()
    }

    /// **★ `above` 复用次数 ✓ ★**（第 702 轮 ✓，**纯观测 ✓**）：**∴ 与 `below` 同一条链 ✓**
    pub fn above_reuse_count(&self) -> usize {
        self.renderer.above_reuse_count()
    }

    /// **（第 95 轮补）** 本项在插入 below 计数时被"抢走"了注释 ✗ ⇒ 按其作用补回 ✓。
    pub fn doc_thumbnail_hash_for_probe(&self) -> Option<yanshi_core::BlobHash> {
        self.document_thumbnail.clone()
    }

    /// **文档级缩略图是否已经是最新** ✓（保存点据此**跳过**重复生成 ✓）。
    pub fn doc_thumbnail_is_current(&self) -> bool {
        self.document_thumbnail.is_some() && self.document_thumbnail_seq == self.render_watermark
    }

    /// **文档级预览渲染**的次数 ✓（`render_document_preview` 真正渲染像素的次数 ✓；
    pub const fn document_preview_render_count(&self) -> usize {
        self.document_preview_renders
    }

    /// 日志被**全量重放**的次数 ✓（打开一次 + 每次"增量前推被拒"的提交 ✓）。
    pub fn full_fold_count(&self) -> usize {
        self.folder.full_steps()
    }

    /// 持久化整幅渲染是否与 HEAD 一致 ✓（判据用）。
    pub fn full_frame_render_is_current(&self) -> bool {
        self.full_frame_render.is_some() && self.full_frame_render_seq == self.log.head_seq()
    }

    /// 生成缩略图并输出 PNG 到 CAS（7 章）。
    pub(super) fn fast_document_thumb(
        &self,
        kind: ThumbKind,
        target: Option<Bbox>,
    ) -> Option<Thumb> {
        if target.is_some() || !kind.is_document_level() {
            return None;
        }
        let _ft0 = std::time::Instant::now();
        let _ftmark = |tag: &str| {
            if std::env::var_os("YANSHI_TRACE_FASTTHUMB").is_some() {
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("/tmp/yanshi-fastthumb-trace.log")
                    .and_then(|mut f| {
                        use std::io::Write;
                        writeln!(f, "FASTTHUMB {tag} {} ms", _ft0.elapsed().as_millis())
                    });
            }
        };
        let hash = self.document_thumbnail.clone()?;
        let bytes = self.store.get(&hash).ok()?;
        _ftmark("store_get");
        let (w, h, rgba8) = yanshi_render::png::decode_png(&bytes)?;
        _ftmark("decode_png");
        let side = kind.size();
        if w <= side * 2 || h <= side * 2 {
            return None;
        }
        let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        if rgba8.len() < expected {
            return None;
        }
        let mut thumb = Thumb::new(kind);
        thumb.update_full_rgba8(&rgba8, w, h, Bbox::new(0.0, 0.0, w as f64, h as f64));
        _ftmark("update_full");
        Some(thumb)
    }

    /// **生成（或刷新）指定种类的缩略图** ✓，并把结果登记进文档 ✓。
    pub fn thumbnail(&mut self, kind: ThumbKind, target: Option<Bbox>) -> Result<RenderedPreview> {
        self.document_thumbnail_renders += 1;
        let thumb: Thumb = match self.fast_document_thumb(kind, target) {
            Some(thumb) => thumb,
            None => render_thumbnail(&mut self.renderer, &self.state, &*self.store, kind, target)?,
        };
        if target.is_none() && kind.is_document_level() {
            self.document_thumb = None;
        }
        let png = encode_png(thumb.size, thumb.size, &thumb.rgba8)
            .ok_or_else(|| internal("PNG 编码失败（缩略图尺寸不匹配）"))?;
        let previous = self.cached_preview_hashes();
        let blob_hash = self.store.put(&png)?;
        self.last_thumb_blob = Some(blob_hash.clone());
        if target.is_none() && kind.is_document_level() {
            self.document_thumbnail = Some(blob_hash.clone());
            self.document_thumbnail_seq = self.render_watermark;
        }
        self.evict_replaced_previews(&previous);
        self.broadcaster.publish_thumbnail(kind);
        Ok(RenderedPreview {
            rgba8: None,
            bbox: target
                .map(|bbox| [bbox.x, bbox.y, bbox.w, bbox.h])
                .unwrap_or([0.0, 0.0, self.state.width as f64, self.state.height as f64]),
            width: thumb.size,
            height: thumb.size,
            blob_hash: blob_hash.clone(),
            url: preview_url(&blob_hash),
            mime_type: "image/png".to_owned(),
            bytes: png.len(),
            tiles: 0,
            thumb_kind: Some(kind),
            filter_padding: 0,
            warnings: Vec::new(),
        })
    }

    /// 渲染状态查询（6.7 `get_render_status`）。
    pub fn render_status(&self, atom_id: &str) -> Result<RenderStatus> {
        let atom = self.log.get(atom_id).ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, format!("原子 {atom_id} 不在日志中"))
                .with_atom(atom_id.to_owned())
        })?;
        Ok(RenderStatus {
            rendered: atom.seq <= self.render_watermark,
            head_seq: self.log.head_seq(),
            rendered_seq: self.render_watermark,
            atom_seq: Some(atom.seq),
            thumb_url: self.document_thumbnail_url(),
        })
    }
}
