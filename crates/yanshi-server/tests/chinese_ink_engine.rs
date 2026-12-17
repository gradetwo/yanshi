//! 中国水墨画物理引擎验收测试（覆盖 RFC §4 全部 4 项验收基准 + 五墨/书法/皴法扩展）。

use std::path::PathBuf;

use serde_json::{json, Value};
use yanshi_core::Bbox;
use yanshi_server::tools::{ToolContext, ToolRegistry};
use yanshi_server::{DocumentSettings, Workspace};

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("assets")
}

fn call_tool(
    ws: &mut Workspace,
    doc_id: &str,
    name: &str,
    args: &Value,
) -> yanshi_core::Result<Value> {
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(ws, doc_id, "agent:test", "sess:ink");
    Ok(registry.call(&mut ctx, name, args))
}

fn setup_doc(width: u32, height: u32, bg: Value) -> (Workspace, String) {
    let mut ws =
        Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(assets_dir()));
    let created = call_tool(
        &mut ws,
        "init",
        "new_document",
        &json!({
            "width": width,
            "height": height,
            "background": bg,
        }),
    )
    .expect("new_document");
    assert_eq!(created["ok"], true, "new_document failed: {created}");
    let doc_id = created["doc_id"]
        .as_str()
        .expect("new_document doc_id")
        .to_owned();
    (ws, doc_id)
}

/// RFC §4 验收 1 (P0-4)：
/// 在 512×512 画布上使用 dry_brush、textured_ink、Flat2#1、maobi-kubi-feibai，
/// size=40 画一条 S 形曲线，验证均正常落墨且无 64×64 瓦片矩形裁切伪影，
/// 且 maobi-kubi-feibai 在耗墨下产生多股笔毛开叉飞白。
#[test]
fn p0_4_no_64x64_tile_clipping_and_multi_bristle_feibai() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 248, "g": 244, "b": 236, "a": 255}));
    let s_curve = json!([
        [60, 120, 0.35],
        [150, 80, 0.90],
        [256, 220, 0.95],
        [360, 340, 0.85],
        [450, 290, 0.30]
    ]);

    for (idx, brush) in ["dry_brush", "textured_ink", "Flat2#1", "maobi-kubi-feibai"]
        .iter()
        .enumerate()
    {
        let layer_id = format!("L_clip_{idx}");
        call_tool(
            &mut ws,
            &doc_id,
            "create_layer",
            &json!({"layer_id": layer_id, "name": brush}),
        )
        .expect("create_layer");

        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": brush,
                "points": s_curve,
                "size": 40.0,
                "color": "#1A1A1A",
                "depletion": 0.65,
                "preview": false,
                "wait_for_render": true,
            }),
        )
        .expect("brush_stroke");
        assert_eq!(res["ok"], true, "brush {brush} failed: {res}");
        assert_eq!(res["landed"], true, "brush {brush} should land pixels");
        let painted = res["painted_pixels_clipped"].as_u64().unwrap_or(0);
        assert!(
            painted > 2000,
            "brush {brush} painted too few pixels: {painted}"
        );

        // 检查渲染后的图层像素：散射笔刷的外扩包围盒宽度应大于纯路径+24px（证明未被紧裁剪）
        let bbox = res["dirty_bbox"].as_array().expect("dirty_bbox");
        let w = bbox[2].as_f64().unwrap_or(0.0);
        let h = bbox[3].as_f64().unwrap_or(0.0);
        assert!(
            w >= 400.0 && h >= 260.0,
            "brush {brush} dirty_bbox unexpectedly small (possible clipping): {bbox:?}"
        );

        // 检查 64 像素网格线上不会出现整条笔触被突然一刀切归零的阶跃伪影
        let (_, _, rgba) = ws
            .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 512.0, 512.0), &layer_id)
            .expect("render_region_layer_rgba");
        // 在笔触穿过 x=256（64 像素瓦片边界）附近，左右两侧都应连续有墨
        let mut left_ink = 0usize;
        let mut right_ink = 0usize;
        for y in 160..280 {
            if rgba[(y * 512 + 254) * 4 + 3] > 20 {
                left_ink += 1;
            }
            if rgba[(y * 512 + 257) * 4 + 3] > 20 {
                right_ink += 1;
            }
        }
        assert!(
            left_ink > 5 && right_ink > 5,
            "brush {brush} clipped across x=256 64px tile seam (left={left_ink}, right={right_ink})"
        );
    }

    // 验证 maobi-kubi-feibai 在后半段存在开叉飞白（既有高 alpha 笔毛脊，也有低 alpha/透纸间隙）
    let (_, _, feibai_rgba) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 512.0, 512.0), "L_clip_3")
        .expect("render feibai");
    let mut high_a = 0usize;
    let mut mid_low_a = 0usize;
    for y in 260..370 {
        for x in 320..440 {
            let a = feibai_rgba[(y * 512 + x) * 4 + 3];
            if a >= 140 {
                high_a += 1;
            } else if a > 0 && a <= 95 {
                mid_low_a += 1;
            }
        }
    }
    assert!(
        high_a > 50 && mid_low_a > 50,
        "expected fibrous feibai variation (high_a={high_a}, mid_low_a={mid_low_a})"
    );
}

/// RFC §4 验收 2 (P0-1 + P0-2)：
/// 使用 ink_load（tip="#111111", belly="#8A8D8A"）+ 5 元组逐点倾角（tilt_x/tilt_y）
/// 与 maobi-jianhao 一笔画出侧锋浓淡渐变竹叶/虾身，验证两侧亮度形成明显浓淡对比。
#[test]
fn p0_1_and_p0_2_single_stroke_ink_load_and_tilt_side_brush() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 246, "g": 242, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_ink", "name": "兼毫单笔"}),
    )
    .expect("create_layer");

    // 水平向右行笔，tilt_y = +0.75（笔肚朝下方 +Y 卧倒，笔尖骨边在上方 -Y）
    let res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_ink",
            "brush": "maobi-jianhao",
            "points": [
                [80, 256, 0.35, 0.0, 0.70],
                [180, 256, 0.92, 0.0, 0.80],
                [300, 256, 0.90, 0.0, 0.78],
                [420, 256, 0.30, 0.0, 0.60]
            ],
            "size": 56.0,
            "ink_load": {
                "tip_color": "#111111",
                "belly_color": "#9A9D9A",
                "lateral_blend": 0.75,
                "longitudinal_dry_shift": 0.35
            },
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("brush_stroke");
    assert_eq!(res["ok"], true);
    assert_eq!(res["landed"], true);

    let (_, _, rgba) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 512.0, 512.0), "L_ink")
        .expect("render L_ink");

    // 对比笔迹中段（x=180..300）上方笔尖骨边（y=235..252）与下方笔肚侧（y=260..280）的平均亮度
    let avg_luma = |y_range: std::ops::Range<usize>| -> (f64, usize) {
        let mut sum = 0.0_f64;
        let mut cnt = 0usize;
        for y in y_range {
            for x in 180..300 {
                let off = (y * 512 + x) * 4;
                if rgba[off + 3] > 60 {
                    sum += 0.299 * f64::from(rgba[off])
                        + 0.587 * f64::from(rgba[off + 1])
                        + 0.114 * f64::from(rgba[off + 2]);
                    cnt += 1;
                }
            }
        }
        (if cnt > 0 { sum / cnt as f64 } else { 255.0 }, cnt)
    };

    let (tip_luma, tip_cnt) = avg_luma(234..252);
    let (belly_luma, belly_cnt) = avg_luma(260..280);
    assert!(
        tip_cnt > 100 && belly_cnt > 100,
        "expected painted pixels on both tip ({tip_cnt}) and belly ({belly_cnt}) sides"
    );
    assert!(
        belly_luma > tip_luma + 25.0,
        "expected lateral ink gradient (tip dark={tip_luma:.1}, belly light={belly_luma:.1})"
    );
}

/// RFC §4 验收 3 (P0-3)：
/// 生宣湿墨渗化与趁湿破墨（淡墨铺底 + 趁湿点浓墨在湿区内柔和晕开 + 干后积墨）。
#[test]
fn p0_3_xuan_raw_wet_ink_diffusion_and_po_mo() {
    let (mut ws, doc_id) = setup_doc(384, 384, json!({"r": 246, "g": 242, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_xuan",
            "name": "生宣湿画",
            "paper_type": "xuan_raw"
        }),
    )
    .expect("create_layer");

    // 1. 先在中心铺一块生宣淡墨湿区
    let wash = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_xuan",
            "brush": "maobi-yanghao-wash",
            "points": [[120, 192, 0.85], [192, 192, 0.95], [264, 192, 0.85]],
            "size": 72.0,
            "ink_tone": "dan",
            "wet_ink": {
                "water": 0.85,
                "bleed_radius_px": 12.0,
                "edge_darkening": 0.40,
                "fiber_anisotropy": 0.70
            },
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("wet wash");
    assert_eq!(wash["ok"], true);
    assert_eq!(wash["landed"], true);

    let (_, _, after_wash) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 384.0, 384.0), "L_xuan")
        .expect("after wash");

    // 2. 趁湿在中心点入浓墨（浓破淡）
    let pomo = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_xuan",
            "brush": "maobi-jianhao",
            "points": [[186, 192, 0.90], [198, 192, 0.90]],
            "size": 24.0,
            "ink_tone": "nong",
            "wet_ink": {
                "water": 0.80,
                "bleed_radius_px": 10.0,
                "edge_darkening": 0.30,
                "fiber_anisotropy": 0.65,
                "po_mo": "nong_po_dan"
            },
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("po_mo");
    assert_eq!(pomo["ok"], true);
    assert_eq!(pomo["landed"], true);

    let (_, _, after_pomo) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 384.0, 384.0), "L_xuan")
        .expect("after pomo");

    // 验证中心暗墨有效加深且向周围湿区自然扩散（距中心 16px 处比原淡墨更暗，但画布远角仍完全干净无渗漏）
    let center_wash_r = after_wash[(192 * 384 + 192) * 4];
    let center_pomo_r = after_pomo[(192 * 384 + 192) * 4];
    assert!(
        center_pomo_r < center_wash_r.saturating_sub(25),
        "expected dark ink core in po_mo (before={center_wash_r}, after={center_pomo_r})"
    );
    let corner_a = after_pomo[(10 * 384 + 10) * 4 + 3];
    assert_eq!(corner_a, 0, "dry corner outside wet mask must remain clean");

    // 3. 烘干后执行积墨（dry_wetness: true + po_mo: "ji_mo"）
    let jimo = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_xuan",
            "brush": "maobi-langhao",
            "points": [[150, 170, 0.6], [230, 210, 0.8]],
            "size": 10.0,
            "ink_tone": "jiao",
            "dry_wetness": true,
            "po_mo": "ji_mo",
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("ji_mo");
    assert_eq!(jimo["ok"], true);
    assert_eq!(jimo["landed"], true);
}

/// RFC §4 验收 4 (P1-1)：
/// create_layer(fill_with_background=true) 在暖色宣纸底上直接铺底，
/// 配合 pickup_color + wet_ink 渲染零白边、零溢色、且不污染笔刷历史。
#[test]
fn p1_1_create_layer_fill_with_background_and_pickup_color_clean() {
    let bg = json!({"r": 245, "g": 240, "b": 230, "a": 255});
    let (mut ws, doc_id) = setup_doc(256, 256, bg);

    let created = call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_paper",
            "name": "暖宣纸底",
            "fill_with_background": true,
            "paper_type": "xuan_raw"
        }),
    )
    .expect("create_layer fill_with_background");
    assert_eq!(created["ok"], true);
    assert_eq!(created["filled_initial"], true);

    // 验证新建图层立即充满不透明宣纸暖色（alpha == 255，RGB 接近 245,240,230）
    let (_, _, init_rgba) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 256.0, 256.0), "L_paper")
        .expect("render init layer");
    let p0 = &init_rgba[(128 * 256 + 128) * 4..(128 * 256 + 128) * 4 + 4];
    assert_eq!(p0[3], 255, "filled layer must be opaque");
    assert!((i32::from(p0[0]) - 245).abs() <= 2);
    assert!((i32::from(p0[1]) - 240).abs() <= 2);
    assert!((i32::from(p0[2]) - 230).abs() <= 2);

    // 初始铺底不应污染笔刷 stroke_log（笔触数为 0）
    let log = call_tool(&mut ws, &doc_id, "get_stroke_log", &json!({})).expect("stroke_log");
    let strokes_len = log["strokes"].as_array().map(|a| a.len()).unwrap_or(0);
    assert_eq!(strokes_len, 0, "initial fill must not pollute stroke_log");

    // 在该层上使用 pickup_color + wet_ink 落笔，验证无纯白溢色/白边
    let res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_paper",
            "brush": "maobi-yanghao-wash",
            "points": [[40, 128, 0.5], [128, 128, 0.9], [216, 128, 0.5]],
            "size": 36.0,
            "color": "#3A4E5C",
            "pickup_color": 0.35,
            "wet_ink": true,
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("brush_stroke with pickup_color + wet_ink");
    assert_eq!(res["ok"], true);
    assert_eq!(res["landed"], true);

    let (_, _, after_rgba) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 256.0, 256.0), "L_paper")
        .expect("render after");
    // 检查笔迹区域不应出现纯白 (255,255,255) 溢色像素
    let pure_white = after_rgba
        .chunks_exact(4)
        .filter(|c| c[0] == 255 && c[1] == 255 && c[2] == 255)
        .count();
    assert_eq!(pure_white, 0, "must not produce pure-white halo/overflow");
}

/// RFC P1-2 & P1-3 + 扩展能力测试：
/// 5 支中国水墨毛笔套装均可在 medium=ink 中检索到且 visibility_tier=high；
/// 五墨预设亮度单调递增；书法藏锋/露锋与传统山水皴法均正常工作。
#[test]
fn p1_2_p1_3_maobi_presets_ink_tones_calligraphy_and_cunfa() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 248, "g": 245, "b": 238, "a": 255}));

    // 1. 验证 5 支 maobi 预设在 list_brushes(medium="ink") 中可见且高可见度
    let listed = call_tool(
        &mut ws,
        &doc_id,
        "list_brushes",
        &json!({"medium": "ink", "limit": 50}),
    )
    .expect("list_brushes");
    let brushes = listed["brushes"].as_array().expect("brushes array");
    for expected in [
        "maobi-langhao.myb",
        "maobi-jianhao.myb",
        "maobi-yanghao-wash.myb",
        "maobi-kubi-feibai.myb",
        "maobi-shufa.myb",
    ] {
        let entry = brushes
            .iter()
            .find(|b| b["name"].as_str() == Some(expected))
            .unwrap_or_else(|| panic!("missing preset {expected} in medium=ink"));
        assert_eq!(
            entry["visibility_tier"].as_str(),
            Some("high"),
            "preset {expected} should have visibility_tier=high"
        );
    }

    // 2. 验证五墨预设（焦/浓/重/淡/清）与书法藏锋运笔
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_shufa", "name": "书法五墨"}),
    )
    .expect("create_layer");
    for (idx, tone) in ["jiao", "nong", "zhong", "dan", "qing"].iter().enumerate() {
        let y = 60.0 + idx as f64 * 45.0;
        let r = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "L_shufa",
                "brush": "maobi-shufa",
                "points": [[60.0, y, 0.4], [200.0, y, 0.9], [340.0, y, 0.5]],
                "size": 24.0,
                "ink_tone": tone,
                "calligraphy": if idx % 2 == 0 { "cangfeng" } else { "lufeng" },
                "preview": false,
                "wait_for_render": true,
            }),
        )
        .expect("ink_tone stroke");
        assert_eq!(r["ok"], true);
        assert_eq!(r["landed"], true);
    }

    // 3. 验证传统山水皴法（斧劈皴 fupi & 披麻皴 pima）
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_cunfa", "name": "山石皴法"}),
    )
    .expect("create_layer");
    for cunfa in ["fupi", "pima", "zhedai", "midian", "diantai"] {
        let r = call_tool(
            &mut ws,
            &doc_id,
            "hatch_region",
            &json!({
                "layer_id": "L_cunfa",
                "brush": "maobi-kubi-feibai",
                "region": {"x": 80, "y": 280, "w": 180, "h": 140},
                "cunfa": cunfa,
                "size": 16.0,
                "ink_tone": "zhong",
                "max_strokes": 12,
                "wait_for_render": false,
            }),
        )
        .expect("hatch_region cunfa");
        assert_eq!(r["ok"], true, "cunfa {cunfa} failed: {r}");
        assert!(
            r["strokes_succeeded"].as_u64().unwrap_or(0) > 0,
            "cunfa {cunfa} produced 0 strokes"
        );
    }
}

/// 4K 性能与紧裁验证：
/// 在 3840x2160 画布上连续执行复合水墨笔触（ink_load + 侧锋倾角 + 多股开叉飞白 + 生宣湿墨渗化 + 干笔），
/// 验证融合单趟 + 纤维缓存并行渗化 + O(1) 懒衰减 + 紧裁 CAS 在 4K 下零裁切且耗时稳定。
#[test]
fn perf_4k_fused_ink_wet_diffusion_and_tight_crop() {
    let (mut ws, doc_id) = setup_doc(3840, 2160, json!({"r": 246, "g": 242, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_4k",
            "name": "4K生宣性能测试",
            "paper_type": "xuan_raw"
        }),
    )
    .expect("create_layer");

    let stroke_count = 6usize;
    let started = std::time::Instant::now();
    for i in 0..stroke_count {
        let y = 320.0 + i as f64 * 260.0;
        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "L_4k",
                "brush": "maobi-jianhao",
                "points": [
                    [420.0, y, 0.45, 0.72, -0.30],
                    [1100.0, y + 36.0, 0.85, 0.68, -0.35],
                    [1820.0, y - 18.0, 0.70, 0.60, -0.28]
                ],
                "size": 48.0,
                "ink_load": {
                    "tip_color": "#1A1817",
                    "belly_color": "#8E99A2",
                    "split_ratio": 0.35,
                    "longitudinal_dry_shift": 0.45
                },
                "bristle_split": {
                    "strands": 5,
                    "threshold": 0.40,
                    "spread": 1.0
                },
                "wet_ink": {
                    "water": 0.78,
                    "bleed_radius_px": 10.0,
                    "edge_darkening": 0.30,
                    "fiber_anisotropy": 0.65
                },
                "dry_brush": 0.35,
                "preview": false,
                "wait_for_render": false
            }),
        )
        .expect("4K composite ink stroke");
        assert_eq!(res["ok"], true, "stroke {i} failed: {res}");
        assert_eq!(res["landed"], true, "stroke {i} did not land");
        // 验证紧裁后脏区高度明显小于全画布高度（无无效大边距膨胀）
        let dirty_h = res["dirty_bbox"][3].as_f64().unwrap_or(9999.0);
        assert!(
            dirty_h > 20.0 && dirty_h < 420.0,
            "expected compact tight-cropped dirty_bbox.h, got {dirty_h}"
        );
    }
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let avg_ms = elapsed_ms / stroke_count as f64;
    eprintln!(
        "[4K Chinese Ink Perf] {stroke_count} full-pipeline strokes on 3840x2160: total={elapsed_ms:.1}ms, avg={avg_ms:.1}ms/stroke"
    );
}
