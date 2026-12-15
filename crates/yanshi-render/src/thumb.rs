//! 缩略图管线（设计文档 7 章）。

use crate::buffer::Buffer;
use crate::color::{linear_premul_to_u8x4_u8lut, srgb_encode_u8_table};
use crate::render::Renderer;
use std::collections::BTreeSet;
use yanshi_core::{Bbox, BlobStore, DocumentState, Result};

/// 缩略图分块边长（7.4）。
pub const THUMB_BLOCK: u32 = 32;

/// 缩略图类型与尺寸（7.2）。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum ThumbKind {
    /// 文档缩略图 64。
    Doc64,
    /// 文档缩略图 128。
    Doc128,
    /// 文档缩略图 256。
    Doc256,
    /// 图层缩略图 32。
    Layer32,
    /// 图层缩略图 64。
    Layer64,
    /// 对象缩略图 16。
    Object16,
    /// 对象缩略图 32。
    Object32,
    /// 历史缩略图 32。
    History32,
    /// 历史缩略图 64。
    History64,
    /// 选区缩略图 32。
    Selection32,
}

impl ThumbKind {
    /// 是否是文档级缩略图（7.3 分级：doc 覆盖整幅画布，可作为「打开即图片」的缓存）。
    pub const fn is_document_level(self) -> bool {
        matches!(self, Self::Doc64 | Self::Doc128 | Self::Doc256)
    }

    /// 全部类型。
    pub const ALL: [ThumbKind; 10] = [
        Self::Doc64,
        Self::Doc128,
        Self::Doc256,
        Self::Layer32,
        Self::Layer64,
        Self::Object16,
        Self::Object32,
        Self::History32,
        Self::History64,
        Self::Selection32,
    ];

    /// 边长（像素）。
    pub const fn size(self) -> u32 {
        match self {
            Self::Doc64 => 64,
            Self::Doc128 => 128,
            Self::Doc256 => 256,
            Self::Layer32 | Self::Object32 | Self::History32 | Self::Selection32 => 32,
            Self::Layer64 | Self::History64 => 64,
            Self::Object16 => 16,
        }
    }

    /// 所属类别（7.2 表格的第一列）。
    pub const fn category(self) -> &'static str {
        match self {
            Self::Doc64 | Self::Doc128 | Self::Doc256 => "doc_thumb",
            Self::Layer32 | Self::Layer64 => "layer_thumb",
            Self::Object16 | Self::Object32 => "object_thumb",
            Self::History32 | Self::History64 => "history_thumb",
            Self::Selection32 => "selection_thumb",
        }
    }

    /// 字符串名（用于 URL 与可观测性）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Doc64 => "doc_64",
            Self::Doc128 => "doc_128",
            Self::Doc256 => "doc_256",
            Self::Layer32 => "layer_32",
            Self::Layer64 => "layer_64",
            Self::Object16 => "object_16",
            Self::Object32 => "object_32",
            Self::History32 => "history_32",
            Self::History64 => "history_64",
            Self::Selection32 => "selection_32",
        }
    }
}

/// 缩略图统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThumbStats {
    /// 总块数。
    pub blocks_total: usize,
    /// 本次重算的块数。
    pub blocks_rendered: usize,
    /// 源像素数。
    pub source_pixels: usize,
}

/// 一张缩略图（u8 RGBA，显示空间，直通 alpha）。
#[derive(Debug, Clone, PartialEq)]
pub struct Thumb {
    /// 类型。
    pub kind: ThumbKind,
    /// 边长。
    pub size: u32,
    /// 像素（行主序 RGBA）。
    pub rgba8: Vec<u8>,
    /// 统计。
    pub stats: ThumbStats,
}

impl Thumb {
    /// 全透明缩略图。
    pub fn new(kind: ThumbKind) -> Self {
        let size = kind.size();
        Self {
            kind,
            size,
            rgba8: vec![0; (size * size * 4) as usize],
            stats: ThumbStats {
                blocks_total: Self::block_count(size),
                ..ThumbStats::default()
            },
        }
    }

    /// 每轴的块数。
    pub fn blocks_per_axis(&self) -> u32 {
        self.size.div_ceil(THUMB_BLOCK)
    }

    /// 总块数。
    pub fn block_count(size: u32) -> usize {
        let per_axis = size.div_ceil(THUMB_BLOCK);
        (per_axis * per_axis) as usize
    }

    /// 某像素。
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.size || y >= self.size {
            return None;
        }
        let index = ((y * self.size + x) * 4) as usize;
        Some([
            self.rgba8[index],
            self.rgba8[index + 1],
            self.rgba8[index + 2],
            self.rgba8[index + 3],
        ])
    }

    /// 块覆盖的缩略图像素范围。
    pub fn block_bounds(&self, block_x: u32, block_y: u32) -> Bbox {
        let x0 = (block_x * THUMB_BLOCK).min(self.size) as f64;
        let y0 = (block_y * THUMB_BLOCK).min(self.size) as f64;
        let x1 = ((block_x + 1) * THUMB_BLOCK).min(self.size) as f64;
        let y1 = ((block_y + 1) * THUMB_BLOCK).min(self.size) as f64;
        Bbox::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    /// 内容在缩略图内的排布（保持宽高比、居中，其余留空）。
    pub fn content_box(&self, doc_size: Bbox) -> Bbox {
        if doc_size.w <= 0.0 || doc_size.h <= 0.0 {
            return Bbox::new(0.0, 0.0, 0.0, 0.0);
        }
        let scale = (self.size as f64 / doc_size.w).min(self.size as f64 / doc_size.h);
        let width = (doc_size.w * scale).round().max(1.0);
        let height = (doc_size.h * scale).round().max(1.0);
        Bbox::new(
            ((self.size as f64 - width) / 2.0).floor(),
            ((self.size as f64 - height) / 2.0).floor(),
            width,
            height,
        )
    }

    /// 文档区域对应的 dirty 块集合（7.4）。
    pub fn dirty_blocks_for(&self, doc_bbox: &Bbox, doc_size: Bbox) -> BTreeSet<(u32, u32)> {
        let mut blocks = BTreeSet::new();
        let content = self.content_box(doc_size);
        if content.w <= 0.0 || content.h <= 0.0 {
            return blocks;
        }
        let scale_x = content.w / doc_size.w.max(1.0);
        let scale_y = content.h / doc_size.h.max(1.0);
        let x0 = (content.x + (doc_bbox.x - doc_size.x) * scale_x)
            .floor()
            .max(0.0) as u32;
        let y0 = (content.y + (doc_bbox.y - doc_size.y) * scale_y)
            .floor()
            .max(0.0) as u32;
        let x1 = (content.x + (doc_bbox.x + doc_bbox.w - doc_size.x) * scale_x)
            .ceil()
            .max(1.0) as u32;
        let y1 = (content.y + (doc_bbox.y + doc_bbox.h - doc_size.y) * scale_y)
            .ceil()
            .max(1.0) as u32;
        let last_x = (x1 - 1).min(self.size.saturating_sub(1)) / THUMB_BLOCK;
        let last_y = (y1 - 1).min(self.size.saturating_sub(1)) / THUMB_BLOCK;
        let last_block = self.blocks_per_axis().saturating_sub(1);
        for by in (y0 / THUMB_BLOCK).min(last_block)..=last_y.min(last_block) {
            for bx in (x0 / THUMB_BLOCK).min(last_block)..=last_x.min(last_block) {
                blocks.insert((bx, by));
            }
        }
        blocks
    }

    /// 用源缓冲区刷新整张缩略图（全分辨率降采样）。
    pub fn update_full(&mut self, source: &Buffer, doc_size: Bbox) {
        let all: BTreeSet<(u32, u32)> = (0..self.blocks_per_axis())
            .flat_map(|by| (0..self.blocks_per_axis()).map(move |bx| (bx, by)))
            .collect();
        self.update_blocks(source, doc_size, &all);
    }

    /// 直接用 sRGB `rgba8` 像素刷新整张缩略图，避免分配整幅线性 `Buffer`。
    pub fn update_full_rgba8(&mut self, rgba8: &[u8], src_w: u32, src_h: u32, doc_size: Bbox) {
        let all: BTreeSet<(u32, u32)> = (0..self.blocks_per_axis())
            .flat_map(|by| (0..self.blocks_per_axis()).map(move |bx| (bx, by)))
            .collect();
        self.update_blocks_from_region_rgba8(rgba8, src_w, src_h, doc_size, doc_size, &all);
    }

    /// 只刷新指定块（7.4 增量更新）；未包含的块保持原值。
    pub fn update_blocks(
        &mut self,
        source: &Buffer,
        doc_size: Bbox,
        blocks: &BTreeSet<(u32, u32)>,
    ) {
        self.update_blocks_from_region(source, doc_size, doc_size, blocks);
    }

    fn precompute_col_ranges(
        thumb_size: usize,
        content: Bbox,
        doc_size: Bbox,
        source_doc: Bbox,
        src_w: usize,
    ) -> Vec<(usize, usize)> {
        let src_doc_w = source_doc.w.max(1e-9);
        let src_wf = src_w as f64;
        let mut col_ranges = vec![(0usize, 0usize); thumb_size];
        for (thumb_x, slot) in col_ranges.iter_mut().enumerate() {
            let u0 = (thumb_x as f64 - content.x) / content.w;
            let u1 = ((thumb_x + 1) as f64 - content.x) / content.w;
            if u1 <= 0.0 || u0 >= 1.0 {
                continue;
            }
            let doc_x0 = doc_size.x + u0.clamp(0.0, 1.0) * doc_size.w;
            let doc_x1 = doc_size.x + u1.clamp(0.0, 1.0) * doc_size.w;
            let sx0 = (((doc_x0 - source_doc.x) / src_doc_w).clamp(0.0, 1.0) * src_wf)
                .floor()
                .max(0.0) as usize;
            let sx1 = (((doc_x1 - source_doc.x) / src_doc_w).clamp(0.0, 1.0) * src_wf)
                .ceil()
                .max(1.0) as usize;
            let sx1_clamped = sx1.max(sx0 + 1).min(src_w);
            if sx0 < sx1_clamped {
                *slot = (sx0, sx1_clamped);
            }
        }
        col_ranges
    }

    fn dispatch_stripes<F>(
        &mut self,
        stripes: &[Vec<u32>],
        src_pixels_count: usize,
        render_stripe: F,
    ) where
        F: Fn(usize, &[u32], &mut [u8]) + Sync,
    {
        let thumb_size = self.size as usize;
        let thumb_row_bytes = thumb_size * 4;
        let non_empty_stripes = stripes.iter().filter(|s| !s.is_empty()).count();
        #[allow(unused_mut, unused_assignments)]
        let mut used_parallel = false;
        #[cfg(not(target_arch = "wasm32"))]
        {
            used_parallel = {
                let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                if workers > 1
                    && non_empty_stripes > 1
                    && src_pixels_count >= crate::rows::PARALLEL_MIN_PIXELS
                {
                    let mut jobs: Vec<(usize, &[u32], &mut [u8])> =
                        Vec::with_capacity(non_empty_stripes);
                    let mut rest = self.rgba8.as_mut_slice();
                    for (by, bxs) in stripes.iter().enumerate() {
                        let stripe_rows = (THUMB_BLOCK as usize)
                            .min(thumb_size.saturating_sub(by * THUMB_BLOCK as usize));
                        let (head, tail) = rest.split_at_mut(stripe_rows * thumb_row_bytes);
                        if !bxs.is_empty() {
                            jobs.push((by, bxs.as_slice(), head));
                        }
                        rest = tail;
                    }
                    let work_ref = &render_stripe;
                    std::thread::scope(|scope| {
                        for (by, bxs, slice) in jobs {
                            scope.spawn(move || work_ref(by, bxs, slice));
                        }
                    });
                    true
                } else {
                    false
                }
            };
        }

        if !used_parallel {
            let mut rest = self.rgba8.as_mut_slice();
            for (by, bxs) in stripes.iter().enumerate() {
                let stripe_rows = (THUMB_BLOCK as usize)
                    .min(thumb_size.saturating_sub(by * THUMB_BLOCK as usize));
                let (head, tail) = rest.split_at_mut(stripe_rows * thumb_row_bytes);
                if !bxs.is_empty() {
                    render_stripe(by, bxs.as_slice(), head);
                }
                rest = tail;
            }
        }
    }

    /// 只刷新指定块，而 `source` **只覆盖文档的一部分** `source_doc` ✓（增量预览用）。
    pub fn update_blocks_from_region(
        &mut self,
        source: &Buffer,
        source_doc: Bbox,
        doc_size: Bbox,
        blocks: &BTreeSet<(u32, u32)>,
    ) {
        let content = self.content_box(doc_size);
        if content.w <= 0.0 || content.h <= 0.0 {
            self.stats.blocks_rendered = 0;
            return;
        }
        let src_w = source.width() as usize;
        let src_h = source.height() as usize;
        if src_w == 0 || src_h == 0 || blocks.is_empty() {
            self.stats.blocks_rendered = blocks.len();
            self.stats.source_pixels = src_w * src_h;
            return;
        }
        let src_pixels = source.pixels();
        let src_row_len = src_w * 4;
        let encode_table = srgb_encode_u8_table();
        let src_doc_h = source_doc.h.max(1e-9);
        let src_hf = src_h as f64;
        let thumb_size = self.size as usize;
        let thumb_row_bytes = thumb_size * 4;

        let col_ranges =
            Self::precompute_col_ranges(thumb_size, content, doc_size, source_doc, src_w);
        let blocks_per_axis = self.blocks_per_axis() as usize;
        let mut stripes: Vec<Vec<u32>> = vec![Vec::new(); blocks_per_axis];
        for &(bx, by) in blocks {
            if (by as usize) < blocks_per_axis {
                stripes[by as usize].push(bx);
            }
        }
        let col_ranges_ref = &col_ranges;

        let render_stripe = |by: usize, bxs: &[u32], stripe_buf: &mut [u8]| {
            if bxs.is_empty() {
                return;
            }
            let stripe_y0 = by * THUMB_BLOCK as usize;
            let stripe_rows = stripe_buf.len() / thumb_row_bytes;
            for ry in 0..stripe_rows {
                let thumb_y = stripe_y0 + ry;
                let v0 = (thumb_y as f64 - content.y) / content.h;
                let v1 = ((thumb_y + 1) as f64 - content.y) / content.h;
                if v1 <= 0.0 || v0 >= 1.0 {
                    continue;
                }
                let doc_y0 = doc_size.y + v0.clamp(0.0, 1.0) * doc_size.h;
                let doc_y1 = doc_size.y + v1.clamp(0.0, 1.0) * doc_size.h;
                let sy0 = (((doc_y0 - source_doc.y) / src_doc_h).clamp(0.0, 1.0) * src_hf)
                    .floor()
                    .max(0.0) as usize;
                let sy1 = (((doc_y1 - source_doc.y) / src_doc_h).clamp(0.0, 1.0) * src_hf)
                    .ceil()
                    .max(1.0) as usize;
                let sy1_clamped = sy1.max(sy0 + 1).min(src_h);
                if sy0 >= sy1_clamped {
                    continue;
                }
                let y_count = sy1_clamped - sy0;
                let dst_row = &mut stripe_buf[ry * thumb_row_bytes..(ry + 1) * thumb_row_bytes];
                for &bx in bxs {
                    let start_x = (bx * THUMB_BLOCK) as usize;
                    let end_x = (start_x + THUMB_BLOCK as usize).min(thumb_size);
                    for (thumb_x, &(sx0, sx1_clamped)) in
                        col_ranges_ref.iter().enumerate().take(end_x).skip(start_x)
                    {
                        if sx0 >= sx1_clamped {
                            continue;
                        }
                        let mut acc0 = 0.0f32;
                        let mut acc1 = 0.0f32;
                        let mut acc2 = 0.0f32;
                        let mut acc3 = 0.0f32;
                        let x_start = sx0 * 4;
                        let x_end = sx1_clamped * 4;
                        for sy in sy0..sy1_clamped {
                            let row_slice =
                                &src_pixels[sy * src_row_len + x_start..sy * src_row_len + x_end];
                            let s = crate::simd::sum_rgba_f32_slice(row_slice);
                            acc0 += s[0];
                            acc1 += s[1];
                            acc2 += s[2];
                            acc3 += s[3];
                        }
                        let inv_count = 1.0 / (y_count * (sx1_clamped - sx0)) as f32;
                        let averaged = [
                            acc0 * inv_count,
                            acc1 * inv_count,
                            acc2 * inv_count,
                            acc3 * inv_count,
                        ];
                        let bytes = linear_premul_to_u8x4_u8lut(encode_table, averaged);
                        let off = thumb_x * 4;
                        dst_row[off..off + 4].copy_from_slice(&bytes);
                    }
                }
            }
        };

        self.dispatch_stripes(&stripes, src_w * src_h, render_stripe);
        self.stats.blocks_rendered = blocks.len();
        self.stats.source_pixels = src_w * src_h;
    }

    /// 直接从 sRGB `rgba8` 像素刷新指定块，按行流式解码并复用单行线性缓冲，
    /// 避免分配整幅 `Buffer`（与 `update_blocks_from_region` 逐字节一致）。
    pub fn update_blocks_from_region_rgba8(
        &mut self,
        rgba8: &[u8],
        src_w: u32,
        src_h: u32,
        source_doc: Bbox,
        doc_size: Bbox,
        blocks: &BTreeSet<(u32, u32)>,
    ) {
        let content = self.content_box(doc_size);
        if content.w <= 0.0 || content.h <= 0.0 {
            self.stats.blocks_rendered = 0;
            return;
        }
        let src_w = src_w as usize;
        let src_h = src_h as usize;
        if src_w == 0 || src_h == 0 || blocks.is_empty() || rgba8.len() < src_w * src_h * 4 {
            self.stats.blocks_rendered = blocks.len();
            self.stats.source_pixels = src_w * src_h;
            return;
        }
        let src_row_bytes = src_w * 4;
        let decode_table = crate::color::srgb_decode_table();
        let encode_table = srgb_encode_u8_table();
        let src_doc_h = source_doc.h.max(1e-9);
        let src_hf = src_h as f64;
        let thumb_size = self.size as usize;
        let thumb_row_bytes = thumb_size * 4;

        let col_ranges =
            Self::precompute_col_ranges(thumb_size, content, doc_size, source_doc, src_w);
        let blocks_per_axis = self.blocks_per_axis() as usize;
        let mut stripes: Vec<Vec<u32>> = vec![Vec::new(); blocks_per_axis];
        for &(bx, by) in blocks {
            if (by as usize) < blocks_per_axis {
                stripes[by as usize].push(bx);
            }
        }
        let col_ranges_ref = &col_ranges;

        let render_stripe = |by: usize, bxs: &[u32], stripe_buf: &mut [u8]| {
            if bxs.is_empty() {
                return;
            }
            let mut active_cols: Vec<(usize, usize, usize)> = Vec::with_capacity(thumb_size);
            let mut min_sx = usize::MAX;
            let mut max_sx = 0usize;
            for &bx in bxs {
                let start_x = (bx * THUMB_BLOCK) as usize;
                let end_x = (start_x + THUMB_BLOCK as usize).min(thumb_size);
                for (thumb_x, &(sx0, sx1_clamped)) in
                    col_ranges_ref.iter().enumerate().take(end_x).skip(start_x)
                {
                    if sx0 < sx1_clamped {
                        active_cols.push((thumb_x, sx0, sx1_clamped));
                        if sx0 < min_sx {
                            min_sx = sx0;
                        }
                        if sx1_clamped > max_sx {
                            max_sx = sx1_clamped;
                        }
                    }
                }
            }
            if active_cols.is_empty() {
                return;
            }
            let span_px = max_sx - min_sx;
            let mut row_f32 = vec![0.0f32; span_px * 4];
            let mut last_sy: Option<usize> = None;
            let mut row_acc = vec![[0.0f32; 4]; active_cols.len()];
            let stripe_y0 = by * THUMB_BLOCK as usize;
            let stripe_rows = stripe_buf.len() / thumb_row_bytes;
            for ry in 0..stripe_rows {
                let thumb_y = stripe_y0 + ry;
                let v0 = (thumb_y as f64 - content.y) / content.h;
                let v1 = ((thumb_y + 1) as f64 - content.y) / content.h;
                if v1 <= 0.0 || v0 >= 1.0 {
                    continue;
                }
                let doc_y0 = doc_size.y + v0.clamp(0.0, 1.0) * doc_size.h;
                let doc_y1 = doc_size.y + v1.clamp(0.0, 1.0) * doc_size.h;
                let sy0 = (((doc_y0 - source_doc.y) / src_doc_h).clamp(0.0, 1.0) * src_hf)
                    .floor()
                    .max(0.0) as usize;
                let sy1 = (((doc_y1 - source_doc.y) / src_doc_h).clamp(0.0, 1.0) * src_hf)
                    .ceil()
                    .max(1.0) as usize;
                let sy1_clamped = sy1.max(sy0 + 1).min(src_h);
                if sy0 >= sy1_clamped {
                    continue;
                }
                let y_count = sy1_clamped - sy0;
                row_acc.fill([0.0f32; 4]);
                for sy in sy0..sy1_clamped {
                    if last_sy != Some(sy) {
                        let base = sy * src_row_bytes + min_sx * 4;
                        let src_span = &rgba8[base..base + span_px * 4];
                        for (dst, px) in row_f32.chunks_exact_mut(4).zip(src_span.chunks_exact(4)) {
                            let lin = crate::color::u8x4_to_linear_premul_with_table(
                                decode_table,
                                [px[0], px[1], px[2], px[3]],
                            );
                            dst.copy_from_slice(&lin);
                        }
                        last_sy = Some(sy);
                    }
                    for (acc, &(_, sx0, sx1_clamped)) in row_acc.iter_mut().zip(active_cols.iter())
                    {
                        let lo = (sx0 - min_sx) * 4;
                        let hi = (sx1_clamped - min_sx) * 4;
                        let s = crate::simd::sum_rgba_f32_slice(&row_f32[lo..hi]);
                        acc[0] += s[0];
                        acc[1] += s[1];
                        acc[2] += s[2];
                        acc[3] += s[3];
                    }
                }
                let dst_row = &mut stripe_buf[ry * thumb_row_bytes..(ry + 1) * thumb_row_bytes];
                for (acc, &(thumb_x, sx0, sx1_clamped)) in row_acc.iter().zip(active_cols.iter()) {
                    let inv_count = 1.0 / (y_count * (sx1_clamped - sx0)) as f32;
                    let averaged = [
                        acc[0] * inv_count,
                        acc[1] * inv_count,
                        acc[2] * inv_count,
                        acc[3] * inv_count,
                    ];
                    let bytes = linear_premul_to_u8x4_u8lut(encode_table, averaged);
                    let off = thumb_x * 4;
                    dst_row[off..off + 4].copy_from_slice(&bytes);
                }
            }
        };

        self.dispatch_stripes(&stripes, src_w * src_h, render_stripe);
        self.stats.blocks_rendered = blocks.len();
        self.stats.source_pixels = src_w * src_h;
    }
}

/// 缩略图源渲染的 LOD：长边封顶 1600，与文档预览的脏区刷新共用同一档位。
///
/// 整幅缩略图与「基座 + 脏区」增量刷新必须从同一分辨率的源像素做同样的
/// 区域平均（`update_blocks_from_region`），结果才能逐字节一致。若整幅路
/// 按缩略图尺寸选 LOD 做点采样、脏区路按全分辨率平均，笔画边缘的覆盖率
/// 必然分叉。因此两条路都调用本函数选 LOD，且都不走点采样直拷。
pub fn thumb_source_lod(region: Bbox) -> u32 {
    let longest = region.w.max(region.h).max(0.0);
    let mut lod = 0u32;
    while lod < 3 && (longest / (1u32 << lod) as f64).ceil() > 1600.0 {
        lod += 1;
    }
    lod
}

/// 渲染一张缩略图（文档 / 图层 / 对象区域）。
pub fn render_thumbnail(
    renderer: &mut Renderer,
    state: &DocumentState,
    store: &dyn BlobStore,
    kind: ThumbKind,
    target: Option<Bbox>,
) -> Result<Thumb> {
    let region =
        target.unwrap_or_else(|| Bbox::new(0.0, 0.0, state.width as f64, state.height as f64));
    let lod = thumb_source_lod(region);
    let render = if lod > 0 {
        renderer.render_region_with_lod(state, store, region, lod)?
    } else {
        renderer.render_region(state, store, region)?
    };
    let mut thumb = Thumb::new(kind);
    thumb.update_full_rgba8(&render.rgba8, render.width, render.height, region);
    Ok(thumb)
}

#[cfg(test)]
#[path = "thumb_tests.rs"]
mod thumb_tests;
