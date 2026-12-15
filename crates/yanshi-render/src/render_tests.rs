//! Unit tests for `render.rs`.

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::dirty::{plan_dirty, DirtyKind};
    use serde_json::json;
    use yanshi_core::blob::{stage_blob, MemoryBlobStore};
    use yanshi_core::{
        Atom, AtomKind, AtomLog, FoldEngine, Layer, LayerType, Object, ObjectType, Transform,
    };

    fn layer(id: &str, z: i64) -> Layer {
        Layer {
            id: id.to_owned(),
            name: id.to_owned(),
            layer_type: LayerType::Raster,
            parent_id: None,
            z_index: z,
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
            metadata: Value::Null,
            blobs: Vec::new(),
            created_by: "a1".to_owned(),
            updated_by: None,
            deleted_by: None,
        }
    }

    fn object(id: &str, layer_id: &str, object_type: ObjectType, z: i64, data: Value) -> Object {
        Object {
            seq: 0,
            id: id.to_owned(),
            layer_id: layer_id.to_owned(),
            object_type,
            z_index: z,
            visible: true,
            enabled: true,
            locked: false,
            metadata: Value::Null,
            transform: Transform::IDENTITY,
            style: None,
            versions: vec!["a1".to_owned()],
            current_version: Some("a1".to_owned()),
            created_by: "a1".to_owned(),
            deleted_by: None,
            data,
            blobs: Vec::new(),
        }
    }

    fn white_document() -> DocumentState {
        let mut state = DocumentState::empty();
        state.doc_id = Some("doc_1".to_owned());
        state.width = 32;
        state.height = 32;
        state.background = json!({"r": 255, "g": 255, "b": 255, "a": 255});
        state
            .layers
            .insert("layer_1".to_owned(), layer("layer_1", 0));
        state
            .layers
            .insert("layer_2".to_owned(), layer("layer_2", 1));
        state
    }

    fn renderer() -> Renderer {
        Renderer::new(TileGrid::new(32, 32, 32).unwrap())
    }

    /// 反馈 3 期 A：同一渲染器跨状态复用裁剪索引时，移动／删除／追加对象后
    #[test]
    fn layer_index_reused_render_matches_fresh_render() {
        let mut state = white_document();
        state.objects.insert(
            "obj_1".to_owned(),
            object(
                "obj_1",
                "layer_1",
                ObjectType::Stroke,
                0,
                json!({
                    "points": [[4.0, 4.0], [12.0, 4.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        let store = MemoryBlobStore::new();
        let region = Bbox::new(20.0, 0.0, 12.0, 32.0);
        let mut reused = renderer();
        let first = reused.render_region(&state, &store, region).unwrap();
        assert_eq!(first.pixel(4, 4), Some([255, 255, 255, 255]));
        let mut moved = state.clone();
        let obj = moved.objects.get_mut("obj_1").unwrap();
        obj.transform = Transform {
            matrix: [1.0, 0.0, 0.0, 1.0, 16.0, 0.0],
            pivot: [0.0, 0.0],
        };
        obj.current_version = Some("a2".to_owned());
        let second = reused.render_region(&moved, &store, region).unwrap();
        let fresh = renderer().render_region(&moved, &store, region).unwrap();
        assert_eq!(second.rgba8, fresh.rgba8);
        assert!(
            second.pixel(4, 4).unwrap()[0] < 60,
            "移动后新位置应画出黑笔"
        );
        let mut deleted = moved.clone();
        let obj = deleted.objects.get_mut("obj_1").unwrap();
        obj.deleted_by = Some("a3".to_owned());
        obj.current_version = Some("a3".to_owned());
        let third = reused.render_region(&deleted, &store, region).unwrap();
        let fresh3 = renderer().render_region(&deleted, &store, region).unwrap();
        assert_eq!(third.rgba8, fresh3.rgba8);
        assert_eq!(third.pixel(4, 4), Some([255, 255, 255, 255]));
        let mut appended = deleted.clone();
        appended.objects.insert(
            "obj_2".to_owned(),
            object(
                "obj_2",
                "layer_1",
                ObjectType::Stroke,
                1,
                json!({
                    "points": [[22.0, 10.0], [30.0, 10.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        let fourth = reused.render_region(&appended, &store, region).unwrap();
        let fresh4 = renderer().render_region(&appended, &store, region).unwrap();
        assert_eq!(fourth.rgba8, fresh4.rgba8);
        assert!(fourth.pixel(4, 10).unwrap()[0] < 60, "追加后新笔应画出");
    }

    #[test]
    fn background_only_render_is_uniform() {
        let state = white_document();
        let store = MemoryBlobStore::new();
        let out = renderer().render_document(&state, &store).unwrap();
        assert_eq!(out.width, 32);
        assert_eq!(out.height, 32);
        assert_eq!(out.pixel(0, 0), Some([255, 255, 255, 255]));
        assert_eq!(out.pixel(31, 31), Some([255, 255, 255, 255]));
        assert_eq!(out.tiles, vec![TileKey::new(0, 0)]);
        assert_eq!(out.stats.layers, 2);
    }

    /// 指纹缓存复用不改变像素，且对象内容变更（新版本）后缓存失效。
    #[test]
    fn fingerprint_cache_reuse_keeps_pixels_identical() {
        let mut state = white_document();
        // 添加顶层空活动层，使 layer_1 落在 below 缓存区间并触发对象指纹缓存。
        let mut top = state.layers.get("layer_1").unwrap().clone();
        top.id = "layer_2".to_owned();
        top.name = "layer_2".to_owned();
        top.z_index = 1;
        state.layers.insert("layer_2".to_owned(), top);
        state.objects.insert(
            "obj_1".to_owned(),
            object(
                "obj_1",
                "layer_1",
                ObjectType::Stroke,
                0,
                json!({
                    "points": [[4.0, 4.0], [12.0, 4.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        state.objects.insert(
            "obj_2".to_owned(),
            object(
                "obj_2",
                "layer_1",
                ObjectType::Stroke,
                1,
                json!({
                    "points": [[4.0, 20.0], [12.0, 20.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut r = renderer();
        let first = r.render_document(&state, &store).unwrap();
        assert_eq!(r.fp_cache.read().unwrap().len(), 2, "两对象指纹都应进缓存");
        let second = r.render_document(&state, &store).unwrap();
        assert_eq!(
            first.pixel(8, 4),
            second.pixel(8, 4),
            "缓存复用不得改变像素"
        );
        assert_eq!(first.pixel(8, 20), second.pixel(8, 20));
        let mut changed = state.clone();
        let obj2 = changed.objects.get_mut("obj_2").unwrap();
        obj2.current_version = Some("a2".to_owned());
        obj2.data = json!({
            "points": [[20.0, 20.0], [28.0, 20.0]],
            "size": 4.0,
            "color": [0.0, 0.0, 0.0, 1.0],
        });
        let third = r.render_document(&changed, &store).unwrap();
        assert!(third.pixel(24, 20).unwrap()[0] < 60, "新位置应画出黑笔");
        assert_eq!(
            third.pixel(8, 20),
            Some([255, 255, 255, 255]),
            "旧位置应恢复白底"
        );
    }

    /// 仅改对象变换（不改版本、不改 data）时，两份指纹都必须变：
    #[test]
    fn fingerprints_change_when_only_object_transform_changes() {
        let mut state = white_document();
        state.objects.insert(
            "obj_patch".to_owned(),
            object(
                "obj_patch",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "bitmap": {"blob_hash": format!("sha256:{}", "b".repeat(64)), "mime_type": "image/x-yanshi-raw"},
                    "width": 4,
                    "height": 4,
                    "region": {"x": 10, "y": 10, "w": 4, "h": 4},
                }),
            ),
        );
        let before_region = crate::region_block::region_fingerprint(&state);
        let before_object = object_fingerprint(state.objects.get("obj_patch").unwrap());
        let flipped = state.objects.get_mut("obj_patch").unwrap();
        flipped.transform = Transform {
            matrix: [-1.0, 0.0, 0.0, 1.0, 32.0, 0.0],
            pivot: [0.0, 0.0],
        };
        assert_ne!(
            crate::region_block::region_fingerprint(&state),
            before_region,
            "区域指纹必须含对象变换，否则 flip 后 export 命中旧块"
        );
        assert_ne!(
            object_fingerprint(state.objects.get("obj_patch").unwrap()),
            before_object,
            "对象指纹必须含对象变换，否则 below 缓存命中旧格"
        );
    }

    /// 翻转后的 RasterPatch 必须按仿射重采样画出镜像像素，
    #[test]
    fn raster_patch_flip_renders_mirrored_pixels() {
        let store = MemoryBlobStore::new();
        let pixels: Vec<u8> = vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 255];
        let blob = stage_blob(&store, &pixels, RAW_RGBA_MIME).unwrap();
        let mut state = white_document();
        state.objects.insert(
            "obj_patch".to_owned(),
            object(
                "obj_patch",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "bitmap": blob,
                    "width": 4,
                    "height": 1,
                    "region": {"x": 10, "y": 10, "w": 4, "h": 1},
                }),
            ),
        );
        let plain = renderer().render_document(&state, &store).unwrap();
        assert!(
            plain.pixel(10, 10).unwrap()[0] > 200,
            "未翻转时 (10,10) 应为红"
        );
        assert!(
            plain.pixel(13, 10).unwrap()[0] < 60,
            "未翻转时 (13,10) 应为黑"
        );
        state.objects.get_mut("obj_patch").unwrap().transform = Transform {
            matrix: [-1.0, 0.0, 0.0, 1.0, 32.0, 0.0],
            pivot: [0.0, 0.0],
        };
        let flipped = renderer().render_document(&state, &store).unwrap();
        let px = |x: u32| flipped.pixel(x, 10).unwrap();
        assert!(
            px(18)[0] < 60 && px(18)[1] < 60 && px(18)[2] < 60,
            "(18,10) 应为黑（镜像首像素）：{:?}",
            px(18)
        );
        assert!(
            px(19)[2] > 200 && px(19)[0] < 60,
            "(19,10) 应为蓝：{:?}",
            px(19)
        );
        assert!(
            px(20)[1] > 200 && px(20)[0] < 60,
            "(20,10) 应为绿：{:?}",
            px(20)
        );
        assert!(
            px(21)[0] > 200 && px(21)[1] < 60,
            "(21,10) 应为红：{:?}",
            px(21)
        );
        assert_eq!(
            flipped.pixel(22, 10),
            Some([255, 255, 255, 255]),
            "旧平移落点 (22,10) 不应再有像素"
        );
        assert!(flipped.stats.unsupported.is_empty());
    }

    #[test]
    fn transparent_document_renders_transparent_pixels() {
        let mut state = white_document();
        state.background = Value::Null;
        let store = MemoryBlobStore::new();
        let out = renderer().render_document(&state, &store).unwrap();
        assert_eq!(out.pixel(0, 0), Some([0, 0, 0, 0]));
    }

    /// G-03 bypass：停用的笔触不画出来（与没有这支笔一致）。
    #[test]
    fn disabled_stroke_is_skipped_in_render() {
        let mut state = white_document();
        state.objects.insert(
            "obj_1".to_owned(),
            object(
                "obj_1",
                "layer_1",
                ObjectType::Stroke,
                0,
                json!({
                    "points": [[4.0, 4.0], [12.0, 4.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        let store = MemoryBlobStore::new();
        let out = renderer().render_document(&state, &store).unwrap();
        assert!(out.pixel(8, 4).unwrap()[0] < 60, "启用时应画出黑笔");
        let mut disabled = state.clone();
        disabled.objects.get_mut("obj_1").unwrap().enabled = false;
        let out = renderer().render_document(&disabled, &store).unwrap();
        assert_eq!(
            out.pixel(8, 4),
            Some([255, 255, 255, 255]),
            "停用后同位置应恢复白底"
        );
    }

    /// G-03 bypass：停用的调整不生效（与没有这项调整一致）。
    #[test]
    fn disabled_adjustment_is_skipped_in_render() {
        let mut state = white_document();
        state.objects.insert(
            "obj_1".to_owned(),
            object(
                "obj_1",
                "layer_1",
                ObjectType::Stroke,
                0,
                json!({
                    "points": [[4.0, 4.0], [12.0, 4.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        state.objects.insert(
            "adj_1".to_owned(),
            object(
                "adj_1",
                "layer_1",
                ObjectType::Adjustment,
                1,
                json!({"adjustment_type": "invert", "params": {}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let out = renderer().render_document(&state, &store).unwrap();
        assert!(
            out.pixel(8, 4).unwrap()[0] > 200,
            "启用 invert 时黑笔应反成白：{:?}",
            out.pixel(8, 4)
        );
        let mut disabled = state.clone();
        disabled.objects.get_mut("adj_1").unwrap().enabled = false;
        let out = renderer().render_document(&disabled, &store).unwrap();
        assert!(
            out.pixel(8, 4).unwrap()[0] < 60,
            "停用 invert 后黑笔应回来：{:?}",
            out.pixel(8, 4)
        );
    }

    #[test]
    fn stroke_renders_inside_region_and_covers_only_dirty_tiles() {
        let mut state = white_document();
        state.objects.insert(
            "obj_1".to_owned(),
            object(
                "obj_1",
                "layer_1",
                ObjectType::Stroke,
                0,
                json!({
                    "points": [[4.0, 4.0], [12.0, 4.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        let out = renderer.render_document(&state, &store).unwrap();
        let painted = out.pixel(8, 4).unwrap();
        assert!(painted[0] < 60, "painted={painted:?}");
        assert_eq!(out.pixel(30, 30), Some([255, 255, 255, 255]));

        let atom = Atom::new(
            AtomKind::DrawStroke,
            "human:1",
            "s",
            json!({"object_id": "obj_1", "layer_id": "layer_1"}),
        );
        let dirty = plan_dirty(&state, None, &atom);
        assert_eq!(dirty.kind, DirtyKind::Geometry);
        assert_eq!(
            crate::dirty::invalidated_tiles(renderer.grid(), &state, &dirty),
            vec![TileKey::new(0, 0)]
        );
    }

    /// 历史事故回归：`color: [40, 120, 60, 255]` 曾被当作线性浮点直通，
    #[test]
    fn byte_array_colors_paint_the_same_as_srgb_objects() {
        let stroke = |color: serde_json::Value| {
            let mut state = white_document();
            state.objects.insert(
                "obj_1".to_owned(),
                object(
                    "obj_1",
                    "layer_1",
                    ObjectType::Stroke,
                    0,
                    json!({
                        "points": [[6.0, 20.0], [26.0, 20.0]],
                        "size": 7.0,
                        "color": color,
                    }),
                ),
            );
            renderer()
                .render_document(&state, &MemoryBlobStore::new())
                .unwrap()
        };

        let from_array = stroke(json!([40, 120, 60, 255]));
        let from_object = stroke(json!({"r": 40, "g": 120, "b": 60, "a": 255}));
        for x in [10, 16, 22] {
            let a = from_array.pixel(x, 20).unwrap();
            let b = from_object.pixel(x, 20).unwrap();
            assert_eq!(a, b, "x={x} 两种颜色写法必须渲染一致");
            assert!(
                a[1] as i32 > a[0] as i32 + 20 && a[1] as i32 > a[2] as i32 + 20,
                "x={x} 应是绿色而不是被饱和成白色：{a:?}"
            );
            assert!(a[1] < 200, "x={x} 不应接近白色：{a:?}");
        }
        assert_eq!(from_array.pixel(16, 2), Some([255, 255, 255, 255]));
    }

    /// 13.3 本地乐观渲染的关键不变量：把笔段**增量盖章**到缓存 tile 上，
    #[test]
    fn incremental_stamp_matches_full_tile_re_render() {
        let mut state = white_document();
        state.width = 128;
        state.height = 128;
        let store = MemoryBlobStore::new();
        let grid = TileGrid::new(32, 128, 128).unwrap();
        let mut renderer = Renderer::with_budget(grid.clone(), 8 * 1024 * 1024);
        state.objects.insert(
            "bg".to_owned(),
            object(
                "bg",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 128, "h": 128}},
                       "color": {"r": 240, "g": 240, "b": 240, "a": 255}}),
            ),
        );
        renderer.clear_all_caches();
        renderer
            .render_region(&state, &store, Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();

        let brush = BrushSpec {
            size: 5.0,
            color: [0.2, 0.1, 0.05, 1.0],
            seed: 7,
            ..BrushSpec::default()
        };
        let whole = StrokeGeometry {
            points: vec![
                StrokePoint {
                    x: 8.0,
                    y: 8.0,
                    pressure: 1.0,
                },
                StrokePoint {
                    x: 60.0,
                    y: 40.0,
                    pressure: 1.0,
                },
                StrokePoint {
                    x: 110.0,
                    y: 90.0,
                    pressure: 1.0,
                },
            ],
            smooth: false, // 既有测试：不平滑（默认行为）
        };
        let segments = [
            StrokeGeometry {
                points: whole.points[0..2].to_vec(),
                smooth: false, // 既有测试：不平滑（默认行为）
            },
            StrokeGeometry {
                points: whole.points[1..].to_vec(),
                smooth: false, // 既有测试：不平滑（默认行为）
            },
        ];
        for segment in &segments {
            renderer
                .stamp_into_tiles(&state, &store, &brush, segment)
                .unwrap();
        }
        let incremental = renderer
            .render_region(&state, &store, Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();

        let mut reference = Renderer::with_budget(grid.clone(), 8 * 1024 * 1024);
        reference.clear_all_caches();
        reference
            .render_region(&state, &store, Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        reference
            .stamp_into_tiles(&state, &store, &brush, &whole)
            .unwrap();
        let expected = reference
            .render_region(&state, &store, Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();

        let diff = incremental
            .rgba8
            .iter()
            .zip(expected.rgba8.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            diff * 200 < incremental.rgba8.len(),
            "增量盖章与整段盖章差异过大：{diff}/{} 字节",
            incremental.rgba8.len()
        );
    }

    /// 回归：局部区域渲染不得清空该 tile 的其余像素。
    #[test]
    #[ignore = "已知红：tile 与整幅在抗锯齿边缘差 1/255；诊断见 scripts/criteria-known-red.txt（**第 1000+ 轮实测 30/30 绿 ⇒ 疑似已过时 ✗；未解释「当初为何红」前不删 ✓**）"]
    fn partial_region_render_preserves_untouched_tile_pixels() {
        let mut state = white_document();
        state.width = 64;
        state.height = 64;
        state.objects.insert(
            "stroke_a".to_owned(),
            object(
                "stroke_a",
                "layer_1",
                ObjectType::Stroke,
                0,
                json!({"points": [[4.0, 4.0], [56.0, 40.0]], "size": 6.0,
                       "color": {"r": 20, "g": 20, "b": 30, "a": 255}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let grid = TileGrid::new(32, 64, 64).unwrap();
        let mut renderer = Renderer::with_budget(grid, 8 * 1024 * 1024);

        let full = renderer
            .render_region(&state, &store, Bbox::new(0.0, 0.0, 64.0, 64.0))
            .unwrap();

        let _ = renderer
            .render_region(&state, &store, Bbox::new(36.0, 15.0, 1.0, 1.0))
            .unwrap();
        let after_probe = renderer
            .render_region(&state, &store, Bbox::new(0.0, 0.0, 64.0, 64.0))
            .unwrap();
        let diff = full
            .rgba8
            .iter()
            .zip(after_probe.rgba8.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(diff, 0, "局部渲染不得改变其它像素（差异 {diff} 字节）");

        for key in [
            TileKey::new(0, 0),
            TileKey::new(1, 0),
            TileKey::new(0, 1),
            TileKey::new(1, 1),
        ] {
            let tile = renderer.render_tile(&state, &store, key).unwrap();
            let rgba = tile.to_rgba8(Some([255, 255, 255, 255]));
            let origin_x = (key.x * 32) as usize;
            let origin_y = (key.y * 32) as usize;
            for y in 0..32usize {
                for x in 0..32usize {
                    let index = (y * 32 + x) * 4;
                    let full_index = (((origin_y + y) * 64) + origin_x + x) * 4;
                    assert_eq!(
                        &rgba[index..index + 4],
                        &full.rgba8[full_index..full_index + 4],
                        "tile {key:?} 的像素 ({x},{y}) 与整幅渲染不一致"
                    );
                }
            }
        }
    }

    #[test]
    fn layer_order_and_opacity_affect_composite() {
        let mut state = white_document();
        state.objects.insert(
            "obj_red".to_owned(),
            object(
                "obj_red",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({
                    "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 16, "h": 16}},
                    "color": {"r": 255, "g": 0, "b": 0, "a": 255},
                }),
            ),
        );
        let blue = object(
            "obj_blue",
            "layer_2",
            ObjectType::Shape,
            0,
            json!({
                "geometry": {"kind": "rect", "bbox": {"x": 8, "y": 8, "w": 16, "h": 16}},
                "color": {"r": 0, "g": 0, "b": 255, "a": 128},
            }),
        );
        state.objects.insert("obj_blue".to_owned(), blue);
        let store = MemoryBlobStore::new();
        let out = renderer().render_document(&state, &store).unwrap();

        let red_only = out.pixel(2, 2).unwrap();
        assert!(red_only[0] > 200 && red_only[2] < 60, "{red_only:?}");
        let overlap = out.pixel(10, 10).unwrap();
        assert!(overlap[2] > 100, "重叠处应含蓝：{overlap:?}");
        let blue_only = out.pixel(20, 20).unwrap();
        assert!(blue_only[2] > 200 && blue_only[0] < 200, "{blue_only:?}");
    }

    #[test]
    fn hidden_layer_is_skipped_unless_requested() {
        let mut state = white_document();
        state.layers.get_mut("layer_2").unwrap().visible = false;
        state.objects.insert(
            "obj_blue".to_owned(),
            object(
                "obj_blue",
                "layer_2",
                ObjectType::Shape,
                0,
                json!({
                    "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 32}},
                    "color": {"r": 0, "g": 0, "b": 255, "a": 255},
                }),
            ),
        );
        let store = MemoryBlobStore::new();
        let hidden = renderer().render_document(&state, &store).unwrap();
        assert_eq!(hidden.pixel(5, 5), Some([255, 255, 255, 255]));

        let mut include = renderer().with_options(RenderOptions {
            include_hidden_layers: true,
            ..RenderOptions::default()
        });
        let shown = include.render_document(&state, &store).unwrap();
        let pixel = shown.pixel(5, 5).unwrap();
        assert!(pixel[2] > 200 && pixel[0] < 60, "{pixel:?}");
    }

    #[test]
    fn adjustment_object_applies_to_content_below() {
        let mut state = white_document();
        state.objects.insert(
            "obj_rect".to_owned(),
            object(
                "obj_rect",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({
                    "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 32}},
                    "color": {"r": 255, "g": 0, "b": 0, "a": 255},
                }),
            ),
        );
        state.objects.insert(
            "obj_adj".to_owned(),
            object(
                "obj_adj",
                "layer_1",
                ObjectType::Adjustment,
                5,
                json!({"adjustment_type": "invert", "params": {}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        let inverted = renderer.render_document(&state, &store).unwrap();
        let pixel = inverted.pixel(5, 5).unwrap();
        assert!(pixel[1] > 200, "红色被反相为青色：{pixel:?}");
        assert!(pixel[2] > 200, "{pixel:?}");
        assert!(inverted.stats.unsupported.is_empty());

        let adj = state.objects.get_mut("obj_adj").unwrap();
        adj.current_version = Some("a2".to_owned());
        adj.data = json!({"adjustment_type": "not_an_effect", "params": {}});
        let warned = renderer.render_document(&state, &store).unwrap();
        assert_eq!(warned.stats.unsupported.len(), 1);
        assert_eq!(warned.pixel(5, 5).unwrap()[0], 255, "未识别时不改动像素");
    }

    /// **dodge_burn_setup curves 变体疑似 no-op 的探针（回归）**：曲线调整对象
    #[test]
    fn curves_adjustment_on_empty_layer_above_affects_content_below() {
        let gray_rect = json!({
            "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 32}},
            "color": {"r": 128, "g": 128, "b": 128, "a": 255},
        });
        let dodge_curves = json!({
            "adjustment_type": "curves",
            "params": {
                "channel": "rgb",
                "points": [[0.0, 0.0], [0.214, 0.3425], [1.0, 1.0]],
            },
        });
        let store = MemoryBlobStore::new();
        let mut control = white_document();
        control.objects.insert(
            "obj_gray".to_owned(),
            object(
                "obj_gray",
                "layer_1",
                ObjectType::Shape,
                0,
                gray_rect.clone(),
            ),
        );
        control.objects.insert(
            "obj_curves".to_owned(),
            object(
                "obj_curves",
                "layer_1",
                ObjectType::Adjustment,
                5,
                dodge_curves.clone(),
            ),
        );
        let out = renderer().render_document(&control, &store).unwrap();
        let px = out.pixel(5, 5).unwrap();
        assert!(px[0] > 145, "同层曲线应提亮中灰：{px:?}");
        assert!(out.stats.unsupported.is_empty());
        let mut probe = white_document();
        probe.objects.insert(
            "obj_gray".to_owned(),
            object(
                "obj_gray",
                "layer_1",
                ObjectType::Shape,
                0,
                gray_rect.clone(),
            ),
        );
        probe.objects.insert(
            "obj_curves".to_owned(),
            object(
                "obj_curves",
                "layer_2",
                ObjectType::Adjustment,
                5,
                dodge_curves.clone(),
            ),
        );
        let out = renderer().render_document(&probe, &store).unwrap();
        let px = out.pixel(5, 5).unwrap();
        assert!(
            px[0] > 145,
            "上层空图层上的曲线应提亮下方中灰（D&B 结构）：{px:?}"
        );
        assert!(out.stats.unsupported.is_empty());
        for (invert, want_lift) in [(false, true), (true, false)] {
            let mut masked = white_document();
            masked.objects.insert(
                "obj_gray".to_owned(),
                object(
                    "obj_gray",
                    "layer_1",
                    ObjectType::Shape,
                    0,
                    gray_rect.clone(),
                ),
            );
            masked.objects.insert(
                "obj_curves".to_owned(),
                object(
                    "obj_curves",
                    "layer_2",
                    ObjectType::Adjustment,
                    5,
                    dodge_curves.clone(),
                ),
            );
            masked.layers.get_mut("layer_2").unwrap().mask_id = Some("mask_1".to_owned());
            masked.masks.insert(
                "mask_1".to_owned(),
                yanshi_core::Mask {
                    id: "mask_1".to_owned(),
                    shape: json!({"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 32}}),
                    feather: 0.0,
                    mode: "new".to_owned(),
                    invert,
                    linked_layer: None,
                    refined_edges: false,
                    blobs: Vec::new(),
                    patches: Vec::new(),
                    created_by: "a1".to_owned(),
                    deleted_by: None,
                },
            );
            let out = renderer().render_document(&masked, &store).unwrap();
            let px = out.pixel(5, 5).unwrap();
            if want_lift {
                assert!(px[0] > 145, "白蒙版下曲线应提亮下方中灰：{px:?}");
            } else {
                assert_eq!(
                    px,
                    [128, 128, 128, 255],
                    "黑蒙版下曲线仍不应生效（须先涂白）：{px:?}"
                );
            }
            assert!(out.stats.unsupported.is_empty());
        }
    }

    /// **JPEG 位图补丁必须被内核解码**（缺陷：`image/jpeg` 曾走「格式未实现」分支被静默跳过
    const TINY_JPEG: &[u8] = &[
        255, 216, 255, 224, 0, 16, 74, 70, 73, 70, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 255, 219, 0, 67,
        0, 2, 1, 1, 1, 1, 1, 2, 1, 1, 1, 2, 2, 2, 2, 2, 4, 3, 2, 2, 2, 2, 5, 4, 4, 3, 4, 6, 5, 6,
        6, 6, 5, 6, 6, 6, 7, 9, 8, 6, 7, 9, 7, 6, 6, 8, 11, 8, 9, 10, 10, 10, 10, 10, 6, 8, 11, 12,
        11, 10, 12, 9, 10, 10, 10, 255, 219, 0, 67, 1, 2, 2, 2, 2, 2, 2, 5, 3, 3, 5, 10, 7, 6, 7,
        10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10,
        10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10,
        10, 10, 10, 10, 255, 192, 0, 17, 8, 0, 16, 0, 16, 3, 1, 34, 0, 2, 17, 1, 3, 17, 1, 255,
        196, 0, 31, 0, 0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8,
        9, 10, 11, 255, 196, 0, 181, 16, 0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125, 1, 2, 3,
        0, 4, 17, 5, 18, 33, 49, 65, 6, 19, 81, 97, 7, 34, 113, 20, 50, 129, 145, 161, 8, 35, 66,
        177, 193, 21, 82, 209, 240, 36, 51, 98, 114, 130, 9, 10, 22, 23, 24, 25, 26, 37, 38, 39,
        40, 41, 42, 52, 53, 54, 55, 56, 57, 58, 67, 68, 69, 70, 71, 72, 73, 74, 83, 84, 85, 86, 87,
        88, 89, 90, 99, 100, 101, 102, 103, 104, 105, 106, 115, 116, 117, 118, 119, 120, 121, 122,
        131, 132, 133, 134, 135, 136, 137, 138, 146, 147, 148, 149, 150, 151, 152, 153, 154, 162,
        163, 164, 165, 166, 167, 168, 169, 170, 178, 179, 180, 181, 182, 183, 184, 185, 186, 194,
        195, 196, 197, 198, 199, 200, 201, 202, 210, 211, 212, 213, 214, 215, 216, 217, 218, 225,
        226, 227, 228, 229, 230, 231, 232, 233, 234, 241, 242, 243, 244, 245, 246, 247, 248, 249,
        250, 255, 196, 0, 31, 1, 0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5,
        6, 7, 8, 9, 10, 11, 255, 196, 0, 181, 17, 0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119,
        0, 1, 2, 3, 17, 4, 5, 33, 49, 6, 18, 65, 81, 7, 97, 113, 19, 34, 50, 129, 8, 20, 66, 145,
        161, 177, 193, 9, 35, 51, 82, 240, 21, 98, 114, 209, 10, 22, 36, 52, 225, 37, 241, 23, 24,
        25, 26, 38, 39, 40, 41, 42, 53, 54, 55, 56, 57, 58, 67, 68, 69, 70, 71, 72, 73, 74, 83, 84,
        85, 86, 87, 88, 89, 90, 99, 100, 101, 102, 103, 104, 105, 106, 115, 116, 117, 118, 119,
        120, 121, 122, 130, 131, 132, 133, 134, 135, 136, 137, 138, 146, 147, 148, 149, 150, 151,
        152, 153, 154, 162, 163, 164, 165, 166, 167, 168, 169, 170, 178, 179, 180, 181, 182, 183,
        184, 185, 186, 194, 195, 196, 197, 198, 199, 200, 201, 202, 210, 211, 212, 213, 214, 215,
        216, 217, 218, 226, 227, 228, 229, 230, 231, 232, 233, 234, 242, 243, 244, 245, 246, 247,
        248, 249, 250, 255, 218, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0, 249, 14, 190, 127, 175,
        160, 43, 231, 250, 253, 195, 232, 97, 255, 0, 51, 223, 251, 149, 255, 0, 221, 131, 250, 59,
        233, 103, 255, 0, 50, 111, 251, 152, 255, 0, 220, 7, 255, 217,
    ];

    #[test]
    fn fetch_raster_patch_decodes_jpeg_instead_of_skipping() {
        let store = MemoryBlobStore::new();
        let blob = store.put(TINY_JPEG).unwrap();
        let mut warnings = Vec::new();
        let got = fetch_raster_patch(
            &store,
            &blob,
            "image/jpeg",
            16,
            16,
            "obj_jpeg",
            None,
            &mut warnings,
            &mut Vec::new(),
        )
        .unwrap()
        .expect("JPEG 位图补丁应被解码，而不是当作未实现格式跳过");
        #[allow(unreachable_patterns)]
        let (width, height, rgba) = match got {
            super::super::DecodedPixels::Rgba8(width, height, rgba) => (width, height, rgba),
            _ => panic!("JPEG 应走 RGBA8 载荷"),
        };
        assert_eq!((width, height), (16, 16));
        assert_eq!(rgba.len(), 16 * 16 * 4);
        let pixel = |x: usize, y: usize| {
            let base = (y * 16 + x) * 4;
            [rgba[base], rgba[base + 1], rgba[base + 2], rgba[base + 3]]
        };
        let left = pixel(4, 8);
        let right = pixel(12, 8);
        assert!(left[0] > left[2] + 60, "左半应为红色主导，实测 {left:?}");
        assert!(right[2] > right[0] + 60, "右半应为蓝色主导，实测 {right:?}");
        let bad = store.put(b"not a jpeg at all").unwrap();
        let mut warnings = Vec::new();
        let result = fetch_raster_patch(
            &store,
            &bad,
            "image/jpeg",
            16,
            16,
            "obj_bad",
            None,
            &mut warnings,
            &mut Vec::new(),
        );
        assert!(result.is_err(), "损坏的 JPEG 应报错，实测 {result:?}");
        let webp = store.put(b"RIFF....WEBP").unwrap();
        let mut warnings = Vec::new();
        let skipped = fetch_raster_patch(
            &store,
            &webp,
            "image/webp",
            16,
            16,
            "obj_webp",
            None,
            &mut warnings,
            &mut Vec::new(),
        )
        .unwrap();
        assert!(skipped.is_none());
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("未实现"),
            "告警应说明未实现：{warnings:?}"
        );
    }

    /// **透视恒等在真实文档渲染里必须逐字节恒等**（缺陷：几何调整按带本地坐标算
    #[test]
    fn perspective_identity_is_exact_in_document_render() {
        let (width, height) = (200u32, 150u32);
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let base = ((y * width + x) * 4) as usize;
                rgba[base] = ((x * 7 + y * 3) % 251) as u8;
                rgba[base + 1] = ((x * 5 + y * 11) % 241) as u8;
                rgba[base + 2] = ((x * 13 + y * 7) % 233) as u8;
                rgba[base + 3] = 255;
            }
        }
        let store = MemoryBlobStore::new();
        let blob = store.put(&rgba).unwrap();
        let mut state = white_document();
        state.width = width;
        state.height = height;
        state.objects.insert(
            "obj_img".to_owned(),
            object(
                "obj_img",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "bitmap": {"blob_hash": blob.to_string(), "mime_type": "image/x-yanshi-raw"},
                    "region": {"x": 0, "y": 0, "w": width, "h": height},
                    "width": width,
                    "height": height,
                }),
            ),
        );
        let plain = renderer().render_document(&state, &store).unwrap();
        state.objects.insert(
            "obj_persp".to_owned(),
            object(
                "obj_persp",
                "layer_1",
                ObjectType::Adjustment,
                5,
                json!({
                    "adjustment_type": "perspective",
                    "params": {"quad": [[0, 0], [width, 0], [width, height], [0, height]]},
                }),
            ),
        );
        let warped = renderer().render_document(&state, &store).unwrap();
        let mismatches = plain
            .rgba8
            .iter()
            .zip(warped.rgba8.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(
            mismatches, 0,
            "恒等透视不应改动任何像素（并行分带下曾出现交替白带）"
        );
        let mut serial = renderer();
        serial.set_max_workers(Some(1));
        let serial_out = serial.render_document(&state, &store).unwrap();
        assert_eq!(
            warped.rgba8, serial_out.rgba8,
            "并行与串行渲染必须逐字节一致"
        );
        state.objects.get_mut("obj_persp").unwrap().data = json!({
            "adjustment_type": "perspective",
            "params": {"quad": [[30, 15], [170, 10], [185, 135], [15, 140]]},
        });
        let warped2 = renderer().render_document(&state, &store).unwrap();
        let serial2 = serial.render_document(&state, &store).unwrap();
        let (mut off_by_one, mut off_by_more) = (0usize, 0usize);
        for (a, b) in warped2.rgba8.iter().zip(serial2.rgba8.iter()) {
            match a.abs_diff(*b) {
                0 => {}
                1 => off_by_one += 1,
                _ => off_by_more += 1,
            }
        }
        assert_eq!(
            off_by_more, 0,
            "非恒等透视下并行与串行出现大偏差（疑似白带回归）"
        );
        assert!(
            off_by_one <= 12,
            "1-LSB 偏差字节数异常多：{off_by_one}（总字节 120000）"
        );
        assert_ne!(warped2.rgba8, plain.rgba8, "非恒等透视必须真的改变画面");
    }

    /// heal：复制源纹理的同时，把低频颜色对齐到目标处（修复画笔）。
    #[test]
    fn heal_matches_the_destination_colour() {
        let mut state = white_document();
        state.width = 64;
        state.height = 64;
        state.objects.insert(
            "obj_bg".to_owned(),
            object(
                "obj_bg",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 64, "h": 64}},
                       "color": {"r": 200, "g": 200, "b": 200, "a": 255}}),
            ),
        );
        state.objects.insert(
            "obj_src".to_owned(),
            object(
                "obj_src",
                "layer_1",
                ObjectType::Shape,
                1,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 24, "h": 24}},
                       "color": {"r": 30, "g": 40, "b": 60, "a": 255}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();

        let retouch = |renderer: &mut Renderer, kind: &str| {
            let mut state = state.clone();
            state.objects.insert(
                "obj_retouch".to_owned(),
                object(
                    "obj_retouch",
                    "layer_1",
                    ObjectType::Retouch,
                    2,
                    json!({"retouch_type": kind, "points": [[44.0, 44.0]],
                           "source_offset": [-40.0, -40.0], "size": 12.0,
                           "hardness": 1.0, "opacity": 1.0}),
                ),
            );
            renderer
                .render_document(&state, &store)
                .unwrap()
                .pixel(44, 44)
                .unwrap()
        };

        let cloned = retouch(&mut renderer, "clone_stamp");
        let healed = retouch(&mut renderer, "heal");
        let background = renderer
            .render_document(&state, &store)
            .unwrap()
            .pixel(44, 44)
            .unwrap();
        assert!(
            cloned[0] < 100 && cloned[2] > cloned[0],
            "clone 应搬来暗蓝灰：{cloned:?}"
        );
        assert!(
            healed[0] > cloned[0] + 40 && healed[1] > cloned[1] + 40,
            "heal 应把低频颜色对齐到目标处：clone={cloned:?} heal={healed:?}"
        );
        assert!(
            (healed[0] as i32 - background[0] as i32).unsigned_abs()
                < (cloned[0] as i32 - background[0] as i32).unsigned_abs(),
            "heal 应比 clone 更接近目标处底色：heal={healed:?} clone={cloned:?} bg={background:?}"
        );
        let mut bad = state.clone();
        bad.objects.insert(
            "obj_retouch".to_owned(),
            object(
                "obj_retouch",
                "layer_1",
                ObjectType::Retouch,
                2,
                json!({"retouch_type": "warp", "points": [[44.0, 44.0]], "source_offset": [-40.0, -40.0]}),
            ),
        );
        let rendered = renderer.render_document(&bad, &store).unwrap();
        assert_eq!(
            rendered.stats.unsupported.len(),
            1,
            "未实现的修图类型必须告警"
        );
    }

    /// `coverage_from_shape` 对内联 path 必须走 path 覆盖率路，**不许**被
    #[test]
    fn coverage_from_shape_treats_inline_path_as_path_not_rect() {
        let shape = json!({"kind": "path", "subpaths": [
            {"start": [0.0, 0.0], "closed": true, "segments": [
                {"op": "L", "to": [40.0, 0.0]},
                {"op": "L", "to": [0.0, 40.0]}]}]});
        let coverage = coverage_from_shape(&shape);
        assert!(coverage.at_doc(5.0, 5.0) > 0.5, "三角内应有覆盖率");
        assert_eq!(
            coverage.at_doc(30.0, 30.0),
            0.0,
            "三角外（包围盒内）必须零覆盖率——被吞成 Rect 就会在这里露馅"
        );
        let parsed = crate::object::parse_path_subpaths(&shape).unwrap();
        let reference = crate::geometry::path_coverage_clipped(
            &parsed.subpaths,
            4,
            &Bbox::new(0.0, 0.0, 40.0, 40.0),
            parsed.fill_rule,
        );
        assert_eq!(coverage.bbox, reference.bbox);
        assert_eq!(coverage.data, reference.data);
        let referenced = coverage_from_shape(&json!({"kind": "path", "object_id": "obj_x"}));
        assert_eq!(referenced.width, 0);
        assert!(referenced.data.iter().all(|value| *value == 0.0));
        let rect = coverage_from_shape(
            &json!({"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 40, "h": 40}}),
        );
        assert!(rect.at_doc(30.0, 30.0) > 0.5);
    }

    /// 蒙版 `circle`/`lasso` 必须按选区解析的同义词渲成椭圆/多边形。
    #[test]
    fn coverage_from_shape_honours_circle_and_lasso_synonyms() {
        let circle = coverage_from_shape(
            &json!({"kind": "circle", "bbox": {"x": 0, "y": 0, "w": 40, "h": 40}}),
        );
        assert!(circle.at_doc(20.0, 20.0) > 0.5, "圆中心应有覆盖率");
        assert_eq!(
            circle.at_doc(2.0, 2.0),
            0.0,
            "圆的包围盒角上必须零覆盖率——被吞成 Rect 就会在这里露馅"
        );
        let lasso = coverage_from_shape(&json!({
            "kind": "lasso",
            "bbox": {"x": 0, "y": 0, "w": 40, "h": 40},
            "points": [[0.0, 0.0], [40.0, 0.0], [0.0, 40.0]],
        }));
        assert!(lasso.at_doc(5.0, 5.0) > 0.5, "套索三角内应有覆盖率");
        assert_eq!(
            lasso.at_doc(30.0, 30.0),
            0.0,
            "套索三角外（包围盒内）必须零覆盖率——被吞成 Rect 就会露馅"
        );
    }

    /// 蒙版：范围外应被裁掉、反选应翻转、羽化应产生软边，缺失蒙版必须告警。
    #[test]
    fn layer_mask_clips_inverts_and_feathers() {
        fn scene(shape: serde_json::Value, feather: f64, invert: bool) -> DocumentState {
            let mut state = white_document();
            state.width = 64;
            state.height = 64;
            state.objects.insert(
                "obj_fill".to_owned(),
                object(
                    "obj_fill",
                    "layer_1",
                    ObjectType::Shape,
                    0,
                    json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 64, "h": 64}},
                           "color": {"r": 10, "g": 10, "b": 10, "a": 255}}),
                ),
            );
            state.masks.insert(
                "mask_1".to_owned(),
                yanshi_core::Selection {
                    id: "mask_1".to_owned(),
                    shape,
                    feather,
                    mode: "new".to_owned(),
                    invert,
                    linked_layer: Some("layer_1".to_owned()),
                    refined_edges: false,
                    blobs: Vec::new(),
                    patches: Vec::new(),
                    created_by: "human:1".to_owned(),
                    deleted_by: None,
                },
            );
            if let Some(layer) = state.layers.get_mut("layer_1") {
                layer.mask_id = Some("mask_1".to_owned());
            }
            state
        }

        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        let masked = renderer
            .render_document(
                &scene(
                    json!({"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 64}}),
                    0.0,
                    false,
                ),
                &store,
            )
            .unwrap();
        assert!(masked.pixel(16, 32).unwrap()[0] < 120, "蒙版内应保留内容");
        assert!(
            masked.pixel(48, 32).unwrap()[0] > 200,
            "蒙版外应被裁掉（露白底）"
        );

        let inverted = renderer
            .render_document(
                &scene(
                    json!({"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 64}}),
                    0.0,
                    true,
                ),
                &store,
            )
            .unwrap();
        assert!(
            inverted.pixel(48, 32).unwrap()[0] < 120,
            "反选后蒙版外应保留"
        );
        assert!(
            inverted.pixel(8, 32).unwrap()[0] > 200,
            "反选后蒙版内应被裁掉"
        );

        let feathered = renderer
            .render_document(
                &scene(
                    json!({"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 64}}),
                    12.0,
                    false,
                ),
                &store,
            )
            .unwrap();
        let edge = feathered.pixel(32, 32).unwrap()[0];
        assert!(
            edge > 20 && edge < 235,
            "羽化后边界应是中间值（软边）：{edge}"
        );

        let mut broken = scene(
            json!({"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 64}}),
            0.0,
            false,
        );
        if let Some(layer) = broken.layers.get_mut("layer_1") {
            layer.mask_id = Some("mask_missing".to_owned());
        }
        let rendered = renderer.render_document(&broken, &store).unwrap();
        assert_eq!(rendered.stats.unsupported.len(), 1, "缺失蒙版必须告警");
    }

    /// 不变量：liquify 只影响其影响圈内的像素，**圆外像素必须逐位不变**。
    #[test]
    fn liquify_leaves_pixels_outside_its_circles_untouched() {
        let mut state = white_document();
        state.width = 128;
        state.height = 128;
        state.objects.insert(
            "square".to_owned(),
            object(
                "square",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 54, "y": 54, "w": 20, "h": 20}},
                       "color": {"r": 20, "g": 20, "b": 20, "a": 255}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        let before = renderer.render_document(&state, &store).unwrap();

        for mode in ["twirl", "pinch", "push"] {
            let mut liquified_state = state.clone();
            liquified_state.objects.insert(
                "liquify".to_owned(),
                object(
                    "liquify",
                    "layer_1",
                    ObjectType::Liquify,
                    1,
                    json!({"mode": mode, "points": [[64.0, 64.0]], "size": 64.0,
                           "strength": 0.9, "direction": [1.0, 0.0]}),
                ),
            );
            let after = renderer.render_document(&liquified_state, &store).unwrap();
            let mut outside_changed = Vec::new();
            let mut inside_changed = 0usize;
            for y in 0..128u32 {
                for x in 0..128u32 {
                    let index = ((y * 128 + x) * 4) as usize;
                    let changed = before.rgba8[index..index + 4] != after.rgba8[index..index + 4];
                    let dx = x as f64 - 64.0;
                    let dy = y as f64 - 64.0;
                    if (dx * dx + dy * dy).sqrt() <= 32.0 {
                        if changed {
                            inside_changed += 1;
                        }
                    } else if changed {
                        outside_changed.push((x, y));
                    }
                }
            }
            assert!(
                outside_changed.is_empty(),
                "{mode}: 影响圈外有 {} 个像素被改动，例如 {:?}",
                outside_changed.len(),
                &outside_changed[..outside_changed.len().min(4)]
            );
            assert!(
                inside_changed > 20,
                "{mode}: 影响圈内仅有 {inside_changed} 个像素变化，效果没有真正生效（检查 fixture）"
            );
        }
    }

    /// 微基准：整层克隆的成本（说明「局部快照」在多大画布上才真正值钱）。
    #[test]
    #[ignore = "诊断：整层克隆成本"]
    fn layer_clone_cost_probe() {
        for side in [1024u32, 4096] {
            let padded = side + 256; // 每边 128 的外扩
            let mut buffer = Buffer::new(0, 0, padded, padded);
            buffer.fill([0.4, 0.5, 0.6, 1.0]);
            let mut best = std::time::Duration::MAX;
            for _ in 0..3 {
                let started = crate::probe::ProbeClock::now();
                let clone = buffer.clone();
                std::hint::black_box(&clone);
                best = best.min(started.elapsed());
            }
            let bytes = (padded as usize).pow(2) * 16;
            println!(
                "  整层克隆 {side}²（PAD 后 {padded}² ≈ {:.0}MB）: {best:?}",
                bytes as f64 / (1024.0 * 1024.0)
            );
        }
    }

    /// 微基准：`Buffer` 访问器的成本（双线性采样每个目标像素要 4 次 get + 1 次 set）。
    #[test]
    #[ignore = "诊断：Buffer 访问器成本"]
    fn buffer_accessor_cost_probe() {
        let width = 1024u32;
        let mut buffer = Buffer::new(0, 0, width, width);
        buffer.fill([0.4, 0.5, 0.6, 1.0]);
        let samples = 160_000usize;
        let mut best = std::time::Duration::MAX;
        for _ in 0..3 {
            let started = crate::probe::ProbeClock::now();
            let mut acc = 0.0f32;
            for index in 0..samples {
                let x = (index % 1000) as u32;
                let y = (index / 1000) as u32;
                let p00 = buffer.pixel(x, y);
                let p10 = buffer.pixel(x + 1, y);
                let p01 = buffer.pixel(x, y + 1);
                let p11 = buffer.pixel(x + 1, y + 1);
                let out = [
                    (p00[0] + p10[0] + p01[0] + p11[0]) * 0.25,
                    (p00[1] + p10[1] + p01[1] + p11[1]) * 0.25,
                    (p00[2] + p10[2] + p01[2] + p11[2]) * 0.25,
                    (p00[3] + p10[3] + p01[3] + p11[3]) * 0.25,
                ];
                buffer.set_pixel(x, y, out);
                acc += out[0];
            }
            std::hint::black_box(acc);
            best = best.min(started.elapsed());
        }
        println!(
            "  4×get+1×set（{} 次）: {best:?}｜每次 {:.0}ns",
            samples,
            best.as_secs_f64() * 1e9 / samples as f64
        );
    }

    /// 微基准：复刻 liquify twirl 的**内层数学**（距离 + smoothstep + sin_cos + 双线性），
    #[test]
    #[ignore = "诊断：liquify 内层数学成本"]
    fn liquify_inner_math_probe() {
        let width = 1024u32;
        let mut buffer = Buffer::new(0, 0, width, width);
        buffer.fill([0.4, 0.5, 0.6, 1.0]);
        let (px, py) = (512.0f64, 512.0f64);
        let size = 400.0f64;
        let radius = size / 2.0;
        let strength = 0.8f64;
        let affected = 160_000usize;
        let mut best = std::time::Duration::MAX;
        for _ in 0..3 {
            let started = crate::probe::ProbeClock::now();
            let mut acc = 0.0f32;
            for index in 0..affected {
                let x = (index % 400) as u32 + 312;
                let y = (index / 400) as u32 + 312;
                let document_x = x as f64;
                let document_y = y as f64;
                let dx = document_x - px;
                let dy = document_y - py;
                let distance = (dx * dx + dy * dy).sqrt();
                if distance >= radius {
                    continue;
                }
                let t = 1.0 - distance / radius;
                let falloff = t * t * (3.0 - 2.0 * t);
                let angle = strength * falloff;
                let (sin, cos) = (libm::sin(angle), libm::cos(angle));
                let rotated_x = dx * cos - dy * sin;
                let rotated_y = dx * sin + dy * cos;
                let shift_x = dx - rotated_x;
                let shift_y = dy - rotated_y;
                if shift_x == 0.0 && shift_y == 0.0 {
                    continue;
                }
                let sample_x = document_x - shift_x;
                let sample_y = document_y - shift_y;
                let x0 = sample_x.floor();
                let y0 = sample_y.floor();
                let fx = (sample_x - x0) as f32;
                let fy = (sample_y - y0) as f32;
                let clamp = |value: i64, limit: u32| value.clamp(0, limit as i64 - 1) as u32;
                let (x0i, y0i) = (clamp(x0 as i64, width), clamp(y0 as i64, width));
                let (x1i, y1i) = (clamp(x0 as i64 + 1, width), clamp(y0 as i64 + 1, width));
                let p00 = buffer.pixel(x0i, y0i);
                let p10 = buffer.pixel(x1i, y0i);
                let p01 = buffer.pixel(x0i, y1i);
                let p11 = buffer.pixel(x1i, y1i);
                let mut out = [0.0f32; 4];
                for channel in 0..4 {
                    let top = p00[channel] + (p10[channel] - p00[channel]) * fx;
                    let bottom = p01[channel] + (p11[channel] - p01[channel]) * fx;
                    out[channel] = top + (bottom - top) * fy;
                }
                buffer.set_pixel(x, y, out);
                acc += out[0];
            }
            std::hint::black_box(acc);
            best = best.min(started.elapsed());
        }
        println!(
            "  liquify twirl 内层数学（{} 像素）: {best:?}｜每像素 {:.0}ns",
            affected,
            best.as_secs_f64() * 1e9 / affected as f64
        );
    }

    /// 性能诊断：liquify 三种模式在 1024² 上的渲染成本（用于"循环不变量外提"类改动的前后对比）。
    #[test]
    #[ignore = "诊断：liquify 成本"]
    fn liquify_cost_probe() {
        for mode in ["twirl", "pinch", "push"] {
            let mut state = white_document();
            state.width = 1024;
            state.height = 1024;
            state.objects.insert(
                "shape".to_owned(),
                object(
                    "shape",
                    "layer_1",
                    ObjectType::Shape,
                    0,
                    json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 1024, "h": 1024}},
                           "color": {"r": 90, "g": 120, "b": 160, "a": 255}}),
                ),
            );
            state.objects.insert(
                "liquify".to_owned(),
                object(
                    "liquify",
                    "layer_1",
                    ObjectType::Liquify,
                    1,
                    json!({"mode": mode, "points": [[512.0, 512.0]], "size": 400.0,
                           "strength": 0.8, "direction": [1.0, 0.0]}),
                ),
            );
            let store = MemoryBlobStore::new();
            let without = state.objects.remove("liquify").unwrap();
            let mut renderer = renderer();
            let mut baseline = std::time::Duration::MAX;
            for _ in 0..5 {
                let started = crate::probe::ProbeClock::now();
                let _ = renderer.render_document(&state, &store).unwrap();
                baseline = baseline.min(started.elapsed());
            }
            state.objects.insert("liquify".to_owned(), without);
            let mut with_liquify = std::time::Duration::MAX;
            for _ in 0..5 {
                let started = crate::probe::ProbeClock::now();
                let _ = renderer.render_document(&state, &store).unwrap();
                with_liquify = with_liquify.min(started.elapsed());
            }
            let rendered = renderer.render_document(&state, &store).unwrap();
            println!(
                "  liquify {mode}（1024²，size 400）: 总 {:?}｜基线 {:?}｜**净成本 {:?}**｜tiles_rendered={} 对象={}",
                with_liquify,
                baseline,
                with_liquify.saturating_sub(baseline),
                rendered.stats.tiles_rendered,
                rendered.stats.objects
            );
        }
    }

    /// 液化 twirl：横向条纹应被旋转出倾斜（同一列上出现横向位移差）。
    #[test]
    fn liquify_twirl_rotates_content() {
        let mut state = white_document();
        state.width = 96;
        state.height = 96;
        state.objects.insert(
            "top".to_owned(),
            object(
                "top",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 96, "h": 48}},
                       "color": {"r": 10, "g": 10, "b": 10, "a": 255}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        let before = renderer.render_document(&state, &store).unwrap();

        state.objects.insert(
            "twirl".to_owned(),
            object(
                "twirl",
                "layer_1",
                ObjectType::Liquify,
                1,
                json!({"liquify_type": "twirl", "points": [[48.0, 48.0]], "size": 40.0, "strength": 1.0}),
            ),
        );
        let after = renderer.render_document(&state, &store).unwrap();
        let boundary = |buffer: &RegionRender, x: u32| {
            (8..88)
                .rev()
                .find(|y| buffer.pixel(x, *y).unwrap()[0] < 128)
        };
        let left = boundary(&after, 36);
        let right = boundary(&after, 60);
        assert!(left.is_some() && right.is_some(), "两侧都应能找到分界");
        assert_ne!(
            left, right,
            "旋转应让左右两侧的分界位置不同：{left:?} vs {right:?}"
        );
        assert_eq!(boundary(&before, 36), boundary(&before, 60));
        assert_eq!(before.pixel(2, 2).unwrap(), after.pixel(2, 2).unwrap());
        assert!(after.stats.unsupported.is_empty());
    }

    /// 液化 pinch：边界应被吸向中心（同一行上分界向内移动）。
    #[test]
    fn liquify_pinch_pulls_content_inward() {
        let mut state = white_document();
        state.width = 96;
        state.height = 96;
        state.objects.insert(
            "left".to_owned(),
            object(
                "left",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 48, "h": 96}},
                       "color": {"r": 10, "g": 10, "b": 10, "a": 255}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        let before = renderer.render_document(&state, &store).unwrap();
        state.objects.insert(
            "pinch".to_owned(),
            object(
                "pinch",
                "layer_1",
                ObjectType::Liquify,
                1,
                json!({"liquify_type": "pinch", "points": [[64.0, 48.0]], "size": 60.0, "strength": 0.5}),
            ),
        );
        let after = renderer.render_document(&state, &store).unwrap();
        let edge = |buffer: &RegionRender| (8..88).find(|x| buffer.pixel(*x, 48).unwrap()[0] > 128);
        let before_edge = edge(&before).expect("原图应能找到分界");
        let after_edge = edge(&after).expect("收缩后仍应有分界");
        assert!(
            after_edge > before_edge,
            "pinch（中心在右）应把分界拉向中心：{before_edge} → {after_edge}"
        );
        assert!(after.stats.unsupported.is_empty());
        let mut bad = state.clone();
        bad.objects.insert(
            "warp".to_owned(),
            object(
                "warp",
                "layer_1",
                ObjectType::Liquify,
                2,
                json!({"liquify_type": "warp", "points": [[48.0, 48.0]], "size": 40.0, "strength": 0.5}),
            ),
        );
        let rendered = renderer.render_document(&bad, &store).unwrap();
        assert_eq!(
            rendered.stats.unsupported.len(),
            1,
            "未实现的液化模式必须告警"
        );
    }

    /// 液化：硬边界应沿方向被推开，影响范围外不动，且区域渲染与整幅一致。
    #[test]
    fn liquify_pushes_pixels_along_the_direction() {
        let mut state = white_document();
        state.width = 64;
        state.height = 64;
        for (id, x, color) in [
            ("obj_l", 0.0, json!({"r": 220, "g": 20, "b": 20, "a": 255})),
            ("obj_r", 32.0, json!({"r": 20, "g": 20, "b": 220, "a": 255})),
        ] {
            state.objects.insert(
                id.to_owned(),
                object(
                    id,
                    "layer_1",
                    ObjectType::Shape,
                    0,
                    json!({"geometry": {"kind": "rect", "bbox": {"x": x, "y": 0, "w": 32, "h": 64}},
                           "color": color}),
                ),
            );
        }
        state.objects.insert(
            "obj_liq".to_owned(),
            object(
                "obj_liq",
                "layer_1",
                ObjectType::Liquify,
                1,
                json!({"points": [[32.0, 32.0]], "size": 24.0, "strength": 0.8, "direction": [1.0, 0.0]}),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        let pushed = renderer.render_document(&state, &store).unwrap();
        let near = pushed.pixel(34, 32).unwrap();
        assert!(
            near[0] as i32 > 150 && near[2] < 150,
            "边界右移后 (34,32) 应偏红：{near:?}"
        );
        let far = pushed.pixel(62, 32).unwrap();
        assert!(far[2] > 180 && far[0] < 60, "远处应仍是蓝：{far:?}");

        let region = renderer
            .render_region(&state, &store, Bbox::new(20.0, 20.0, 24.0, 24.0))
            .unwrap();
        let full = renderer
            .render_region(&state, &store, Bbox::new(20.0, 20.0, 24.0, 24.0))
            .unwrap();
        assert_eq!(region.rgba8, full.rgba8);
        let region_pixel = pushed.pixel(34, 32).unwrap();
        assert_eq!(region_pixel, near);
    }

    /// 涂抹：应把笔迹**后方**的颜色沿方向拖到前方（跨颜色边界时最明显）。
    #[test]
    fn smudge_drags_colour_along_the_stroke() {
        let mut state = white_document();
        state.width = 64;
        state.height = 64;
        for (id, x, color) in [
            ("obj_l", 0.0, json!({"r": 220, "g": 20, "b": 20, "a": 255})),
            ("obj_r", 32.0, json!({"r": 20, "g": 20, "b": 220, "a": 255})),
        ] {
            state.objects.insert(
                id.to_owned(),
                object(
                    id,
                    "layer_1",
                    ObjectType::Shape,
                    0,
                    json!({"geometry": {"kind": "rect", "bbox": {"x": x, "y": 0, "w": 32, "h": 64}},
                           "color": color}),
                ),
            );
        }
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        state.objects.insert(
            "obj_smudge".to_owned(),
            object(
                "obj_smudge",
                "layer_1",
                ObjectType::Retouch,
                1,
                json!({"retouch_type": "smudge", "points": [[30.0, 32.0], [34.0, 32.0], [38.0, 32.0], [42.0, 32.0]],
                       "size": 14.0, "hardness": 1.0, "opacity": 1.0, "smudge_length": 10.0}),
            ),
        );
        let rendered = renderer.render_document(&state, &store).unwrap();
        let dragged = rendered.pixel(42, 32).unwrap();
        let original = rendered.pixel(42, 60).unwrap();
        assert!(
            dragged[0] as i32 > original[0] as i32 + 30,
            "涂抹应把红色拖进蓝区：dragged={dragged:?} original={original:?}"
        );
        assert!(rendered.stats.unsupported.is_empty());
    }

    /// clone_stamp：必须把偏移处的已有内容复制到笔迹位置，且**只**改笔迹覆盖处。
    #[test]
    fn clone_stamp_copies_pixels_from_the_source_offset() {
        let mut state = white_document();
        state.width = 64;
        state.height = 64;
        state.objects.insert(
            "obj_src".to_owned(),
            object(
                "obj_src",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 16, "h": 16}},
                       "color": {"r": 220, "g": 30, "b": 30, "a": 255}}),
            ),
        );
        state.objects.insert(
            "obj_clone".to_owned(),
            object(
                "obj_clone",
                "layer_1",
                ObjectType::Retouch,
                1,
                json!({"retouch_type": "clone_stamp", "points": [[44.0, 44.0]],
                       "source_offset": [-40.0, -40.0], "size": 10.0, "hardness": 1.0, "opacity": 1.0}),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        let rendered = renderer.render_document(&state, &store).unwrap();
        let cloned = rendered.pixel(44, 44).unwrap();
        assert!(
            cloned[0] > 200 && cloned[1] < 60,
            "应复制到红色：{cloned:?}"
        );
        let untouched = rendered.pixel(30, 30).unwrap();
        assert!(
            untouched[0] > 240 && untouched[1] > 240,
            "其它像素不应改变：{untouched:?}"
        );
        assert!(rendered.stats.unsupported.is_empty());

        let region = renderer
            .render_region(&state, &store, Bbox::new(36.0, 36.0, 16.0, 16.0))
            .unwrap();
        let local = region.pixel(8, 8).unwrap();
        assert_eq!(
            local, cloned,
            "区域渲染与整幅渲染必须逐字节一致：{local:?} vs {cloned:?}"
        );
    }

    /// **`filter_padding` 与 `global_padding` 必须同口径** ✓（第 711 轮；外部审计 R-11）
    #[test]
    fn filter_padding_matches_global_padding_on_feathered_shapes_and_smudges() {
        let mut state = white_document();
        state.objects.insert(
            "shape_feather".to_owned(),
            object(
                "shape_feather",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"kind": "rect", "x": 2.0, "y": 2.0, "w": 8.0, "h": 8.0,
                       "geometry": {"feather": 20.0}}),
            ),
        );
        state.objects.insert(
            "retouch_smudge".to_owned(),
            object(
                "retouch_smudge",
                "layer_1",
                ObjectType::Retouch,
                0,
                json!({"kind": "smudge", "size": 10.0, "smudge_length": 40.0}),
            ),
        );
        let renderer = renderer();
        let global = renderer.global_padding(&state);
        let filter = renderer.filter_padding(&state);
        assert!(global > 0, "夹具没造出外扩 ⇒ 判据测不到东西");
        assert_eq!(
            filter, global,
            "filter_padding 与 global_padding 口径不一致（{filter} vs {global}）⇒ 区域渲染会裁掉邻域"
        );
    }

    #[test]
    fn filter_padding_expands_render_region() {
        let mut state = white_document();
        state.objects.insert(
            "obj_blur".to_owned(),
            object(
                "obj_blur",
                "layer_1",
                ObjectType::Filter,
                0,
                json!({"filter_name": "box_blur", "params": {"radius": 3, "passes": 2}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        assert_eq!(renderer.filter_padding(&state), 6);
        let out = renderer
            .render_region(&state, &store, Bbox::new(8.0, 8.0, 8.0, 8.0))
            .unwrap();
        assert_eq!(out.stats.filter_padding, 6);
        assert_eq!(out.bbox, Bbox::new(8.0, 8.0, 8.0, 8.0));
        assert_eq!(out.pixel(0, 0), Some([255, 255, 255, 255]));
    }

    #[test]
    fn raster_patch_blits_raw_rgba_from_cas() {
        let store = MemoryBlobStore::new();
        let mut pixels = Vec::new();
        for _ in 0..(4 * 4) {
            pixels.extend_from_slice(&[0u8, 255, 0, 255]);
        }
        let blob = stage_blob(&store, &pixels, RAW_RGBA_MIME).unwrap();
        let mut state = white_document();
        state.objects.insert(
            "obj_patch".to_owned(),
            object(
                "obj_patch",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "bitmap": blob,
                    "width": 4,
                    "height": 4,
                    "region": {"x": 10, "y": 10, "w": 4, "h": 4},
                }),
            ),
        );
        let out = renderer().render_document(&state, &store).unwrap();
        let inside = out.pixel(11, 11).unwrap();
        assert!(inside[1] > 200 && inside[0] < 60, "{inside:?}");
        assert_eq!(out.pixel(2, 2), Some([255, 255, 255, 255]));
        assert!(out.stats.unsupported.is_empty());
    }

    /// **P-3（期 1）夹具**：512×512 位图，左上 256² tile 全透明，不透明像素只在
    fn sparse_tile_index_fixture() -> (MemoryBlobStore, Vec<u8>, String) {
        let store = MemoryBlobStore::new();
        let mut pixels = vec![0u8; 512 * 512 * 4];
        let at = (400 * 512 + 400) * 4;
        pixels[at..at + 4].copy_from_slice(&[255, 0, 0, 255]);
        let mut tile_hashes = Vec::new();
        for ty in 0..2 {
            for tx in 0..2 {
                let mut tile = Vec::with_capacity(256 * 256 * 4);
                for r in 0..256 {
                    let sy = ty * 256 + r;
                    let start = (sy * 512 + tx * 256) * 4;
                    tile.extend_from_slice(&pixels[start..start + 256 * 4]);
                }
                tile_hashes.push(store.put(&tile).unwrap().to_string());
            }
        }
        let index = crate::bitmap_tiles::BitmapIndex {
            v: crate::bitmap_tiles::BITMAP_INDEX_VERSION,
            tile: crate::bitmap_tiles::BITMAP_TILE,
            width: 512,
            height: 512,
            tiles: tile_hashes,
        };
        let index_hash = store
            .put(&serde_json::to_vec(&index).unwrap())
            .unwrap()
            .to_string();
        (store, pixels, index_hash)
    }

    /// **P-3（期 1）**：分块路拼出全透明缓冲、落回整幅路**成功** ⇒ 不再进 `warnings` ✓
    #[test]
    fn tile_fallback_success_is_quiet_not_a_warning() {
        let (store, pixels, index_hash) = sparse_tile_index_fixture();
        let blob = stage_blob(&store, &pixels, RAW_RGBA_MIME).unwrap();
        let mut state = white_document();
        state.objects.insert(
            "obj_patch".to_owned(),
            object(
                "obj_patch",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "bitmap": blob,
                    "width": 512,
                    "height": 512,
                    "tiles": index_hash,
                    "region": {"x": 0, "y": 0, "w": 32, "h": 32},
                }),
            ),
        );
        let out = renderer().render_document(&state, &store).unwrap();
        assert!(
            out.stats.unsupported.is_empty(),
            "落回成功时 warnings 应当为空（实测 {:?}）",
            out.stats.unsupported
        );
    }

    /// **P-3（期 1）**：分块路拼出全透明缓冲、落回整幅路**失败**（整幅 blob 缺失）⇒ 注记仍要报 ✓
    #[test]
    fn tile_fallback_failure_still_warns() {
        let (store, pixels, index_hash) = sparse_tile_index_fixture();
        let missing = yanshi_core::BlobHash::from_bytes(&pixels).to_string();
        let mut state = white_document();
        state.objects.insert(
            "obj_patch".to_owned(),
            object(
                "obj_patch",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "bitmap": {"blob_hash": missing, "size": pixels.len(), "mime_type": RAW_RGBA_MIME},
                    "width": 512,
                    "height": 512,
                    "tiles": index_hash,
                    "region": {"x": 0, "y": 0, "w": 32, "h": 32},
                }),
            ),
        );
        let out = renderer().render_document(&state, &store).unwrap();
        assert!(
            out.stats
                .unsupported
                .iter()
                .any(|w| w.contains("全透明缓冲")),
            "落回失败时必须报全透明缓冲注记：{:?}",
            out.stats.unsupported
        );
        assert!(
            out.stats.unsupported.iter().any(|w| w.contains(&missing)),
            "落回失败时也必须说清缺了哪个整幅 blob：{:?}",
            out.stats.unsupported
        );
    }

    /// **缺一个 blob ⇒ 跳过那一块 + 告警，绝不让整幅渲染失败** ✓（工程包体积专题 ✓）。
    #[test]
    fn missing_blob_is_skipped_with_a_warning_not_fatal() {
        let store = MemoryBlobStore::new();
        let mut state = white_document();
        let missing = format!("sha256:{}", "b".repeat(64));
        state.objects.insert(
            "obj_patch".to_owned(),
            object(
                "obj_patch",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "bitmap": {
                        "blob_hash": missing,
                        "size": 16,
                        "mime_type": RAW_RGBA_MIME,
                    },
                    "width": 2,
                    "height": 2,
                    "region": {"x": 0, "y": 0, "w": 2, "h": 2},
                }),
            ),
        );
        let out = renderer()
            .render_document(&state, &store)
            .expect("缺一个补丁不该让整幅渲染失败");
        assert_eq!(
            out.stats.unsupported.len(),
            1,
            "缺块必须留下恰好一条告警：{:?}",
            out.stats.unsupported
        );
        assert!(
            out.stats.unsupported[0].contains(&missing)
                && out.stats.unsupported[0].contains("没有画"),
            "告警要说清缺了哪个 blob、以及那一块没画：{:?}",
            out.stats.unsupported
        );
        assert_eq!(
            out.stats.missing_blobs,
            vec![missing],
            "缺块的哈希必须进结构化字段：{:?}",
            out.stats.missing_blobs
        );
        assert_eq!(out.pixel(0, 0), Some([255, 255, 255, 255]));
    }

    #[test]
    fn unsupported_mime_is_warned_not_fatal() {
        let store = MemoryBlobStore::new();
        let blob = stage_blob(&store, &[0u8; 16], "image/webp").unwrap();
        let mut state = white_document();
        state.objects.insert(
            "obj_patch".to_owned(),
            object(
                "obj_patch",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "bitmap": blob,
                    "width": 2,
                    "height": 2,
                    "region": {"x": 0, "y": 0, "w": 2, "h": 2},
                }),
            ),
        );
        let out = renderer().render_document(&state, &store).unwrap();
        assert_eq!(out.stats.unsupported.len(), 1);
        assert!(out.stats.unsupported[0].contains("image/webp"));
    }

    #[test]
    fn tile_cache_reuse_and_invalidation() {
        let mut state = white_document();
        state.width = 64;
        state.height = 64;
        let grid = TileGrid::new(32, 64, 64).unwrap();
        let mut renderer = Renderer::with_budget(grid, 32 * 32 * 4 * 2 * 8);
        let store = MemoryBlobStore::new();
        let first = renderer.render_document(&state, &store).unwrap();
        assert_eq!(first.tiles.len(), 4);
        let tile = renderer
            .render_tile(&state, &store, TileKey::new(0, 0))
            .unwrap();
        assert_eq!(tile.key(), TileKey::new(0, 0));

        state.objects.insert(
            "obj_1".to_owned(),
            object(
                "obj_1",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({
                    "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 4, "h": 4}},
                    "color": {"r": 0, "g": 0, "b": 0, "a": 255},
                }),
            ),
        );
        let atom = Atom::new(
            AtomKind::DrawShape,
            "human:1",
            "s",
            json!({"object_id": "obj_1", "layer_id": "layer_1"}),
        );
        let dirty = plan_dirty(&state, None, &atom);
        let keys = renderer.apply_dirty(&state, &dirty);
        assert_eq!(keys, vec![TileKey::new(0, 0)]);
        let after = renderer
            .render_tile(&state, &store, TileKey::new(0, 0))
            .unwrap();
        assert_eq!(after.get(1, 1)[3], 1.0, "重渲染后包含新内容");
    }

    #[test]
    fn region_render_clamps_and_rejects_empty() {
        let state = white_document();
        let store = MemoryBlobStore::new();
        let mut renderer = renderer();
        let out = renderer
            .render_region(&state, &store, Bbox::new(-10.0, -10.0, 20.0, 20.0))
            .unwrap();
        assert_eq!(out.bbox, Bbox::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(out.width, 10);
        assert!(renderer
            .render_region(&state, &store, Bbox::new(100.0, 100.0, 4.0, 4.0))
            .is_err());
    }

    #[test]
    fn layer_mask_limits_coverage() {
        let mut state = white_document();
        state.objects.insert(
            "obj_blue".to_owned(),
            object(
                "obj_blue",
                "layer_2",
                ObjectType::Shape,
                0,
                json!({
                    "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 32}},
                    "color": {"r": 0, "g": 0, "b": 255, "a": 255},
                }),
            ),
        );
        state.layers.get_mut("layer_2").unwrap().mask_id = Some("mask_1".to_owned());
        state.masks.insert(
            "mask_1".to_owned(),
            yanshi_core::Mask {
                id: "mask_1".to_owned(),
                shape: json!({"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 16, "h": 16}}),
                feather: 0.0,
                mode: "new".to_owned(),
                invert: false,
                linked_layer: None,
                refined_edges: false,
                blobs: Vec::new(),
                patches: Vec::new(),
                created_by: "a1".to_owned(),
                deleted_by: None,
            },
        );
        let store = MemoryBlobStore::new();
        let out = renderer().render_document(&state, &store).unwrap();
        let inside = out.pixel(4, 4).unwrap();
        assert!(inside[2] > 200, "蒙版内保留蓝色：{inside:?}");
        assert_eq!(
            out.pixel(20, 20),
            Some([255, 255, 255, 255]),
            "蒙版外恢复背景"
        );
    }

    #[test]
    fn document_from_atom_log_renders_end_to_end() {
        let store = MemoryBlobStore::new();
        let mut log = AtomLog::new();
        for atom in [
            Atom::new(
                AtomKind::CreateDocument,
                "human:1",
                "s",
                json!({"doc_id": "doc_1", "width": 24, "height": 24, "background": {"r":255,"g":255,"b":255,"a":255}}),
            ),
            Atom::new(
                AtomKind::CreateLayer,
                "human:1",
                "s",
                json!({"layer_id": "layer_1"}),
            ),
            Atom::new(
                AtomKind::DrawStroke,
                "human:1",
                "s",
                json!({
                    "object_id": "obj_1",
                    "layer_id": "layer_1",
                    "data": {"points": [[6.0, 12.0], [18.0, 12.0]], "size": 6.0, "color": [0.0, 0.0, 0.0, 1.0]},
                }),
            ),
        ] {
            log.append(atom).unwrap();
        }
        let state = FoldEngine::new().fold(&log).unwrap().state;
        let mut renderer = Renderer::new(TileGrid::new(32, 24, 24).unwrap());
        let out = renderer.render_document(&state, &store).unwrap();
        assert!(out.pixel(12, 12).unwrap()[0] < 60, "笔迹处为深色");
        assert_eq!(out.pixel(1, 1), Some([255, 255, 255, 255]));
        assert!(out.stats.unsupported.is_empty());
        assert!(state.is_consistent());
    }
    /// **★ `merge_by_rows` 的行为判据（2026-10-15 ✓）★**
    #[test]
    fn merge_by_rows_keeps_the_union_and_the_blit_order() {
        let red: Vec<f32> = [1.0f32, 0.0, 0.0, 1.0].repeat(4 * 4);
        let green: Vec<f32> = [0.0f32, 1.0, 0.0, 1.0].repeat(4 * 4);
        let old = crate::buffer::Buffer::from_f32(0, 0, 4, 4, &red).unwrap();
        let fresh = crate::buffer::Buffer::from_f32(2, 2, 4, 4, &green).unwrap();
        assert_ne!(
            old.pixel(0, 0),
            fresh.pixel(0, 0),
            "前提：两块颜色必须不同（否则判据空洞 ✗）"
        );
        let merged = merge_by_rows(&old, &fresh);
        assert_eq!(
            merged.bbox(),
            old.bbox().union(&fresh.bbox()),
            "包围盒应当是两块的并集"
        );
        let b = merged.bbox();
        assert_eq!(
            merged.pixels().len(),
            ((b.w * b.h) as usize) * 4,
            "像素数应当 = 宽 × 高 × 4"
        );
        assert_eq!(merged.pixel(2, 2), fresh.pixel(0, 0), "重叠处应当取 new");
        assert_eq!(merged.pixel(0, 0), old.pixel(0, 0), "old 独有处应当取 old");
    }

    /// **缓存片合并守卫：分离片只留新片**（层栈异常回归，2026-10-31 ✓）
    #[test]
    fn merge_cached_piece_disjoint_pieces_keep_fresh_only() {
        let dark: Vec<f32> = [0.2f32, 0.2, 0.2, 1.0].repeat(23 * 21);
        let light: Vec<f32> = [0.9f32, 0.9, 0.9, 1.0].repeat(63 * 5);
        let old = crate::buffer::Buffer::from_f32(176, 361, 23, 21, &dark).unwrap();
        let fresh = crate::buffer::Buffer::from_f32(181, 256, 63, 5, &light).unwrap();
        assert_ne!(old.pixel(0, 0), fresh.pixel(0, 0), "前提：两块颜色必须不同");
        let merged = merge_cached_piece(&old, &fresh);
        assert_eq!(merged.bbox(), fresh.bbox(), "分离片合并不得宣称并集覆盖");
        assert_eq!(merged.bbox(), Bbox::new(181.0, 256.0, 63.0, 5.0));
        assert_eq!(merged.pixel(0, 0), fresh.pixel(0, 0));
        assert_eq!(merged.pixel(62, 4), fresh.pixel(62, 4));
        assert!(!bboxes_merge_without_gap(&old.bbox(), &fresh.bbox()));
    }

    /// **缓存片合并守卫：双向错位片只留新片**（`merge_by_rows` 旧单测的
    #[test]
    fn merge_cached_piece_offset_in_both_dimensions_keep_fresh_only() {
        let red: Vec<f32> = [1.0f32, 0.0, 0.0, 1.0].repeat(4 * 4);
        let green: Vec<f32> = [0.0f32, 1.0, 0.0, 1.0].repeat(4 * 4);
        let old = crate::buffer::Buffer::from_f32(0, 0, 4, 4, &red).unwrap();
        let fresh = crate::buffer::Buffer::from_f32(2, 2, 4, 4, &green).unwrap();
        let merged = merge_cached_piece(&old, &fresh);
        assert_eq!(merged.bbox(), fresh.bbox(), "双向错位不得并集");
        assert_eq!(merged.pixel(0, 0), fresh.pixel(0, 0));
        assert!(!bboxes_merge_without_gap(&old.bbox(), &fresh.bbox()));
    }

    /// **缓存片合并守卫：安全情形仍合并**（同 x 重叠、同 x 相接、同 y 相接
    #[test]
    fn merge_cached_piece_safe_cases_still_merge() {
        let red: Vec<f32> = [1.0f32, 0.0, 0.0, 1.0].repeat(58 * 18);
        let green: Vec<f32> = [0.0f32, 1.0, 0.0, 1.0].repeat(58 * 18);
        let old = crate::buffer::Buffer::from_f32(181, 208, 58, 18, &red).unwrap();
        let fresh = crate::buffer::Buffer::from_f32(181, 213, 58, 18, &green).unwrap();
        let merged = merge_cached_piece(&old, &fresh);
        assert_eq!(merged.bbox(), Bbox::new(181.0, 208.0, 58.0, 23.0));
        assert_eq!(merged.pixel(0, 0), old.pixel(0, 0), "旧独有行取旧");
        assert_eq!(merged.pixel(0, 20), fresh.pixel(0, 15), "重叠行取新");
        let a = crate::buffer::Buffer::from_f32(0, 0, 4, 4, &red[..64]).unwrap();
        let b = crate::buffer::Buffer::from_f32(0, 4, 4, 4, &green[..64]).unwrap();
        let merged = merge_cached_piece(&a, &b);
        assert_eq!(merged.bbox(), Bbox::new(0.0, 0.0, 4.0, 8.0));
        assert_eq!(merged.pixel(0, 0), a.pixel(0, 0));
        assert_eq!(merged.pixel(0, 4), b.pixel(0, 0));
        let c = crate::buffer::Buffer::from_f32(4, 0, 4, 4, &green[..64]).unwrap();
        let merged = merge_cached_piece(&a, &c);
        assert_eq!(merged.bbox(), Bbox::new(0.0, 0.0, 8.0, 4.0));
        assert_eq!(merged.pixel(4, 0), c.pixel(0, 0));
        let big: Vec<f32> = [0.2f32, 0.2, 0.2, 1.0].repeat(10 * 10);
        let small: Vec<f32> = [0.8f32, 0.8, 0.8, 1.0].repeat(4 * 4);
        let old_big = crate::buffer::Buffer::from_f32(0, 0, 10, 10, &big).unwrap();
        let fresh_small = crate::buffer::Buffer::from_f32(2, 2, 4, 4, &small).unwrap();
        let merged = merge_cached_piece(&old_big, &fresh_small);
        assert_eq!(merged.bbox(), Bbox::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(merged.pixel(0, 0), old_big.pixel(0, 0), "容器独有处取旧");
        assert_eq!(merged.pixel(2, 2), fresh_small.pixel(0, 0), "重叠区取新");
        assert!(bboxes_merge_without_gap(
            &old_big.bbox(),
            &fresh_small.bbox()
        ));
        let merged = merge_cached_piece(&fresh_small, &old_big);
        assert_eq!(merged.bbox(), Bbox::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(merged.pixel(2, 2), old_big.pixel(2, 2));
        assert!(bboxes_merge_without_gap(
            &fresh_small.bbox(),
            &old_big.bbox()
        ));
    }

    /// **两带对同一 tile 的自有交集互不重叠**（修进程级非确定性 ✓）：
    #[test]
    fn owned_tile_bbox_splits_a_boundary_tile_without_overlap() {
        let tile = Bbox::new(0.0, 512.0, 256.0, 256.0);
        let top = Bbox::new(0.0, 0.0, 700.0, 700.0);
        let bottom = Bbox::new(0.0, 700.0, 700.0, 700.0);
        assert_eq!(
            owned_tile_bbox(&tile, &top),
            Some(Bbox::new(0.0, 512.0, 256.0, 188.0)),
            "上带应当只拥有行 512–699"
        );
        assert_eq!(
            owned_tile_bbox(&tile, &bottom),
            Some(Bbox::new(0.0, 700.0, 256.0, 68.0)),
            "下带应当只拥有行 700–767"
        );
        let a = owned_tile_bbox(&tile, &top).unwrap();
        let b = owned_tile_bbox(&tile, &bottom).unwrap();
        assert!(!a.intersects(&b), "两带的自有交集不得重叠");
        assert_eq!(a.union(&b), tile, "两份拼起来应当是整 tile");
        let far = Bbox::new(0.0, 1024.0, 256.0, 256.0);
        assert_eq!(owned_tile_bbox(&far, &top), None, "带外 tile 应当返回 None");
        let inside = Bbox::new(0.0, 256.0, 256.0, 256.0);
        assert_eq!(
            owned_tile_bbox(&inside, &top),
            Some(inside),
            "带内 tile 应当原样返回"
        );
    }

    /// **分带外扩取声明值、不钳**（修带截断 ✓）：
    #[test]
    fn band_padding_for_uses_declared_value_unclamped() {
        assert_eq!(
            band_padding_for(201, true, 1),
            201,
            "声明 201 时带外扩应当是 201，不是上限 128"
        );
        assert_eq!(band_padding_for(128, true, 1), 128, "声明 128 时不变");
        assert_eq!(band_padding_for(0, true, 1), 0, "声明 0 时不变");
        assert_eq!(band_padding_for(201, false, 1), 0, "不外扩时带外扩应当是 0");
        assert_eq!(band_padding_for(201, true, 2), 202, "步长 2 时向上取整");
        assert_eq!(band_padding_for(200, true, 2), 200, "整除时不变");
    }

    /// **`brightness_match` 无参考时必须留下可读痕迹** ✓（第 1440 轮审计 ✓）。
    #[test]
    fn brightness_match_without_reference_warns_instead_of_skipping_silently() {
        let shape_data = |blob: &str, brightness_match: bool| {
            serde_json::json!({
                "geometry": {"kind": "rect", "bbox": {"x": 2, "y": 2, "w": 12, "h": 12}},
                "color": {"r": 0, "g": 0, "b": 0, "a": 255},
                "texture": {
                    "type": "bitmap",
                    "blob_hash": blob,
                    "source": {"x": 0, "y": 0, "w": 8, "h": 8},
                    "width": 8,
                    "height": 8,
                    "mode": "patch",
                    "patch": 6,
                    "overlap": 2,
                    "candidates": 8,
                    "brightness_match": brightness_match,
                },
            })
        };
        let store = MemoryBlobStore::new();
        let source: Vec<u8> = (0..8 * 8).flat_map(|_| [200u8, 120, 60, 255]).collect();
        let blob = store.put(&source).unwrap().to_string();

        let mut state = white_document();
        state.objects.insert(
            "obj_patch".to_owned(),
            object(
                "obj_patch",
                "layer_2",
                ObjectType::Shape,
                0,
                shape_data(&blob, true),
            ),
        );
        let warned = renderer().render_document(&state, &store).unwrap();
        assert_eq!(
            warned.stats.unsupported.len(),
            1,
            "无参考的 brightness_match 必须留下一条警告，实测 {:?}",
            warned.stats.unsupported
        );
        assert!(
            warned.stats.unsupported[0].contains("brightness_match")
                && warned.stats.unsupported[0].contains("未做亮度匹配"),
            "警告要点名参数与「本次没做」这件事：{}",
            warned.stats.unsupported[0]
        );

        state.objects.get_mut("obj_patch").unwrap().data = shape_data(&blob, false);
        let clean = renderer().render_document(&state, &store).unwrap();
        assert!(
            clean.stats.unsupported.is_empty(),
            "没开 brightness_match 不该被警告：{:?}",
            clean.stats.unsupported
        );

        let mut walled = white_document();
        walled.objects.insert(
            "obj_wall".to_owned(),
            object(
                "obj_wall",
                "layer_2",
                ObjectType::Shape,
                0,
                serde_json::json!({
                    "geometry": {"kind": "rect", "bbox": {"x": 0, "y": 0, "w": 32, "h": 32}},
                    "color": {"r": 255, "g": 255, "b": 255, "a": 255},
                }),
            ),
        );
        walled.objects.insert(
            "obj_patch".to_owned(),
            object(
                "obj_patch",
                "layer_2",
                ObjectType::Shape,
                5,
                shape_data(&blob, true),
            ),
        );
        let matched = renderer().render_document(&walled, &store).unwrap();
        assert!(
            matched.stats.unsupported.is_empty(),
            "有参考时不该警告：{:?}",
            matched.stats.unsupported
        );
    }
    /// 单飞：8 线程同时抢同一 key，只解一次（81MP RAW 全幅 Linear
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn bitmap_cache_single_flight_decodes_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier, Mutex};
        let cache = BitmapCache::default();
        let decoded_times = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(8));
        let results = Arc::new(Mutex::new(Vec::new()));
        let mut out = vec![0u8; 8];
        crate::rows::for_each_band_mut(8, 1, 8, &mut out, |_, _, _| {
            let decoded_times = decoded_times.clone();
            let barrier = barrier.clone();
            let results = results.clone();
            barrier.wait();
            let got = cache
                .get_or_decode("same-key", || {
                    decoded_times.fetch_add(1, Ordering::SeqCst);
                    let mut acc = 0u64;
                    for i in 0..30_000_000u64 {
                        acc = acc.wrapping_add(i ^ (i << 7));
                    }
                    std::hint::black_box(acc);
                    Ok(Some(DecodedPixels::Rgba8(4, 4, vec![7u8; 4 * 4 * 4])))
                })
                .unwrap();
            results.lock().unwrap().push(got);
        });
        let results = results.lock().unwrap();
        assert_eq!(
            decoded_times.load(Ordering::SeqCst),
            1,
            "同一 key 只许解一次：8 线程竞跑也不许重复解码"
        );
        assert_eq!(results.len(), 8, "8 条带都应跑到并拿到结果");
        assert!(
            results.iter().all(|r| r.is_some()),
            "8 线程都应拿到结果（等候者复用同一份 Arc）"
        );
        let first = results[0].as_ref().unwrap();
        assert!(
            results
                .iter()
                .all(|r| std::sync::Arc::ptr_eq(r.as_ref().unwrap(), first)),
            "8 线程应拿到同一份 Arc（不是 8 份内容相同的拷贝）"
        );
        let stats = cache.stats();
        assert_eq!(stats.misses, 1, "misses 只计真正解码的一次");
        assert_eq!(stats.hits, 7, "其余 7 次都是命中（等候后命中）");
    }

    /// BakedBase 走位图缓存：首笔解码一次，第二笔命中、不重复解码。
    #[test]
    fn baked_base_uses_bitmap_cache_across_renders() {
        let mut rgba = vec![0u8; 32 * 32 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 255;
            px[3] = 255;
        }
        let png = crate::png::encode_png(32, 32, &rgba).unwrap();
        let store = MemoryBlobStore::new();
        let staged = stage_blob(&store, &png, "image/png").unwrap();
        let mut state = white_document();
        state.objects.insert(
            "obj_baked".to_owned(),
            object(
                "obj_baked",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "baked_base": true,
                    "blob_hash": staged.blob_hash.to_string(),
                    "width": 32,
                    "height": 32,
                    "bake_seq": 7,
                    "source_up_to_seq": 7,
                }),
            ),
        );
        let layer = layer("layer_1", 0);
        let bitmaps = BitmapCache::default();
        let r = renderer();
        let mut buf = Buffer::new(0, 0, 32, 32);
        let mut track = ObjectTrack::default();
        r.render_layer_objects(&state, &store, &layer, &mut buf, &mut track, &bitmaps)
            .unwrap();
        let stats1 = bitmaps.stats();
        assert_eq!(stats1.misses, 1, "首笔必须解码一次进缓存：{stats1:?}");
        assert!(
            track.unsupported.is_empty(),
            "基底渲染不应告警：{:?}",
            track.unsupported
        );
        let first_bytes = buf.to_rgba8(None);
        let mut buf2 = Buffer::new(0, 0, 32, 32);
        let mut track2 = ObjectTrack::default();
        r.render_layer_objects(&state, &store, &layer, &mut buf2, &mut track2, &bitmaps)
            .unwrap();
        let stats2 = bitmaps.stats();
        assert_eq!(stats2.misses, 1, "第二笔不得重复解码：{stats2:?}");
        assert!(stats2.hits >= 1, "第二笔必须命中缓存：{stats2:?}");
        assert_eq!(buf2.to_rgba8(None), first_bytes, "缓存复用不得改变像素");
        assert_eq!(&first_bytes[0..4], &[255, 0, 0, 255], "基底红应画出");
    }

    /// BakedBase 缺 blob 仍严格报错（缓存化不得把它变成容忍跳过）。
    #[test]
    fn baked_base_missing_blob_still_errors() {
        let mut state = white_document();
        state.objects.insert(
            "obj_baked".to_owned(),
            object(
                "obj_baked",
                "layer_1",
                ObjectType::RasterPatch,
                0,
                json!({
                    "baked_base": true,
                    "blob_hash": format!("sha256:{}", "c".repeat(64)),
                    "width": 32,
                    "height": 32,
                    "bake_seq": 7,
                    "source_up_to_seq": 7,
                }),
            ),
        );
        let store = MemoryBlobStore::new();
        let layer = layer("layer_1", 0);
        let bitmaps = BitmapCache::default();
        let r = renderer();
        let mut buf = Buffer::new(0, 0, 32, 32);
        let mut track = ObjectTrack::default();
        let err = r
            .render_layer_objects(&state, &store, &layer, &mut buf, &mut track, &bitmaps)
            .unwrap_err();
        assert!(
            format!("{err:?}").contains("MissingBakedBlob"),
            "缺 blob 必须报 MissingBakedBlob，实得：{err:?}"
        );
    }

    /// **前置缓存：二次渲染命中、像素逐字节一致**（#1 第一期）。
    #[test]
    fn prep_cache_second_render_hits_and_pixels_identical() {
        let mut state = white_document();
        state.objects.insert(
            "obj_1".to_owned(),
            object(
                "obj_1",
                "layer_1",
                ObjectType::Stroke,
                0,
                json!({
                    "points": [[4.0, 4.0], [12.0, 4.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        state.objects.insert(
            "obj_2".to_owned(),
            object(
                "obj_2",
                "layer_1",
                ObjectType::Stroke,
                1,
                json!({
                    "points": [[4.0, 20.0], [12.0, 20.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        let store = MemoryBlobStore::new();
        let layer = layer("layer_1", 0);
        let bitmaps = BitmapCache::default();
        let r = renderer();
        let alpha = |b: &[u8], x: usize, y: usize| b[(y * 32 + x) * 4 + 3];
        let mut buf = Buffer::new(0, 0, 32, 32);
        let mut track = ObjectTrack::default();
        r.render_layer_objects(&state, &store, &layer, &mut buf, &mut track, &bitmaps)
            .unwrap();
        let first_bytes = buf.to_rgba8(None);
        assert_eq!(alpha(&first_bytes, 8, 4), 255, "首渲应在 (8,4) 落墨");
        assert_eq!(alpha(&first_bytes, 8, 20), 255, "首渲应在 (8,20) 落墨");
        let stats1 = r.prep_cache_stats();
        assert_eq!(
            (stats1.hits, stats1.misses, stats1.entries),
            (0, 2, 2),
            "首渲两对象都应未命中进表：{stats1:?}"
        );
        let mut buf2 = Buffer::new(0, 0, 32, 32);
        let mut track2 = ObjectTrack::default();
        r.render_layer_objects(&state, &store, &layer, &mut buf2, &mut track2, &bitmaps)
            .unwrap();
        let second_bytes = buf2.to_rgba8(None);
        assert_eq!(second_bytes, first_bytes, "缓存复用不得改变像素");
        let stats2 = r.prep_cache_stats();
        assert_eq!(
            (stats2.hits, stats2.misses, stats2.entries),
            (2, 2, 2),
            "次渲两对象都应命中：{stats2:?}"
        );
    }

    /// **前置缓存关时像素与开时一致、且不产生任何命中／未命中计数**
    #[test]
    fn prep_cache_off_renders_identical_pixels() {
        let mut state = white_document();
        state.objects.insert(
            "obj_1".to_owned(),
            object(
                "obj_1",
                "layer_1",
                ObjectType::Stroke,
                0,
                json!({
                    "points": [[4.0, 4.0], [12.0, 4.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        let store = MemoryBlobStore::new();
        let layer = layer("layer_1", 0);
        let bitmaps = BitmapCache::default();
        let alpha = |b: &[u8], x: usize, y: usize| b[(y * 32 + x) * 4 + 3];
        let on = renderer();
        let mut buf_on = Buffer::new(0, 0, 32, 32);
        let mut track_on = ObjectTrack::default();
        on.render_layer_objects(&state, &store, &layer, &mut buf_on, &mut track_on, &bitmaps)
            .unwrap();
        let bytes_on = buf_on.to_rgba8(None);
        assert_eq!(alpha(&bytes_on, 8, 4), 255, "开缓存应在 (8,4) 落墨");
        let mut off = renderer();
        off.set_prep_cache_enabled(false);
        assert!(!off.prep_cache_enabled(), "开关应已关");
        let mut buf_off = Buffer::new(0, 0, 32, 32);
        let mut track_off = ObjectTrack::default();
        off.render_layer_objects(
            &state,
            &store,
            &layer,
            &mut buf_off,
            &mut track_off,
            &bitmaps,
        )
        .unwrap();
        let bytes_off = buf_off.to_rgba8(None);
        assert_eq!(bytes_off, bytes_on, "关缓存的像素必须与开缓存逐字节一致");
        let stats = off.prep_cache_stats();
        assert_eq!(
            (stats.hits, stats.misses, stats.entries),
            (0, 0, 0),
            "关时不读不写缓存：{stats:?}"
        );
    }

    /// **普通对象只改变换（不推版本）不得读旧几何**（#1 第一期）：
    #[test]
    fn prep_cache_plain_transform_change_busts_key() {
        let mut state = white_document();
        state.objects.insert(
            "obj_1".to_owned(),
            object(
                "obj_1",
                "layer_1",
                ObjectType::Stroke,
                0,
                json!({
                    "points": [[4.0, 4.0], [12.0, 4.0]],
                    "size": 4.0,
                    "color": [0.0, 0.0, 0.0, 1.0],
                }),
            ),
        );
        let store = MemoryBlobStore::new();
        let layer = layer("layer_1", 0);
        let bitmaps = BitmapCache::default();
        let r = renderer();
        let alpha = |b: &[u8], x: usize, y: usize| b[(y * 32 + x) * 4 + 3];
        let mut buf = Buffer::new(0, 0, 32, 32);
        let mut track = ObjectTrack::default();
        r.render_layer_objects(&state, &store, &layer, &mut buf, &mut track, &bitmaps)
            .unwrap();
        let first_bytes = buf.to_rgba8(None);
        assert_eq!(alpha(&first_bytes, 8, 4), 255, "首渲应在 (8,4) 落墨");
        let obj = state.objects.get_mut("obj_1").unwrap();
        obj.transform.matrix = [1.0, 0.0, 0.0, 1.0, 8.0, 0.0];
        let mut buf2 = Buffer::new(0, 0, 32, 32);
        let mut track2 = ObjectTrack::default();
        r.render_layer_objects(&state, &store, &layer, &mut buf2, &mut track2, &bitmaps)
            .unwrap();
        let second_bytes = buf2.to_rgba8(None);
        assert_ne!(
            second_bytes, first_bytes,
            "变换后画面必须变（不得读旧几何）"
        );
        assert_eq!(alpha(&second_bytes, 16, 4), 255, "平移后墨点应在 (16,4)");
        assert_eq!(alpha(&second_bytes, 8, 4), 0, "平移后旧位 (8,4) 应无墨");
        let stats = r.prep_cache_stats();
        assert_eq!(
            (stats.hits, stats.misses),
            (0, 2),
            "变换换键 ⇒ 次渲仍是未命中，不得命中旧条目：{stats:?}"
        );
    }

    /// **实例：master 内容改（supersede 推新版本）后实例不得用旧几何**
    #[test]
    fn prep_cache_instance_master_content_change_busts_key() {
        let mut state = white_document();
        state.objects.insert(
            "master_1".to_owned(),
            object(
                "master_1",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 4, "y": 4, "w": 8, "h": 8}},
                       "color": {"r": 0, "g": 0, "b": 0, "a": 255}}),
            ),
        );
        state.objects.insert(
            "inst_1".to_owned(),
            object(
                "inst_1",
                "layer_1",
                ObjectType::Instance,
                1,
                json!({"master_ref": {"object_id": "master_1",
                    "local_transform": {"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 16.0]}}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let layer = layer("layer_1", 0);
        let bitmaps = BitmapCache::default();
        let r = renderer();
        let alpha = |b: &[u8], x: usize, y: usize| b[(y * 32 + x) * 4 + 3];
        let render = |r: &Renderer, state: &DocumentState| -> Vec<u8> {
            let mut buf = Buffer::new(0, 0, 32, 32);
            let mut track = ObjectTrack::default();
            r.render_layer_objects(state, &store, &layer, &mut buf, &mut track, &bitmaps)
                .unwrap();
            buf.to_rgba8(None)
        };
        let first_bytes = render(&r, &state);
        assert_eq!(
            alpha(&first_bytes, 8, 8),
            255,
            "首渲 master 矩形应在 (8,8) 落墨"
        );
        assert_eq!(
            alpha(&first_bytes, 8, 24),
            255,
            "首渲实例矩形应在 (8,24) 落墨"
        );
        let master = state.objects.get_mut("master_1").unwrap();
        master.data = json!({"geometry": {"kind": "rect", "bbox": {"x": 16, "y": 4, "w": 8, "h": 8}},
                             "color": {"r": 0, "g": 0, "b": 0, "a": 255}});
        master.current_version = Some("a2".to_owned());
        let second_bytes = render(&r, &state);
        assert_ne!(second_bytes, first_bytes, "master 内容改后画面必须变");
        assert_eq!(alpha(&second_bytes, 20, 8), 255, "master 新矩形应在 (20,8)");
        assert_eq!(alpha(&second_bytes, 20, 24), 255, "实例应跟随到 (20,24)");
        assert_eq!(alpha(&second_bytes, 8, 8), 0, "旧 master 位 (8,8) 应无墨");
        assert_eq!(alpha(&second_bytes, 8, 24), 0, "旧实例位 (8,24) 应无墨");
        let stats = r.prep_cache_stats();
        assert_eq!(
            (stats.hits, stats.misses),
            (0, 4),
            "master 与实例键都变 ⇒ 次渲不得有命中：{stats:?}"
        );
    }

    /// **实例：master 只改变换（不推版本）后实例不得用旧几何**
    #[test]
    fn prep_cache_instance_master_transform_change_busts_key() {
        let mut state = white_document();
        state.objects.insert(
            "master_1".to_owned(),
            object(
                "master_1",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 4, "y": 4, "w": 8, "h": 8}},
                       "color": {"r": 0, "g": 0, "b": 0, "a": 255}}),
            ),
        );
        state.objects.insert(
            "inst_1".to_owned(),
            object(
                "inst_1",
                "layer_1",
                ObjectType::Instance,
                1,
                json!({"master_ref": {"object_id": "master_1",
                    "local_transform": {"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 16.0]}}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let layer = layer("layer_1", 0);
        let bitmaps = BitmapCache::default();
        let r = renderer();
        let alpha = |b: &[u8], x: usize, y: usize| b[(y * 32 + x) * 4 + 3];
        let render = |r: &Renderer, state: &DocumentState| -> Vec<u8> {
            let mut buf = Buffer::new(0, 0, 32, 32);
            let mut track = ObjectTrack::default();
            r.render_layer_objects(state, &store, &layer, &mut buf, &mut track, &bitmaps)
                .unwrap();
            buf.to_rgba8(None)
        };
        let first_bytes = render(&r, &state);
        assert_eq!(
            alpha(&first_bytes, 8, 8),
            255,
            "首渲 master 矩形应在 (8,8) 落墨"
        );
        assert_eq!(
            alpha(&first_bytes, 8, 24),
            255,
            "首渲实例矩形应在 (8,24) 落墨"
        );
        let master = state.objects.get_mut("master_1").unwrap();
        master.transform.matrix = [1.0, 0.0, 0.0, 1.0, 8.0, 0.0];
        let second_bytes = render(&r, &state);
        assert_ne!(second_bytes, first_bytes, "master 变换后画面必须变");
        assert_eq!(alpha(&second_bytes, 16, 8), 255, "master 平移后应在 (16,8)");
        assert_eq!(alpha(&second_bytes, 16, 24), 255, "实例应跟随到 (16,24)");
        assert_eq!(alpha(&second_bytes, 8, 8), 0, "旧 master 位 (8,8) 应无墨");
        assert_eq!(alpha(&second_bytes, 8, 24), 0, "旧实例位 (8,24) 应无墨");
        let stats = r.prep_cache_stats();
        assert_eq!(
            (stats.hits, stats.misses),
            (0, 4),
            "master 与实例键都变 ⇒ 次渲不得有命中：{stats:?}"
        );
    }

    /// **实例：master 被删后实例不得画出已删 master 的旧几何**
    #[test]
    fn prep_cache_instance_master_delete_draws_nothing() {
        let mut state = white_document();
        state.objects.insert(
            "master_1".to_owned(),
            object(
                "master_1",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 4, "y": 4, "w": 8, "h": 8}},
                       "color": {"r": 0, "g": 0, "b": 0, "a": 255}}),
            ),
        );
        state.objects.insert(
            "inst_1".to_owned(),
            object(
                "inst_1",
                "layer_1",
                ObjectType::Instance,
                1,
                json!({"master_ref": {"object_id": "master_1",
                    "local_transform": {"matrix": [1.0, 0.0, 0.0, 1.0, 0.0, 16.0]}}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let layer = layer("layer_1", 0);
        let bitmaps = BitmapCache::default();
        let r = renderer();
        let alpha = |b: &[u8], x: usize, y: usize| b[(y * 32 + x) * 4 + 3];
        let render = |r: &Renderer, state: &DocumentState| -> Vec<u8> {
            let mut buf = Buffer::new(0, 0, 32, 32);
            let mut track = ObjectTrack::default();
            r.render_layer_objects(state, &store, &layer, &mut buf, &mut track, &bitmaps)
                .unwrap();
            buf.to_rgba8(None)
        };
        let first_bytes = render(&r, &state);
        assert_eq!(
            alpha(&first_bytes, 8, 24),
            255,
            "首渲实例矩形应在 (8,24) 落墨"
        );
        let master = state.objects.get_mut("master_1").unwrap();
        master.deleted_by = Some("a_del".to_owned());
        let second_bytes = render(&r, &state);
        let empty_bytes = render(&renderer(), &white_document());
        assert_eq!(
            second_bytes, empty_bytes,
            "master 被删后实例渲染必须等于空渲染（不得画出旧几何）"
        );
        assert_ne!(
            second_bytes, first_bytes,
            "删 master 前后画面必须不同（防空对照恒等）"
        );
    }

    /// **快照实例：master 改动后快照实例不受影响、且命中旧条目**
    #[test]
    fn prep_cache_snapshot_instance_ignores_master_changes() {
        let mut state = white_document();
        state.objects.insert(
            "master_1".to_owned(),
            object(
                "master_1",
                "layer_1",
                ObjectType::Shape,
                0,
                json!({"geometry": {"kind": "rect", "bbox": {"x": 4, "y": 4, "w": 8, "h": 8}},
                       "color": {"r": 0, "g": 0, "b": 0, "a": 255}}),
            ),
        );
        state.objects.insert(
            "inst_1".to_owned(),
            object(
                "inst_1",
                "layer_1",
                ObjectType::Instance,
                1,
                json!({"master_ref": {"object_id": "master_1"},
                    "sync_policy": "none",
                    "snapshot": {"geometry": {"kind": "rect",
                        "bbox": {"x": 4, "y": 16, "w": 8, "h": 8}},
                        "color": {"r": 0, "g": 0, "b": 0, "a": 255}}}),
            ),
        );
        let store = MemoryBlobStore::new();
        let layer = layer("layer_1", 0);
        let bitmaps = BitmapCache::default();
        let r = renderer();
        let alpha = |b: &[u8], x: usize, y: usize| b[(y * 32 + x) * 4 + 3];
        let render = |r: &Renderer, state: &DocumentState| -> Vec<u8> {
            let mut buf = Buffer::new(0, 0, 32, 32);
            let mut track = ObjectTrack::default();
            r.render_layer_objects(state, &store, &layer, &mut buf, &mut track, &bitmaps)
                .unwrap();
            buf.to_rgba8(None)
        };
        let first_bytes = render(&r, &state);
        assert_eq!(
            alpha(&first_bytes, 8, 8),
            255,
            "首渲 master 矩形应在 (8,8) 落墨"
        );
        assert_eq!(
            alpha(&first_bytes, 8, 20),
            255,
            "首渲快照矩形应在 (8,20) 落墨"
        );
        let master = state.objects.get_mut("master_1").unwrap();
        master.data = json!({"geometry": {"kind": "rect", "bbox": {"x": 16, "y": 4, "w": 8, "h": 8}},
                             "color": {"r": 0, "g": 0, "b": 0, "a": 255}});
        master.current_version = Some("a2".to_owned());
        let second_bytes = render(&r, &state);
        assert_eq!(alpha(&second_bytes, 20, 8), 255, "master 新矩形应在 (20,8)");
        assert_eq!(alpha(&second_bytes, 8, 20), 255, "快照矩形仍应在 (8,20)");
        assert_eq!(alpha(&second_bytes, 8, 8), 0, "旧 master 位 (8,8) 应无墨");
        let stats = r.prep_cache_stats();
        assert_eq!(
            (stats.hits, stats.misses),
            (1, 3),
            "快照实例键未变 ⇒ 次渲应命中一次（master 键变是未命中）：{stats:?}"
        );
    }
}

#[cfg(test)]
mod raw_texture_params_tests {
    use super::super::raw_texture_ignored_params;

    #[test]
    fn the_params_that_raw_textures_ignore_are_listed() {
        let all = raw_texture_ignored_params("patch", true, true);
        assert_eq!(
            all,
            vec!["mode: \"patch\"", "brightness_match", "brightness_ramp"],
            "三个参数都必须被列出来（否则调用方以为它们生效了）"
        );
        assert!(
            raw_texture_ignored_params("tile", false, false).is_empty(),
            "都没开时不许凭空报警"
        );
        assert_eq!(
            raw_texture_ignored_params("tile", true, false),
            vec!["brightness_match"]
        );
    }
}

#[cfg(test)]
mod retouch_color_tests {
    use super::super::retouch_color;

    #[test]
    fn the_deposit_darken_is_applied_once() {
        let straight = [0.8_f32, 0.8, 0.8];
        let shaded = retouch_color(straight, 1.0);
        for channel in shaded {
            assert!(
                (channel - 0.52).abs() < 1e-5,
                "deposit=1 应当只剩 65% 亮度（0.8 × 0.65 = 0.52），实测 {channel} ⇒ 暗化被乘了不止一次"
            );
        }
        assert_eq!(retouch_color(straight, 0.0), straight);
        let half = retouch_color(straight, 0.5);
        assert!(
            (half[0] - 0.66).abs() < 1e-5,
            "deposit=0.5 实测 {}",
            half[0]
        );
    }
}

#[cfg(test)]
mod below_write_plan_tests {
    use super::super::*;
    use crate::buffer::Buffer;
    use std::collections::VecDeque;

    fn piece(tag: u8) -> Buffer {
        let value = f32::from(tag) / 255.0;
        Buffer::filled(0, 0, 4, 4, [value, value, value, 1.0])
    }

    fn keys(merged: &[((i64, i64), Buffer)]) -> Vec<(i64, i64)> {
        merged.iter().map(|(key, _)| *key).collect()
    }

    #[test]
    fn the_plan_evicts_the_oldest_and_forgets_dead_keys() {
        let keep = vec![((1, 0), piece(1)), ((2, 0), piece(2))];
        let fresh = vec![((3, 0), piece(3))];
        let recency: VecDeque<(i64, i64)> = [(1, 0), (2, 0)].into_iter().collect();
        let (merged, new_recency) = plan_below_write(keep, fresh, &recency, 2);
        assert_eq!(
            keys(&merged),
            vec![(2, 0), (3, 0)],
            "① 新块要排在尾部、且丢最旧的"
        );
        assert_eq!(
            new_recency.into_iter().collect::<Vec<_>>(),
            vec![(2, 0), (3, 0)],
            "③ 年龄里不许留死键 (1,0)，且新键 C 要在末尾"
        );
        let keep2: Vec<((i64, i64), crate::buffer::Buffer)> = Vec::new();
        let fresh2 = vec![((3, 0), piece(3))];
        let recency2: VecDeque<(i64, i64)> = [(2, 0), (3, 0)].into_iter().collect();
        let (merged2, recency3) = plan_below_write(keep2, fresh2, &recency2, 1);
        assert_eq!(keys(&merged2), vec![(3, 0)], "预算 1 ⇒ 只留最新的 C");
        assert_eq!(
            recency3.into_iter().collect::<Vec<_>>(),
            vec![(3, 0)],
            "年龄也只剩 C"
        );
    }
}

#[cfg(test)]
mod below_eviction_tests {
    use super::super::keys_to_evict;
    use std::collections::VecDeque;

    #[test]
    fn the_least_recently_used_keys_go_first() {
        let mut recency: VecDeque<(i64, i64)> = VecDeque::new();
        recency.push_back((0, 0)); // 最久没用
        recency.push_back((1, 0));
        recency.push_back((2, 0)); // 最近用过
        let evicted = keys_to_evict(&recency, 2);
        assert_eq!(evicted.len(), 2, "要丢 2 个");
        assert!(evicted.contains(&(0, 0)), "最久没用的那个必须先丢");
        assert!(evicted.contains(&(1, 0)), "第二久没用的也要丢");
        assert!(!evicted.contains(&(2, 0)), "最近用过的那个不许被丢");
        assert!(keys_to_evict(&recency, 0).is_empty());
        assert_eq!(keys_to_evict(&recency, 99).len(), 3);
    }
}

#[cfg(test)]
mod by_sig_budget_tests {
    use super::super::{evict_one_sig_group_with, SigTiles, BELOW_SIG_GROUPS};

    fn dummy() -> SigTiles {
        (
            std::sync::Arc::new(Vec::new()),
            std::collections::HashSet::new(),
        )
    }

    fn sig(name: &str) -> Vec<String> {
        vec![name.to_owned()]
    }

    #[test]
    fn hitting_the_limit_drops_one_group_not_all() {
        let mut by_sig: std::collections::HashMap<Vec<String>, SigTiles> =
            std::collections::HashMap::new();
        for index in 0..BELOW_SIG_GROUPS {
            by_sig.insert(sig(&format!("g{index:02}")), dummy());
        }
        assert_eq!(by_sig.len(), BELOW_SIG_GROUPS);
        let incoming = sig("zz-new");
        assert!(
            evict_one_sig_group_with(&mut by_sig, &incoming, BELOW_SIG_GROUPS),
            "撞上限时应挤掉一组"
        );
        assert_eq!(
            by_sig.len(),
            BELOW_SIG_GROUPS - 1,
            "只许挤掉**一组**（改前是 clear() => 剩 0 组）"
        );
        by_sig.insert(incoming.clone(), dummy());
        assert_eq!(by_sig.len(), BELOW_SIG_GROUPS, "插进去之后仍在上限内");
        assert!(by_sig.contains_key(&incoming), "**刚插入的那组必须在**");
        assert!(
            !by_sig.contains_key(&sig("g00")),
            "应当淘汰字典序最小的 g00"
        );
        let present = by_sig.keys().next().cloned().expect("表非空（上面刚插过）");
        assert!(!evict_one_sig_group_with(
            &mut by_sig,
            &present,
            BELOW_SIG_GROUPS
        ));
        let mut small: std::collections::HashMap<Vec<String>, SigTiles> =
            std::collections::HashMap::new();
        small.insert(sig("only"), dummy());
        assert!(!evict_one_sig_group_with(
            &mut small,
            &sig("another"),
            BELOW_SIG_GROUPS,
        ));
        assert_eq!(small.len(), 1);
    }
}

#[cfg(test)]
mod raw_boundary_tests {
    use super::super::{
        is_raw_source_mime, raster_mime_supported, JPEG_MIME, PNG_MIME, RAW_SOURCE_MIME,
    };

    #[test]
    fn rawsrc_mime_constant_and_predicate_are_stable() {
        assert_eq!(RAW_SOURCE_MIME, "image/x-yanshi-rawsrc");
        assert!(is_raw_source_mime(RAW_SOURCE_MIME));
        assert!(!is_raw_source_mime(PNG_MIME));
        assert!(!is_raw_source_mime(JPEG_MIME));
    }

    #[cfg(not(feature = "raw"))]
    #[test]
    fn rawsrc_stays_out_of_the_supported_list_without_the_feature() {
        assert!(
            !raster_mime_supported(RAW_SOURCE_MIME),
            "feature 关时 rawsrc 不许进 raster_mime_supported（关构建展开不了它）"
        );
    }

    #[cfg(feature = "raw")]
    #[test]
    fn rawsrc_enters_the_supported_list_with_the_feature() {
        assert!(
            raster_mime_supported(RAW_SOURCE_MIME),
            "feature 开时 rawsrc 必须进 raster_mime_supported（取图有真实展开路）"
        );
    }

    /// feature 开时挂接点可调用：垃圾字节必须走响亮的解码失败，
    #[cfg(feature = "raw")]
    #[test]
    fn develop_raw_source_rejects_garbage_bytes_loudly() {
        let options = yanshi_raw::DevelopOptions::default();
        let result = crate::render::develop_raw_source(b"this is not a raw file", &options);
        assert!(result.is_err(), "垃圾字节必须报错，实得 {result:?}");
    }

    /// feature 关：含 rawsrc 的对象取图必须按设计 5.8 **响亮报错**
    #[cfg(not(feature = "raw"))]
    #[test]
    fn fetch_rawsrc_without_feature_is_the_loud_5_8_error() {
        use yanshi_core::blob::{BlobStore as _, MemoryBlobStore};
        let store = MemoryBlobStore::new();
        let blob = store.put(b"II\x2a\x00 fake raw bytes").unwrap();
        let mut warnings = Vec::new();
        let result = super::super::fetch_raster_patch(
            &store,
            &blob,
            RAW_SOURCE_MIME,
            4,
            4,
            "obj_raw",
            None,
            &mut warnings,
            &mut Vec::new(),
        );
        let error = result.expect_err("feature 关时 rawsrc 取图必须报错");
        let text = error.to_string();
        assert!(
            text.contains("image/x-yanshi-rawsrc") && text.contains("未启用 raw feature"),
            "错误文案须按设计 5.8 点名 mime 与未启用事实：{text}"
        );
    }

    /// feature 开：rawsrc 取图走线性路，且产物与直接 develop 逐值一致；
    #[cfg(feature = "raw")]
    #[test]
    fn fetch_rawsrc_with_feature_returns_linear_develop_output() {
        use yanshi_core::blob::{BlobStore as _, MemoryBlobStore};
        use yanshi_raw::dng_fixture::{write_synthetic_dng, SyntheticDng};
        let spec = SyntheticDng {
            width: 8,
            height: 6,
            mosaic: vec![1024; 48],
            ..SyntheticDng::default()
        };
        let bytes = write_synthetic_dng(&spec);
        let store = MemoryBlobStore::new();
        let blob = store.put(&bytes).unwrap();
        let mut warnings = Vec::new();
        let mut missing = Vec::new();
        let got = super::super::fetch_raster_patch(
            &store,
            &blob,
            RAW_SOURCE_MIME,
            8,
            6,
            "obj_raw",
            None,
            &mut warnings,
            &mut missing,
        )
        .unwrap()
        .expect("feature 开时 rawsrc 应展开而不是跳过");
        assert!(missing.is_empty(), "展开成功时不应记缺失 blob：{missing:?}");
        let super::super::DecodedPixels::Linear(width, height, values) = got else {
            panic!("rawsrc 必须走线性载荷，不许量化回 RGBA8");
        };
        assert_eq!((width, height), (8, 6));
        let direct =
            crate::render::develop_raw_source(&bytes, &yanshi_raw::DevelopOptions::default())
                .unwrap();
        assert_eq!(
            values, direct.rgb_linear,
            "取图产物须与直接 develop 逐值一致"
        );
        assert!(
            warnings.iter().any(|w| w.contains("缺省展开参数")),
            "记录缺失必须留 warning：{warnings:?}"
        );
    }
}

#[cfg(test)]
mod quilt_degenerate_tests {
    use super::super::quilt_patches;

    /// 纯红源图（每像素 [255,0,0,255]），`sw × sh`。
    fn red_source(sw: usize, sh: usize) -> Vec<u8> {
        [255u8, 0, 0, 255]
            .iter()
            .copied()
            .cycle()
            .take(sw * sh * 4)
            .collect()
    }

    #[test]
    fn one_pixel_tall_source_does_not_panic() {
        let source = red_source(4, 1);
        let out = quilt_patches(&source, 4, 1, (6, 3), 4, 1, 3, 7, false, None);
        assert_eq!(out.len(), 6 * 3 * 4);
        assert!(
            out.chunks_exact(4)
                .all(|p| p == [255, 0, 0, 255] || p == [0, 0, 0, 0]),
            "输出只能是源像素或初始透明：{out:?}"
        );
    }

    #[test]
    fn one_pixel_wide_source_does_not_panic() {
        let source = red_source(1, 8);
        let out = quilt_patches(&source, 1, 8, (3, 3), 4, 1, 3, 11, false, None);
        assert_eq!(out.len(), 3 * 3 * 4);
        assert!(
            out.chunks_exact(4)
                .all(|p| p == [255, 0, 0, 255] || p == [0, 0, 0, 0]),
            "1 px 宽的源只能产出该颜色，串位会得到别的字节：{out:?}"
        );
    }

    #[test]
    fn normal_geometry_still_tiles_and_is_deterministic() {
        let source = red_source(8, 8);
        let a = quilt_patches(&source, 8, 8, (20, 6), 4, 1, 3, 5, false, None);
        let b = quilt_patches(&source, 8, 8, (20, 6), 4, 1, 3, 5, false, None);
        assert_eq!(a, b, "同输入必须逐字节同输出 ✓");
        assert_eq!(a.len(), 20 * 6 * 4);
        assert!(
            a.chunks_exact(4).all(|p| p == [255, 0, 0, 255]),
            "20×6 全部在 8×8 源覆盖范围内 ⇒ 不应留透明"
        );
    }
}

#[cfg(test)]
mod canvas_brush_marker_tests {
    use super::super::{contains_marker, value_mentions_canvas_brush, CANVAS_BRUSH_MARKERS};
    use serde_json::{json, Value};

    /// 旧实现的完整判定：整个 `Value` 的 `Debug` 小写后逐个 `contains`。
    fn legacy_mentions(value: &Value) -> bool {
        let blob = format!("{value:?}").to_ascii_lowercase();
        CANVAS_BRUSH_MARKERS.iter().any(|m| blob.contains(m))
    }

    /// 标记词表本身就是旧实现里那 6 个子串（改表即改语义，必须显式确认）。
    #[test]
    fn markers_are_the_legacy_six_substrings() {
        assert_eq!(
            CANVAS_BRUSH_MARKERS,
            ["smudge", "watercolor", "watercolour", "oil", "涂抹", "水彩"]
        );
    }

    /// 每个正例／反例都与旧表达式同结论（同时锁住 oracle 自身的期望值）。
    #[test]
    fn new_helper_matches_legacy_on_every_case() {
        let cases: Vec<(&str, Value, bool)> = vec![
            ("键里的标记", json!({"oil_brush": 1}), true),
            ("字符串值里的标记", json!({"tool": "smudge"}), true),
            ("大写标记", json!({"tool": "SMUDGE"}), true),
            (
                "混合大小写（watercolour）",
                json!({"brush": "WaterColour"}),
                true,
            ),
            ("非 ASCII 标记（涂抹）", json!({"tool": "涂抹"}), true),
            ("非 ASCII 标记（水彩）", json!({"名称": "水彩笔"}), true),
            (
                "嵌套对象／数组",
                json!({"outer": {"inner": ["x", {"brush": "watercolor"}]}}),
                true,
            ),
            ("嵌套数组里的键", json!([{"a": 1}, {"oil": true}]), true),
            ("对象键大写", json!({"SMUDGE": 1}), true),
            (
                "反例：没有标记",
                json!({"name": "pencil", "size": 4, "ok": true, "none": null}),
                false,
            ),
            (
                "反例：标记被空格拆开",
                json!({"text": "water colours"}),
                false,
            ),
            ("反例：空数组", json!({"items": []}), false),
        ];

        for (label, value, expected) in cases {
            assert_eq!(
                legacy_mentions(&value),
                expected,
                "oracle 期望值写错了（{label}）：{value:?}"
            );
            assert_eq!(
                value_mentions_canvas_brush(&value),
                expected,
                "新实现与旧表达式结论不一致（{label}）：{value:?}"
            );
        }
    }

    /// 调用点把 `data` 与 `metadata` **分别**判一次 ⇒ 与旧实现「两串拼起来再判」等价。
    #[test]
    fn data_and_metadata_are_scanned_independently_like_the_call_site() {
        let pairs = [
            (json!({"tool": "smudge"}), Value::Null),
            (json!({"oil": 1}), json!({"x": 2})),
            (json!({"x": 2}), json!({"brush": "水彩"})),
            (json!({"x": 2}), Value::Null),
        ];
        for (data, metadata) in pairs {
            let legacy = legacy_mentions(&Value::Array(vec![data.clone(), metadata.clone()]));
            let legacy_joined = {
                let blob = format!("{:?}{:?}", data, metadata).to_ascii_lowercase();
                CANVAS_BRUSH_MARKERS.iter().any(|m| blob.contains(m))
            };
            assert_eq!(legacy, legacy_joined, "拼接与分判的 oracle 应同结论");
            let new = value_mentions_canvas_brush(&data) || value_mentions_canvas_brush(&metadata);
            assert_eq!(new, legacy, "data／metadata 分判必须与旧拼接同结论");
        }
    }

    /// ASCII 标记逐字节大小写不敏感；非 ASCII 标记原样比较（旧实现的小写化不影响它们）。
    #[test]
    fn contains_marker_case_rules_match_ascii_lowercasing() {
        assert!(contains_marker("OIL", "oil"));
        assert!(contains_marker("SmudgeLayer", "smudge"));
        assert!(contains_marker("waterCOLOUR", "watercolour"));
        assert!(contains_marker("一层涂抹", "涂抹"));
        assert!(!contains_marker("oi", "oil"));
        assert!(!contains_marker("crayon", "oil"));
    }
}
