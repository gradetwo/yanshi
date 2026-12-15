//! 工作区渲染委托、缩略图/预览缓存、令牌鉴权、缓存统计与日志刷盘（由 `service.rs` 拆分）。

use super::*;

impl Workspace {
    /// **只渲染某一层** ✓（单图层导出 ✓）—— 缓存那条注意事项见 `Document::render_region_raw_layer` ✓。
    pub fn render_region_raw_layer(
        &mut self,
        doc_id: &str,
        bbox: Bbox,
        layer_id: &str,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.render_region_raw_layer_with_lod(doc_id, bbox, layer_id, 0)
    }

    /// 与 [`Self::render_region_raw_layer`] 相同，但取样步长为 `1 << lod`（期 4 `export_png` 的 `lod`）。
    pub fn render_region_raw_layer_with_lod(
        &mut self,
        doc_id: &str,
        bbox: Bbox,
        layer_id: &str,
        lod: u32,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.document_mut(doc_id)?
            .render_region_raw_layer_with_lod(bbox, layer_id, lod)
    }

    /// **只渲染某一层，透明底** ✓（笔刷本层底图用 ✓）—— 语义见 `Document::render_region_layer_rgba` ✓。
    pub fn render_region_layer_rgba(
        &mut self,
        doc_id: &str,
        bbox: Bbox,
        layer_id: &str,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.document_mut(doc_id)?
            .render_region_layer_rgba(bbox, layer_id)
    }

    /// **只渲染某一层里的一个对象子集** ✓（一行转调，语义见 `Document` 侧 ✓）。
    pub fn render_layer_objects_subset(
        &mut self,
        doc_id: &str,
        bbox: Bbox,
        layer_id: &str,
        keep: &std::collections::BTreeSet<yanshi_core::ObjectId>,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.document_mut(doc_id)?
            .render_layer_objects_subset(bbox, layer_id, keep)
    }

    /// 渲染区域。
    pub fn render_region_raw(&mut self, doc_id: &str, bbox: Bbox) -> Result<(u32, u32, Vec<u8>)> {
        self.render_region_raw_with_lod(doc_id, bbox, 0)
    }

    /// 与 [`Self::render_region_raw`] 相同，但取样步长为 `1 << lod`（期 4 `export_png` 的 `lod`）。
    pub fn render_region_raw_with_lod(
        &mut self,
        doc_id: &str,
        bbox: Bbox,
        lod: u32,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.document_mut(doc_id)?
            .render_region_raw_with_lod(bbox, lod)
    }

    /// **★ 同上，但指定"当前层"作切点 ✓ ★**（第 521 轮 ✓）：**一行转调 ✓**。
    pub fn render_region_raw_active(
        &mut self,
        doc_id: &str,
        bbox: Bbox,
        active_layer: Option<&str>,
    ) -> Result<(u32, u32, Vec<u8>)> {
        self.document_mut(doc_id)?
            .render_region_raw_active(bbox, active_layer)
    }

    /// **区域字节缓存的统计** ✓（设计 §8.4 ✓；用于观测与测试 ✓）。
    pub fn region_cache_stats(
        &self,
        doc_id: &str,
    ) -> Result<yanshi_render::region_block::RegionBlockStats> {
        let document = self.document(doc_id).ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, format!("文档 {doc_id} 未打开"))
        })?;
        Ok(document.region_cache_stats())
    }

    /// **渲染区域、完成 job，但既不编码也不落盘** ✓（第 5 轮 ✓，P0 预览解耦 ✓）。
    pub fn render_region_complete_jobs(&mut self, doc_id: &str, bbox: Bbox) -> Result<()> {
        let document = self.document_mut(doc_id)?;
        document.render_region_complete_jobs(bbox)
    }

    /// 变更后预览：降采样渲染并返回可展示的预览（P-01 M1 ✓）。
    pub fn render_region_preview(&mut self, doc_id: &str, bbox: Bbox) -> Result<RenderedPreview> {
        let document = self.document_mut(doc_id)?;
        document.render_region_preview(bbox)
    }

    /// 渲染区域、写入渲染缓存并返回可展示的预览（含 PNG blob 与取回地址）。
    pub fn render_region(&mut self, doc_id: &str, bbox: Bbox) -> Result<RenderedPreview> {
        let (preview, head, png, full_frame) = {
            let document = self.document_mut(doc_id)?;
            let (width, height) = (document.state().width, document.state().height);
            let preview = document.render_region(bbox)?;
            let png = document.store().get(&preview.blob_hash)?;
            let covers =
                bbox.x <= 0.0 && bbox.y <= 0.0 && bbox.w >= width as f64 && bbox.h >= height as f64;
            (preview, document.head_seq(), png, covers)
        };
        if full_frame {
            if let Some(persist) = &self.persist {
                let _ = persist.save_render(doc_id, head, &png);
            }
        }
        Ok(preview)
    }

    /// **★ 单层缩略图预览（不污染文档级缓存）✗ ★**（第 185 轮 ✓）。
    pub fn render_region_layer(
        &mut self,
        doc_id: &str,
        bbox: Bbox,
        layer_id: &str,
    ) -> Result<RenderedPreview> {
        let document = self.document_mut(doc_id)?;
        document.render_region_layer_preview(bbox, layer_id)
    }

    /// **最近一次渲染里被跳过的东西** ✓（裸像素出口的告警通道 ✓，见
    pub fn last_render_warnings(&self, doc_id: &str) -> Vec<String> {
        self.document(doc_id)
            .map(|document| document.last_render_warnings().to_vec())
            .unwrap_or_default()
    }

    /// **最近一次渲染里缺失的本体 blob 哈希**（期 2 块 3，P2-11）。
    pub fn last_missing_blobs(&self, doc_id: &str) -> Vec<String> {
        self.document(doc_id)
            .map(|document| document.last_missing_blobs().to_vec())
            .unwrap_or_default()
    }

    /// **把一张"整幅"PNG 存成渲染缓存** ✓（`render.png` + `render.seq` ✓，"打开即图片" 14.5 ✓）。
    pub fn cache_full_frame_png(&mut self, doc_id: &str, png: &[u8]) -> Result<()> {
        let head = self.document_mut(doc_id)?.head_seq();
        if let Some(persist) = &self.persist {
            persist.save_render(doc_id, head, png)?;
        }
        Ok(())
    }

    /// 生成缩略图；文档级缩略图会落盘为渲染缓存（14.5）。
    pub fn thumbnail(
        &mut self,
        doc_id: &str,
        kind: ThumbKind,
        target: Option<Bbox>,
    ) -> Result<RenderedPreview> {
        let (preview, head, png) = {
            let document = self.document_mut(doc_id)?;
            let preview = document.thumbnail(kind, target)?;
            let png = document.store().get(&preview.blob_hash)?;
            (preview, document.head_seq(), png)
        };
        if target.is_none() && kind.is_document_level() {
            if let Some(persist) = &self.persist {
                let _ = persist.save_render(doc_id, head, &png);
            }
        }
        Ok(preview)
    }

    /// **★ 查询某文档的预览状态 ✓ ★**（第 589 轮 ✓）。
    pub fn preview_state(&mut self, doc_id: &str, size: DocThumbSize) -> Result<PreviewState> {
        if self.document_thumbnail_is_current(doc_id) {
            if let Some(url) = self
                .document(doc_id)
                .and_then(|d| d.document_thumbnail_url())
            {
                return Ok(PreviewState::Ready(url));
            }
        }
        if matches!(size, DocThumbSize::Skip) {
            return Ok(PreviewState::Unavailable);
        }
        let now = yanshi_core::now_ms();
        match self.preview_pending_at.get(doc_id).copied() {
            Some(started) if now - started < PREVIEW_PENDING_GRACE_MS => Ok(PreviewState::Pending),
            Some(_) => {
                let url = self.ensure_document_thumbnail(doc_id, size)?;
                self.preview_pending_at.remove(doc_id);
                Ok(url
                    .map(PreviewState::Ready)
                    .unwrap_or(PreviewState::Unavailable))
            }
            None => {
                if let Some(doc) = self.documents.get_mut(doc_id) {
                    doc.mark_preview_pending("server:preview".to_owned());
                }
                self.preview_pending_at.insert(doc_id.to_owned(), now);
                Ok(PreviewState::Pending)
            }
        }
    }

    /// **文档缩略图是否已是最新 ✓**（**只读转发 ✓**）：**已是最新 ⇒ 可直接返回已存 URL ✓**；
    pub fn document_thumbnail_is_current(&self, doc_id: &str) -> bool {
        self.document(doc_id)
            .map(|d| d.document_thumbnail_is_current())
            .unwrap_or(false)
    }

    /// **★ 标记「预览已推迟过一次」✗ 并返回**之前**是否已推迟**✗ ★**（**第 247 轮 ✓）
    pub fn mark_preview_deferred(&mut self, doc_id: &str) -> bool {
        self.document_mut(doc_id)
            .map(|d| d.mark_preview_deferred())
            .unwrap_or(true)
    }

    /// **确保文档缩略图存在 ✓**（**按需生成并落盘 ✓**；**已是最新 ⇒ 直接返回已存 URL ✓**）。
    pub fn ensure_document_thumbnail(
        &mut self,
        doc_id: &str,
        size: DocThumbSize,
    ) -> Result<Option<String>> {
        {
            let document = self.document_mut(doc_id)?;
            if document.document_thumbnail_is_current() {
                if let Some(url) = document.document_thumbnail_url() {
                    return Ok(Some(url));
                }
            }
        }
        if matches!(size, DocThumbSize::Skip) {
            return Ok(None);
        }
        let kind = size.kind();
        if kind == ThumbKind::Doc256 {
            let (preview, head, png) = {
                let document = self.document_mut(doc_id)?;
                let preview = document.render_document_preview()?;
                let png = document.store().get(&preview.blob_hash)?;
                (preview, document.head_seq(), png)
            };
            if let Some(persist) = &self.persist {
                let _ = persist.save_preview(doc_id, head, &png);
            }
            return Ok(Some(preview.url));
        }
        let preview = self.thumbnail(doc_id, kind, None)?;
        Ok(Some(preview.url))
    }

    /// **把当前文档预览落盘** ✓（若它已与 HEAD 一致 ✓）——「打开即图片」的写入端 ✓。
    pub fn cache_document_preview(&mut self, doc_id: &str) -> Result<()> {
        let Some(persist) = self.persist.clone() else {
            return Ok(());
        };
        let (head, png) = {
            let document = self.document_mut(doc_id)?;
            if !document.document_thumbnail_is_current() {
                return Ok(());
            }
            let Some(blob) = document.document_thumbnail_blob() else {
                return Ok(());
            };
            let png = document.store().get(blob)?;
            (document.head_seq(), png)
        };
        let Some((width, height)) = crate::document::png_dimensions(&png) else {
            return Ok(());
        };
        if width != height || width != ThumbKind::Doc256.size() {
            return Ok(());
        }
        let _ = persist.save_preview(doc_id, head, &png);
        Ok(())
    }

    /// 渲染状态。
    pub fn render_status(&mut self, doc_id: &str, atom_id: &str) -> Result<RenderStatus> {
        let document = self.document_mut(doc_id)?;
        document.render_status(atom_id)
    }

    /// 发放令牌并持久化（12.7）；返回 `(令牌, 被淘汰的旧令牌数)` ✓（审计 P2-1）。
    pub fn issue_token(
        &mut self,
        doc_id: &str,
        actor: &str,
        role: Role,
    ) -> Result<(CapabilityToken, usize)> {
        let (token, evicted, width, height) = {
            let document = self.document_mut(doc_id)?;
            let width = document.state().width;
            let height = document.state().height;
            let (token, evicted) = document.issue_token(actor, role);
            (token, evicted, width, height)
        };
        if let Some(persist) = &self.persist {
            persist.record_token(doc_id, width, height, &token, actor, role)?;
        }
        Ok((token, evicted))
    }

    /// 列出文档当前已签发令牌的非敏感摘要（不含明文）。
    pub fn list_tokens(&self, doc_id: &str) -> Result<Vec<crate::token::TokenSummary>> {
        let document = self.document(doc_id).ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, format!("文档 {doc_id} 未打开"))
        })?;
        Ok(document.authority().list())
    }

    /// 吊销令牌（审计 H-2）：**内存与 `meta.json` 同步删除** ✓ ⇒ 重启后不会复活 ✓。
    pub fn revoke_token(&mut self, doc_id: &str, token: &CapabilityToken) -> Result<(bool, usize)> {
        let (removed, remaining) = {
            let document = self.document_mut(doc_id)?;
            let removed = document.authority_mut().revoke(token);
            (removed, document.authority_mut().len())
        };
        if let Some(persist) = &self.persist {
            persist.forget_token(doc_id, token.as_str())?;
        }
        Ok((removed, remaining))
    }

    /// 按 `token_id`（摘要或唯一前缀）吊销令牌，内存与 `meta.json` 同步删除。
    pub fn revoke_token_by_id(
        &mut self,
        doc_id: &str,
        token_id: &str,
    ) -> Result<(Option<String>, usize)> {
        let (digest, remaining) = {
            let document = self.document_mut(doc_id)?;
            let digest = document.authority_mut().revoke_by_id(token_id)?;
            (digest, document.authority_mut().len())
        };
        if let (Some(persist), Some(digest)) = (&self.persist, digest.as_deref()) {
            persist.forget_token_digest(doc_id, digest)?;
        }
        Ok((digest, remaining))
    }

    /// 鉴权（决定提交时的 actor 与权限）。
    pub fn authorize(
        &mut self,
        doc_id: &str,
        token: Option<&CapabilityToken>,
        transport: TransportKind,
        fallback_actor: &str,
    ) -> Result<Principal> {
        if !self.documents.contains_key(doc_id) {
            if transport.is_local() {
                let exists = match &self.persist {
                    Some(persist) => persist.has_atoms(doc_id)?,
                    None => false,
                };
                if exists {
                    self.open_document(doc_id)?;
                }
            } else {
                let Some(token) = token else {
                    return Err(crate::tools::err_detail!(
                        PermissionDenied,
                        "缺少 capability token"
                    ));
                };
                if !self.token_known_on_disk(doc_id, token)? {
                    return Err(crate::tools::err_detail!(
                        PermissionDenied,
                        "capability token 无效或已吊销"
                    ));
                }
                self.open_document(doc_id)?;
            }
        }
        let document = self.document(doc_id).ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, format!("文档 {doc_id} 未打开"))
        })?;
        document.authorize(token, transport, fallback_actor)
    }

    /// 令牌是否在该文档 `meta.json` 的令牌表里（[`Workspace::authorize`] 的浅探针）。
    pub(super) fn token_known_on_disk(
        &self,
        doc_id: &str,
        token: &CapabilityToken,
    ) -> Result<bool> {
        let Some(persist) = &self.persist else {
            return Ok(false);
        };
        let Some(meta) = persist.load_meta(doc_id)? else {
            return Ok(false);
        };
        Ok(meta.tokens.iter().any(|record| {
            if meta.tokens_hashed {
                record.token == crate::token::token_digest(token.as_str())
            } else {
                record.token == token.as_str()
            }
        }))
    }

    /// 文档 capability URL（打开文档时返回内嵌 token 的 URL，12.7）。
    pub fn capability_url(&self, doc_id: &str, token: &CapabilityToken) -> String {
        format!("yanshi://doc/{doc_id}?token={token}")
    }

    /// 文档数量。
    pub fn below_groups_count(&self) -> usize {
        yanshi_render::render::below_groups_count()
    }

    /// **`by_sig` 分组数的峰值（进程级观测；第 254 轮）**。
    pub fn below_groups_peak(&self) -> usize {
        yanshi_render::render::below_groups_peak()
    }

    /// **below 复用的累计次数**（所有文档求和）—— 与 `below_missing_count`/`below_wanted_count`
    pub fn below_reuse_count(&self) -> usize {
        self.documents.values().map(|d| d.below_reuse_count()).sum()
    }

    /// **below 缓存累计缺了几格（全文档求和）**（第 342 轮，纯观测）。
    pub fn below_missing_count(&self) -> usize {
        self.documents
            .values()
            .map(|d| d.below_missing_count())
            .sum()
    }

    /// **below 缓存累计想要几格（全文档求和）**（第 342 轮，纯观测）。
    pub fn below_wanted_count(&self) -> usize {
        self.documents
            .values()
            .map(|d| d.below_wanted_count())
            .sum()
    }

    /// **★ 某一个文档的 below 复用计数 ✓ ★**（第 535 轮 ✓）：**只读转发 ✓**。
    pub fn document_below_tiles(&self, doc_id: &str) -> (usize, usize, usize, usize) {
        self.document(doc_id)
            .map(|d| d.below_tiles())
            .unwrap_or((0, 0, 0, 0))
    }

    /// **某一个文档的**下方合成复用计数** ✗**（**语义计数 ✓，见 `below_tiles` 的三元账目 ✓）**。
    pub fn document_below_reuse_count(&self, doc_id: &str) -> usize {
        self.document(doc_id)
            .map(|d| d.below_reuse_count())
            .unwrap_or(0)
    }

    /// **★ 某一个文档的**整幅缓存命中计数** ✗ ★**（第 804 轮 ✓；**目标第 4 条 ✓**）：
    pub fn document_full_frame_hits(&self, doc_id: &str) -> u64 {
        self.document(doc_id)
            .map(|d| d.full_frame_hits())
            .unwrap_or(0)
    }

    /// **★ 某一个文档的 `above` 复用计数 ✓ ★**（第 704 轮 ✓）：**只读转发 ✓**。
    pub fn document_above_reuse_count(&self, doc_id: &str) -> usize {
        self.document(doc_id)
            .map(|d| d.above_reuse_count())
            .unwrap_or(0)
    }

    /// **（第 95 轮补）** 本项在插入 below 计数时被"抢走"了注释 ✗ ⇒ 按其作用补回 ✓。
    pub fn bitmap_cache_hits_misses(&self) -> (usize, usize) {
        let mut hits = 0usize;
        let mut misses = 0usize;
        for document in self.documents.values() {
            let (h, m) = document.bitmap_cache_hits_misses();
            hits += h;
            misses += m;
        }
        (hits, misses)
    }

    /// **★ 区域字节缓存的命中／未命中（**全文档求和 ✓）✗ ★**（**第 247 轮 ✓）
    pub fn region_cache_hits_misses(&self) -> (u64, u64, u64, u64) {
        let mut hits = 0u64;
        let mut misses = 0u64;
        let mut stale = 0u64;
        let mut evicted = 0u64;
        for document in self.documents.values() {
            let stats = document.region_cache_stats();
            hits += stats.hits;
            misses += stats.misses;
            stale += stats.stale;
            evicted += stats.evicted;
        }
        (hits, misses, stale, evicted)
    }

    /// **位图缓存未命中字节之和（全文档）** ✓（第 133 轮 ✓，纯观测 ✓）。
    pub fn bitmap_cache_missed_bytes(&self) -> u64 {
        self.documents
            .values()
            .map(|d| d.bitmap_cache_missed_bytes())
            .sum()
    }

    /// **tile 缓存的统计（全文档聚合）** ✓：`(tiles, used_bytes, evictions, misses, hits)` ✓。
    pub fn cache_stats(&self) -> (usize, usize, u64, u64, u64) {
        let mut tiles = 0usize;
        let mut used_bytes = 0usize;
        let mut evictions = 0u64;
        let mut misses = 0u64;
        let mut hits = 0u64;
        for document in self.documents.values() {
            let stats = document.cache_stats();
            tiles += stats.tiles;
            used_bytes += stats.used_bytes;
            evictions += stats.evictions;
            misses += stats.misses;
            hits += stats.hits;
        }
        (tiles, used_bytes, evictions, misses, hits)
    }

    /// 所有已打开文档的像素缓冲**估算上界**（按「每层整幅 RGBA8」计）。
    pub fn pixel_bytes_estimate(&self) -> usize {
        self.documents
            .values()
            .map(|document| document.pixel_bytes())
            .sum()
    }

    /// 已打开文档数量。
    pub fn len(&self) -> usize {
        self.documents.len()
    }

    /// 是否没有打开的文档。
    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }

    /// 累计创建过的文档数。
    pub const fn created(&self) -> u64 {
        self.created
    }

    /// 文档摘要 JSON（`get_document` 工具用）。
    pub fn summary_json(&self, doc_id: &str) -> Result<Value> {
        let document = self.document(doc_id).ok_or_else(|| {
            crate::tools::err_detail!(ReferenceNotFound, format!("文档 {doc_id} 未打开"))
        })?;
        let state = document.state();
        let live_layers = state
            .layers
            .values()
            .filter(|layer| !layer.is_deleted())
            .count();
        let live_objects = state
            .objects
            .values()
            .filter(|object| !object.is_deleted())
            .count();
        let live_selections = state
            .selections
            .values()
            .filter(|selection| !selection.is_deleted())
            .count();
        Ok(json!({
            "doc_id": doc_id,
            "width": state.width,
            "height": state.height,
            "color_space": state.color_space,
            "background": state.background,
            "head_seq": document.head_seq(),
            "head_atom": state.head_atom,
            "eval_origin_seq": state.eval_origin_seq(),
            "layers": live_layers,
            "objects": live_objects,
            "selections": live_selections,
            "tombstoned_layers": state.layers.len() - live_layers,
            "tombstoned_objects": state.objects.len() - live_objects,
            "atoms": document.atom_count(),
            "rendered_seq": document.render_watermark(),
            "medium": state.medium,
        }))
    }

    /// **落盘这份文档日志里"还没在盘上"的全部原子，再存快照** ✓。
    pub(super) fn journal(&mut self, doc_id: &str) -> Result<()> {
        self.flush_journal(doc_id)?;
        let Some(persist) = &self.persist else {
            return Ok(());
        };
        if let Some(snapshot) = self
            .documents
            .get(doc_id)
            .and_then(|document| document.latest_usable_snapshot())
        {
            if let Err(error) = persist.save_snapshot(doc_id, snapshot) {
                eprintln!("快照落盘失败（不影响提交 ✓）：{error}");
            }
        }
        Ok(())
    }

    /// **把 `journal_watermark + 1 ..= head_seq` 的原子逐条落盘** ✓（`journal` 的落笔部分 ✓）。
    pub fn sync_next_seq_from_disk(&mut self, doc_id: &str) -> Result<()> {
        let Some(persist) = &self.persist else {
            return Ok(());
        };
        let len = persist.journal_len(doc_id)?;
        if self.disk_len_seen.get(doc_id).copied() == Some(len) {
            return Ok(());
        }
        let Some(last) = persist.last_seq_on_disk(doc_id)? else {
            self.disk_len_seen.insert(doc_id.to_owned(), len);
            return Ok(());
        };
        self.disk_len_seen.insert(doc_id.to_owned(), len);
        let head = self
            .documents
            .get(doc_id)
            .map_or(0, |document| document.log().head_seq());
        if last > head {
            let extra: Vec<yanshi_core::Atom> = persist.load_atoms_since(doc_id, head)?;
            let adopted_head = {
                let document = self.documents.get_mut(doc_id);
                match document {
                    Some(document) => {
                        let before = document.log().head_seq();
                        document.adopt_atoms(extra);
                        document.log().head_seq().max(before)
                    }
                    None => head,
                }
            };
            if let Some(document) = self.documents.get_mut(doc_id) {
                if adopted_head > document.journal_watermark() {
                    document.set_journal_watermark(adopted_head);
                }
            }
        }
        if let Some(document) = self.documents.get_mut(doc_id) {
            document.bump_next_seq_at_least(last);
        }
        Ok(())
    }

    pub(crate) fn flush_journal(&mut self, doc_id: &str) -> Result<()> {
        let not_open =
            || crate::tools::err_detail!(ReferenceNotFound, format!("文档 {doc_id} 未打开"));
        let head = self
            .documents
            .get(doc_id)
            .map_or_else(|| Err(not_open()), |document| Ok(document.log().head_seq()))?;
        let watermark = self.documents.get(doc_id).map_or_else(
            || Err(not_open()),
            |document| Ok(document.journal_watermark()),
        )?;
        let Some(persist) = &self.persist else {
            if let Some(document) = self.documents.get_mut(doc_id) {
                document.set_journal_watermark(head);
            }
            return Ok(());
        };
        for seq in watermark + 1..=head {
            match self
                .documents
                .get(doc_id)
                .and_then(|document| document.log().by_seq(seq))
            {
                Some(atom) => persist.append_atom(doc_id, atom)?,
                None => {
                    eprintln!("⚠ 日志落盘：文档 {doc_id} 的日志里没有 seq {seq} ⇒ 跳过这一条")
                }
            }
            let document = self.documents.get_mut(doc_id).ok_or_else(not_open)?;
            document.set_journal_watermark(seq);
        }
        Ok(())
    }
}
