use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scene_atoms() -> Vec<Value> {
        vec![
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA01", "seq": 1, "kind": "create_document",
                   "actor": "human:1", "session": "s", "timestamp": 1,
                   "payload": {"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                               "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}),
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA02", "seq": 2, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 2,
                   "payload": {"layer_id": "layer_1", "name": "ink"}}),
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA03", "seq": 3, "kind": "draw_stroke",
                   "actor": "human:1", "session": "s", "timestamp": 3,
                   "payload": {"object_id": "obj_1", "layer_id": "layer_1",
                               "data": {"points": [[10.0, 10.0], [110.0, 40.0]], "size": 6.0,
                                        "color": [30, 30, 40, 255]}}}),
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA04", "seq": 4, "kind": "draw_shape",
                   "actor": "human:1", "session": "s", "timestamp": 4,
                   "payload": {"object_id": "obj_2", "layer_id": "layer_1",
                               "data": {"geometry": {"kind": "rect", "bbox": {"x": 20, "y": 60, "w": 40, "h": 30}},
                                        "color": "#c0392b"}}}),
        ]
    }

    fn kernel_with(atoms: &[Value], memory_limit: usize) -> Kernel {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, memory_limit).unwrap();
        for atom in atoms {
            kernel
                .apply_atom_json(&atom.to_string())
                .unwrap_or_else(|error| panic!("应用原子失败：{error:?}"));
        }
        kernel
    }

    #[test]
    fn applies_atoms_incrementally_and_matches_full_fold() {
        let atoms = scene_atoms();
        let kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        assert_eq!(kernel.head_seq(), 4);
        assert_eq!(kernel.state().objects.len(), 2);
        assert_eq!(kernel.state().layers.len(), 2);

        let mut full = Kernel::new("doc_1", 32, 128, 128, DEFAULT_MEMORY_LIMIT).unwrap();
        let array = serde_json::to_string(&atoms).unwrap();
        full.load_atoms_json(&array).unwrap();
        assert_eq!(
            serde_json::to_value(full.state()).unwrap(),
            serde_json::to_value(kernel.state()).unwrap()
        );
        assert_eq!(full.head_seq(), kernel.head_seq());
    }

    #[test]
    fn duplicate_and_out_of_order_atoms_are_handled() {
        let atoms = scene_atoms();
        let mut kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);

        let report = kernel.apply_atom_json(&atoms[2].to_string()).unwrap();
        assert_eq!(report["report"]["duplicate"], json!(true));
        assert_eq!(kernel.head_seq(), 4);
        assert_eq!(kernel.stats().duplicates, 1);

        let mut skipped = atoms[3].clone();
        skipped["id"] = json!("01AAAAAAAAAAAAAAAAAAAAAAAA09");
        skipped["seq"] = json!(9);
        let error = kernel.apply_atom_json(&skipped.to_string()).unwrap_err();
        assert_eq!(error.code, "out_of_order");
        assert!(error.to_json()["retryable"].as_bool().unwrap());
        assert_eq!(kernel.head_seq(), 4, "拒绝的原子不应进入本地日志");
    }

    #[test]
    fn revert_suppresses_and_reapply_restores_locally() {
        let mut atoms = scene_atoms();
        atoms.push(
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA05", "seq": 5, "kind": "revert",
                          "actor": "human:1", "session": "s", "timestamp": 5,
                          "payload": {"target": "01AAAAAAAAAAAAAAAAAAAAAAAA03"}}),
        );
        let mut kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        assert!(kernel.suppressed().contains("01AAAAAAAAAAAAAAAAAAAAAAAA03"));

        atoms.push(
            json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA06", "seq": 6, "kind": "reapply",
                          "actor": "human:1", "session": "s", "timestamp": 6,
                          "payload": {"target": "01AAAAAAAAAAAAAAAAAAAAAAAA03"}}),
        );
        let reapply = atoms.last().unwrap().clone();
        kernel.apply_atom_json(&reapply.to_string()).unwrap();
        assert!(kernel.suppressed().is_empty(), "reapply 后恢复");
    }

    #[test]
    fn watermark_auto_evicts_without_js_and_keeps_pixels_identical() {
        let atoms = scene_atoms();
        let tiny = 2 * 32 * 32 * 8;
        let mut kernel = kernel_with(&atoms, tiny);
        kernel.set_viewport(Bbox::new(0.0, 0.0, 64.0, 64.0));

        let first = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        assert!(
            kernel.stats().auto_evictions > 0,
            "达到 90% 水位应自动淘汰：{:?}",
            kernel.stats()
        );
        assert!(kernel.stats().used_bytes <= kernel.memory_limit());

        let generous = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let mut generous = generous;
        let second = generous
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        assert_eq!(
            first.png, second.png,
            "水位淘汰后的渲染必须与宽预算渲染 bit-exact"
        );
        assert_eq!(first.rgba8, second.rgba8);
        assert!(kernel.stats().watermark <= 0.9);
    }

    #[test]
    fn evict_outside_viewport_is_driven_by_js_and_reports_counts() {
        let atoms = scene_atoms();
        let mut kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let before = kernel.stats().tiles;
        assert!(before > 1, "128×128 至少两块 tile：{before}");

        let evicted = kernel.evict_outside_viewport(Bbox::new(0.0, 0.0, 32.0, 32.0));
        assert!(evicted > 0);
        assert_eq!(kernel.stats().tiles, before - evicted);
        assert!(kernel.stats().cache_evictions >= evicted as u64);

        let after = kernel
            .render_region(Bbox::new(0.0, 0.0, 32.0, 32.0))
            .unwrap();
        let mut reference = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let full = reference
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let expected: Vec<u8> = (0..32)
            .flat_map(|y| {
                let start = ((y * 128) * 4) as usize;
                full.rgba8[start..start + 32 * 4].to_vec()
            })
            .collect();
        assert_eq!(after.rgba8, expected, "视口内像素应与整幅渲染一致");
    }

    /// Phase 2 出口条件：客户端（按 tile 组合）与服务端（整幅区域渲染）必须 bit-exact。
    #[test]
    fn tile_composed_render_is_bit_exact_with_whole_region_render() {
        use yanshi_core::blob::MemoryBlobStore;
        use yanshi_render::render::Renderer;
        use yanshi_render::tile::TileGrid;

        let atoms = scene_atoms();
        let kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let state = kernel.state();

        for tile_size in [32u32, 64] {
            let grid = TileGrid::new(tile_size, state.width, state.height).unwrap();
            let mut server_side = Renderer::with_budget(grid, DEFAULT_MEMORY_LIMIT);
            let whole = server_side
                .render_region(
                    state,
                    &MemoryBlobStore::new(),
                    Bbox::new(0.0, 0.0, state.width as f64, state.height as f64),
                )
                .unwrap();

            let mut client_side = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
            let composed = client_side
                .render_region(Bbox::new(0.0, 0.0, state.width as f64, state.height as f64))
                .unwrap();

            assert_eq!(whole.width, composed.width);
            assert_eq!(whole.height, composed.height);
            assert_eq!(
                whole.rgba8, composed.rgba8,
                "tile_size={tile_size}：服务端整幅渲染与客户端按 tile 组合必须逐字节一致"
            );
        }
    }

    /// 待提交覆盖层：笔迹随指针增长可见，且**完全不动原子日志**。
    #[test]
    fn preview_overlay_grows_without_touching_the_atom_log() {
        let atoms = scene_atoms();
        let mut kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let log_before = kernel.log().len();
        let head_before = kernel.head_seq();

        let stroke = |points: serde_json::Value| {
            json!({
                "id": "preview",
                "layer_id": "layer_1",
                "type": "stroke",
                "visible": true,
                "data": {"points": points, "size": 6.0, "color": [20, 20, 30, 255]},
            })
            .to_string()
        };

        let first = kernel
            .set_preview_object(&stroke(json!([[10.0, 10.0], [40.0, 20.0]])))
            .unwrap()
            .expect("应返回重绘区域");
        assert!(kernel.has_preview());
        let painted = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let sample = |rgba: &[u8], x: u32, y: u32| {
            let index = ((y * 128 + x) * 4) as usize;
            rgba[index]
        };
        let dark = |rgba: &[u8], y: u32| (0..128).filter(|x| sample(rgba, *x, y) < 200).count();
        let dark_before = dark(&painted.rgba8, 15);
        assert!(dark_before > 0, "第一段应画出来");

        let second = kernel
            .set_preview_object(&stroke(json!([[10.0, 10.0], [110.0, 90.0]])))
            .unwrap()
            .expect("应返回重绘区域");
        assert!(
            second.w > first.w || second.h > first.h,
            "并集区域应覆盖增长后的笔迹：{first:?} → {second:?}"
        );
        let painted = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let dark_after = dark(&painted.rgba8, 15) + dark(&painted.rgba8, 40);
        assert!(
            dark_after > dark_before,
            "笔迹应随指针增长：{dark_before} → {dark_after}"
        );

        assert_eq!(kernel.log().len(), log_before, "覆盖层不得写入原子日志");
        assert_eq!(kernel.head_seq(), head_before);

        let cleared = kernel.clear_preview().expect("应返回重绘区域");
        assert!(!kernel.has_preview());
        assert!(cleared.w > 0.0);
        let after = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        let mut baseline = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let baseline = baseline
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        assert_eq!(after.rgba8, baseline.rgba8, "清除覆盖层后应回到提交状态");
        assert_eq!(kernel.log().len(), log_before);
    }

    /// 增量盖章路径：逐帧延长笔迹后，像素必须与「一次性整段覆盖层」一致（允许接缝处极小差异）。
    #[test]
    fn incremental_preview_stroke_matches_single_shot_overlay() {
        let atoms = scene_atoms();
        let stroke = |points: Vec<[f64; 2]>| {
            json!({
                "layer_id": "layer_1",
                "type": "stroke",
                "data": {"points": points, "size": 6.0, "color": [20, 20, 30, 255], "hardness": 0.7},
            })
            .to_string()
        };
        let full_points: Vec<[f64; 2]> = (0..9)
            .map(|i| [10.0 + i as f64 * 11.0, 20.0 + i as f64 * 9.0])
            .collect();

        let mut incremental = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        for count in 1..=full_points.len() {
            incremental
                .extend_preview_stroke(&stroke(full_points[..count].to_vec()))
                .unwrap();
            if std::env::var("YANSHI_DEBUG_PROBE").is_ok() {
                let probe = incremental
                    .render_region(Bbox::new(36.0, 15.0, 1.0, 1.0))
                    .unwrap();
                println!(
                    "  帧 {count}: 场景(36,15) = {:?}",
                    [
                        probe.rgba8[0],
                        probe.rgba8[1],
                        probe.rgba8[2],
                        probe.rgba8[3]
                    ]
                );
            }
        }
        let incremental_pixels = incremental
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();

        let mut single = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        single
            .set_preview_object(&stroke(full_points[..full_points.len()].to_vec()))
            .unwrap();
        let single_pixels = single
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();

        let mut diff = 0usize;
        let mut far_from_stroke = 0usize;
        for (index, (a, b)) in incremental_pixels
            .rgba8
            .iter()
            .zip(single_pixels.rgba8.iter())
            .enumerate()
        {
            if a == b {
                continue;
            }
            diff += 1;
            let pixel = index / 4;
            let x = (pixel % 128) as f64;
            let y = (pixel / 128) as f64;
            let distance = point_segment_distance(x, y, 10.0, 20.0, 98.0, 92.0);
            if distance > 20.0 {
                far_from_stroke += 1;
            }
        }
        assert_eq!(
            diff,
            0,
            "覆盖层路径必须与一次性整段渲染逐字节一致（差异 {diff}/{}）",
            incremental_pixels.rgba8.len()
        );
        assert_eq!(far_from_stroke, 0);
        assert_eq!(incremental.head_seq(), single.head_seq(), "覆盖层不改 HEAD");
        assert_eq!(
            incremental.log().len(),
            single.log().len(),
            "覆盖层不写日志"
        );
    }

    #[test]
    fn blobs_are_stored_locally_and_required_before_use() {
        let mut kernel = Kernel::new("doc_1", 32, 64, 64, DEFAULT_MEMORY_LIMIT).unwrap();
        let hash = kernel.blob_put(&[1u8, 2, 3, 4]).unwrap();
        assert!(hash.starts_with("sha256:"));
        assert_eq!(kernel.blob_get(&hash).unwrap(), vec![1, 2, 3, 4]);
        let missing = format!("sha256:{}", "0".repeat(64));
        assert_eq!(
            kernel.blob_get(&missing).unwrap_err().code,
            "reference_not_found"
        );
        assert_eq!(kernel.stats().blobs, 1);
    }

    #[test]
    fn state_json_exposes_the_summary_used_by_the_editor() {
        let atoms = scene_atoms();
        let kernel = kernel_with(&atoms, DEFAULT_MEMORY_LIMIT);
        let summary = kernel.state_json();
        assert_eq!(summary["doc_id"], json!("doc_1"));
        assert_eq!(summary["head_seq"], json!(4));
        assert_eq!(summary["layers"], json!(2));
        assert_eq!(summary["objects"], json!(2));
        assert_eq!(summary["width"], json!(128));
    }

    /// 压平基底缺 Blob 时，两条渲染路都必须报 `missing_baked_blob`
    #[test]
    fn missing_baked_base_renders_missing_baked_blob_error() {
        let mut kernel = kernel_with(&scene_atoms(), DEFAULT_MEMORY_LIMIT);
        let missing = BlobHash::from_bytes(b"never put into the host store");
        let atom = json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA05", "seq": 5, "kind": "bake_layer",
            "actor": "human:1", "session": "s", "timestamp": 5,
            "payload": {"layer_id": "layer_1", "blob_hash": missing.to_string(), "up_to_seq": 4}});
        kernel.apply_atom_json(&atom.to_string()).unwrap();
        assert!(!kernel.blob_exists(&missing.to_string()));
        let region = Bbox::new(0.0, 0.0, 128.0, 128.0);
        let tile_err = kernel.render_region(region).unwrap_err();
        assert_eq!(
            tile_err.code, "missing_baked_blob",
            "tile 组合路必须报缺基底码：{tile_err:?}"
        );
        assert!(
            tile_err.detail.contains("layer_1"),
            "detail 必须写明图层：{}",
            tile_err.detail
        );
        let direct_err = kernel
            .render_region_direct_rgba(0, 0, 128, 128)
            .unwrap_err();
        assert_eq!(
            direct_err.code, "missing_baked_blob",
            "直绘路必须报同一码：{direct_err:?}"
        );
    }

    /// 压平基底经宿主 store 推入后，两条渲染路都必须画出基底像素。
    #[test]
    fn baked_base_renders_after_host_blob_put() {
        let mut kernel = kernel_with(&scene_atoms(), DEFAULT_MEMORY_LIMIT);
        let mut rgba = vec![0u8; 128 * 128 * 4];
        for pixel in rgba.chunks_mut(4) {
            pixel[0] = 200;
            pixel[1] = 30;
            pixel[2] = 60;
            pixel[3] = 255;
        }
        let png = yanshi_render::png::encode_png(128, 128, &rgba).expect("PNG 编码");
        let hash = kernel.blob_put(&png).unwrap();
        assert!(kernel.blob_exists(&hash));
        assert_eq!(kernel.stats().blobs, 1);
        let atom = json!({"id": "01AAAAAAAAAAAAAAAAAAAAAAAA05", "seq": 5, "kind": "bake_layer",
            "actor": "human:1", "session": "s", "timestamp": 5,
            "payload": {"layer_id": "layer_1", "blob_hash": hash, "up_to_seq": 4}});
        kernel.apply_atom_json(&atom.to_string()).unwrap();
        let rendered = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .unwrap();
        assert_eq!(&rendered.rgba8[0..4], &[200, 30, 60, 255]);
        let direct = kernel.render_region_direct_rgba(0, 0, 128, 128).unwrap();
        assert_eq!(&direct[0..4], &[200, 30, 60, 255]);
    }
}

#[cfg(test)]
mod second_layer_tests {
    use super::*;
    use serde_json::json;

    fn atom(id_suffix: u8, seq: u64, kind: &str, payload: Value) -> Value {
        json!({
            "id": format!("01BBBBBBBBBBBBBBBBBBBBBBBB{id_suffix:02}"),
            "seq": seq,
            "kind": kind,
            "actor": "human:1",
            "session": "s",
            "timestamp": seq,
            "payload": payload,
        })
    }

    /// 回归：**第二个图层上的内容必须被内核渲染出来**。
    #[test]
    fn content_on_the_second_layer_is_rendered() {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, 8 * 1024 * 1024).unwrap();
        let atoms = [
            atom(
                1,
                1,
                "create_document",
                json!({"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                       "background": {"r": 255, "g": 255, "b": 255, "a": 255}}),
            ),
            atom(
                2,
                2,
                "create_layer",
                json!({"layer_id": "layer_1", "name": "first"}),
            ),
            atom(
                3,
                3,
                "create_layer",
                json!({"layer_id": "layer_2", "name": "second"}),
            ),
            atom(
                4,
                4,
                "draw_stroke",
                json!({"object_id": "obj_first", "layer_id": "layer_1",
                       "data": {"points": [[10.0, 10.0], [40.0, 10.0]], "size": 6.0,
                                "color": [20, 20, 20, 255]}}),
            ),
            atom(
                5,
                5,
                "draw_stroke",
                json!({"object_id": "obj_second", "layer_id": "layer_2",
                       "data": {"points": [[70.0, 90.0], [110.0, 90.0]], "size": 8.0,
                                "color": [200, 20, 20, 255]}}),
            ),
        ];
        for value in &atoms {
            kernel
                .apply_atom_json(&value.to_string())
                .unwrap_or_else(|error| panic!("应用原子失败：{error:?}"));
        }

        let result = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .expect("渲染应成功");

        let mut red_on_second = 0;
        for y in 80..100usize {
            for x in 60..120usize {
                let index = (y * 128 + x) * 4;
                let (r, g, b) = (
                    result.rgba8[index],
                    result.rgba8[index + 1],
                    result.rgba8[index + 2],
                );
                if r > 120 && g < 120 && b < 120 {
                    red_on_second += 1;
                }
            }
        }
        let mut dark_on_first = 0;
        for y in 0..25usize {
            for x in 0..50usize {
                let index = (y * 128 + x) * 4;
                if result.rgba8[index] < 120 {
                    dark_on_first += 1;
                }
            }
        }
        assert!(
            dark_on_first > 0,
            "第一个图层上的笔迹也没渲染出来（基线不成立）"
        );
        assert!(
            red_on_second > 0,
            "第二个图层上的内容没有被渲染（第二个图层被跳过）——这是实际使用中报告的空白画布缺陷"
        );
    }
}

#[cfg(test)]
mod preview_commit_tests {
    use super::*;
    use serde_json::json;

    fn doc_and_layers() -> Vec<Value> {
        vec![
            json!({"id": "01CCCCCCCCCCCCCCCCCCCCCCCC01", "seq": 1, "kind": "create_document",
                   "actor": "human:1", "session": "s", "timestamp": 1,
                   "payload": {"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                               "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}),
            json!({"id": "01CCCCCCCCCCCCCCCCCCCCCCCC02", "seq": 2, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 2,
                   "payload": {"layer_id": "layer_1", "name": "first"}}),
            json!({"id": "01CCCCCCCCCCCCCCCCCCCCCCCC03", "seq": 3, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 3,
                   "payload": {"layer_id": "layer_2", "name": "second"}}),
        ]
    }

    fn red_pixels(result: &RenderResult, region: (usize, usize, usize, usize)) -> usize {
        let (x0, y0, x1, y1) = region;
        let width = result.width as usize;
        let mut count = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                let index = (y * width + x) * 4;
                if result.rgba8[index] > 120
                    && result.rgba8[index + 1] < 120
                    && result.rgba8[index + 2] < 120
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// 回归（用户实际报告）：**在第二个图层上落笔后，画布不能变空白**。
    #[test]
    fn stroke_committed_on_the_second_layer_stays_visible() {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, 8 * 1024 * 1024).unwrap();
        for value in doc_and_layers() {
            kernel.apply_atom_json(&value.to_string()).unwrap();
        }

        let preview = json!({"object_id": PREVIEW_OBJECT_ID, "layer_id": "layer_2",
                             "type": "stroke",
                             "data": {"points": [[20.0, 100.0], [100.0, 100.0]], "size": 10.0,
                                      "color": {"r": 220, "g": 20, "b": 20, "a": 255}}});
        kernel
            .extend_preview_stroke(&preview.to_string())
            .expect("覆盖层盖章应成功");

        let atom = json!({"id": "01CCCCCCCCCCCCCCCCCCCCCCCC04", "kind": "draw_stroke",
                          "actor": "human:web", "session": "session:wasm", "timestamp": 4,
                          "payload": {"object_id": "obj_second", "layer_id": "layer_2",
                                      "data": {"points": [[20.0, 100.0], [100.0, 100.0]], "size": 10.0,
                                               "color": [220, 20, 20, 255]}}});
        let report = kernel
            .commit_preview(&atom.to_string())
            .expect("落笔提交应成功");
        assert!(
            report.dirty_bbox.is_some(),
            "落笔提交必须给出脏区，否则调用方无从重绘（这正是画布空白的原因）"
        );

        let result = kernel
            .render_region(Bbox::new(0.0, 0.0, 128.0, 128.0))
            .expect("渲染应成功");
        let red = red_pixels(&result, (0, 85, 128, 115));
        assert!(
            red > 0,
            "落笔后第二个图层上的笔迹没有出现在渲染结果里（画布空白缺陷复发）"
        );
    }
}

#[cfg(test)]
mod preview_bbox_tests {
    use super::*;
    use serde_json::json;

    fn setup() -> Kernel {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, 8 * 1024 * 1024).unwrap();
        for value in [
            json!({"id": "01DDDDDDDDDDDDDDDDDDDDDDDD01", "seq": 1, "kind": "create_document",
                   "actor": "human:1", "session": "s", "timestamp": 1,
                   "payload": {"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                               "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}),
            json!({"id": "01DDDDDDDDDDDDDDDDDDDDDDDD02", "seq": 2, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 2,
                   "payload": {"layer_id": "layer_1", "name": "first"}}),
            json!({"id": "01DDDDDDDDDDDDDDDDDDDDDDDD03", "seq": 3, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 3,
                   "payload": {"layer_id": "layer_2", "name": "second"}}),
        ] {
            kernel.apply_atom_json(&value.to_string()).unwrap();
        }
        kernel
    }

    fn preview(points: Value) -> String {
        json!({"object_id": PREVIEW_OBJECT_ID, "layer_id": "layer_2", "type": "stroke",
               "data": {"points": points, "size": 10.0,
                        "color": {"r": 220, "g": 20, "b": 20, "a": 255}}})
        .to_string()
    }

    /// 查看器每次 pointermove 都会增量盖章，**每一次都必须返回可重绘的区域**。
    #[test]
    fn every_preview_stamp_reports_a_repaint_bbox() {
        let mut kernel = setup();
        let first = kernel
            .extend_preview_stroke(&preview(json!([[20.0, 100.0], [60.0, 100.0]])))
            .expect("第一次盖章");
        assert!(first.is_some(), "第一次盖章必须给出脏区");

        let second = kernel
            .extend_preview_stroke(&preview(json!([
                [20.0, 100.0],
                [60.0, 100.0],
                [100.0, 100.0]
            ])))
            .expect("第二次盖章（增量）");
        assert!(
            second.is_some(),
            "增量盖章必须给出新增笔段的脏区，否则查看器无法重绘（画布空白缺陷）"
        );

        let third = kernel.extend_preview_stroke(&preview(json!([
            [20.0, 100.0],
            [60.0, 100.0],
            [100.0, 100.0]
        ])));
        assert!(third.is_ok(), "重复盖章不应失败：{third:?}");
    }
}

#[cfg(test)]
mod direct_render_tests {
    use super::*;
    use serde_json::json;

    /// 回归：**预览盖章后立刻直接渲染**必须能工作（查看器每次 pointermove 都这么做）。
    #[test]
    fn direct_render_after_preview_on_second_layer() {
        let mut kernel = Kernel::new("doc_1", 32, 128, 128, 8 * 1024 * 1024).unwrap();
        for value in [
            json!({"id": "01EEEEEEEEEEEEEEEEEEEEEEEE01", "seq": 1, "kind": "create_document",
                   "actor": "human:1", "session": "s", "timestamp": 1,
                   "payload": {"doc_id": "doc_1", "width": 128, "height": 128, "color_space": "srgb",
                               "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}),
            json!({"id": "01EEEEEEEEEEEEEEEEEEEEEEEE02", "seq": 2, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 2,
                   "payload": {"layer_id": "layer_1", "name": "first"}}),
            json!({"id": "01EEEEEEEEEEEEEEEEEEEEEEEE03", "seq": 3, "kind": "create_layer",
                   "actor": "human:1", "session": "s", "timestamp": 3,
                   "payload": {"layer_id": "layer_2", "name": "second"}}),
        ] {
            kernel.apply_atom_json(&value.to_string()).unwrap();
        }

        let preview = json!({"object_id": PREVIEW_OBJECT_ID, "layer_id": "layer_2", "type": "stroke",
                             "data": {"points": [[20.0, 100.0]], "size": 10.0,
                                      "color": {"r": 220, "g": 20, "b": 20, "a": 255}}});
        let bbox = kernel
            .extend_preview_stroke(&preview.to_string())
            .expect("盖章应成功")
            .expect("应给出脏区");

        let x = bbox.x.floor().max(0.0) as u32;
        let y = bbox.y.floor().max(0.0) as u32;
        let w = bbox.w.ceil().max(1.0) as u32;
        let h = bbox.h.ceil().max(1.0) as u32;
        let rgba = kernel
            .render_region_direct_rgba(x, y, w, h)
            .expect("直接渲染不应失败（查看器依赖它做拖动反馈）");
        assert_eq!(rgba.len(), (w * h * 4) as usize, "像素数应与区域匹配");
        let mut dark = 0;
        for index in (0..rgba.len()).step_by(4) {
            if rgba[index] < 200 || rgba[index + 1] < 200 || rgba[index + 2] < 200 {
                dark += 1;
            }
        }
        assert!(dark > 0, "直接渲染应包含刚盖章的笔迹");
    }

    /// **离线落笔那条路必须真的画出像素** ✓ —— 这是 `viewer-app.js` 的 `paintBrushOffline` 的内核一侧：
    #[test]
    fn imported_raster_patch_pixels_render_locally() {
        let mut kernel = Kernel::new("doc_1", 256, 320, 240, DEFAULT_MEMORY_LIMIT).unwrap();
        kernel
            .load_atoms_json(
                &json!([{"id": "01AAAAAAAAAAAAAAAAAAAAAAAA01", "seq": 1, "kind": "create_document",
                        "actor": "human:web", "session": "s", "timestamp": 1,
                        "payload": {"doc_id": "doc_1", "width": 320, "height": 240,
                                    "color_space": "srgb",
                                    "background": {"r": 255, "g": 255, "b": 255, "a": 255}}}])
                .to_string(),
            )
            .unwrap();
        let layer = kernel.state().alive_layers().first().map(|l| l.id.clone());
        let layer_id = layer.expect("create_document 必须留下一个可画图层");
        let before = kernel
            .render_region(Bbox::new(0.0, 0.0, 320.0, 240.0))
            .unwrap();
        assert!(before.rgba8.len() == 320 * 240 * 4);
        let region = json!({"x": 46, "y": 46, "w": 108, "h": 48});
        let (w, h) = (108usize, 48usize);
        let mut pixels = vec![0u8; w * h * 4];
        for pixel in pixels.chunks_mut(4) {
            pixel[0] = 200;
            pixel[1] = 30;
            pixel[2] = 60;
            pixel[3] = 255;
        }
        let hash = kernel.blob_put(&pixels).unwrap();
        let atom = json!({
            "id": "01AAAAAAAAAAAAAAAAAAAAAAAA02", "kind": "import_image",
            "actor": "human:web", "session": "session:wasm", "timestamp": 2,
            "payload": {
                "object_id": "obj_offline", "layer_id": layer_id, "type": "raster_patch",
                "bitmap": {"blob_hash": hash, "size": pixels.len(), "mime_type": "image/x-yanshi-raw"},
                "region": region, "width": w, "height": h,
            },
        });
        let report = kernel.commit_preview(&atom.to_string()).unwrap();
        assert_eq!(report.head, 2);
        let rendered = kernel
            .render_region(Bbox::new(0.0, 0.0, 320.0, 240.0))
            .unwrap();
        let mut ink = 0;
        for index in (0..rendered.rgba8.len()).step_by(4) {
            let (r, g, b, a) = (
                rendered.rgba8[index],
                rendered.rgba8[index + 1],
                rendered.rgba8[index + 2],
                rendered.rgba8[index + 3],
            );
            if a > 8 && !(r == 255 && g == 255 && b == 255) {
                ink += 1;
            }
        }
        assert!(
            ink > 0,
            "离线落笔的 import_image 必须渲染出像素（实际 {ink}）"
        );
        assert_eq!(kernel.stats().blobs, 1, "blob 必须先落进本地 CAS");
    }

    #[test]
    fn incremental_preview_commit_and_direct_stroke_avoid_eviction_and_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_inc", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_inc", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let doc_atom = Atom::new(
            yanshi_core::AtomKind::CreateDocument,
            "u",
            "s",
            json!({
                "doc_id": "doc_inc",
                "width": 512,
                "height": 256,
                "background": { "r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0 }
            }),
        );
        live.apply_atom(doc_atom.clone()).unwrap();
        cold.apply_atom(doc_atom).unwrap();

        // Warm tile cache on `live`
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Live preview (10 frames) + pen-up commit with 2 extra tail points
        let mut pts = Vec::new();
        for f in 0..10 {
            pts.push(
                json!({ "x": 40.0 + f as f64 * 10.0, "y": 80.0 + f as f64 * 4.0, "pressure": 0.9 }),
            );
            let preview = json!({
                "layer_id": "layer_default",
                "type": "stroke",
                "data": {
                    "points": pts,
                    "size": 8.0,
                    "hardness": 0.75,
                    "opacity": 0.9,
                    "spacing": 0.25,
                    "color": [30, 80, 200, 255]
                }
            })
            .to_string();
            let dirty = live.extend_preview_stroke(&preview).unwrap();
            if let Some(bb) = dirty {
                let _ = live.render_region_rgba(bb).unwrap();
            }
        }
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental preview must not evict cached tiles"
        );

        // Add 2 final tail points at pen-up commit
        pts.push(json!({ "x": 140.0, "y": 120.0, "pressure": 0.85 }));
        pts.push(json!({ "x": 152.0, "y": 125.0, "pressure": 0.8 }));
        let mut commit_atom = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_live_1",
                "layer_id": "layer_default",
                "points": pts,
                "size": 8.0,
                "hardness": 0.75,
                "opacity": 0.9,
                "spacing": 0.25,
                "color": [30, 80, 200, 255]
            }),
        );
        commit_atom.id = "a_live_1".to_owned();
        let commit_json = serde_json::to_string(&commit_atom).unwrap();
        live.commit_preview(&commit_json).unwrap();
        cold.apply_atom(commit_atom).unwrap();

        let live_after_commit = live.render_region_rgba(viewport).unwrap();
        let cold_after_commit = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "promoted commit_preview must not evict cached tiles"
        );
        assert_eq!(
            live_after_commit, cold_after_commit,
            "promoted commit_preview must be byte-exact with cold render"
        );

        // 2. Direct apply_atom(DrawStroke) on cached tiles
        let mut direct_atom = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_direct_1",
                "layer_id": "layer_default",
                "points": [
                    { "x": 220.0, "y": 50.0, "pressure": 0.9 },
                    { "x": 310.0, "y": 140.0, "pressure": 0.8 }
                ],
                "size": 10.0,
                "hardness": 0.8,
                "opacity": 0.85,
                "spacing": 0.25,
                "color": [200, 40, 60, 255]
            }),
        );
        direct_atom.id = "a_direct_1".to_owned();
        live.apply_atom(direct_atom.clone()).unwrap();
        cold.apply_atom(direct_atom).unwrap();

        let live_after_direct = live.render_region_rgba(viewport).unwrap();
        let cold_after_direct = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "direct DrawStroke incremental stamping must not evict cached tiles"
        );
        assert_eq!(
            live_after_direct, cold_after_direct,
            "direct DrawStroke incremental stamping must be byte-exact with cold render"
        );
    }

    #[test]
    fn multilayer_blended_incremental_preview_commit_and_direct_stroke_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_ml", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_ml", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let setup_atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "doc_ml",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.94, "b": 0.90, "a": 1.0 }
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_bg_1",
                    "layer_id": "layer_default",
                    "points": [
                        { "x": 40.0, "y": 60.0, "pressure": 0.9 },
                        { "x": 380.0, "y": 180.0, "pressure": 0.9 }
                    ],
                    "size": 36.0,
                    "hardness": 0.5,
                    "opacity": 0.8,
                    "spacing": 0.25,
                    "color": [220, 180, 90, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_mid",
                    "name": "Shading",
                    "blend_mode": "multiply",
                    "opacity": 0.75
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_mid_0",
                    "layer_id": "layer_mid",
                    "points": [
                        { "x": 120.0, "y": 40.0, "pressure": 0.85 },
                        { "x": 320.0, "y": 140.0, "pressure": 0.85 }
                    ],
                    "size": 14.0,
                    "hardness": 0.7,
                    "opacity": 0.7,
                    "spacing": 0.25,
                    "color": [90, 60, 170, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_top",
                    "name": "Highlight",
                    "blend_mode": "overlay",
                    "opacity": 0.6
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_top_1",
                    "layer_id": "layer_top",
                    "points": [
                        { "x": 160.0, "y": 30.0, "pressure": 0.9 },
                        { "x": 300.0, "y": 210.0, "pressure": 0.9 }
                    ],
                    "size": 24.0,
                    "hardness": 0.6,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [240, 230, 120, 255]
                }),
            ),
        ];
        for atom in setup_atoms {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
        }

        // Warm tile cache on `live`
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Live preview on middle Multiply(0.75) layer crossing tile boundary (x=256)
        let mut pts = Vec::new();
        for f in 0..10 {
            pts.push(json!({
                "x": 180.0 + f as f64 * 14.0,
                "y": 70.0 + f as f64 * 6.0,
                "pressure": 0.85
            }));
            let preview = json!({
                "layer_id": "layer_mid",
                "type": "stroke",
                "data": {
                    "points": pts,
                    "size": 10.0,
                    "hardness": 0.75,
                    "opacity": 0.8,
                    "spacing": 0.25,
                    "color": [35, 110, 190, 255]
                }
            })
            .to_string();
            let dirty = live.extend_preview_stroke(&preview).unwrap();
            if let Some(bb) = dirty {
                let _ = live.render_region_rgba(bb).unwrap();
            }
        }
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "multi-layer split preview must not evict cached tiles"
        );

        // Pen-up commit with 2 extra tail points
        pts.push(json!({ "x": 320.0, "y": 130.0, "pressure": 0.8 }));
        pts.push(json!({ "x": 334.0, "y": 136.0, "pressure": 0.75 }));
        let mut commit_atom = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_ml_live_1",
                "layer_id": "layer_mid",
                "points": pts,
                "size": 10.0,
                "hardness": 0.75,
                "opacity": 0.8,
                "spacing": 0.25,
                "color": [35, 110, 190, 255]
            }),
        );
        commit_atom.id = "a_ml_live_1".to_owned();
        let commit_json = serde_json::to_string(&commit_atom).unwrap();
        live.commit_preview(&commit_json).unwrap();
        cold.apply_atom(commit_atom).unwrap();

        let live_after_commit = live.render_region_rgba(viewport).unwrap();
        let cold_after_commit = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "multi-layer promoted commit_preview must not evict cached tiles"
        );
        assert_eq!(
            live_after_commit, cold_after_commit,
            "multi-layer promoted commit_preview must be byte-exact with cold render"
        );

        // 2. Two consecutive direct apply_atom(DrawStroke) calls on layer_mid (reusing warm split cache)
        for (idx, (x0, y0, x1, y1)) in [(190.0, 120.0, 290.0, 170.0), (210.0, 60.0, 310.0, 110.0)]
            .into_iter()
            .enumerate()
        {
            let mut direct_atom = Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": format!("o_ml_direct_{idx}"),
                    "layer_id": "layer_mid",
                    "points": [
                        { "x": x0, "y": y0, "pressure": 0.9 },
                        { "x": x1, "y": y1, "pressure": 0.8 }
                    ],
                    "size": 12.0,
                    "hardness": 0.8,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [180, 50, 70, 255]
                }),
            );
            direct_atom.id = format!("a_ml_direct_{idx}");
            live.apply_atom(direct_atom.clone()).unwrap();
            cold.apply_atom(direct_atom).unwrap();
        }

        let live_after_direct = live.render_region_rgba(viewport).unwrap();
        let cold_after_direct = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "multi-layer direct DrawStroke split stamping must not evict cached tiles"
        );
        assert_eq!(
            live_after_direct, cold_after_direct,
            "multi-layer direct DrawStroke split stamping must be byte-exact with cold render"
        );
    }

    #[test]
    fn layer_property_recomposite_and_smooth_blended_strokes_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_b68", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_b68", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let setup_atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "doc_b68",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.94, "b": 0.90, "a": 1.0 }
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_bg",
                    "layer_id": "layer_default",
                    "points": [
                        { "x": 30.0, "y": 50.0, "pressure": 0.9 },
                        { "x": 420.0, "y": 190.0, "pressure": 0.9 }
                    ],
                    "size": 32.0,
                    "hardness": 0.5,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [220, 170, 80, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_mid",
                    "name": "Mid",
                    "blend_mode": "multiply",
                    "opacity": 0.75
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_mid",
                    "layer_id": "layer_mid",
                    "points": [
                        { "x": 100.0, "y": 40.0, "pressure": 0.85 },
                        { "x": 360.0, "y": 180.0, "pressure": 0.85 }
                    ],
                    "size": 18.0,
                    "hardness": 0.7,
                    "opacity": 0.8,
                    "spacing": 0.25,
                    "color": [70, 90, 190, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_top",
                    "name": "Top",
                    "blend_mode": "overlay",
                    "opacity": 0.6
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_top",
                    "layer_id": "layer_top",
                    "points": [
                        { "x": 140.0, "y": 30.0, "pressure": 0.9 },
                        { "x": 340.0, "y": 210.0, "pressure": 0.9 }
                    ],
                    "size": 24.0,
                    "hardness": 0.6,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [240, 230, 110, 255]
                }),
            ),
        ];
        for atom in setup_atoms {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
        }

        // Warm both viewport tiles on `live`
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Layer SetProperty (opacity, blend_mode, visible false -> true) with zero tile evictions
        let prop_atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.35 }),
            ),
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "blend_mode", "value": "screen" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "visible", "value": false }),
            ),
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "visible", "value": true }),
            ),
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.8 }),
            ),
        ];
        for atom in prop_atoms {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            let live_px = live.render_region_rgba(viewport).unwrap();
            let cold_px = cold.render_region_rgba(viewport).unwrap();
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "layer SetProperty recomposite must not evict cached tiles"
            );
            assert_eq!(
                live_px, cold_px,
                "layer SetProperty recomposite must be byte-exact with cold render"
            );
        }

        // 2. Direct smooth + blended DrawStroke on middle layer & top layer
        for (idx, lid) in ["layer_mid", "layer_top"].into_iter().enumerate() {
            let stroke = Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": format!("o_smooth_blend_{idx}"),
                    "layer_id": lid,
                    "smooth": true,
                    "blend_mode": "multiply",
                    "points": [
                        { "x": 180.0 + idx as f64 * 20.0, "y": 70.0, "pressure": 0.8 },
                        { "x": 230.0 + idx as f64 * 20.0, "y": 110.0, "pressure": 0.9 },
                        { "x": 280.0 + idx as f64 * 20.0, "y": 90.0, "pressure": 0.85 },
                        { "x": 330.0 + idx as f64 * 20.0, "y": 140.0, "pressure": 0.75 }
                    ],
                    "size": 14.0,
                    "hardness": 0.7,
                    "opacity": 0.8,
                    "spacing": 0.25,
                    "color": [50, 130, 200, 255]
                }),
            );
            live.apply_atom(stroke.clone()).unwrap();
            cold.apply_atom(stroke).unwrap();
        }
        let live_after_sb = live.render_region_rgba(viewport).unwrap();
        let cold_after_sb = cold.render_region_rgba(viewport).unwrap();
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "smooth + blended direct DrawStroke must not evict cached tiles"
        );
        assert_eq!(
            live_after_sb, cold_after_sb,
            "smooth + blended direct DrawStroke must be byte-exact with cold render"
        );
    }

    #[test]
    fn undo_redo_stroke_tile_snapshots_avoid_eviction_and_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_b69", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_b69", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let setup_atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "doc_b69",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.94, "b": 0.90, "a": 1.0 }
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_bg",
                    "layer_id": "layer_default",
                    "points": [
                        { "x": 30.0, "y": 50.0, "pressure": 0.9 },
                        { "x": 420.0, "y": 190.0, "pressure": 0.9 }
                    ],
                    "size": 30.0,
                    "hardness": 0.5,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [220, 170, 80, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_mid",
                    "name": "Mid",
                    "blend_mode": "multiply",
                    "opacity": 0.75
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_top",
                    "name": "Top",
                    "blend_mode": "overlay",
                    "opacity": 0.6
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_top",
                    "layer_id": "layer_top",
                    "points": [
                        { "x": 140.0, "y": 30.0, "pressure": 0.9 },
                        { "x": 340.0, "y": 210.0, "pressure": 0.9 }
                    ],
                    "size": 24.0,
                    "hardness": 0.6,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [240, 230, 110, 255]
                }),
            ),
        ];
        for atom in setup_atoms {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
        }

        // Warm viewport tiles
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Live preview + promoted commit on layer_mid
        let mut pts = Vec::new();
        for f in 0..5 {
            pts.push(json!({ "x": 200.0 + f as f64 * 18.0, "y": 80.0 + f as f64 * 10.0, "pressure": 0.85 }));
            let preview = json!({
                "layer_id": "layer_mid",
                "type": "stroke",
                "data": {
                    "points": pts,
                    "size": 12.0,
                    "hardness": 0.75,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [35, 110, 190, 255]
                }
            })
            .to_string();
            let _ = live.extend_preview_stroke(&preview).unwrap();
        }
        let mut s1 = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_ur_1",
                "layer_id": "layer_mid",
                "points": pts,
                "size": 12.0,
                "hardness": 0.75,
                "opacity": 0.85,
                "spacing": 0.25,
                "color": [35, 110, 190, 255]
            }),
        );
        s1.id = "a_ur_1".to_owned();
        live.commit_preview(&serde_json::to_string(&s1).unwrap())
            .unwrap();
        cold.apply_atom(s1).unwrap();

        // 2. Direct DrawStroke on layer_mid
        let mut s2 = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_ur_2",
                "layer_id": "layer_mid",
                "points": [
                    { "x": 160.0, "y": 140.0, "pressure": 0.85 },
                    { "x": 310.0, "y": 180.0, "pressure": 0.85 }
                ],
                "size": 14.0,
                "hardness": 0.7,
                "opacity": 0.8,
                "spacing": 0.25,
                "color": [180, 50, 70, 255]
            }),
        );
        s2.id = "a_ur_2".to_owned();
        live.apply_atom(s2.clone()).unwrap();
        cold.apply_atom(s2).unwrap();

        // 3. Undo s2, then Undo s1 -> zero cache misses & byte-exact with cold render
        for target in ["a_ur_2", "a_ur_1"] {
            let rev = Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": target }),
            );
            live.apply_atom(rev.clone()).unwrap();
            cold.apply_atom(rev).unwrap();
            let live_px = live.render_region_rgba(viewport).unwrap();
            let cold_px = cold.render_region_rgba(viewport).unwrap();
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "LIFO Revert of {target} must not evict cached tiles"
            );
            assert_eq!(
                live_px, cold_px,
                "LIFO Revert of {target} must be byte-exact with cold render"
            );
        }

        // 4. Redo s1, then Redo s2 -> zero cache misses & byte-exact with cold render
        for target in ["a_ur_1", "a_ur_2"] {
            let reap = Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": target }),
            );
            live.apply_atom(reap.clone()).unwrap();
            cold.apply_atom(reap).unwrap();
            let live_px = live.render_region_rgba(viewport).unwrap();
            let cold_px = cold.render_region_rgba(viewport).unwrap();
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "LIFO Reapply of {target} must not evict cached tiles"
            );
            assert_eq!(
                live_px, cold_px,
                "LIFO Reapply of {target} must be byte-exact with cold render"
            );
        }

        // 5. Out-of-order Revert (s1 while s2 is on top) cleanly falls back & stays byte-exact
        let ooo_rev = Atom::new(
            yanshi_core::AtomKind::Revert,
            "u",
            "s",
            json!({ "target": "a_ur_1" }),
        );
        live.apply_atom(ooo_rev.clone()).unwrap();
        cold.apply_atom(ooo_rev).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "out-of-order Revert fallback must be byte-exact with cold render"
        );
    }

    #[test]
    fn erase_and_artistic_stroke_avoid_eviction_and_match_cold_render() {
        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let mut live = Kernel::new("doc_b70", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("doc_b70", 256, 512, 256, 16 * 1024 * 1024).unwrap();

        let setup = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "doc_b70",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.94, "b": 0.90, "a": 1.0 }
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_bg",
                    "layer_id": "layer_default",
                    "points": [
                        { "x": 40.0, "y": 60.0, "pressure": 0.9 },
                        { "x": 380.0, "y": 180.0, "pressure": 0.9 }
                    ],
                    "size": 36.0,
                    "hardness": 0.5,
                    "opacity": 0.85,
                    "spacing": 0.25,
                    "color": [220, 180, 90, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_mid",
                    "name": "Mid",
                    "blend_mode": "multiply",
                    "opacity": 0.75
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_mid",
                    "layer_id": "layer_mid",
                    "points": [
                        { "x": 80.0, "y": 50.0, "pressure": 0.9 },
                        { "x": 340.0, "y": 200.0, "pressure": 0.9 }
                    ],
                    "size": 32.0,
                    "hardness": 0.6,
                    "opacity": 0.9,
                    "spacing": 0.25,
                    "color": [80, 120, 200, 255]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({
                    "layer_id": "layer_top",
                    "name": "Top"
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "o_top",
                    "layer_id": "layer_top",
                    "points": [
                        { "x": 100.0, "y": 80.0, "pressure": 0.9 },
                        { "x": 320.0, "y": 160.0, "pressure": 0.9 }
                    ],
                    "size": 28.0,
                    "hardness": 0.7,
                    "opacity": 0.9,
                    "spacing": 0.25,
                    "color": [210, 60, 70, 255]
                }),
            ),
        ];
        live.apply_segment(setup.clone()).unwrap();
        cold.apply_segment(setup).unwrap();
        let _ = live.render_region_rgba(viewport).unwrap();
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Erase on middle Multiply layer -> zero cache misses & byte-exact
        let mut er_mid = Atom::new(
            yanshi_core::AtomKind::Erase,
            "u",
            "s",
            json!({
                "object_id": "er_mid_1",
                "layer_id": "layer_mid",
                "points": [[120.0, 80.0, 0.9], [280.0, 170.0, 0.8]],
                "size": 24.0,
                "hardness": 0.6,
                "opacity": 0.85
            }),
        );
        er_mid.id = "a_er_mid".to_owned();
        live.apply_atom(er_mid.clone()).unwrap();
        cold.apply_atom(er_mid).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "incremental Erase on middle Multiply layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental Erase must not evict cached tiles"
        );

        // 2. Undo & Redo of Erase -> zero cache misses & byte-exact
        for (kind, label) in [
            (yanshi_core::AtomKind::Revert, "Revert"),
            (yanshi_core::AtomKind::Reapply, "Reapply"),
        ] {
            let op = Atom::new(kind, "u", "s", json!({ "target": "a_er_mid" }));
            live.apply_atom(op.clone()).unwrap();
            cold.apply_atom(op).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "LIFO {label} of Erase must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "LIFO {label} of Erase must not evict cached tiles"
            );
        }

        // 3. Configured artistic DrawStroke (curves + dynamics + wet paint mixing) on layer_mid
        //    even AFTER an Erase exists in the document -> zero cache misses & byte-exact
        let art = Atom::new(
            yanshi_core::AtomKind::DrawStroke,
            "u",
            "s",
            json!({
                "object_id": "o_art_1",
                "layer_id": "layer_mid",
                "points": [
                    { "x": 140.0, "y": 70.0, "pressure": 0.7 },
                    { "x": 220.0, "y": 120.0, "pressure": 1.0 },
                    { "x": 300.0, "y": 150.0, "pressure": 0.6 }
                ],
                "size": 18.0,
                "hardness": 0.65,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [40, 150, 110, 230],
                "appearance": {
                    "curves": {
                        "size": [[0.0, 0.4], [0.5, 1.0], [1.0, 0.3]],
                        "opacity": [[0.0, 0.6], [1.0, 1.0]]
                    },
                    "dynamics": {
                        "jitter": 3.0,
                        "scatter": 0.15,
                        "size_variance": 0.15,
                        "seed": 77,
                        "texture": { "kind": "paper", "scale": 12.0, "strength": 0.35 }
                    },
                    "paint": {
                        "wetness": 0.25,
                        "mixing": 0.2,
                        "paint_load": 0.85
                    }
                }
            }),
        );
        live.apply_atom(art.clone()).unwrap();
        cold.apply_atom(art).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "incremental artistic StrokeAppearance on Multiply layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental artistic StrokeAppearance must not evict cached tiles"
        );

        // 4. DrawShape + DrawText on layer_mid -> zero cache misses & byte-exact, plus Undo/Redo
        let mut shape = Atom::new(
            yanshi_core::AtomKind::DrawShape,
            "u",
            "s",
            json!({
                "object_id": "o_shape_1",
                "layer_id": "layer_mid",
                "shape": "rect",
                "bbox": [160.0, 90.0, 120.0, 70.0],
                "color": [230, 120, 40, 220],
                "stroke_width": 4.0,
                "stroke_color": [30, 40, 60, 255]
            }),
        );
        shape.id = "a_shape_1".to_owned();
        live.apply_atom(shape.clone()).unwrap();
        cold.apply_atom(shape).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "incremental DrawShape on Multiply layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental DrawShape must not evict cached tiles"
        );

        let mut text = Atom::new(
            yanshi_core::AtomKind::DrawText,
            "u",
            "s",
            json!({
                "object_id": "o_text_1",
                "layer_id": "layer_mid",
                "text": "Hi",
                "position": [200.0, 110.0],
                "font_size": 24.0,
                "color": [20, 30, 40, 255]
            }),
        );
        text.id = "a_text_1".to_owned();
        live.apply_atom(text.clone()).unwrap();
        cold.apply_atom(text).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "incremental DrawText on Multiply layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "incremental DrawText must not evict cached tiles"
        );

        // Undo text & shape -> zero cache misses & byte-exact
        for target in ["a_text_1", "a_shape_1"] {
            let rev = Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": target }),
            );
            live.apply_atom(rev.clone()).unwrap();
            cold.apply_atom(rev).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "LIFO Revert of {target} must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "LIFO Revert of {target} must not evict cached tiles"
            );
        }

        // 5. SetProperty (opacity) + Revert + Reapply -> zero cache misses & byte-exact
        let mut set_op = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.35 }),
        );
        set_op.id = "a_prop_op".to_owned();
        live.apply_atom(set_op.clone()).unwrap();
        cold.apply_atom(set_op).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "SetProperty opacity must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "SetProperty opacity must not evict cached tiles"
        );

        for (kind, label) in [
            (yanshi_core::AtomKind::Revert, "Revert"),
            (yanshi_core::AtomKind::Reapply, "Reapply"),
        ] {
            let op = Atom::new(kind, "u", "s", json!({ "target": "a_prop_op" }));
            live.apply_atom(op.clone()).unwrap();
            cold.apply_atom(op).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "{label} of layer SetProperty must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "{label} of layer SetProperty must not evict cached tiles"
            );
        }
    }

    #[test]
    fn zero_eviction_object_drag_and_live_erase_preview_are_byte_exact() {
        let setup = |k: &mut Kernel| {
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "d_b71",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.95, "g": 0.95, "b": 0.95, "a": 1.0 }
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "name": "mid", "z_index": 1, "blend_mode": "multiply", "opacity": 0.75 }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({ "layer_id": "layer_top", "name": "top", "z_index": 2, "opacity": 0.85 }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "bg_mid",
                    "layer_id": "layer_mid",
                    "z_index": 1,
                    "points": [{ "x": 60.0, "y": 60.0 }, { "x": 380.0, "y": 180.0 }],
                    "size": 36.0,
                    "hardness": 0.7,
                    "color": [210, 80, 50, 230]
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u",
                "s",
                json!({
                    "object_id": "drag_shape",
                    "layer_id": "layer_mid",
                    "z_index": 10,
                    "shape": "rect",
                    "bbox": [120.0, 70.0, 90.0, 60.0],
                    "color": [40, 140, 220, 220],
                    "stroke_width": 4.0,
                    "stroke_color": [20, 30, 60, 255]
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "drag_stroke",
                    "layer_id": "layer_top",
                    "z_index": 10,
                    "points": [{ "x": 140.0, "y": 80.0 }, { "x": 260.0, "y": 140.0 }],
                    "size": 20.0,
                    "hardness": 0.6,
                    "color": [40, 180, 90, 220]
                }),
            ))
            .unwrap();
        };

        let mut live = Kernel::new("d_b71", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("d_b71", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        setup(&mut live);
        setup(&mut cold);

        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap()
        );
        let misses_after_warmup = live.stats().cache_misses;

        // 1. Move drag_shape on Multiply middle layer + Revert + Reapply (O(1) fold + 0 cache misses)
        let mut mv1 = Atom::new(
            yanshi_core::AtomKind::Move,
            "u",
            "s",
            json!({ "object_id": "drag_shape", "delta": { "dx": 24.0, "dy": 14.0 } }),
        );
        mv1.id = "a_mv_1".to_owned();
        let mut mv2 = Atom::new(
            yanshi_core::AtomKind::Move,
            "u",
            "s",
            json!({ "object_id": "drag_shape", "delta": { "dx": 18.0, "dy": -8.0 } }),
        );
        mv2.id = "a_mv_2".to_owned();
        for atom in [mv1, mv2] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "Move on Multiply layer must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "Move on Multiply layer must not evict cached tiles"
            );
        }

        let (_, _, full_before_undo, _) = live.fold_counters();
        for (kind, target, label) in [
            (yanshi_core::AtomKind::Revert, "a_mv_2", "Revert mv2"),
            (yanshi_core::AtomKind::Revert, "a_mv_1", "Revert mv1"),
            (yanshi_core::AtomKind::Reapply, "a_mv_1", "Reapply mv1"),
        ] {
            let op = Atom::new(kind, "u", "s", json!({ "target": target }));
            live.apply_atom(op.clone()).unwrap();
            cold.apply_atom(op).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "{label} must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "{label} must not evict cached tiles"
            );
        }
        let (_, _, full_after_undo, _) = live.fold_counters();
        assert_eq!(
            full_after_undo, full_before_undo,
            "Move Revert/Reapply must fold incrementally without full replay"
        );

        // 2. Transform drag_stroke on top layer -> 0 cache misses & byte-exact
        let tf = Atom::new(
            yanshi_core::AtomKind::Transform,
            "u",
            "s",
            json!({
                "object_id": "drag_stroke",
                "transform": { "matrix": [1.0, 0.0, 0.0, 1.0, 32.0, 18.0] }
            }),
        );
        live.apply_atom(tf.clone()).unwrap();
        cold.apply_atom(tf).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "Transform on top layer must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "Transform on top layer must not evict cached tiles"
        );

        // 3. Live eraser preview across multiple frames + commit_preview + Undo/Redo
        let pts_seq: Vec<[f64; 3]> = vec![
            [110.0, 80.0, 0.9],
            [155.0, 100.0, 0.85],
            [210.0, 120.0, 0.95],
            [275.0, 135.0, 0.8],
        ];
        for n in 1..=pts_seq.len() {
            let preview = json!({
                "type": "retouch",
                "layer_id": "layer_mid",
                "z_index": 50,
                "data": {
                    "retouch_type": "erase",
                    "points": &pts_seq[..n],
                    "size": 24.0,
                    "hardness": 0.6,
                    "opacity": 0.85
                }
            });
            let _ = live.extend_preview_stroke(&preview.to_string()).unwrap();
            let _ = live.render_region_rgba(viewport).unwrap();
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "live erase preview frame {n} must not evict cached tiles"
            );
        }
        let mut commit_erase = Atom::new(
            yanshi_core::AtomKind::Erase,
            "u",
            "s",
            json!({
                "object_id": "o_live_er",
                "layer_id": "layer_mid",
                "z_index": 50,
                "points": pts_seq,
                "size": 24.0,
                "hardness": 0.6,
                "opacity": 0.85
            }),
        );
        commit_erase.id = "a_live_er".to_owned();
        live.commit_preview(&serde_json::to_string(&commit_erase).unwrap())
            .unwrap();
        cold.apply_atom(commit_erase).unwrap();
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap(),
            "commit_preview of live erase must be byte-exact"
        );
        assert_eq!(
            live.stats().cache_misses,
            misses_after_warmup,
            "commit_preview of live erase must not evict cached tiles"
        );

        for (kind, label) in [
            (yanshi_core::AtomKind::Revert, "Revert"),
            (yanshi_core::AtomKind::Reapply, "Reapply"),
        ] {
            let op = Atom::new(kind, "u", "s", json!({ "target": "a_live_er" }));
            live.apply_atom(op.clone()).unwrap();
            cold.apply_atom(op).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap(),
                "{label} after live erase commit_preview must be byte-exact"
            );
            assert_eq!(
                live.stats().cache_misses,
                misses_after_warmup,
                "{label} after live erase commit_preview must not evict cached tiles"
            );
        }
    }

    #[test]
    fn zero_eviction_tombstone_visibility_and_o1_undo_folds_are_byte_exact() {
        let setup = |k: &mut Kernel| {
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u",
                "s",
                json!({
                    "doc_id": "d_b72",
                    "width": 512,
                    "height": 256,
                    "background": { "r": 0.96, "g": 0.96, "b": 0.96, "a": 1.0 }
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({ "layer_id": "layer_mid", "name": "mid", "z_index": 1, "blend_mode": "multiply", "opacity": 0.75 }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u",
                "s",
                json!({ "layer_id": "layer_top", "name": "top", "z_index": 2, "opacity": 0.9 }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "bg_mid",
                    "layer_id": "layer_mid",
                    "z_index": 1,
                    "points": [{ "x": 50.0, "y": 50.0 }, { "x": 380.0, "y": 190.0 }],
                    "size": 34.0,
                    "hardness": 0.7,
                    "color": [210, 70, 50, 230]
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u",
                "s",
                json!({
                    "object_id": "target_shape",
                    "layer_id": "layer_mid",
                    "z_index": 10,
                    "shape": "rect",
                    "bbox": [120.0, 70.0, 96.0, 64.0],
                    "color": [40, 140, 220, 220],
                    "stroke_width": 4.0,
                    "stroke_color": [20, 30, 60, 255]
                }),
            ))
            .unwrap();
            k.apply_atom(Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u",
                "s",
                json!({
                    "object_id": "target_stroke",
                    "layer_id": "layer_top",
                    "z_index": 10,
                    "points": [{ "x": 140.0, "y": 80.0 }, { "x": 260.0, "y": 140.0 }],
                    "size": 18.0,
                    "hardness": 0.65,
                    "color": [40, 180, 90, 220]
                }),
            ))
            .unwrap();
        };

        let mut live = Kernel::new("d_b72", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        let mut cold = Kernel::new("d_b72", 256, 512, 256, 16 * 1024 * 1024).unwrap();
        setup(&mut live);
        setup(&mut cold);

        let viewport = Bbox::new(0.0, 0.0, 512.0, 256.0);
        assert_eq!(
            live.render_region_rgba(viewport).unwrap(),
            cold.render_region_rgba(viewport).unwrap()
        );
        let misses0 = live.stats().cache_misses;
        let (_, _, full0, _) = live.fold_counters();

        // 1. Layer SetProperty + Revert + Reapply (0 full folds, 0 cache misses, byte-exact)
        let mut lp1 = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.4 }),
        );
        lp1.id = "a_lp1".to_owned();
        let mut lp2 = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "layer_id": "layer_mid", "key": "opacity", "value": 0.2 }),
        );
        lp2.id = "a_lp2".to_owned();
        for atom in [
            lp1,
            lp2,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_lp2" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_lp1" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": "a_lp1" }),
            ),
        ] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap()
            );
            assert_eq!(live.stats().cache_misses, misses0);
        }

        // 2. Transform + Revert + Reapply (0 full folds, 0 cache misses, byte-exact)
        let mut tf1 = Atom::new(
            yanshi_core::AtomKind::Transform,
            "u",
            "s",
            json!({ "object_id": "target_stroke", "transform": { "matrix": [1.0, 0.0, 0.0, 1.0, 20.0, 12.0] } }),
        );
        tf1.id = "a_tf1".to_owned();
        let mut tf2 = Atom::new(
            yanshi_core::AtomKind::Transform,
            "u",
            "s",
            json!({ "object_id": "target_stroke", "transform": { "matrix": [1.0, 0.0, 0.0, 1.0, 40.0, 24.0] } }),
        );
        tf2.id = "a_tf2".to_owned();
        for atom in [
            tf1,
            tf2,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_tf2" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_tf1" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": "a_tf1" }),
            ),
        ] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap()
            );
            assert_eq!(live.stats().cache_misses, misses0);
        }

        // 3. Object Tombstone + Revert + Reapply + Revert (0 full folds, 0 cache misses, byte-exact)
        let mut tomb = Atom::new(
            yanshi_core::AtomKind::Tombstone,
            "u",
            "s",
            json!({ "object_id": "target_shape" }),
        );
        tomb.id = "a_tomb".to_owned();
        for atom in [
            tomb,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_tomb" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": "a_tomb" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_tomb" }),
            ),
        ] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap()
            );
            assert_eq!(live.stats().cache_misses, misses0);
        }

        // 4. Object SetProperty (visible / enabled) + Revert + Reapply (0 full folds, 0 cache misses, byte-exact)
        let mut hide = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "object_id": "target_shape", "key": "visible", "value": false }),
        );
        hide.id = "a_hide".to_owned();
        let mut disable = Atom::new(
            yanshi_core::AtomKind::SetProperty,
            "u",
            "s",
            json!({ "object_id": "target_shape", "key": "enabled", "value": false }),
        );
        disable.id = "a_disable".to_owned();
        for atom in [
            hide,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_hide" }),
            ),
            disable,
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u",
                "s",
                json!({ "target": "a_disable" }),
            ),
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u",
                "s",
                json!({ "target": "a_disable" }),
            ),
        ] {
            live.apply_atom(atom.clone()).unwrap();
            cold.apply_atom(atom).unwrap();
            assert_eq!(
                live.render_region_rgba(viewport).unwrap(),
                cold.render_region_rgba(viewport).unwrap()
            );
            assert_eq!(live.stats().cache_misses, misses0);
        }

        let (_, _, full1, _) = live.fold_counters();
        assert_eq!(
            full1, full0,
            "all Batch 72 Revert/Reapply operations must fold incrementally without full replay"
        );
    }

    #[test]
    fn zero_eviction_layer_stack_background_reorder_tombstone_and_o1_undo_are_byte_exact() {
        let mut atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({
                    "doc_id": "doc_b73",
                    "width": 512,
                    "height": 256,
                    "background": {"r": 250, "g": 248, "b": 244, "a": 255},
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L1", "name": "L1", "z_index": 1, "blend_mode": "multiply", "opacity": 0.75}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L2", "name": "L2", "z_index": 2, "blend_mode": "normal", "opacity": 0.85}),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "s0",
                    "layer_id": "layer_default",
                    "brush": {"type": "round", "size": 24.0, "color": "#2266aa", "opacity": 1.0, "hardness": 0.8},
                    "points": [{"x": 40.0, "y": 40.0, "pressure": 1.0}, {"x": 240.0, "y": 200.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "s1",
                    "layer_id": "L1",
                    "brush": {"type": "round", "size": 28.0, "color": "#dd5533", "opacity": 0.9, "hardness": 0.7},
                    "points": [{"x": 80.0, "y": 180.0, "pressure": 1.0}, {"x": 380.0, "y": 60.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "s2",
                    "layer_id": "L2",
                    "brush": {"type": "round", "size": 22.0, "color": "#22aa66", "opacity": 0.95, "hardness": 0.9},
                    "points": [{"x": 120.0, "y": 50.0, "pressure": 1.0}, {"x": 440.0, "y": 210.0, "pressure": 1.0}]
                }),
            ),
        ];

        let mut kernel = Kernel::new("doc_b73", 256, 512, 256, 64 * 1024 * 1024).unwrap();
        for a in &atoms {
            kernel.apply_atom(a.clone()).unwrap();
        }
        let region = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let _ = kernel.render_region_rgba(region).unwrap();

        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |a: Atom, atoms: &mut Vec<Atom>, kernel: &mut Kernel| {
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
            let hot_px = kernel.render_region_rgba(region).unwrap();
            let mut cold = Kernel::new("doc_b73", 256, 512, 256, 64 * 1024 * 1024).unwrap();
            for x in atoms.iter() {
                cold.apply_atom(x.clone()).unwrap();
            }
            let cold_px = cold.render_region_rgba(region).unwrap();
            assert_eq!(
                hot_px,
                cold_px,
                "pixel mismatch after {:?}",
                atoms.last().unwrap().kind
            );
            assert_eq!(kernel.state().background, cold.state().background);
            assert_eq!(
                kernel.state().alive_layers().len(),
                cold.state().alive_layers().len()
            );
        };

        // 1. SetBackground + Undo + Redo
        let bg1 = Atom::new(
            yanshi_core::AtomKind::SetBackground,
            "u1",
            "s1",
            json!({"background": {"r": 30, "g": 40, "b": 60, "a": 255}}),
        );
        let bg1_id = bg1.id.clone();
        push_and_check(bg1, &mut atoms, &mut kernel);
        let bg2 = Atom::new(
            yanshi_core::AtomKind::SetBackground,
            "u1",
            "s1",
            json!({"background": {"r": 210, "g": 230, "b": 245, "a": 255}}),
        );
        let bg2_id = bg2.id.clone();
        push_and_check(bg2, &mut atoms, &mut kernel);
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": bg2_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": bg1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": bg1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 2. ReorderLayers + Undo + Redo
        let ro1 = Atom::new(
            yanshi_core::AtomKind::ReorderLayers,
            "u1",
            "s1",
            json!({"order": ["L2", "layer_default", "L1"]}),
        );
        let ro1_id = ro1.id.clone();
        push_and_check(ro1, &mut atoms, &mut kernel);
        let ro2 = Atom::new(
            yanshi_core::AtomKind::ReorderLayers,
            "u1",
            "s1",
            json!({"order": ["L1", "L2", "layer_default"]}),
        );
        let ro2_id = ro2.id.clone();
        push_and_check(ro2, &mut atoms, &mut kernel);
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": ro2_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": ro1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": ro1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 3. Cross-layer SetProperty reusing hot layer_stack_split_cache
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L1", "key": "opacity", "value": 0.45}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L2", "key": "blend_mode", "value": "screen"}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 4. Layer Tombstone + Undo + Redo
        let del_l1 = Atom::new(
            yanshi_core::AtomKind::Tombstone,
            "u1",
            "s1",
            json!({"layer_id": "L1"}),
        );
        let del_l1_id = del_l1.id.clone();
        push_and_check(del_l1, &mut atoms, &mut kernel);
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": del_l1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": del_l1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds"
        );
    }

    #[test]
    fn zero_eviction_reorder_objects_and_o1_undo_are_byte_exact() {
        let mut atoms = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({
                    "doc_id": "doc_b74",
                    "width": 512,
                    "height": 256,
                    "background": {"r": 248, "g": 246, "b": 242, "a": 255},
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L1", "name": "L1", "z_index": 1, "blend_mode": "multiply", "opacity": 0.75}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L2", "name": "L2", "z_index": 2, "blend_mode": "normal", "opacity": 0.85}),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "bg_s",
                    "layer_id": "layer_default",
                    "brush": {"type": "round", "size": 30.0, "color": "#225588", "opacity": 1.0, "hardness": 0.8},
                    "points": [{"x": 40.0, "y": 40.0, "pressure": 1.0}, {"x": 240.0, "y": 200.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "a1",
                    "layer_id": "L1",
                    "brush": {"type": "round", "size": 36.0, "color": "#dd3322", "opacity": 0.9, "hardness": 0.9},
                    "points": [{"x": 80.0, "y": 80.0, "pressure": 1.0}, {"x": 180.0, "y": 140.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "a2",
                    "layer_id": "L1",
                    "brush": {"type": "round", "size": 36.0, "color": "#22aa44", "opacity": 0.9, "hardness": 0.9},
                    "points": [{"x": 100.0, "y": 70.0, "pressure": 1.0}, {"x": 160.0, "y": 160.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "a3",
                    "layer_id": "L1",
                    "brush": {"type": "round", "size": 36.0, "color": "#3366ee", "opacity": 0.9, "hardness": 0.9},
                    "points": [{"x": 90.0, "y": 110.0, "pressure": 1.0}, {"x": 190.0, "y": 110.0, "pressure": 1.0}]
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "top_s",
                    "layer_id": "L2",
                    "brush": {"type": "round", "size": 24.0, "color": "#eeaa22", "opacity": 0.7, "hardness": 0.8},
                    "points": [{"x": 110.0, "y": 60.0, "pressure": 1.0}, {"x": 170.0, "y": 180.0, "pressure": 1.0}]
                }),
            ),
        ];

        let mut kernel = Kernel::new("doc_b74", 256, 512, 256, 64 * 1024 * 1024).unwrap();
        for a in &atoms {
            kernel.apply_atom(a.clone()).unwrap();
        }
        let region = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let _ = kernel.render_region_rgba(region).unwrap();

        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |a: Atom, atoms: &mut Vec<Atom>, kernel: &mut Kernel| {
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
            let hot_px = kernel.render_region_rgba(region).unwrap();
            let mut cold = Kernel::new("doc_b74", 256, 512, 256, 64 * 1024 * 1024).unwrap();
            for x in atoms.iter() {
                cold.apply_atom(x.clone()).unwrap();
            }
            let cold_px = cold.render_region_rgba(region).unwrap();
            assert_eq!(
                hot_px,
                cold_px,
                "pixel mismatch after {:?}",
                atoms.last().unwrap().kind
            );
        };

        let r1 = Atom::new(
            yanshi_core::AtomKind::ReorderObjects,
            "u1",
            "s1",
            json!({"order": ["a2", "a3", "a1"]}),
        );
        let r1_id = r1.id.clone();
        push_and_check(r1, &mut atoms, &mut kernel);

        let r2 = Atom::new(
            yanshi_core::AtomKind::ReorderObjects,
            "u1",
            "s1",
            json!({"order": ["a3", "a2", "a1"]}),
        );
        let r2_id = r2.id.clone();
        push_and_check(r2, &mut atoms, &mut kernel);

        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": r2_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": r1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": r1_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds"
        );
    }

    #[test]
    fn zero_eviction_b75_props_create_layer_supersede_are_byte_exact() {
        let mut kernel = Kernel::new("doc_b75_test", 128, 256, 256, 16 * 1024 * 1024).unwrap();
        let mut atoms: Vec<Atom> = Vec::new();
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);

        let setup = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({"document_id": "doc_b75_test", "width": 256, "height": 256, "background": "#faf6f0"}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L0", "name": "L0", "z_index": 0, "blend_mode": "normal", "opacity": 0.9}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L1", "name": "L1", "z_index": 10, "blend_mode": "multiply", "opacity": 0.75}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L2", "name": "L2", "z_index": 20, "blend_mode": "normal", "opacity": 0.85}),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "base_rect",
                    "layer_id": "L0",
                    "z_index": 1,
                    "shape": "rect",
                    "geometry": {"x": 20.0, "y": 20.0, "w": 180.0, "h": 180.0},
                    "fill": "#2980b9",
                    "opacity": 0.8,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "mid_a",
                    "layer_id": "L1",
                    "z_index": 10,
                    "shape": "rect",
                    "geometry": {"x": 50.0, "y": 50.0, "w": 120.0, "h": 120.0},
                    "fill": "#c0392b",
                    "opacity": 0.85,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "mid_b",
                    "layer_id": "L1",
                    "z_index": 20,
                    "shape": "rect",
                    "geometry": {"x": 80.0, "y": 80.0, "w": 120.0, "h": 120.0},
                    "fill": "#27ae60",
                    "opacity": 0.85,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "top_rect",
                    "layer_id": "L2",
                    "z_index": 1,
                    "shape": "rect",
                    "geometry": {"x": 100.0, "y": 40.0, "w": 100.0, "h": 140.0},
                    "fill": "#8e44ad",
                    "opacity": 0.5,
                }),
            ),
        ];
        for mut a in setup {
            a.seq = (atoms.len() as u64) + 1;
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
        }
        let _ = kernel.render_region(full).unwrap();

        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |mut a: Atom, atoms: &mut Vec<Atom>, kernel: &mut Kernel| -> String {
            a.seq = (atoms.len() as u64) + 1;
            let id = a.id.clone();
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
            let got = kernel.render_region(full).unwrap();
            let mut cold = Kernel::new("doc_b75_test", 128, 256, 256, 16 * 1024 * 1024).unwrap();
            for ca in atoms.iter() {
                cold.apply_atom(ca.clone()).unwrap();
            }
            let expected = cold.render_region(full).unwrap();
            assert_eq!(got.rgba8, expected.rgba8, "mismatch after atom {id}");
            id
        };

        // 1. Layer name + locked + Revert/Reapply
        let name_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L1", "key": "name", "value": "Renamed"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let lock_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L1", "key": "locked", "value": true}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": lock_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": name_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": name_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 2. Empty CreateLayer + Revert + Reapply
        let tmp_layer_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L_tmp", "name": "Tmp", "z_index": 99}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": tmp_layer_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": tmp_layer_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 3. Layer z_index + Revert + Reapply
        let lz_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L1", "key": "z_index", "value": 30}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": lz_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": lz_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 4. Object fill + opacity + locked + Revert/Reapply
        let fill_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mid_b", "key": "fill", "value": "#f39c12"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let obj_lock_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mid_b", "key": "locked", "value": true}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": obj_lock_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": fill_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": fill_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 5. Object Supersede + Revert + Reapply
        let sup_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Supersede,
                "u1",
                "s1",
                json!({
                    "object_id": "mid_b",
                    "data": {
                        "shape": "rect",
                        "geometry": {"x": 60.0, "y": 60.0, "w": 130.0, "h": 110.0},
                        "fill": "#16a085",
                        "opacity": 0.7,
                    }
                }),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": sup_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": sup_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 6. Object z_index + Revert + Reapply
        let oz_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mid_b", "key": "z_index", "value": 5}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": oz_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": oz_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds"
        );
    }

    #[test]
    fn zero_eviction_b76_cross_layer_move_alpha_lock_transform_are_byte_exact() {
        let mut kernel = Kernel::new("doc_b76_test", 128, 256, 256, 16 * 1024 * 1024).unwrap();
        let mut atoms: Vec<Atom> = Vec::new();
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);

        let setup = vec![
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({"document_id": "doc_b76_test", "width": 256, "height": 256, "background": "#faf6f0"}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L0", "name": "L0", "z_index": 0, "blend_mode": "normal", "opacity": 0.9}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L1", "name": "L1", "z_index": 10, "blend_mode": "multiply", "opacity": 0.75}),
            ),
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "L2", "name": "L2", "z_index": 20, "blend_mode": "normal", "opacity": 0.85}),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "base_rect",
                    "layer_id": "L0",
                    "z_index": 1,
                    "shape": "rect",
                    "geometry": {"x": 20.0, "y": 20.0, "w": 200.0, "h": 200.0},
                    "fill": "#2980b9",
                    "opacity": 0.8,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "mover",
                    "layer_id": "L1",
                    "z_index": 10,
                    "shape": "rect",
                    "geometry": {"x": 60.0, "y": 60.0, "w": 140.0, "h": 140.0},
                    "fill": "#e67e22",
                    "opacity": 0.85,
                }),
            ),
            Atom::new(
                yanshi_core::AtomKind::DrawShape,
                "u1",
                "s1",
                json!({
                    "object_id": "top_rect",
                    "layer_id": "L2",
                    "z_index": 1,
                    "shape": "rect",
                    "geometry": {"x": 100.0, "y": 40.0, "w": 110.0, "h": 150.0},
                    "fill": "#8e44ad",
                    "opacity": 0.5,
                }),
            ),
        ];
        for mut a in setup {
            a.seq = (atoms.len() as u64) + 1;
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
        }
        let _ = kernel.render_region_rgba(full).unwrap();

        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |mut a: Atom, atoms: &mut Vec<Atom>, kernel: &mut Kernel| -> String {
            a.seq = (atoms.len() as u64) + 1;
            let id = a.id.clone();
            atoms.push(a.clone());
            kernel.apply_atom(a).unwrap();
            let got = kernel.render_region_rgba(full).unwrap();
            let mut cold = Kernel::new("doc_b76_test", 128, 256, 256, 16 * 1024 * 1024).unwrap();
            for ca in atoms.iter() {
                cold.apply_atom(ca.clone()).unwrap();
            }
            let expected = cold.render_region_rgba(full).unwrap();
            assert_eq!(got, expected, "mismatch after atom {id}");
            id
        };

        // 1. Cross-layer move L1 -> L2 -> L0 + Revert + Reapply
        let m1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mover", "key": "layer_id", "value": "L2"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let m2 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mover", "key": "layer_id", "value": "L0"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": m2}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": m1}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": m1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 2. Layer alpha_lock + Revert + Reapply
        let al_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "L2", "key": "alpha_lock", "value": true}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": al_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": al_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        // 3. Object SetProperty("transform") + Revert + Reapply
        let tf_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"object_id": "mover", "key": "transform", "value": [1.0, 0.0, 0.0, 1.0, 18.0, -12.0]}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": tf_id}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": tf_id}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds"
        );
    }

    #[test]
    fn zero_eviction_b77_selection_and_mask_ops_are_byte_exact() {
        let mut kernel = Kernel::new("doc_b77_test", 128, 256, 256, 32 * 1024 * 1024).unwrap();
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);
        let mut atoms: Vec<Atom> = Vec::new();
        let mut blobs: Vec<Vec<u8>> = Vec::new();

        let make_l8_patch = |w: u32, h: u32, val: u8| -> Vec<u8> {
            let mut px = vec![0u8; (w * h) as usize];
            for y in 2..h.saturating_sub(2) {
                for x in 2..w.saturating_sub(2) {
                    px[(y * w + x) as usize] = val;
                }
            }
            yanshi_render::png::encode_png_l8(w, h, &px).expect("encode_png_l8")
        };

        let mut push_seed = |a: Atom, k: &mut Kernel| {
            let rep = k.apply_atom(a.clone()).unwrap();
            let applied = k.log.by_seq(rep.seq).unwrap().clone();
            atoms.push(applied);
        };
        push_seed(
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({"document_id": "doc_b77_test", "width": 256, "height": 256, "background": "#faf6f0"}),
            ),
            &mut kernel,
        );
        for (lid, z, blend) in [
            ("l0", 10, "normal"),
            ("l1", 20, "multiply"),
            ("l2", 30, "normal"),
        ] {
            push_seed(
                Atom::new(
                    yanshi_core::AtomKind::CreateLayer,
                    "u1",
                    "s1",
                    json!({"layer_id": lid, "name": lid, "z_index": z, "blend_mode": blend, "opacity": 0.85}),
                ),
                &mut kernel,
            );
        }
        for i in 0..12usize {
            let lid = ["l0", "l1", "l2"][i % 3];
            let x = 20.0 + (i as f64) * 14.0;
            let y = 24.0 + ((i * 23) % 160) as f64;
            push_seed(
                Atom::new(
                    yanshi_core::AtomKind::DrawStroke,
                    "u1",
                    "s1",
                    json!({
                        "object_id": format!("s_{i}"),
                        "layer_id": lid,
                        "z_index": (i as i64) * 2,
                        "brush": {"size": 18.0, "color": "#c0392b", "opacity": 0.7, "hardness": 0.75},
                        "points": [[x, y, 1.0], [x + 48.0, y + 32.0, 0.9]],
                    }),
                ),
                &mut kernel,
            );
        }
        let _ = kernel.render_region_rgba(full).unwrap();
        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check =
            |a: Atom, atoms: &mut Vec<Atom>, blobs: &[Vec<u8>], k: &mut Kernel| -> String {
                let rep = k.apply_atom(a).unwrap();
                let applied = k.log.by_seq(rep.seq).unwrap().clone();
                let id = applied.id.clone();
                atoms.push(applied);
                let actual = k.render_region_rgba(full).unwrap();

                let mut fresh =
                    Kernel::new("doc_b77_test", 128, 256, 256, 32 * 1024 * 1024).unwrap();
                for b in blobs {
                    fresh.blob_put(b).unwrap();
                }
                for item in atoms.iter() {
                    fresh.apply_atom(item.clone()).unwrap();
                }
                let expected = fresh.render_region_rgba(full).unwrap();
                assert_eq!(actual, expected, "mismatch after atom {id}");
                id
            };

        // 1. Selection lifecycle (CreateSelection -> UpdateSelection -> Tombstone -> Revert/Reapply)
        let cs_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateSelection,
                "u1",
                "s1",
                json!({"selection_id": "sel_1", "shape": {"kind": "rect", "x": 16, "y": 16, "w": 120, "h": 120}}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let us_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::UpdateSelection,
                "u1",
                "s1",
                json!({"selection_id": "sel_1", "invert": true, "feather": 2.0}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let ts_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Tombstone,
                "u1",
                "s1",
                json!({"selection_id": "sel_1"}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        for tid in [ts_id.clone(), us_id.clone(), cs_id.clone()] {
            push_and_check(
                Atom::new(
                    yanshi_core::AtomKind::Revert,
                    "u1",
                    "s1",
                    json!({"target": tid}),
                ),
                &mut atoms,
                &blobs,
                &mut kernel,
            );
        }
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": cs_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": cs_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );

        // 2. Unattached mask CreateMask -> DeleteMask -> Revert/Reapply
        let cm_unattached = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateMask,
                "u1",
                "s1",
                json!({"mask_id": "m_unused", "shape": {"kind": "rect", "x": 10, "y": 10, "w": 64, "h": 64}}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let dm_unattached = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::DeleteMask,
                "u1",
                "s1",
                json!({"mask_id": "m_unused"}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": dm_unattached}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": cm_unattached}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );

        // 3. Attached mask: CreateMask -> SetProperty(mask_id) -> UpdateMask patches -> Revert/Reapply -> detach -> Revert
        let p1_bytes = make_l8_patch(48, 48, 220);
        let p1_hash = kernel.blob_put(&p1_bytes).unwrap();
        blobs.push(p1_bytes);
        let p2_bytes = make_l8_patch(48, 48, 180);
        let p2_hash = kernel.blob_put(&p2_bytes).unwrap();
        blobs.push(p2_bytes);

        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateMask,
                "u1",
                "s1",
                json!({"mask_id": "m_live", "shape": {"kind": "rect", "x": 32, "y": 32, "w": 160, "h": 160}}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let attach_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "l1", "key": "mask_id", "value": "m_live"}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let um1_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::UpdateMask,
                "u1",
                "s1",
                json!({
                    "mask_id": "m_live",
                    "patch": {"bbox": [40, 40, 48, 48], "target_u8": 0, "op": "lerp_deposit", "blob": p1_hash}
                }),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        let um2_id = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::UpdateMask,
                "u1",
                "s1",
                json!({
                    "mask_id": "m_live",
                    "patch": {"bbox": [96, 80, 48, 48], "target_u8": 255, "op": "lerp_deposit", "blob": p2_hash}
                }),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": um2_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": um2_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": um2_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": um1_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": attach_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": attach_id}),
            ),
            &mut atoms,
            &blobs,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses across all B77 selection & mask ops"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds across all B77 selection & mask ops"
        );
    }

    #[test]
    fn zero_eviction_b78_metadata_anchors_styles_collab_are_byte_exact() {
        let mut kernel = Kernel::new("doc_b78_test", 128, 256, 256, 32 * 1024 * 1024).unwrap();
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);
        let mut atoms: Vec<Atom> = Vec::new();

        let mut push_seed = |a: Atom, k: &mut Kernel| {
            let rep = k.apply_atom(a).unwrap();
            atoms.push(k.log.by_seq(rep.seq).unwrap().clone());
        };
        push_seed(
            Atom::new(
                yanshi_core::AtomKind::CreateDocument,
                "u1",
                "s1",
                json!({"document_id": "doc_b78_test", "width": 256, "height": 256, "background": "#faf6f0"}),
            ),
            &mut kernel,
        );
        push_seed(
            Atom::new(
                yanshi_core::AtomKind::CreateLayer,
                "u1",
                "s1",
                json!({"layer_id": "l0", "name": "L0", "z_index": 10}),
            ),
            &mut kernel,
        );
        push_seed(
            Atom::new(
                yanshi_core::AtomKind::DrawStroke,
                "u1",
                "s1",
                json!({
                    "object_id": "s_0",
                    "layer_id": "l0",
                    "z_index": 1,
                    "brush": {"size": 16.0, "color": "#2980b9", "opacity": 0.8, "hardness": 0.7},
                    "points": [[32.0, 32.0, 1.0], [180.0, 160.0, 0.9]],
                }),
            ),
            &mut kernel,
        );
        let _ = kernel.render_region_rgba(full).unwrap();
        let misses_before = kernel.stats().cache_misses;
        let full_folds_before = kernel.fold_counters().1;

        let push_and_check = |a: Atom, atoms: &mut Vec<Atom>, k: &mut Kernel| -> String {
            let rep = k.apply_atom(a).unwrap();
            let applied = k.log.by_seq(rep.seq).unwrap().clone();
            let id = applied.id.clone();
            atoms.push(applied);
            let actual = k.render_region_rgba(full).unwrap();

            let mut fresh = Kernel::new("doc_b78_test", 128, 256, 256, 32 * 1024 * 1024).unwrap();
            for item in atoms.iter() {
                fresh.apply_atom(item.clone()).unwrap();
            }
            let expected = fresh.render_region_rgba(full).unwrap();
            assert_eq!(actual, expected, "mismatch after atom {id}");
            id
        };

        let a1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetAnchor,
                "u1",
                "s1",
                json!({"name": "p1", "x": 100.0, "y": 120.0, "note": "n1"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let a2 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::DeleteAnchor,
                "u1",
                "s1",
                json!({"name": "p1"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": a2}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": a1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        let st1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateStyle,
                "u1",
                "s1",
                json!({"style_id": "st1", "name": "Ink"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        let st_del = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Tombstone,
                "u1",
                "s1",
                json!({"style_id": "st1"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": st_del}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": st1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        let c1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Comment,
                "u1",
                "s1",
                json!({"text": "note"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": c1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        let ck1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::CreateCheckpoint,
                "u1",
                "s1",
                json!({"checkpoint_id": "ck1", "name": "v1"}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": ck1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        let md1 = push_and_check(
            Atom::new(
                yanshi_core::AtomKind::SetProperty,
                "u1",
                "s1",
                json!({"layer_id": "l0", "key": "metadata", "value": {"tag": "hero"}}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Revert,
                "u1",
                "s1",
                json!({"target": md1}),
            ),
            &mut atoms,
            &mut kernel,
        );
        push_and_check(
            Atom::new(
                yanshi_core::AtomKind::Reapply,
                "u1",
                "s1",
                json!({"target": md1}),
            ),
            &mut atoms,
            &mut kernel,
        );

        assert_eq!(
            kernel.stats().cache_misses,
            misses_before,
            "expected 0 cache misses across all B78 metadata/anchor/style/collab ops"
        );
        assert_eq!(
            kernel.fold_counters().1,
            full_folds_before,
            "expected 0 full folds across all B78 metadata/anchor/style/collab ops"
        );
    }

    #[test]
    fn zero_eviction_b79_symmetry_and_transformed_strokes_are_byte_exact() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b79", 128, 256, 256, 64 * 1024 * 1024).expect("new");
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let mut push = |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| {
            let mut a =
                Atom::new(kind, "human:1", "session:a", payload).with_id(format!("a_{seq}"));
            a.seq = seq;
            seq += 1;
            log.push(a.clone());
            k.apply_atom(a).expect("apply");
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            json!({ "width": 256, "height": 256 }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            json!({ "layer_id": "L1", "z_index": 0 }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            json!({ "layer_id": "L2", "z_index": 1, "opacity": 0.85 }),
        );
        let full = Bbox::new(0.0, 0.0, 256.0, 256.0);
        let blank = k.render_region_rgba(full).expect("warm");
        let misses_before = k.stats().cache_misses;
        let full_before = k.fold_counters().2;

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| -> Vec<u8> {
            let live = k.render_region_rgba(full).expect("live");
            let mut cold =
                Kernel::new("doc_b79_cold", 128, 256, 256, 64 * 1024 * 1024).expect("cold new");
            for a in log {
                cold.apply_atom(a.clone()).expect("cold apply");
            }
            let expected = cold.render_region_rgba(full).expect("cold");
            assert_eq!(live, expected, "mismatch at {label}");
            live
        };

        // 1. Vertical symmetry stroke on top layer L2 (LayerSplit due to opacity < 1)
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            json!({
                "object_id": "s_vert",
                "layer_id": "L2",
                "z_index": 0,
                "points": [
                    { "x": 24.0, "y": 40.0, "pressure": 0.8 },
                    { "x": 64.0, "y": 96.0, "pressure": 1.0 }
                ],
                "size": 14.0,
                "hardness": 0.7,
                "opacity": 1.0,
                "spacing": 0.25,
                "color": [230, 50, 50, 255],
                "symmetry": "vertical"
            }),
        );
        let vert_id = log.last().unwrap().id.clone();
        let after_vert = assert_cold_eq(&mut k, &log, "vertical symmetry stroke");
        assert_ne!(after_vert, blank, "vertical symmetry stroke must paint ink");
        // Verify mirrored side (x = 256 - 24 = 232, y = 40) actually received red ink
        let m_idx = ((40 * 256 + 232) * 4) as usize;
        assert!(
            after_vert[m_idx + 3] > 0,
            "mirrored pixel must be painted by vertical symmetry stroke"
        );

        // 2. Horizontal symmetry stroke on bottom layer L1 (LayerSplit)
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            json!({
                "object_id": "s_horiz",
                "layer_id": "L1",
                "z_index": 0,
                "points": [
                    { "x": 36.0, "y": 30.0, "pressure": 0.9 },
                    { "x": 140.0, "y": 62.0, "pressure": 0.8 }
                ],
                "size": 12.0,
                "hardness": 0.6,
                "opacity": 1.0,
                "spacing": 0.25,
                "color": [25, 130, 230, 255],
                "symmetry": "horizontal"
            }),
        );
        let horiz_id = log.last().unwrap().id.clone();
        let after_horiz = assert_cold_eq(&mut k, &log, "horizontal symmetry stroke");
        let mh_idx = (((256 - 30) * 256 + 36) * 4) as usize;
        assert!(
            after_horiz[mh_idx + 3] > 0,
            "mirrored pixel must be painted by horizontal symmetry stroke"
        );

        // 3. Transformed stroke (non-identity transform)
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            json!({
                "object_id": "s_xform",
                "layer_id": "L2",
                "z_index": 1,
                "transform": { "matrix": [1.0, 0.0, 0.0, 1.0, 30.0, 20.0], "pivot": [0.0, 0.0] },
                "points": [
                    { "x": 50.0, "y": 50.0, "pressure": 1.0 },
                    { "x": 110.0, "y": 110.0, "pressure": 0.9 }
                ],
                "size": 10.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.25,
                "color": [25, 205, 50, 255]
            }),
        );
        let xform_id = log.last().unwrap().id.clone();
        let after_xform = assert_cold_eq(&mut k, &log, "transformed stroke");
        assert_ne!(
            after_xform, after_horiz,
            "transformed stroke must paint ink"
        );

        // 4. Undo & Redo transformed stroke, horizontal symmetry stroke, vertical symmetry stroke
        for (label, tid) in [("xform", xform_id), ("horiz", horiz_id), ("vert", vert_id)] {
            push(&mut k, &mut log, AtomKind::Revert, json!({ "target": tid }));
            let _ = assert_cold_eq(&mut k, &log, &format!("revert {label}"));
            push(
                &mut k,
                &mut log,
                AtomKind::Reapply,
                json!({ "target": tid }),
            );
            let _ = assert_cold_eq(&mut k, &log, &format!("reapply {label}"));
            push(&mut k, &mut log, AtomKind::Revert, json!({ "target": tid }));
            let _ = assert_cold_eq(&mut k, &log, &format!("revert2 {label}"));
        }

        assert_eq!(
            k.stats().cache_misses,
            misses_before,
            "symmetry and transformed strokes + undo/redo must incur zero tile cache misses"
        );
        assert_eq!(
            k.fold_counters().2,
            full_before,
            "symmetry and transformed strokes + undo/redo must incur zero full folds"
        );
    }

    #[test]
    fn zero_eviction_b80_symmetry_preview_smooth_commit_and_cancel_are_byte_exact() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc-b80", 64, 256, 256, 32 * 1024 * 1024).unwrap();
        let full_bbox = Bbox::new(0.0, 0.0, 256.0, 256.0);
        let mut seq = 1u64;
        let mut log: Vec<String> = Vec::new();
        let make_atom = |seq: &mut u64, kind: AtomKind, payload: Value| -> (String, String) {
            let id = format!("a{}", *seq);
            let mut atom = Atom::new(kind, "human:1", "session:a", payload).with_id(id.clone());
            atom.seq = *seq;
            *seq += 1;
            (id, serde_json::to_string(&atom).unwrap())
        };
        let push = |k: &mut Kernel,
                    log: &mut Vec<String>,
                    seq: &mut u64,
                    kind: AtomKind,
                    payload: Value|
         -> String {
            let (id, s) = make_atom(seq, kind, payload);
            k.apply_atom_json(&s).unwrap();
            log.push(s);
            id
        };
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::CreateDocument,
            serde_json::json!({"width": 256, "height": 256}),
        );
        let assert_cold_eq = |k: &mut Kernel, log: &[String], max_tol: u8, label: &str| {
            let hot = k.render_region_rgba(full_bbox).unwrap();
            let mut cold = Kernel::new("doc-b80-cold", 64, 256, 256, 32 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom_json(a).unwrap();
            }
            let expected = cold.render_region_rgba(full_bbox).unwrap();
            let mut max_diff = 0u8;
            let mut diffs = 0usize;
            for (&a, &b) in hot.iter().zip(expected.iter()) {
                let d = a.abs_diff(b);
                if d > max_diff {
                    max_diff = d;
                }
                if d > max_tol {
                    diffs += 1;
                }
            }
            assert_eq!(
                diffs, 0,
                "RGBA mismatch at {label}: {diffs} channels exceed tol={max_tol} (max_diff={max_diff})"
            );
        };

        // 3 layers: L1 (bottom), L2 (middle, opacity 0.8), L3 (top)
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base"}),
        );
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Mid", "opacity": 0.8}),
        );
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "Top"}),
        );
        // Seed strokes on all layers
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "seed_l1",
                "layer_id": "L1",
                "points": [[16.0, 16.0, 1.0], [240.0, 240.0, 1.0]],
                "size": 12.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "color": [0.9, 0.2, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "seed_l3",
                "layer_id": "L3",
                "points": [[240.0, 20.0, 1.0], [20.0, 240.0, 1.0]],
                "size": 8.0,
                "hardness": 0.9,
                "opacity": 0.5,
                "color": [0.2, 0.3, 0.9, 1.0]
            }),
        );
        let _ = k.render_region_rgba(full_bbox).unwrap();

        let misses_before = k.stats().cache_misses;
        let full_before = k.fold_counters().2;

        // Case 1: Live Symmetry::Vertical preview (non-axis-crossing) on TopDirect (L3) -> direct promote + undo/redo
        let pts_left = vec![
            [24.0, 40.0, 0.7],
            [42.0, 68.0, 0.85],
            [64.0, 96.0, 0.95],
            [82.0, 128.0, 0.8],
        ];
        for end in 2..=pts_left.len() {
            let preview = serde_json::json!({
                "layer_id": "L3",
                "type": "stroke",
                "data": {
                    "points": &pts_left[..end],
                    "size": 10.0,
                    "hardness": 0.75,
                    "opacity": 0.8,
                    "spacing": 0.2,
                    "color": [0.1, 0.75, 0.3, 1.0],
                    "symmetry": "vertical"
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let (c1_id, c1_atom) = make_atom(
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "sym_v_top",
                "layer_id": "L3",
                "points": pts_left,
                "size": 10.0,
                "hardness": 0.75,
                "opacity": 0.8,
                "spacing": 0.2,
                "color": [0.1, 0.75, 0.3, 1.0],
                "symmetry": "vertical"
            }),
        );
        k.commit_preview(&c1_atom).unwrap();
        log.push(c1_atom);
        assert_cold_eq(&mut k, &log, 0, "case1 commit sym_v_top");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Revert,
            serde_json::json!({"target": c1_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case1 revert sym_v_top");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Reapply,
            serde_json::json!({"target": c1_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case1 reapply sym_v_top");

        // Case 2: Live Symmetry::Vertical preview (non-axis-crossing) on LayerSplit (L2) -> direct promote + undo/redo
        let pts_l2 = vec![
            [30.0, 150.0, 0.85],
            [55.0, 175.0, 0.85],
            [78.0, 200.0, 0.85],
        ];
        for end in 2..=pts_l2.len() {
            let preview = serde_json::json!({
                "layer_id": "L2",
                "type": "stroke",
                "data": {
                    "points": &pts_l2[..end],
                    "size": 12.0,
                    "hardness": 0.7,
                    "opacity": 0.85,
                    "spacing": 0.2,
                    "color": [0.85, 0.5, 0.1, 1.0],
                    "symmetry": "vertical"
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let (c2_id, c2_atom) = make_atom(
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "sym_v_mid",
                "layer_id": "L2",
                "points": pts_l2,
                "size": 12.0,
                "hardness": 0.7,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.85, 0.5, 0.1, 1.0],
                "symmetry": "vertical"
            }),
        );
        k.commit_preview(&c2_atom).unwrap();
        log.push(c2_atom);
        assert_cold_eq(&mut k, &log, 0, "case2 commit sym_v_mid");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Revert,
            serde_json::json!({"target": c2_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case2 revert sym_v_mid");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Reapply,
            serde_json::json!({"target": c2_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case2 reapply sym_v_mid");

        // Case 4: Raw preview -> pointer-up smoothed commit (`smooth: true`) -> zero-eviction restore + smooth stamp
        let pts_smooth = vec![
            [150.0, 30.0, 0.7],
            [175.0, 60.0, 0.9],
            [205.0, 48.0, 0.85],
            [225.0, 90.0, 0.75],
        ];
        for end in 2..=pts_smooth.len() {
            let preview = serde_json::json!({
                "layer_id": "L2",
                "type": "stroke",
                "data": {
                    "points": &pts_smooth[..end],
                    "size": 9.0,
                    "hardness": 0.8,
                    "opacity": 0.9,
                    "spacing": 0.2,
                    "color": [0.1, 0.6, 0.9, 1.0]
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let (c4_id, c4_atom) = make_atom(
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "smooth_commit_l2",
                "layer_id": "L2",
                "points": pts_smooth,
                "smooth": true,
                "size": 9.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.1, 0.6, 0.9, 1.0]
            }),
        );
        k.commit_preview(&c4_atom).unwrap();
        log.push(c4_atom);
        assert_cold_eq(&mut k, &log, 0, "case4 commit smooth_commit_l2");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Revert,
            serde_json::json!({"target": c4_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case4 revert smooth_commit_l2");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Reapply,
            serde_json::json!({"target": c4_id}),
        );
        assert_cold_eq(&mut k, &log, 0, "case4 reapply smooth_commit_l2");

        // Case 3: Axis-crossing Symmetry::Horizontal preview -> non-promoted zero-eviction restore + exact re-stamp
        let pts_cross = vec![[50.0, 100.0, 0.8], [90.0, 128.0, 0.9], [140.0, 156.0, 0.85]];
        for end in 2..=pts_cross.len() {
            let preview = serde_json::json!({
                "layer_id": "L3",
                "type": "stroke",
                "data": {
                    "points": &pts_cross[..end],
                    "size": 14.0,
                    "hardness": 0.65,
                    "opacity": 0.6,
                    "spacing": 0.2,
                    "color": [0.6, 0.1, 0.85, 1.0],
                    "symmetry": "horizontal"
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let (c3_id, c3_atom) = make_atom(
            &mut seq,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "sym_h_cross",
                "layer_id": "L3",
                "points": pts_cross,
                "size": 14.0,
                "hardness": 0.65,
                "opacity": 0.6,
                "spacing": 0.2,
                "color": [0.6, 0.1, 0.85, 1.0],
                "symmetry": "horizontal"
            }),
        );
        k.commit_preview(&c3_atom).unwrap();
        log.push(c3_atom);
        assert_cold_eq(&mut k, &log, 1, "case3 commit axis-crossing sym_h");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Revert,
            serde_json::json!({"target": c3_id}),
        );
        assert_cold_eq(&mut k, &log, 1, "case3 revert axis-crossing sym_h");
        push(
            &mut k,
            &mut log,
            &mut seq,
            AtomKind::Reapply,
            serde_json::json!({"target": c3_id}),
        );
        assert_cold_eq(&mut k, &log, 1, "case3 reapply axis-crossing sym_h");

        // Case 5: Live symmetry preview cancelled via `clear_preview()` -> zero-eviction pre-tile restore
        let pts_cancel = [[30.0, 30.0, 0.9], [60.0, 60.0, 0.9], [90.0, 90.0, 0.9]];
        for end in 2..=pts_cancel.len() {
            let preview = serde_json::json!({
                "layer_id": "L3",
                "type": "stroke",
                "data": {
                    "points": &pts_cancel[..end],
                    "size": 16.0,
                    "hardness": 0.8,
                    "opacity": 0.95,
                    "spacing": 0.2,
                    "color": [0.95, 0.1, 0.1, 1.0],
                    "symmetry": "vertical"
                }
            })
            .to_string();
            k.extend_preview_stroke(&preview).unwrap();
            let _ = k.render_region_rgba(full_bbox).unwrap();
        }
        let cancelled_bb = k.clear_preview();
        assert!(cancelled_bb.is_some());
        assert_cold_eq(&mut k, &log, 1, "case5 after clear_preview symmetry cancel");

        assert_eq!(
            k.stats().cache_misses,
            misses_before,
            "Batch 80 symmetry preview, smooth commit, axis-crossing commit, and cancel must incur zero tile cache misses"
        );
        assert_eq!(
            k.fold_counters().2,
            full_before,
            "Batch 80 must incur zero full folds"
        );
    }

    #[test]
    fn zero_eviction_b81_clipping_mask_segment_metadata_and_symmetry() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b81", 128, 384, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let full = Bbox::new(0.0, 0.0, 384.0, 256.0);

        let make_atom = |seq: &mut u64, kind: AtomKind, payload: Value| -> Atom {
            let s = *seq;
            *seq += 1;
            let mut a = Atom::new(kind, "human:test", "s1", payload);
            a.id = format!("a_{s}");
            a.seq = s;
            a
        };

        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                let a = make_atom(&mut seq, kind, payload);
                let id = a.id.clone();
                k.apply_atom(a.clone()).unwrap();
                log.push(a);
                id
            };

        // Transparent canvas so clipping_mask visibly clips against lower layer alpha
        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({
                "doc_id": "doc_b81",
                "width": 384,
                "height": 256,
                "background": [0, 0, 0, 0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "z_index": 0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Clip", "z_index": 1}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "Top", "z_index": 2}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "base_s",
                "layer_id": "L1",
                "points": [[60.0, 60.0, 1.0], [180.0, 140.0, 1.0]],
                "size": 48.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.15, 0.55, 0.9, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "clip_s",
                "layer_id": "L2",
                "points": [[40.0, 120.0, 1.0], [260.0, 80.0, 1.0]],
                "size": 44.0,
                "hardness": 0.8,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.95, 0.25, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "sym_s",
                "layer_id": "L1",
                "points": [[30.0, 40.0, 0.9], [70.0, 190.0, 0.9]],
                "size": 16.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.1, 0.85, 0.3, 1.0],
                "symmetry": "vertical"
            }),
        );

        // Warm tile cache
        let _ = k.render_region_rgba(full).unwrap();
        let warm_tiles = k.renderer.cache().len();
        assert!(warm_tiles > 0);
        let misses_baseline = k.renderer.cache().stats().misses;

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let live = k.render_region_rgba(full).unwrap();
            assert_eq!(
                k.renderer.cache().len(),
                warm_tiles,
                "{label}: tile cache must not shrink"
            );
            assert_eq!(
                k.renderer.cache().stats().misses,
                misses_baseline,
                "{label}: must incur 0 tile cache misses (0 evictions)"
            );
            let mut cold = Kernel::new("doc_b81_cold", 128, 384, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom(a.clone()).unwrap();
            }
            let expected = cold.render_region_rgba(full).unwrap();
            if live != expected {
                let mut diff_cnt = 0usize;
                let mut first = None;
                for i in (0..live.len()).step_by(4) {
                    if live[i..i + 4] != expected[i..i + 4] {
                        diff_cnt += 1;
                        if first.is_none() {
                            let px = i / 4;
                            first =
                                Some((px % 384, px / 384, &live[i..i + 4], &expected[i..i + 4]));
                        }
                    }
                }
                panic!("{label}: {diff_cnt} differing pixels, first={first:?}");
            }
        };

        // 1. Toggle clipping_mask + blend_mode + opacity + Revert/Reapply (0 evictions)
        let clip_on = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "clipping_mask", "value": true}),
        );
        assert_cold_eq(&mut k, &log, "clipping_mask on");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "blend_mode", "value": "multiply"}),
        );
        assert_cold_eq(&mut k, &log, "blend_mode with clipping_mask");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.55}),
        );
        assert_cold_eq(&mut k, &log, "opacity with clipping_mask");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": clip_on}),
        );
        assert_cold_eq(&mut k, &log, "revert clipping_mask");

        push(
            &mut k,
            &mut log,
            AtomKind::Reapply,
            serde_json::json!({"target": clip_on}),
        );
        assert_cold_eq(&mut k, &log, "reapply clipping_mask");

        // 2. Custom layer metadata key (0 dirty tiles & 0 evictions)
        let meta_id = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L1", "key": "color_tag", "value": "orange"}),
        );
        assert_eq!(
            k.last_tiles.len(),
            0,
            "custom layer metadata must report 0 dirty tiles"
        );
        assert_cold_eq(&mut k, &log, "custom layer metadata");
        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": meta_id}),
        );
        assert_eq!(k.last_tiles.len(), 0);
        assert_cold_eq(&mut k, &log, "revert custom layer metadata");

        // Turn clipping_mask off before cross-layer / reorder / tombstone symmetry tests
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "clipping_mask", "value": false}),
        );
        assert_cold_eq(&mut k, &log, "clipping_mask off");

        // 3. Symmetry stroke cross-layer move, z_index, tombstone (both halves bit-exact)
        let move_sym = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"object_id": "sym_s", "key": "layer_id", "value": "L3"}),
        );
        assert_cold_eq(&mut k, &log, "symmetry cross-layer move");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": move_sym}),
        );
        assert_cold_eq(&mut k, &log, "revert symmetry cross-layer move");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"object_id": "sym_s", "key": "z_index", "value": -1}),
        );
        assert_cold_eq(&mut k, &log, "symmetry z_index");

        let tomb_sym = push(
            &mut k,
            &mut log,
            AtomKind::Tombstone,
            serde_json::json!({"object_id": "sym_s"}),
        );
        assert_cold_eq(&mut k, &log, "symmetry tombstone");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": tomb_sym}),
        );
        assert_cold_eq(&mut k, &log, "revert symmetry tombstone");

        // 4. Warm-cache apply_segment (mixed strokes + layer props <= 64 atoms) -> 0 evictions + bit-exact
        let mut bad_atom = Atom::new(
            AtomKind::SetProperty,
            "human:test",
            "s1",
            serde_json::json!({"layer_id": "L1", "key": "name", "value": "Bad"}),
        );
        bad_atom.id = "bad_ooo".to_owned();
        bad_atom.seq = seq + 99;
        assert!(
            k.apply_segment(vec![bad_atom]).is_err(),
            "out-of-order segment must fail atomically"
        );

        let seg_atoms = vec![
            make_atom(
                &mut seq,
                AtomKind::DrawStroke,
                serde_json::json!({
                    "object_id": "seg_s1",
                    "layer_id": "L3",
                    "points": [[100.0, 20.0, 0.8], [220.0, 60.0, 0.9]],
                    "size": 12.0,
                    "hardness": 0.7,
                    "opacity": 0.8,
                    "spacing": 0.2,
                    "color": [0.9, 0.8, 0.1, 1.0]
                }),
            ),
            make_atom(
                &mut seq,
                AtomKind::SetProperty,
                serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.75}),
            ),
            make_atom(
                &mut seq,
                AtomKind::SetProperty,
                serde_json::json!({"layer_id": "L3", "key": "color_tag", "value": "blue"}),
            ),
        ];
        let _seg_report = k.apply_segment(seg_atoms.clone()).unwrap();
        log.extend(seg_atoms);
        assert_cold_eq(&mut k, &log, "warm-cache apply_segment");

        // 5. Regression: TopDirect stroke on L3 after L2 opacity split-cache, then L2 opacity again
        let seg2 = vec![
            make_atom(
                &mut seq,
                AtomKind::DrawStroke,
                serde_json::json!({
                    "object_id": "seg_s2",
                    "layer_id": "L3",
                    "points": [[140.0, 100.0, 0.9], [260.0, 140.0, 0.9]],
                    "size": 14.0,
                    "hardness": 0.8,
                    "opacity": 0.9,
                    "spacing": 0.2,
                    "color": [0.2, 0.9, 0.8, 1.0]
                }),
            ),
            make_atom(
                &mut seq,
                AtomKind::SetProperty,
                serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.6}),
            ),
        ];
        let _ = k.apply_segment(seg2.clone()).unwrap();
        log.extend(seg2);
        assert_cold_eq(
            &mut k,
            &log,
            "top-direct invalidates lower layer_split_cache",
        );
    }

    #[test]
    fn zero_eviction_b82_layer_group_and_surgical_cache_invalidation() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b82", 128, 384, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let full = Bbox::new(0.0, 0.0, 384.0, 256.0);

        let make_atom = |seq: &mut u64, kind: AtomKind, payload: Value| -> Atom {
            let s = *seq;
            *seq += 1;
            let mut a = Atom::new(kind, "human:test", "s1", payload);
            a.id = format!("a_{s}");
            a.seq = s;
            a
        };

        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                let a = make_atom(&mut seq, kind, payload);
                let id = a.id.clone();
                k.apply_atom(a.clone()).unwrap();
                log.push(a);
                id
            };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({
                "doc_id": "doc_b82",
                "width": 384,
                "height": 256,
                "background": [250, 248, 245, 255]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "G1", "name": "Group1", "type": "layer_group", "z_index": 0, "opacity": 0.8}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Child1", "parent_id": "G1", "z_index": 1}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Child2", "parent_id": "G1", "z_index": 2}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "Top", "z_index": 3}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s1",
                "layer_id": "L1",
                "points": [[40.0, 40.0, 1.0], [180.0, 120.0, 1.0]],
                "size": 30.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.1, 0.45, 0.9, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s2",
                "layer_id": "L2",
                "points": [[80.0, 140.0, 1.0], [280.0, 60.0, 1.0]],
                "size": 28.0,
                "hardness": 0.8,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.95, 0.25, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s3",
                "layer_id": "L3",
                "points": [[240.0, 160.0, 1.0], [340.0, 210.0, 1.0]],
                "size": 24.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.2, 0.8, 0.3, 1.0]
            }),
        );

        let _ = k.render_region_rgba(full).unwrap();
        let warm_tiles = k.renderer.cache().len();
        let misses_baseline = k.renderer.cache().stats().misses;

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let live = k.render_region_rgba(full).unwrap();
            assert_eq!(k.renderer.cache().len(), warm_tiles, "{label}: cache size");
            assert_eq!(
                k.renderer.cache().stats().misses,
                misses_baseline,
                "{label}: must incur 0 cache misses"
            );
            let mut cold = Kernel::new("doc_b82_cold", 128, 384, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom(a.clone()).unwrap();
            }
            let expected = cold.render_region_rgba(full).unwrap();
            let max_diff = live
                .iter()
                .zip(expected.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(max_diff <= 1, "{label}: max_diff={max_diff} vs cold render");
        };

        // 1. LayerGroup opacity, visibility, reparenting (parent_id)
        let g_op = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "G1", "key": "opacity", "value": 0.45}),
        );
        assert!(k.renderer.has_layer_stack_split_cache());
        assert_cold_eq(&mut k, &log, "group opacity");

        let g_vis = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "G1", "key": "visible", "value": false}),
        );
        assert_cold_eq(&mut k, &log, "group hide");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": g_vis}),
        );
        assert_cold_eq(&mut k, &log, "group show via revert");

        let reparent = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L3", "key": "parent_id", "value": "G1"}),
        );
        assert_cold_eq(&mut k, &log, "reparent L3 into G1");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": reparent}),
        );
        assert_cold_eq(&mut k, &log, "revert reparent L3");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": g_op}),
        );
        assert_cold_eq(&mut k, &log, "revert group opacity");

        // 2. Surgical cache invalidation across TopDirect, LayerSplit, and ObjectDrag
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L1", "key": "parent_id", "value": null}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "parent_id", "value": null}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::Tombstone,
            serde_json::json!({"layer_id": "G1"}),
        );
        assert!(k.renderer.has_layer_stack_split_cache());
        assert_cold_eq(&mut k, &log, "after removing group");

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_top_surgical",
                "layer_id": "L3",
                "points": [[20.0, 20.0, 0.9], [50.0, 50.0, 0.9]],
                "size": 12.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.9, 0.6, 0.1, 1.0]
            }),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "TopDirect stroke must surgically preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "surgical TopDirect stroke");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.55}),
        );
        assert_cold_eq(&mut k, &log, "L2 opacity after surgical TopDirect");

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_mid_surgical",
                "layer_id": "L2",
                "points": [[290.0, 30.0, 0.9], [340.0, 70.0, 0.9]],
                "size": 14.0,
                "hardness": 0.7,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.6, 0.1, 0.9, 1.0]
            }),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "LayerSplit stroke must surgically preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "surgical LayerSplit stroke");

        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "s1", "dx": 12.0, "dy": 8.0}),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "ObjectDrag must surgically preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "surgical ObjectDrag");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L1", "key": "opacity", "value": 0.7}),
        );
        assert_cold_eq(&mut k, &log, "L1 opacity after surgical ObjectDrag");
    }

    #[test]
    fn zero_eviction_b83_preview_undo_and_cross_layer_group_clip() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b83", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);

        let make_atom = |seq: &mut u64, kind: AtomKind, payload: Value| -> Atom {
            let s = *seq;
            *seq += 1;
            let mut a = Atom::new(kind, "human:test", "s1", payload);
            a.id = format!("b83_{s}");
            a.seq = 0;
            a
        };

        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                let a = make_atom(&mut seq, kind, payload);
                let id = a.id.clone();
                k.apply_atom(a.clone()).unwrap();
                log.push(a);
                id
            };

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let misses_before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot");
            let misses_after = k.stats().cache_misses;
            assert_eq!(
                misses_after, misses_before,
                "{label}: must incur 0 tile cache misses (0 evictions)"
            );
            let mut cold = Kernel::new("doc_b83", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom(a.clone()).expect("cold apply");
            }
            let expected = cold.render_region_rgba(full).expect("cold");
            assert_eq!(hot.len(), expected.len(), "{label}: length mismatch");
            let max_diff = hot
                .iter()
                .zip(expected.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(
                max_diff <= 1,
                "{label}: pixel mismatch (max_diff={max_diff})"
            );
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({
                "doc_id": "doc_b83",
                "width": 512,
                "height": 256,
                "background": [240, 236, 228, 255]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "G1", "name": "Group", "layer_type": "layer_group", "z_index": 0, "opacity": 0.9}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "parent_id": "G1", "z_index": 1, "blend_mode": "multiply", "opacity": 0.85}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Clip", "parent_id": "G1", "z_index": 2, "clipping_mask": true, "opacity": 0.8}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "Top", "z_index": 3}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_base",
                "layer_id": "L1",
                "points": [[60.0, 60.0, 1.0], [200.0, 180.0, 1.0]],
                "size": 36.0,
                "hardness": 0.8,
                "opacity": 0.95,
                "spacing": 0.2,
                "color": [0.85, 0.3, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_clip",
                "layer_id": "L2",
                "points": [[80.0, 40.0, 1.0], [180.0, 200.0, 1.0]],
                "size": 28.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.15, 0.45, 0.9, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_top",
                "layer_id": "L3",
                "points": [[300.0, 60.0, 1.0], [440.0, 180.0, 1.0]],
                "size": 20.0,
                "hardness": 0.85,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.1, 0.7, 0.35, 1.0]
            }),
        );

        // Warm tile cache + layer_stack_split_cache.
        let _ = k.render_region_rgba(full).expect("warm");
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "G1", "key": "opacity", "value": 0.8}),
        );
        assert!(k.renderer.has_layer_stack_split_cache());
        assert_cold_eq(&mut k, &log, "warm layer_stack_split_cache");

        // 1. Live TopDirect preview -> commit_preview preserves layer_stack_split_cache.
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L3",
            "points": [[310.0, 50.0, 1.0], [340.0, 80.0, 1.0]],
            "size": 12.0,
            "hardness": 0.8,
            "opacity": 1.0,
            "spacing": 0.2,
            "color": [0.9, 0.1, 0.2, 1.0]
        });
        let p2 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L3",
            "points": [[310.0, 50.0, 1.0], [340.0, 80.0, 1.0], [370.0, 110.0, 1.0]],
            "size": 12.0,
            "hardness": 0.8,
            "opacity": 1.0,
            "spacing": 0.2,
            "color": [0.9, 0.1, 0.2, 1.0]
        });
        let _ = k.extend_preview_stroke(&p1.to_string()).expect("preview 1");
        let _ = k.extend_preview_stroke(&p2.to_string()).expect("preview 2");
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "TopDirect live preview must preserve layer_stack_split_cache"
        );
        let mut commit_atom = Atom::new(
            AtomKind::DrawStroke,
            "human:test",
            "s1",
            serde_json::json!({
                "object_id": "s_live_top",
                "layer_id": "L3",
                "points": [[310.0, 50.0, 1.0], [340.0, 80.0, 1.0], [370.0, 110.0, 1.0]],
                "size": 12.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.9, 0.1, 0.2, 1.0]
            }),
        );
        commit_atom.id = "b83_commit_live".to_owned();
        let commit_id = commit_atom.id.clone();
        log.push(commit_atom.clone());
        let commit_json = serde_json::to_string(&commit_atom).unwrap();
        k.commit_preview(&commit_json).expect("commit preview");
        assert!(k.renderer.has_layer_stack_split_cache());
        assert_cold_eq(&mut k, &log, "TopDirect preview commit");

        // 2. LIFO Revert + Reapply via restore_tile_snapshot preserves layer_stack_split_cache.
        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": commit_id}),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "LIFO Revert restore_tile_snapshot must preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "LIFO Revert of TopDirect stroke");

        push(
            &mut k,
            &mut log,
            AtomKind::Reapply,
            serde_json::json!({"target": commit_id}),
        );
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "LIFO Reapply restore_tile_snapshot must preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "LIFO Reapply of TopDirect stroke");

        // 3. LayerSplit live preview cancelled via clear_preview preserves layer_stack_split_cache.
        let p_mid = serde_json::json!({
            "type": "stroke",
            "layer_id": "L1",
            "points": [[90.0, 90.0, 1.0], [130.0, 130.0, 1.0]],
            "size": 16.0,
            "hardness": 0.7,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.2, 0.8, 0.3, 1.0]
        });
        let _ = k
            .extend_preview_stroke(&p_mid.to_string())
            .expect("preview mid");
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "LayerSplit live preview must preserve layer_stack_split_cache"
        );
        let _ = k.clear_preview();
        assert!(
            k.renderer.has_layer_stack_split_cache(),
            "clear_preview restore_tile_snapshot must preserve layer_stack_split_cache"
        );
        assert_cold_eq(&mut k, &log, "after LayerSplit clear_preview");

        // 4. Cross-layer move inside LayerGroup + clipping_mask + Multiply + non-transparent bg.
        let move_id = push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"object_id": "s_clip", "key": "layer_id", "value": "L3"}),
        );
        assert_cold_eq(
            &mut k,
            &log,
            "cross-layer move out of clipping_mask LayerGroup",
        );

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": move_id}),
        );
        assert_cold_eq(&mut k, &log, "Revert cross-layer move");

        push(
            &mut k,
            &mut log,
            AtomKind::Reapply,
            serde_json::json!({"target": move_id}),
        );
        assert_cold_eq(&mut k, &log, "Reapply cross-layer move");
    }

    #[test]
    fn zero_eviction_b84_layer_split_drag_reorder_in_group_and_clip() {
        use yanshi_core::AtomKind;
        let mut k = Kernel::new("doc_b84", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 1u64;
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);

        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                let s = seq;
                seq += 1;
                let mut a = Atom::new(kind, "human:test", "s1", payload);
                a.id = format!("b84_{s}");
                a.seq = 0;
                let id = a.id.clone();
                k.apply_atom(a.clone()).unwrap();
                log.push(a);
                id
            };

        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let misses_before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot");
            let misses_after = k.stats().cache_misses;
            assert_eq!(
                misses_after, misses_before,
                "{label}: must incur 0 tile cache misses (0 evictions)"
            );
            let mut cold = Kernel::new("doc_b84", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold.apply_atom(a.clone()).expect("cold apply");
            }
            let expected = cold.render_region_rgba(full).expect("cold");
            assert_eq!(hot.len(), expected.len(), "{label}: length mismatch");
            let max_diff = hot
                .iter()
                .zip(expected.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(
                max_diff <= 1,
                "{label}: pixel mismatch (max_diff={max_diff})"
            );
        };

        // Transparent background so clipping_mask alpha clipping is strongly exercised!
        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({"doc_id": "doc_b84", "width": 512, "height": 256}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "G1", "name": "Group", "type": "layer_group", "z_index": 0, "opacity": 0.85}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "parent_id": "G1", "z_index": 1, "opacity": 0.9}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Clip", "parent_id": "G1", "z_index": 2, "clipping_mask": true, "blend_mode": "multiply", "opacity": 0.8}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L3", "name": "TopChild", "parent_id": "G1", "z_index": 3, "opacity": 1.0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_base_a",
                "layer_id": "L1",
                "points": [[60.0, 60.0, 1.0], [200.0, 180.0, 1.0]],
                "size": 44.0,
                "hardness": 0.8,
                "opacity": 0.95,
                "spacing": 0.2,
                "color": [0.9, 0.35, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_base_b",
                "layer_id": "L1",
                "points": [[100.0, 40.0, 1.0], [160.0, 200.0, 1.0]],
                "size": 36.0,
                "hardness": 0.75,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.2, 0.8, 0.3, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_clip_a",
                "layer_id": "L2",
                "points": [[40.0, 120.0, 1.0], [230.0, 120.0, 1.0]],
                "size": 40.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.15, 0.45, 0.95, 1.0]
            }),
        );

        // Warm tile cache.
        let _ = k.render_region_rgba(full).expect("warm");

        // 1. Direct DrawStroke on child base layer L1 (under clipping_mask L2) -> LayerSplit, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_base_c",
                "layer_id": "L1",
                "points": [[50.0, 150.0, 1.0], [210.0, 90.0, 1.0]],
                "size": 24.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.95, 0.75, 0.1, 1.0]
            }),
        );
        assert_cold_eq(
            &mut k,
            &log,
            "LayerSplit DrawStroke on L1 under clipping_mask",
        );

        // 2. Direct DrawStroke + Erase on clipping_mask layer L2 -> LayerSplit, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_clip_b",
                "layer_id": "L2",
                "points": [[70.0, 70.0, 1.0], [220.0, 170.0, 1.0]],
                "size": 26.0,
                "hardness": 0.75,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.8, 0.15, 0.75, 1.0]
            }),
        );
        assert_cold_eq(&mut k, &log, "LayerSplit DrawStroke on clipping_mask L2");

        push(
            &mut k,
            &mut log,
            AtomKind::Erase,
            serde_json::json!({
                "object_id": "e_clip",
                "layer_id": "L2",
                "points": [[100.0, 100.0, 1.0], [160.0, 140.0, 1.0]],
                "size": 22.0,
                "hardness": 0.7,
                "opacity": 0.8
            }),
        );
        assert_cold_eq(&mut k, &log, "LayerSplit Erase on clipping_mask L2");

        // 3. Live preview + commit on top child layer L3 (parent G1 has opacity 0.85 -> must use LayerSplit, NOT TopDirect!).
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L3",
            "points": [[280.0, 60.0, 1.0], [340.0, 120.0, 1.0]],
            "size": 18.0,
            "hardness": 0.8,
            "opacity": 1.0,
            "spacing": 0.2,
            "color": [0.2, 0.6, 0.9, 1.0]
        });
        let _ = k
            .extend_preview_stroke(&p1.to_string())
            .expect("preview L3");
        let mut c_atom = Atom::new(
            AtomKind::DrawStroke,
            "human:test",
            "s1",
            serde_json::json!({
                "object_id": "s_top_child",
                "layer_id": "L3",
                "points": [[280.0, 60.0, 1.0], [340.0, 120.0, 1.0]],
                "size": 18.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.2, 0.6, 0.9, 1.0]
            }),
        );
        c_atom.id = "b84_commit_l3".to_owned();
        c_atom.seq = 0;
        log.push(c_atom.clone());
        k.commit_preview(&serde_json::to_string(&c_atom).unwrap())
            .expect("commit L3");
        assert_cold_eq(
            &mut k,
            &log,
            "live preview + commit on L3 inside opacity<1 group",
        );

        // 4. Object drag (Move) on L1 (under clipping_mask) AND on L2 (clipping_mask itself) -> 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "s_base_c", "dx": 18.0, "dy": -12.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag on L1 under clipping_mask");

        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "s_clip_b", "dx": -14.0, "dy": 16.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag on clipping_mask L2");

        // 5. ReorderObjects on L1 (under clipping_mask) -> 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::ReorderObjects,
            serde_json::json!({"layer_id": "L1", "order": ["s_base_c", "s_base_b", "s_base_a"]}),
        );
        assert_cold_eq(&mut k, &log, "ReorderObjects on L1 under clipping_mask");

        // 6. Layer SetProperty on clipping_mask L2 -> LayerSplit recomposite, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "opacity", "value": 0.55}),
        );
        assert_cold_eq(&mut k, &log, "SetProperty opacity on clipping_mask L2");
    }

    #[test]
    fn zero_eviction_b85_masked_layer_alpha_lock_and_empty_group_create() {
        use yanshi_core::AtomKind;

        let mut k = Kernel::new("doc_b85", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut idx = 0u64;
        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                idx += 1;
                let mut a = Atom::new(kind, "human:test", "s1", payload);
                a.id = format!("b85_{idx}");
                a.seq = 0;
                log.push(a.clone());
                k.apply_atom(a).expect("apply");
                format!("b85_{idx}")
            };
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let assert_cold_eq_tol = |k: &mut Kernel, log: &[Atom], label: &str, tol: u8| {
            let before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot render");
            let after = k.stats().cache_misses;
            assert_eq!(after, before, "{label}: expected 0 tile cache misses");

            let mut cold_k = Kernel::new("doc_b85", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold_k.apply_atom(a.clone()).expect("cold apply");
            }
            let cold = cold_k.render_region_rgba(full).expect("cold render");
            let max_diff = hot
                .iter()
                .zip(cold.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            let diff_px = hot
                .chunks_exact(4)
                .zip(cold.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            assert!(
                max_diff <= tol,
                "{label}: hot vs cold pixel mismatch (max_diff={max_diff}, diff_px={diff_px}, tol={tol})"
            );
        };
        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            assert_cold_eq_tol(k, log, label, 0);
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({"width": 512, "height": 256, "background": "transparent"}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "z_index": 0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateMask,
            serde_json::json!({
                "mask_id": "M1",
                "shape": {"kind": "rect", "x": 60.0, "y": 40.0, "w": 220.0, "h": 170.0}
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({
                "layer_id": "L2",
                "name": "Masked",
                "z_index": 1,
                "mask_id": "M1",
                "blend_mode": "multiply",
                "opacity": 0.85
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({
                "layer_id": "L3",
                "name": "TopAlphaLock",
                "z_index": 2,
                "alpha_lock": true
            }),
        );

        // Seed strokes on L1, L2 (masked), and L3 (alpha_lock).
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l1",
                "layer_id": "L1",
                "points": [[20.0, 20.0, 1.0], [460.0, 220.0, 1.0]],
                "size": 50.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.9, 0.85, 0.7, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_a",
                "layer_id": "L2",
                "points": [[30.0, 80.0, 1.0], [340.0, 140.0, 1.0]],
                "size": 36.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.85, 0.2, 0.2, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_b",
                "layer_id": "L2",
                "points": [[120.0, 30.0, 1.0], [180.0, 230.0, 1.0]],
                "size": 24.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.15, 0.45, 0.9, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l3_a",
                "layer_id": "L3",
                "points": [[300.0, 40.0, 1.0], [420.0, 160.0, 1.0]],
                "size": 22.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.2, 0.75, 0.35, 1.0]
            }),
        );

        // Warm tile cache.
        let _ = k.render_region_rgba(full).expect("warm");
        assert_cold_eq(&mut k, &log, "initial warm");

        // 1. DrawStroke directly on masked layer L2 -> LayerSplit with active_mask, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_c",
                "layer_id": "L2",
                "points": [[40.0, 190.0, 1.0], [320.0, 70.0, 1.0]],
                "size": 28.0,
                "hardness": 0.6,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.7, 0.1, 0.8, 1.0]
            }),
        );
        assert_cold_eq(&mut k, &log, "DrawStroke on masked layer L2");

        // 2. Live preview + commit on masked layer L2 -> 0 evictions.
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L2",
            "points": [[50.0, 50.0, 1.0], [140.0, 120.0, 1.0]],
            "size": 20.0,
            "hardness": 0.7,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.1, 0.8, 0.7, 1.0]
        });
        let _ = k
            .extend_preview_stroke(&p1.to_string())
            .expect("preview 1 on masked L2");
        let p2 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L2",
            "points": [[50.0, 50.0, 1.0], [140.0, 120.0, 1.0], [220.0, 180.0, 1.0], [310.0, 210.0, 1.0]],
            "size": 20.0,
            "hardness": 0.7,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.1, 0.8, 0.7, 1.0]
        });
        let _ = k
            .extend_preview_stroke(&p2.to_string())
            .expect("preview 2 on masked L2");
        let mut c_atom = Atom::new(
            AtomKind::DrawStroke,
            "human:test",
            "s1",
            serde_json::json!({
                "object_id": "s_l2_prev",
                "layer_id": "L2",
                "points": [
                    [50.0, 50.0, 1.0],
                    [140.0, 120.0, 1.0],
                    [220.0, 180.0, 1.0],
                    [310.0, 210.0, 1.0]
                ],
                "size": 20.0,
                "hardness": 0.7,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.1, 0.8, 0.7, 1.0]
            }),
        );
        c_atom.id = "b85_commit_l2".to_owned();
        c_atom.seq = 0;
        log.push(c_atom.clone());
        k.commit_preview(&serde_json::to_string(&c_atom).unwrap())
            .expect("commit preview on masked L2");
        assert_cold_eq(&mut k, &log, "live preview + commit on masked L2");

        // 3. Erase on masked layer L2 -> 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::Erase,
            serde_json::json!({
                "object_id": "e_l2",
                "layer_id": "L2",
                "points": [[100.0, 90.0, 1.0], [200.0, 150.0, 1.0]],
                "size": 22.0,
                "hardness": 0.7,
                "opacity": 0.8
            }),
        );
        assert_cold_eq(&mut k, &log, "Erase on masked layer L2");

        // 4. ObjectDrag (Move) on masked layer L2 -> ObjectDrag with active_mask, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "s_l2_c", "dx": 22.0, "dy": -14.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag on masked layer L2");

        // 5. UpdateMask (patch) + Revert + Reapply -> recomposite_cached_tiles_for_layer_mask, 0 evictions.
        let um_id = push(
            &mut k,
            &mut log,
            AtomKind::UpdateMask,
            serde_json::json!({
                "mask_id": "M1",
                "patch": {
                    "op": "subtract",
                    "shape": {"kind": "rect", "x": 110.0, "y": 80.0, "w": 90.0, "h": 70.0},
                    "bbox": [110.0, 80.0, 90.0, 70.0]
                }
            }),
        );
        assert_cold_eq(&mut k, &log, "UpdateMask patch on M1");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": um_id}),
        );
        assert_cold_eq(&mut k, &log, "Revert UpdateMask on M1");

        push(
            &mut k,
            &mut log,
            AtomKind::Reapply,
            serde_json::json!({"target": um_id}),
        );
        assert_cold_eq(&mut k, &log, "Reapply UpdateMask on M1");

        // 6. Detach and re-attach mask_id via SetProperty -> 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "mask_id", "value": Value::Null}),
        );
        assert_cold_eq(&mut k, &log, "Detach mask_id on L2");

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L2", "key": "mask_id", "value": "M1"}),
        );
        assert_cold_eq(&mut k, &log, "Re-attach mask_id on L2");

        // 7. DrawStroke on top layer L3 with alpha_lock: true -> TopDirect, 0 evictions.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l3_b",
                "layer_id": "L3",
                "points": [[310.0, 170.0, 1.0], [450.0, 70.0, 1.0]],
                "size": 18.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.95, 0.5, 0.1, 1.0]
            }),
        );
        assert_cold_eq_tol(&mut k, &log, "DrawStroke on alpha_lock top layer L3", 1);

        // 8. Create empty LayerGroup, empty child layer, and empty clipping_mask layer -> 0 evictions.
        let _ = push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "G_empty", "name": "EmptyGroup", "type": "layer_group", "z_index": 3}),
        );
        assert_cold_eq_tol(&mut k, &log, "CreateLayer empty LayerGroup", 1);

        let c_empty_id = push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L_child_empty", "name": "EmptyChild", "parent_id": "G_empty", "clipping_mask": true, "z_index": 4}),
        );
        assert_cold_eq_tol(
            &mut k,
            &log,
            "CreateLayer empty child clipping_mask layer",
            1,
        );

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": c_empty_id}),
        );
        assert_cold_eq_tol(&mut k, &log, "Revert empty child clipping_mask layer", 1);

        push(
            &mut k,
            &mut log,
            AtomKind::SetProperty,
            serde_json::json!({"layer_id": "L3", "key": "alpha_lock", "value": false}),
        );
        assert_cold_eq_tol(&mut k, &log, "SetProperty alpha_lock O(1) toggle", 1);
    }

    #[test]
    fn zero_eviction_b86_active_selection_stroke_preview_erase_drag_and_linked_layer() {
        use yanshi_core::AtomKind;

        let mut k = Kernel::new("doc_b86", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 0u64;
        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                seq += 1;
                let id = format!("b86_{seq:04}");
                let mut a = Atom::new(kind, "human:test", "s1", payload);
                a.id = id.clone();
                a.seq = 0;
                log.push(a.clone());
                k.apply_atom(a).expect("apply");
                id
            };
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let assert_cold_eq_tol = |k: &mut Kernel, log: &[Atom], label: &str, tol: u8| {
            let before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot render");
            let after = k.stats().cache_misses;
            assert_eq!(after, before, "{label}: expected 0 tile cache misses");

            let mut cold_k = Kernel::new("doc_b86", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold_k.apply_atom(a.clone()).expect("cold apply");
            }
            let cold = cold_k.render_region_rgba(full).expect("cold render");
            let max_diff = hot
                .iter()
                .zip(cold.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            let diff_px = hot
                .chunks_exact(4)
                .zip(cold.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            assert!(
                max_diff <= tol,
                "{label}: hot vs cold pixel mismatch (max_diff={max_diff}, diff_px={diff_px}, tol={tol})"
            );
        };
        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            assert_cold_eq_tol(k, log, label, 0);
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({"width": 512, "height": 256, "background": "transparent"}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "Base", "z_index": 0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L2", "name": "Top", "z_index": 1}),
        );
        // Base strokes on L1 & L2 before any selection.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l1_base",
                "layer_id": "L1",
                "points": [[30.0, 40.0, 1.0], [260.0, 200.0, 1.0]],
                "size": 28.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.2, 0.4, 0.85, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_base",
                "layer_id": "L2",
                "points": [[60.0, 180.0, 1.0], [420.0, 70.0, 1.0]],
                "size": 26.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.85, 0.25, 0.2, 1.0]
            }),
        );
        // Warm tile cache.
        let _ = k.render_region_rgba(full).expect("warm");
        assert_cold_eq(&mut k, &log, "initial warm");

        // 1. Create global selection SEL_GLOBAL -> 0 evictions, bit-exact.
        let sel_global_id = push(
            &mut k,
            &mut log,
            AtomKind::CreateSelection,
            serde_json::json!({
                "selection_id": "SEL_GLOBAL",
                "shape": {"kind": "rect", "x": 80.0, "y": 50.0, "w": 220.0, "h": 150.0}
            }),
        );
        assert_cold_eq(&mut k, &log, "CreateSelection global SEL_GLOBAL");

        // 2. Live stroke preview + clear + commit DrawStroke under SEL_GLOBAL -> LayerSplit, 0 evictions, bit-exact.
        let misses_prev = k.stats().cache_misses;
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L2",
            "points": [[40.0, 120.0, 1.0], [180.0, 120.0, 1.0]],
            "size": 24.0,
            "hardness": 0.8,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.95, 0.8, 0.1, 1.0]
        });
        let _ = k.extend_preview_stroke(&p1.to_string()).expect("preview 1");
        let p2 = serde_json::json!({
            "type": "stroke",
            "layer_id": "L2",
            "points": [[40.0, 120.0, 1.0], [180.0, 120.0, 1.0], [340.0, 120.0, 1.0]],
            "size": 24.0,
            "hardness": 0.8,
            "opacity": 0.9,
            "spacing": 0.2,
            "color": [0.95, 0.8, 0.1, 1.0]
        });
        let _ = k.extend_preview_stroke(&p2.to_string()).expect("preview 2");
        let _ = k.render_region_rgba(full).expect("render preview");
        assert_eq!(
            k.stats().cache_misses,
            misses_prev,
            "Preview stroke under SEL_GLOBAL should have 0 tile misses"
        );
        let _ = k.clear_preview();

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_sel_a",
                "layer_id": "L2",
                "points": [[40.0, 120.0, 1.0], [180.0, 120.0, 1.0], [340.0, 120.0, 1.0]],
                "size": 24.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.95, 0.8, 0.1, 1.0]
            }),
        );
        assert_cold_eq(&mut k, &log, "DrawStroke #1 under SEL_GLOBAL");

        // Second DrawStroke on already-built split tiles -> exercises pre-existing split tile clipped stamping.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_sel_b",
                "layer_id": "L2",
                "points": [[60.0, 80.0, 1.0], [320.0, 190.0, 1.0]],
                "size": 22.0,
                "hardness": 0.7,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.6, 0.2, 0.9, 1.0]
            }),
        );
        assert_cold_eq(
            &mut k,
            &log,
            "DrawStroke #2 (cached split) under SEL_GLOBAL",
        );

        // 3. Live erase preview + clear + commit Erase under SEL_GLOBAL -> 0 evictions, bit-exact.
        let misses_eprev = k.stats().cache_misses;
        let ep1 = serde_json::json!({
            "type": "retouch",
            "retouch_type": "erase",
            "layer_id": "L2",
            "points": [[60.0, 110.0, 1.0], [200.0, 130.0, 1.0]],
            "size": 28.0,
            "hardness": 0.7,
            "opacity": 1.0
        });
        let _ = k
            .extend_preview_stroke(&ep1.to_string())
            .expect("erase preview");
        let _ = k.render_region_rgba(full).expect("render erase preview");
        assert_eq!(
            k.stats().cache_misses,
            misses_eprev,
            "Preview erase under SEL_GLOBAL should have 0 tile misses"
        );
        let _ = k.clear_preview();

        push(
            &mut k,
            &mut log,
            AtomKind::Erase,
            serde_json::json!({
                "object_id": "e_l2_sel",
                "layer_id": "L2",
                "points": [[60.0, 110.0, 1.0], [200.0, 130.0, 1.0], [330.0, 130.0, 1.0]],
                "size": 28.0,
                "hardness": 0.7,
                "opacity": 1.0
            }),
        );
        assert_cold_eq(&mut k, &log, "Erase under SEL_GLOBAL");

        // 4. CreateObject (Shape) under SEL_GLOBAL -> LayerSplit, 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::CreateObject,
            serde_json::json!({
                "object_id": "sh_l2_sel",
                "layer_id": "L2",
                "object_type": "shape",
                "data": {
                    "kind": "rect",
                    "x": 150.0,
                    "y": 30.0,
                    "w": 180.0,
                    "h": 140.0,
                    "color": [0.1, 0.8, 0.85, 0.9]
                }
            }),
        );
        assert_cold_eq(&mut k, &log, "CreateObject Shape under SEL_GLOBAL");

        // 5. ObjectDrag (Move) under SEL_GLOBAL -> 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "sh_l2_sel", "dx": -30.0, "dy": 25.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag Move under SEL_GLOBAL");

        // 6. Remove SEL_GLOBAL, create selection linked ONLY to L1 -> L2 uses TopDirect (0 evictions).
        let _ = sel_global_id;
        push(
            &mut k,
            &mut log,
            AtomKind::Tombstone,
            serde_json::json!({"selection_id": "SEL_GLOBAL", "target": sel_global_id}),
        );
        // Re-warm after removing SEL_GLOBAL (which affected objects created after it).
        let _ = k
            .render_region_rgba(full)
            .expect("rewarm after tombstoning SEL_GLOBAL");
        push(
            &mut k,
            &mut log,
            AtomKind::CreateSelection,
            serde_json::json!({
                "selection_id": "SEL_L1",
                "linked_layer": "L1",
                "shape": {"kind": "rect", "x": 40.0, "y": 40.0, "w": 160.0, "h": 140.0}
            }),
        );
        assert_cold_eq(&mut k, &log, "CreateSelection linked to L1");

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "s_l2_unclipped",
                "layer_id": "L2",
                "points": [[280.0, 40.0, 1.0], [460.0, 210.0, 1.0]],
                "size": 20.0,
                "hardness": 0.8,
                "opacity": 1.0,
                "spacing": 0.2,
                "color": [0.1, 0.75, 0.35, 1.0]
            }),
        );
        assert_cold_eq_tol(
            &mut k,
            &log,
            "DrawStroke on L2 with selection linked to L1",
            1,
        );
    }

    #[test]
    fn zero_eviction_b87_vector_layer_draw_preview_erase_supersede_drag_and_tombstone() {
        use yanshi_core::AtomKind;

        let mut k = Kernel::new("doc_b87", 128, 512, 256, 64 * 1024 * 1024).unwrap();
        let mut log: Vec<Atom> = Vec::new();
        let mut seq = 0u64;
        let mut push =
            |k: &mut Kernel, log: &mut Vec<Atom>, kind: AtomKind, payload: Value| -> String {
                seq += 1;
                let id = format!("b87_{seq:04}");
                let mut a = Atom::new(kind, "human:test", "s1", payload);
                a.id = id.clone();
                a.seq = 0;
                log.push(a.clone());
                k.apply_atom(a).expect("apply");
                id
            };
        let full = Bbox::new(0.0, 0.0, 512.0, 256.0);
        let assert_cold_eq = |k: &mut Kernel, log: &[Atom], label: &str| {
            let before = k.stats().cache_misses;
            let hot = k.render_region_rgba(full).expect("hot render");
            let after = k.stats().cache_misses;
            assert_eq!(after, before, "{label}: expected 0 tile cache misses");

            let mut cold_k = Kernel::new("doc_b87", 128, 512, 256, 64 * 1024 * 1024).unwrap();
            for a in log {
                cold_k.apply_atom(a.clone()).expect("cold apply");
            }
            let cold = cold_k.render_region_rgba(full).expect("cold render");
            let max_diff = hot
                .iter()
                .zip(cold.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            let diff_px = hot
                .chunks_exact(4)
                .zip(cold.chunks_exact(4))
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(
                max_diff, 0,
                "{label}: hot vs cold pixel mismatch (max_diff={max_diff}, diff_px={diff_px})"
            );
        };

        push(
            &mut k,
            &mut log,
            AtomKind::CreateDocument,
            serde_json::json!({"width": 512, "height": 256, "background": "transparent"}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "L1", "name": "RasterBase", "z_index": 0}),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::CreateLayer,
            serde_json::json!({"layer_id": "V1", "name": "VectorInk", "type": "vector", "z_index": 1}),
        );
        // Seed strokes on L1 and V1.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "r_base",
                "layer_id": "L1",
                "points": [[20.0, 30.0, 1.0], [460.0, 210.0, 1.0]],
                "size": 36.0,
                "hardness": 0.8,
                "opacity": 0.9,
                "spacing": 0.2,
                "color": [0.85, 0.8, 0.65, 1.0]
            }),
        );
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "v_s1",
                "layer_id": "V1",
                "points": [[40.0, 60.0, 1.0], [320.0, 190.0, 1.0]],
                "size": 24.0,
                "hardness": 0.75,
                "opacity": 0.85,
                "spacing": 0.2,
                "color": [0.15, 0.35, 0.85, 1.0]
            }),
        );
        // Warm tile cache.
        let _ = k.render_region_rgba(full).expect("warm");
        assert_cold_eq(&mut k, &log, "initial warm");

        // 1. Live stroke preview + clear + commit DrawStroke #1 & #2 on Vector layer V1 -> LayerSplit + vector_raster cache, 0 evictions, bit-exact.
        let misses_prev = k.stats().cache_misses;
        let p1 = serde_json::json!({
            "type": "stroke",
            "layer_id": "V1",
            "points": [[80.0, 200.0, 1.0], [220.0, 110.0, 1.0]],
            "size": 20.0,
            "hardness": 0.8,
            "opacity": 0.8,
            "spacing": 0.2,
            "color": [0.9, 0.2, 0.3, 1.0]
        });
        let _ = k.extend_preview_stroke(&p1.to_string()).expect("preview 1");
        let p2 = serde_json::json!({
            "type": "stroke",
            "layer_id": "V1",
            "points": [[80.0, 200.0, 1.0], [220.0, 110.0, 1.0], [380.0, 60.0, 1.0]],
            "size": 20.0,
            "hardness": 0.8,
            "opacity": 0.8,
            "spacing": 0.2,
            "color": [0.9, 0.2, 0.3, 1.0]
        });
        let _ = k.extend_preview_stroke(&p2.to_string()).expect("preview 2");
        let _ = k.render_region_rgba(full).expect("render preview");
        assert_eq!(
            k.stats().cache_misses,
            misses_prev,
            "Preview stroke on Vector layer V1 should have 0 tile misses"
        );
        let _ = k.clear_preview();

        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "v_s2",
                "layer_id": "V1",
                "points": [[80.0, 200.0, 1.0], [220.0, 110.0, 1.0], [380.0, 60.0, 1.0]],
                "size": 20.0,
                "hardness": 0.8,
                "opacity": 0.8,
                "spacing": 0.2,
                "color": [0.9, 0.2, 0.3, 1.0]
            }),
        );
        assert_cold_eq(&mut k, &log, "DrawStroke #1 on Vector layer V1");

        // Second stroke hits pre-existing LayerSplit tiles -> exercises stamp_stroke_via_cache in split loop.
        push(
            &mut k,
            &mut log,
            AtomKind::DrawStroke,
            serde_json::json!({
                "object_id": "v_s3",
                "layer_id": "V1",
                "points": [[120.0, 40.0, 1.0], [340.0, 210.0, 1.0]],
                "size": 18.0,
                "hardness": 0.7,
                "opacity": 0.75,
                "spacing": 0.2,
                "color": [0.1, 0.75, 0.4, 1.0]
            }),
        );
        assert_cold_eq(
            &mut k,
            &log,
            "DrawStroke #2 (cached split) on Vector layer V1",
        );

        // 2. Erase on Vector layer V1 -> 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::Erase,
            serde_json::json!({
                "object_id": "v_e1",
                "layer_id": "V1",
                "points": [[150.0, 100.0, 1.0], [270.0, 150.0, 1.0]],
                "size": 26.0,
                "hardness": 0.7,
                "opacity": 1.0
            }),
        );
        assert_cold_eq(&mut k, &log, "Erase on Vector layer V1");

        // 3. CreateObject (Shape) + Move (ObjectDrag) on Vector layer V1 -> 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::CreateObject,
            serde_json::json!({
                "object_id": "v_sh1",
                "layer_id": "V1",
                "object_type": "shape",
                "data": {
                    "kind": "rect",
                    "x": 200.0,
                    "y": 60.0,
                    "w": 110.0,
                    "h": 90.0,
                    "color": [0.7, 0.2, 0.9, 0.85]
                }
            }),
        );
        assert_cold_eq(&mut k, &log, "CreateObject Shape on Vector layer V1");

        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "v_sh1", "dx": 35.0, "dy": 25.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag Move Shape on Vector layer V1");

        // 4. Move a vector stroke (v_s3) -> ObjectDrag + vector_raster fingerprint update, 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::Move,
            serde_json::json!({"object_id": "v_s3", "dx": -24.0, "dy": 18.0}),
        );
        assert_cold_eq(&mut k, &log, "ObjectDrag Move Stroke on Vector layer V1");

        // 5. Supersede a vector stroke (v_s2) in place -> ObjectDrag, 0 evictions, bit-exact.
        push(
            &mut k,
            &mut log,
            AtomKind::Supersede,
            serde_json::json!({
                "object_id": "v_s2",
                "layer_id": "V1",
                "object_type": "stroke",
                "data": {
                    "points": [[90.0, 190.0, 1.0], [260.0, 90.0, 1.0], [410.0, 80.0, 1.0]],
                    "size": 22.0,
                    "hardness": 0.8,
                    "opacity": 0.9,
                    "spacing": 0.2,
                    "color": [0.95, 0.55, 0.1, 1.0]
                }
            }),
        );
        assert_cold_eq(&mut k, &log, "Supersede Stroke on Vector layer V1");

        // 6. Tombstone + Revert on Vector layer V1 -> ObjectDrag, 0 evictions, bit-exact.
        let tomb_id = push(
            &mut k,
            &mut log,
            AtomKind::Tombstone,
            serde_json::json!({"object_id": "v_sh1"}),
        );
        assert_cold_eq(&mut k, &log, "Tombstone Shape on Vector layer V1");

        push(
            &mut k,
            &mut log,
            AtomKind::Revert,
            serde_json::json!({"target": tomb_id}),
        );
        assert_cold_eq(&mut k, &log, "Revert Tombstone Shape on Vector layer V1");
    }
}
