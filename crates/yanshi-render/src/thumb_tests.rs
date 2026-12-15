#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tile::TileGrid;
    use serde_json::json;
    use yanshi_core::blob::MemoryBlobStore;
    use yanshi_core::{Layer, LayerType, Object, ObjectType, Transform};

    fn document_with_rect() -> DocumentState {
        let mut state = DocumentState::empty();
        state.width = 64;
        state.height = 64;
        state.background = json!({"r": 255, "g": 255, "b": 255, "a": 255});
        state.layers.insert(
            "layer_1".to_owned(),
            Layer {
                id: "layer_1".to_owned(),
                name: "l".to_owned(),
                layer_type: LayerType::Raster,
                parent_id: None,
                z_index: 0,
                blend_mode: "normal".to_owned(),
                opacity: 1.0,
                visible: true,
                locked: false,
                alpha_lock: false,
                clipping_mask: false,
                mask_id: None,
                transform: Transform::IDENTITY,
                medium: None,
                style: None,
                metadata: serde_json::Value::Null,
                blobs: Vec::new(),
                created_by: "a1".to_owned(),
                updated_by: None,
                deleted_by: None,
            },
        );
        state.objects.insert(
            "obj_1".to_owned(),
            Object {
                seq: 0,
                id: "obj_1".to_owned(),
                layer_id: "layer_1".to_owned(),
                object_type: ObjectType::Shape,
                z_index: 0,
                visible: true,
                enabled: true,
                locked: false,
                metadata: serde_json::Value::Null,
                transform: Transform::IDENTITY,
                style: None,
                versions: vec!["a1".to_owned()],
                current_version: Some("a1".to_owned()),
                created_by: "a1".to_owned(),
                deleted_by: None,
                data: json!({
                    "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 32}},
                    "color": {"r": 0, "g": 0, "b": 0, "a": 255},
                }),
                blobs: Vec::new(),
            },
        );
        state
    }

    #[test]
    fn thumb_kinds_match_the_design_table() {
        assert_eq!(ThumbKind::Doc64.size(), 64);
        assert_eq!(ThumbKind::Doc128.size(), 128);
        assert_eq!(ThumbKind::Doc256.size(), 256);
        assert_eq!(ThumbKind::Layer32.size(), 32);
        assert_eq!(ThumbKind::Layer64.size(), 64);
        assert_eq!(ThumbKind::Object16.size(), 16);
        assert_eq!(ThumbKind::Object32.size(), 32);
        assert_eq!(ThumbKind::History32.size(), 32);
        assert_eq!(ThumbKind::History64.size(), 64);
        assert_eq!(ThumbKind::Selection32.size(), 32);

        assert_eq!(ThumbKind::Doc256.category(), "doc_thumb");
        assert_eq!(ThumbKind::Layer32.category(), "layer_thumb");
        assert_eq!(ThumbKind::Object16.category(), "object_thumb");
        assert_eq!(ThumbKind::History64.category(), "history_thumb");
        assert_eq!(ThumbKind::Selection32.category(), "selection_thumb");
        assert_eq!(ThumbKind::ALL.len(), 10);
        assert_eq!(ThumbKind::Doc64.as_str(), "doc_64");
    }

    #[test]
    fn thumb_from_render_downsamples_document() {
        let state = document_with_rect();
        let store = MemoryBlobStore::new();
        let mut renderer = Renderer::new(TileGrid::new(32, 64, 64).unwrap());
        let thumb =
            render_thumbnail(&mut renderer, &state, &store, ThumbKind::Doc64, None).unwrap();
        assert_eq!(thumb.size, 64);
        assert_eq!(thumb.rgba8.len(), 64 * 64 * 4);
        let dark = thumb.pixel(4, 4).unwrap();
        assert!(dark[0] < 40, "{dark:?}");
        let light = thumb.pixel(60, 60).unwrap();
        assert!(light[0] > 200, "{light:?}");
        assert_eq!(thumb.stats.blocks_rendered, thumb.stats.blocks_total);
    }

    #[test]
    fn layer_and_object_thumbnails_use_target_region() {
        let state = document_with_rect();
        let store = MemoryBlobStore::new();
        let mut renderer = Renderer::new(TileGrid::new(32, 64, 64).unwrap());
        let layer = render_thumbnail(
            &mut renderer,
            &state,
            &store,
            ThumbKind::Layer32,
            Some(Bbox::new(0.0, 0.0, 32.0, 32.0)),
        )
        .unwrap();
        assert_eq!(layer.size, 32);
        assert!(layer.pixel(1, 1).unwrap()[0] < 40);
        assert!(layer.pixel(30, 30).unwrap()[0] < 40);

        let object = render_thumbnail(
            &mut renderer,
            &state,
            &store,
            ThumbKind::Object16,
            Some(Bbox::new(0.0, 0.0, 16.0, 16.0)),
        )
        .unwrap();
        assert_eq!(object.size, 16);
        assert!(object.pixel(8, 8).unwrap()[0] < 40);
    }

    #[test]
    fn non_square_documents_are_letterboxed() {
        let mut state = document_with_rect();
        state.width = 64;
        state.height = 32;
        let store = MemoryBlobStore::new();
        let mut renderer = Renderer::new(TileGrid::new(32, 64, 32).unwrap());
        let thumb =
            render_thumbnail(&mut renderer, &state, &store, ThumbKind::Doc64, None).unwrap();
        let content = thumb.content_box(Bbox::new(0.0, 0.0, 64.0, 32.0));
        assert_eq!((content.w, content.h), (64.0, 32.0));
        assert_eq!(content.y, 16.0, "纵向居中留白");

        assert!(thumb.pixel(32, 32).unwrap()[3] > 0, "内容区内可见");
        assert_eq!(thumb.pixel(32, 4).unwrap(), [0, 0, 0, 0], "上方留白透明");
        assert_eq!(thumb.pixel(32, 60).unwrap(), [0, 0, 0, 0], "下方留白透明");

        let blocks = thumb.dirty_blocks_for(
            &Bbox::new(0.0, 0.0, 64.0, 32.0),
            Bbox::new(0.0, 0.0, 64.0, 32.0),
        );
        assert_eq!(blocks.len(), thumb.stats.blocks_total);
    }

    #[test]
    fn incremental_blocks_match_full_update() {
        let state = document_with_rect();
        let store = MemoryBlobStore::new();
        let mut renderer = Renderer::new(TileGrid::new(32, 64, 64).unwrap());
        let full = render_thumbnail(&mut renderer, &state, &store, ThumbKind::Doc64, None).unwrap();

        let region = Bbox::new(0.0, 0.0, 64.0, 64.0);
        let render = renderer.render_region(&state, &store, region).unwrap();
        let mut buffer = Buffer::new(0, 0, render.width, render.height);
        let decode_table = crate::color::srgb_decode_table();
        for y in 0..render.height {
            for x in 0..render.width {
                if let Some(pixel) = render.pixel(x, y) {
                    buffer.set_pixel(
                        x,
                        y,
                        crate::color::u8x4_to_linear_premul_with_table(decode_table, pixel),
                    );
                }
            }
        }
        let mut incremental = Thumb::new(ThumbKind::Doc64);
        let dirty = incremental.dirty_blocks_for(&Bbox::new(0.0, 0.0, 32.0, 32.0), region);
        assert!(!dirty.is_empty());
        incremental.update_blocks(&buffer, region, &dirty);
        assert!(incremental.stats.blocks_rendered < incremental.stats.blocks_total);

        for (bx, by) in dirty {
            let bounds = incremental.block_bounds(bx, by);
            for y in (bounds.y as u32)..((bounds.y + bounds.h) as u32) {
                for x in (bounds.x as u32)..((bounds.x + bounds.w) as u32) {
                    assert_eq!(
                        incremental.pixel(x, y),
                        full.pixel(x, y),
                        "块 ({bx},{by}) 像素 ({x},{y})"
                    );
                }
            }
        }

        let mut again = Thumb::new(ThumbKind::Doc64);
        let all: BTreeSet<(u32, u32)> = (0..again.blocks_per_axis())
            .flat_map(|by| (0..again.blocks_per_axis()).map(move |bx| (bx, by)))
            .collect();
        again.update_blocks(&buffer, region, &all);
        assert_eq!(again.rgba8, full.rgba8);
    }

    #[test]
    fn dirty_blocks_cover_scaled_region() {
        let thumb = Thumb::new(ThumbKind::Doc128);
        let doc = Bbox::new(0.0, 0.0, 256.0, 256.0);
        let blocks = thumb.dirty_blocks_for(&Bbox::new(0.0, 0.0, 32.0, 32.0), doc);
        assert_eq!(blocks, [(0, 0)].into_iter().collect());
        let blocks = thumb.dirty_blocks_for(&Bbox::new(120.0, 120.0, 16.0, 16.0), doc);
        assert_eq!(
            blocks,
            [(1, 1), (1, 2), (2, 1), (2, 2)].into_iter().collect()
        );
        let all = thumb.dirty_blocks_for(&doc, doc);
        assert_eq!(all.len(), thumb.stats.blocks_total);
    }
}

#[cfg(test)]
mod uniform_source_guard {
    use super::*;

    /// **缩块护栏**（第 1391 轮，目标 (B)③ 的前置）：**均匀源 ⇒ 内容区恰好一种颜色，留边全透明**。
    #[test]
    fn uniform_source_gives_uniform_content_and_transparent_padding() {
        let (w, h) = (320u32, 240u32);
        let level = 0.4f32;
        let f = vec![level; (w * h * 4) as usize];
        let b = crate::buffer::Buffer::from_f32(0, 0, w, h, &f).expect("buffer");
        let doc = Bbox::new(0.0, 0.0, w as f64, h as f64);

        let mut thumb = Thumb::new(ThumbKind::Doc256);
        let content = thumb.content_box(doc);
        let blocks = thumb.dirty_blocks_for(&doc, doc);
        thumb.update_blocks_from_region(&b, doc, doc, &blocks);

        let mut inside: Option<[u8; 4]> = None;
        let mut inside_count = 0usize;
        let mut padding_nonzero = 0usize;
        let size = thumb.size as usize;
        for y in 0..size {
            for x in 0..size {
                let px = [
                    thumb.rgba8[(y * size + x) * 4],
                    thumb.rgba8[(y * size + x) * 4 + 1],
                    thumb.rgba8[(y * size + x) * 4 + 2],
                    thumb.rgba8[(y * size + x) * 4 + 3],
                ];
                let in_content = (x as f64) >= content.x
                    && (x as f64) < content.x + content.w
                    && (y as f64) >= content.y
                    && (y as f64) < content.y + content.h;
                if in_content {
                    inside_count += 1;
                    match inside {
                        None => inside = Some(px),
                        Some(first) => assert_eq!(
                            px, first,
                            "均匀源的内容区不一致：({x},{y}) = {px:?}，首个 = {first:?} \
                             ⇒ 缩块把均匀输入变成了不均匀输出"
                        ),
                    }
                } else if px != [0, 0, 0, 0] {
                    padding_nonzero += 1;
                }
            }
        }
        let first = inside.expect("内容区必须至少有一个像素（否则判据无法成立）");
        assert_eq!(
            padding_nonzero, 0,
            "留边区有 {padding_nonzero} 个像素不是全透明"
        );
        assert_ne!(
            first[3], 0,
            "内容区 alpha 为 0 ⇒ 内容没被写入（首像素 {first:?}）"
        );
        assert!(
            inside_count > 0 && inside_count < size * size,
            "内容区必须严格小于整张图（否则留边规则无从检查）"
        );
    }
}
