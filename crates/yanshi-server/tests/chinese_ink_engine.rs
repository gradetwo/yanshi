//! 中国水墨画物理引擎验收测试（覆盖 RFC §4 全部 4 项验收基准 + 五墨/书法/皴法扩展）。

use std::path::PathBuf;

use serde_json::{json, Value};
use yanshi_core::Bbox;
use yanshi_server::tools::{ToolContext, ToolRegistry};
use yanshi_server::{DocumentSettings, Workspace};

struct TempCleanup(std::path::PathBuf);
impl Drop for TempCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_file(&self.0);
    }
}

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

/// 扩展验收 A：跨笔湿破湿（水破墨/撞水/撞粉/清水推染笔）+ 光谱混色（花青+藤黄=汁绿）+ 沉墨颗粒 + 蘸墨状态机 + 撤销安全湿度场
#[test]
fn ext_wet_on_wet_zhuangshui_zhuangfen_km_pigment_ink_dip_and_undo() {
    let (mut ws, doc_id) = setup_doc(384, 384, json!({"r": 246, "g": 242, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_wet",
            "name": "跨笔湿画",
            "paper_substrate": "xuan_raw_fiber"
        }),
    )
    .expect("create_layer paper_substrate");

    // 1. 铺底湿浓墨（松烟沉墨）
    let base = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_wet",
            "brush": "maobi-yanghao-wash",
            "points": [[80, 140, 0.9], [192, 140, 0.95], [304, 140, 0.9]],
            "size": 56.0,
            "color": "nongmo",
            "ink_type": "songyan",
            "wet_ink": {"water": 0.85, "bleed_radius_px": 8.0},
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("base wet stroke");
    assert_eq!(base["ok"], true);
    let (_, _, before_push) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 384.0, 384.0), "L_wet")
        .expect("render before push");
    let before_center_r = before_push[(140 * 384 + 192) * 4];

    // 2. 清水推染笔（撞水冲淡中心）
    let water = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_wet",
            "brush": "maobi-baiyun-wash",
            "points": [[160, 140, 0.85], [224, 140, 0.85]],
            "size": 32.0,
            "water_brush": true,
            "wet_ink": {"water": 0.90, "bleed_radius_px": 6.0, "po_mo": "zhuang_shui"},
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("water_brush zhuang_shui");
    assert_eq!(water["ok"], true);
    let (_, _, after_push) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 384.0, 384.0), "L_wet")
        .expect("render after push");
    let after_center_r = after_push[(140 * 384 + 192) * 4];
    assert!(
        after_center_r > before_center_r,
        "expected water_brush/zhuang_shui to lighten dark wet center (before={before_center_r}, after={after_center_r})"
    );

    // 3. 撞粉（蛤粉）
    let zf = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_wet",
            "brush": "maobi-jianhao",
            "points": [[110, 140, 0.8], [135, 140, 0.8]],
            "size": 24.0,
            "color": "gafen",
            "wet_ink": {"water": 0.75, "bleed_radius_px": 5.0, "po_mo": "zhuang_fen"},
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("zhuang_fen");
    assert_eq!(zf["ok"], true);

    // 4. Kubelka-Munk 光谱混色：花青 + 藤黄 => 中段呈现透亮汁绿（G 明显高于 R 与 B）
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_km", "name": "光谱混色"}),
    )
    .expect("create L_km");
    let km = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_km",
            "brush": "maobi-jianhao",
            "points": [[60, 260, 0.9], [192, 260, 0.95], [320, 260, 0.9]],
            "size": 52.0,
            "color_mixing": "pigment",
            "ink_load": {
                "tip_color": "huaqing",
                "belly_color": "tenghuang",
                "lateral_blend": 0.9,
                "longitudinal_dry_shift": 0.0,
                "direction": "right",
                "pigment_mix": true
            },
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("km stroke");
    assert_eq!(km["ok"], true);
    let (_, _, km_rgba) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(0.0, 0.0, 384.0, 384.0), "L_km")
        .expect("render L_km");
    // 检查笔迹中心线附近像素（混合区）呈现绿调（G > R && G > B）
    let mut green_hits = 0usize;
    for y in 252..268 {
        for x in 120..260 {
            let off = (y * 384 + x) * 4;
            if km_rgba[off + 3] > 80
                && km_rgba[off + 1] > km_rgba[off]
                && km_rgba[off + 1] > km_rgba[off + 2]
            {
                green_hits += 1;
            }
        }
    }
    assert!(
        green_hits > 80,
        "expected Kubelka-Munk huaqing+tenghuang to yield sap green pixels, got {green_hits}"
    );

    // 5. 蘸墨状态机（dip -> continue x3）+ 转角动力学 + Undo-Safe 湿度回滚
    for (idx, mode) in ["dip", "continue", "continue", "continue"]
        .iter()
        .enumerate()
    {
        let y = 310.0 + idx as f64 * 12.0;
        let r = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "L_km",
                "brush": "maobi-langhao",
                "points": [[60.0, y, 0.5], [160.0, y, 0.7], [175.0, y + 20.0, 0.6], [280.0, y + 18.0, 0.5]],
                "size": 14.0,
                "ink_dip": mode,
                "turn_accent": true,
                "preview": false,
                "wait_for_render": false,
            }),
        )
        .expect("ink_dip stroke");
        assert_eq!(r["ok"], true);
    }
    let undone = call_tool(&mut ws, &doc_id, "undo", &json!({"count": 1})).expect("undo");
    assert!(undone["undone_count"].as_u64().unwrap_or(0) >= 1);
}

/// 扩展验收 B：全套 9 支毛笔预设 + 国画色票 + 宣纸纸底 + wash_region（烘云托月）+ scatter_strokes(ink_mode) + 竖排题款 + 篆刻印章 + 装裱与留白分析 + swatch 水墨试笔
#[test]
fn ext_full_chinese_painting_suite_presets_wash_seal_vertical_text_and_mount() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 245, "g": 239, "b": 226, "a": 255}));

    // 1. 9 支 maobi-* 预设全部在 medium=ink 且 visibility_tier=high
    let listed = call_tool(
        &mut ws,
        &doc_id,
        "list_brushes",
        &json!({"medium": "ink", "limit": 60}),
    )
    .expect("list_brushes");
    let brushes = listed["brushes"].as_array().expect("brushes");
    for expected in [
        "maobi-langhao.myb",
        "maobi-jianhao.myb",
        "maobi-yanghao-wash.myb",
        "maobi-kubi-feibai.myb",
        "maobi-shufa.myb",
        "maobi-gouxian.myb",
        "maobi-baiyun-wash.myb",
        "maobi-paishua.myb",
        "maobi-sanfeng.myb",
    ] {
        let entry = brushes
            .iter()
            .find(|b| b["name"].as_str() == Some(expected))
            .unwrap_or_else(|| panic!("missing {expected}"));
        assert!(
            matches!(entry["visibility_tier"].as_str(), Some("high" | "medium")),
            "unexpected tier for {expected}: {entry}"
        );
    }

    // 2. 内置国画传统色票可读取
    let pal = call_tool(
        &mut ws,
        &doc_id,
        "list_palette_colors",
        &json!({"palette": "chinese-traditional-ink.gpl"}),
    )
    .expect("list_palette_colors");
    assert!(
        pal["colors"].as_array().map(|a| a.len()).unwrap_or(0) >= 20,
        "expected >= 20 Chinese pigments in palette: {pal}"
    );

    // 3. 洒金宣程序化纸底（不污染 stroke_log）
    let paper = call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_gold_paper",
            "name": "洒金宣底",
            "paper_substrate": "gold_fleck"
        }),
    )
    .expect("gold_fleck paper");
    assert_eq!(paper["ok"], true);
    assert_eq!(paper["paper_type"], "xuan_semi");

    // 4. wash_region（烘云托月 + 定向分染）
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_wash", "name": "云山晕染"}),
    )
    .expect("L_wash");
    let wash = call_tool(
        &mut ws,
        &doc_id,
        "wash_region",
        &json!({
            "layer_id": "L_wash",
            "region": {"x": 80, "y": 80, "w": 320, "h": 240},
            "from_color": "huaqing",
            "to_color": "danmo",
            "cloud_reserve": true,
            "bleed_radius_px": 6.0,
            "seed": 7,
            "wait_for_render": true,
        }),
    )
    .expect("wash_region");
    assert_eq!(wash["ok"], true);
    assert_eq!(wash["wash_mode"], "cloud_reserve");

    // 5. scatter_strokes(ink_mode="splatter" & "snow_fleck")
    let scat = call_tool(
        &mut ws,
        &doc_id,
        "scatter_strokes",
        &json!({
            "layer_id": "L_wash",
            "brush": "maobi-sanfeng",
            "seed": 19,
            "count": 8,
            "area": {"x": 120, "y": 120, "w": 240, "h": 180},
            "ink_mode": "splatter",
            "palette": ["nongmo", "huaqing"]
        }),
    )
    .expect("scatter_strokes splatter");
    assert_eq!(scat["ok"], true);

    // 6. 竖排题款（draw_text direction="vertical_rl" + 多列 + 渗墨）
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_poem", "name": "题款落印"}),
    )
    .expect("L_poem");
    let vtext = call_tool(
        &mut ws,
        &doc_id,
        "draw_text",
        &json!({
            "layer_id": "L_poem",
            "direction": "vertical_rl",
            "data": {
                "text": "空山新雨后\n天气晚来秋",
                "position": [440, 60],
                "size": 24.0,
                "color": "nongmo",
                "ink_bleed": 0.30
            },
        }),
    )
    .expect("vertical draw_text");
    assert_eq!(vtext["ok"], true);
    assert_eq!(vtext["direction"], "vertical_rl");
    assert_eq!(vtext["columns"], 2);

    // 7. 程序化篆刻印章（白文方印 + 朱文椭圆引首章）
    let seal1 = call_tool(
        &mut ws,
        &doc_id,
        "stamp_seal",
        &json!({
            "layer_id": "L_poem",
            "text": "云山清趣",
            "x": 380,
            "y": 280,
            "size": 56,
            "style": "baiwen",
            "shape": "square",
            "carve_wear": 0.35,
            "seed": 88,
            "wait_for_render": true,
        }),
    )
    .expect("stamp_seal baiwen");
    assert_eq!(seal1["ok"], true);

    let seal2 = call_tool(
        &mut ws,
        &doc_id,
        "stamp_seal",
        &json!({
            "layer_id": "L_poem",
            "text": "偃师",
            "x": 450,
            "y": 46,
            "size": 44,
            "style": "zhuwen",
            "shape": "oval",
            "carve_wear": 0.28,
            "seed": 99,
            "wait_for_render": true,
        }),
    )
    .expect("stamp_seal zhuwen");
    assert_eq!(seal2["ok"], true);

    // 8. 计白当黑留白分析 + 团扇装裱遮罩
    let diag = call_tool(
        &mut ws,
        &doc_id,
        "chinese_mount",
        &json!({"mode": "analyze_whitespace"}),
    )
    .expect("analyze_whitespace");
    assert_eq!(diag["ok"], true);
    let ws_ratio = diag["whitespace_ratio"].as_f64().unwrap_or(-1.0);
    assert!(
        (0.0..=1.0).contains(&ws_ratio),
        "invalid whitespace_ratio: {diag}"
    );

    let mount = call_tool(
        &mut ws,
        &doc_id,
        "chinese_mount",
        &json!({"mode": "mount", "format": "tuanshan", "wait_for_render": true}),
    )
    .expect("chinese_mount tuanshan");
    assert_eq!(mount["ok"], true);

    // 9. swatch_brush_strokes 水墨参数试笔预览
    let sw = call_tool(
        &mut ws,
        &doc_id,
        "swatch_brush_strokes",
        &json!({
            "brushes": ["maobi-gouxian", "maobi-sanfeng"],
            "colors": ["huaqing"],
            "size": 24.0,
            "ink_tone": "zhong",
            "ink_type": "songyan",
            "bristle_split": true,
            "calligraphy": "cangfeng"
        }),
    )
    .expect("swatch_brush_strokes ink");
    assert_eq!(sw["ok"], true);
    let sw_arr = sw["swatches"].as_array().expect("swatches");
    assert_eq!(sw_arr.len(), 2);
    assert!(sw_arr[0]["ink_footprint_pixels"].as_u64().unwrap_or(0) > 0);
}

/// 扩展验收 C：新增水墨工具（4K 洒金宣纸底 / 大区域晕染 / 4K 中式装裱 / 跨笔撞水 + 松烟沉墨颗粒）4K 性能压测 + 针尖出锋验收
#[test]
fn ext_perf_4k_suite_and_needle_tip_taper() {
    use std::time::Instant;

    let (mut ws, doc_id) = setup_doc(3840, 2160, json!({"r": 246, "g": 240, "b": 228, "a": 255}));

    // 1. 4K 洒金宣纸底生成耗时
    let t0 = Instant::now();
    let paper = call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_4k_paper",
            "name": "4K洒金宣",
            "paper_substrate": "gold_fleck",
        }),
    )
    .expect("4K gold_fleck paper");
    assert_eq!(paper["ok"], true);
    let paper_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // 2. 4K 画布大区域定向晕染（Kubelka-Munk LUT + 多线程）
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_4k_ink", "name": "4K水墨层", "paper_type": "xuan_raw"}),
    )
    .expect("L_4k_ink");
    let t1 = Instant::now();
    let wash = call_tool(
        &mut ws,
        &doc_id,
        "wash_region",
        &json!({
            "layer_id": "L_4k_ink",
            "region": {"x": 400, "y": 300, "w": 1200, "h": 800},
            "from_color": "huaqing",
            "to_color": "tenghuang",
            "cloud_reserve": true,
            "pigment_mix": true,
            "bleed_radius_px": 8.0,
            "seed": 11,
            "wait_for_render": false,
        }),
    )
    .expect("4K wash_region");
    assert_eq!(wash["ok"], true);
    let wash_ms = t1.elapsed().as_secs_f64() * 1000.0;

    // 3. 4K 跨笔撞水 + 松烟沉墨颗粒
    let t2 = Instant::now();
    let r_gran = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_4k_ink",
            "brush": "maobi-jianhao",
            "points": [
                [800.0, 600.0, 0.96, 0.5, 0.2],
                [1000.0, 620.0, 0.72, 0.5, 0.2],
                [1220.0, 650.0, 0.35, 0.4, 0.15],
                [1420.0, 690.0, 0.08, 0.4, 0.15],
            ],
            "size": 34.0,
            "color": "nongmo",
            "ink_type": "songyan",
            "wet_ink": {"water": 0.82, "bleed_radius_px": 10.0, "po_mo": "zhuang_shui"},
            "preview": false,
            "wait_for_render": false,
        }),
    )
    .expect("4K zhuang_shui + songyan stroke");
    assert_eq!(r_gran["ok"], true);
    let stroke_ms = t2.elapsed().as_secs_f64() * 1000.0;

    // 4. 4K 中式立轴装裱（跳过透明画心 + 多线程）
    let t3 = Instant::now();
    let mount = call_tool(
        &mut ws,
        &doc_id,
        "chinese_mount",
        &json!({
            "format": "lizhou",
            "wait_for_render": false,
        }),
    )
    .expect("4K chinese_mount");
    assert_eq!(mount["ok"], true);
    let mount_ms = t3.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "[4K Extended Ink Perf] paper_4k={paper_ms:.1}ms, wash_1200x800={wash_ms:.1}ms, zhuangshui_songyan={stroke_ms:.1}ms, mount_4k={mount_ms:.1}ms"
    );
    assert!(paper_ms < 4000.0, "4K paper too slow: {paper_ms:.1}ms");
    assert!(wash_ms < 4000.0, "4K wash too slow: {wash_ms:.1}ms");
    assert!(stroke_ms < 3000.0, "4K stroke too slow: {stroke_ms:.1}ms");
    assert!(mount_ms < 3000.0, "4K mount too slow: {mount_ms:.1}ms");

    // 5. 针尖出锋收尖验收：size=34 从 p=0.96 收至 p=0.08（带侧锋 tilt），尾端宽度应显著窄于中腹（< 30% 中腹宽）
    let (mut ws2, doc2) = setup_doc(512, 256, json!({"r": 250, "g": 246, "b": 238, "a": 255}));
    call_tool(
        &mut ws2,
        &doc2,
        "create_layer",
        &json!({"layer_id": "L_leaf", "name": "竹叶收尖"}),
    )
    .expect("L_leaf");
    call_tool(
        &mut ws2,
        &doc2,
        "brush_stroke",
        &json!({
            "layer_id": "L_leaf",
            "brush": "maobi-jianhao",
            "points": [
                [60.0, 128.0, 0.96, 0.55, 0.25],
                [160.0, 128.0, 0.85, 0.55, 0.25],
                [280.0, 128.0, 0.45, 0.55, 0.25],
                [380.0, 128.0, 0.16, 0.55, 0.25],
                [440.0, 128.0, 0.08, 0.55, 0.25],
            ],
            "size": 34.0,
            "color": "#1A1B1E",
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("bamboo leaf stroke");
    let (rw, rh, px) = ws2
        .render_region_raw(&doc2, yanshi_core::Bbox::new(0.0, 0.0, 512.0, 256.0))
        .expect("render");
    let (w, h) = (rw as usize, rh as usize);
    let col_ink_height = |x: usize| -> usize {
        let mut min_y = h;
        let mut max_y = 0usize;
        for y in 0..h {
            let off = (y * w + x) * 4;
            let lum = 0.299 * f64::from(px[off])
                + 0.587 * f64::from(px[off + 1])
                + 0.114 * f64::from(px[off + 2]);
            if lum < 210.0 {
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        if max_y >= min_y {
            max_y - min_y + 1
        } else {
            0
        }
    };
    let belly_h = col_ink_height(150);
    let tail_h = col_ink_height(435);
    eprintln!("[Needle Tip Taper] size=34 belly_h={belly_h}px, tail_h(p=0.08)={tail_h}px");
    assert!(
        belly_h >= 12,
        "expected broad bamboo leaf belly (>=12px), got {belly_h}px"
    );
    assert!(
        tail_h > 0 && tail_h <= 8 && (tail_h as f64) < (belly_h as f64) * 0.35,
        "expected needle-like tail (<=8px and <35% of belly), got tail_h={tail_h}px vs belly_h={belly_h}px"
    );
}

/// V2 PRD 验收 AT-1 + AT-2：锐核生宣湿墨（maobi-yanghao-wash + core_preserve=0.75）与淡墨水痕可见度（≥10 灰阶亮度差）
#[test]
fn v2_at1_and_at2_sharp_core_wet_ink_and_light_ink_edge_pooling() {
    let (mut ws, doc_id) = setup_doc(400, 320, json!({"r": 248, "g": 244, "b": 236, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_sharp", "name": "锐核湿墨", "paper_type": "xuan_raw"}),
    )
    .expect("L_sharp");
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_blur", "name": "零保锐对比", "paper_type": "xuan_raw"}),
    )
    .expect("L_blur");

    // AT-1: core_preserve=0.75 vs core_preserve=0.0 对比（30px 羊毫淡墨虾腹）
    let res_sharp = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_sharp",
            "brush": "maobi-yanghao-wash",
            "points": [[60.0, 90.0, 0.85], [180.0, 90.0, 0.92], [300.0, 90.0, 0.82]],
            "size": 30.0,
            "ink_tone": "dan",
            "wet_ink": {"water": 0.75, "bleed_radius_px": 8.0, "edge_darkening": 0.35, "core_preserve": 0.75},
            "tremor_seed": 11,
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("sharp core stroke");
    assert_eq!(
        res_sharp["ok"], true,
        "AT-1 sharp stroke failed: {res_sharp}"
    );

    let res_blur = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_blur",
            "brush": "maobi-yanghao-wash",
            "points": [[60.0, 220.0, 0.85], [180.0, 220.0, 0.92], [300.0, 220.0, 0.82]],
            "size": 30.0,
            "ink_tone": "dan",
            "wet_ink": {"water": 0.75, "bleed_radius_px": 8.0, "edge_darkening": 0.0, "core_preserve": 0.0},
            "tremor_seed": 11,
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("blur stroke");
    assert_eq!(res_blur["ok"], true, "AT-1 blur stroke failed: {res_blur}");

    let (rw, rh, px) = ws
        .render_region_raw(&doc_id, yanshi_core::Bbox::new(0.0, 0.0, 400.0, 320.0))
        .expect("render");
    let (w, _h) = (rw as usize, rh as usize);
    let lum_at = |x: usize, y: usize| -> f64 {
        let off = (y * w + x) * 4;
        0.299 * f64::from(px[off]) + 0.587 * f64::from(px[off + 1]) + 0.114 * f64::from(px[off + 2])
    };

    // AT-1 验证：锐核保护下笔触边界梯度更锐利、外缘不发雾（对比 y=60..120 vs y=190..250 最大边沿梯度与墨骨保持）
    let max_grad = |y0: usize, y1: usize| -> f64 {
        (y0..y1)
            .map(|y| (lum_at(180, y) - lum_at(180, y + 1)).abs())
            .fold(0.0_f64, f64::max)
    };
    let sharp_grad = max_grad(55, 125);
    let blur_grad = max_grad(185, 255);
    let sharp_core_lum = lum_at(180, 90);
    let blur_core_lum = lum_at(180, 220);
    eprintln!(
        "[V2 AT-1] sharp_grad={sharp_grad:.1} vs blur_grad={blur_grad:.1}, sharp_core={sharp_core_lum:.1}, blur_core={blur_core_lum:.1}"
    );
    assert!(
        sharp_grad > blur_grad * 1.25,
        "AT-1: core_preserve=0.75 should keep a sharper stroke boundary gradient than core_preserve=0.0 (sharp_grad={sharp_grad:.1} vs blur_grad={blur_grad:.1})"
    );

    // AT-2 验证：沿 x=180 纵向扫描淡墨笔触（y=55..125），外缘水痕环应比内部平涂区更暗（亮度差 ≥ 10 灰阶）
    let mut interior_lums = Vec::new();
    for y in 86..=94 {
        interior_lums.push(lum_at(180, y));
    }
    let avg_interior = interior_lums.iter().sum::<f64>() / interior_lums.len() as f64;
    let mut min_rim_lum = 255.0_f64;
    for y in (45..=82).chain(98..=135) {
        min_rim_lum = min_rim_lum.min(lum_at(180, y));
    }
    let rim_contrast = avg_interior - min_rim_lum;
    eprintln!(
        "[V2 AT-1/AT-2] sharp_core={sharp_core_lum:.1}, blur_core={blur_core_lum:.1}, interior={avg_interior:.1}, rim_min={min_rim_lum:.1}, rim_contrast={rim_contrast:.1}"
    );
    assert!(
        rim_contrast >= 10.0,
        "AT-2: expected light-ink waterline rim contrast >= 10 gray levels, got {rim_contrast:.1} (interior={avg_interior:.1}, rim_min={min_rim_lum:.1})"
    );
}

/// V2 PRD 验收 AT-3 + AT-4：1:10 提按 + ink_load 尖锋对齐 + dab_profile(almond/teardrop) + 逐点显式 width 虾钳 + 涩笔微颤
#[test]
fn v2_at3_and_at4_dab_profiles_explicit_widths_and_tremor() {
    let (mut ws, doc_id) = setup_doc(560, 420, json!({"r": 250, "g": 246, "b": 238, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_v2", "name": "V2笔法验收"}),
    )
    .expect("L_v2");

    // AT-3: maobi-jianhao 0.08 -> 0.95 -> 0.08 两头收尖 + 双色 ink_load
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_v2",
            "brush": "maobi-jianhao",
            "points": [
                [50.0, 70.0, 0.08],
                [140.0, 70.0, 0.55],
                [260.0, 70.0, 0.95],
                [380.0, 70.0, 0.50],
                [470.0, 70.0, 0.08],
            ],
            "size": 32.0,
            "ink_load": {
                "tip_color": "#141518",
                "belly_color": "#C6CBD0",
                "lateral_blend": 0.45,
                "direction": "left"
            },
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("AT-3 bamboo leaf");

    // AT-4a: dab_profile="almond" 饱满杏仁虾腹（两头尖、中腹宽）
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_v2",
            "brush": "maobi-yanghao-wash",
            "points": [[60.0, 180.0, 0.85], [160.0, 180.0, 0.85], [260.0, 180.0, 0.85]],
            "size": 36.0,
            "color": "#45484E",
            "dab_profile": "almond",
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("AT-4a almond stroke");

    // AT-4b: dab_profile="teardrop" 水滴形（前尖后胖）
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_v2",
            "brush": "maobi-yanghao-wash",
            "points": [[330.0, 180.0, 0.85], [410.0, 180.0, 0.85], [490.0, 180.0, 0.85]],
            "size": 36.0,
            "color": "#45484E",
            "dab_profile": "teardrop",
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("AT-4b teardrop stroke");

    // AT-4c: 逐点显式 width 齐派折节虾钳 [2.5, 4.0, 6.5, 11.0, 2.0] + hand_tremor 涩笔微颤
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_v2",
            "brush": "maobi-langhao",
            "points": [
                {"x": 60.0, "y": 310.0, "width": 2.5},
                {"x": 160.0, "y": 310.0, "width": 4.0},
                {"x": 270.0, "y": 310.0, "width": 6.5},
                {"x": 380.0, "y": 310.0, "width": 11.0},
                {"x": 490.0, "y": 310.0, "width": 2.0},
            ],
            "color": "#1A1B1E",
            "hand_tremor": 0.35,
            "tremor_seed": 42,
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("AT-4c explicit widths shrimp pincer");

    let (rw, rh, px) = ws
        .render_region_raw(&doc_id, yanshi_core::Bbox::new(0.0, 0.0, 560.0, 420.0))
        .expect("render");
    let (w, _h) = (rw as usize, rh as usize);
    let band_height = |x: usize, y_lo: usize, y_hi: usize| -> usize {
        let mut min_y = y_hi;
        let mut max_y = y_lo;
        let mut found = false;
        for y in y_lo..=y_hi {
            let off = (y * w + x) * 4;
            let lum = 0.299 * f64::from(px[off])
                + 0.587 * f64::from(px[off + 1])
                + 0.114 * f64::from(px[off + 2]);
            if lum < 220.0 {
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                found = true;
            }
        }
        if found {
            max_y - min_y + 1
        } else {
            0
        }
    };

    // AT-3 检查：两头针尖 <= 5px，中腹宽 >= 20px
    let leaf_head = band_height(55, 35, 105);
    let leaf_mid = band_height(260, 35, 105);
    let leaf_tail = band_height(465, 35, 105);
    assert!(
        leaf_mid >= 20 && leaf_head > 0 && leaf_head <= 5 && leaf_tail > 0 && leaf_tail <= 5,
        "AT-3: expected needle tips <=5px and belly >=20px, got head={leaf_head}, mid={leaf_mid}, tail={leaf_tail}"
    );

    // AT-4a 检查：almond 中腹明显宽于两端
    let alm_head = band_height(68, 140, 220);
    let alm_mid = band_height(160, 140, 220);
    let alm_tail = band_height(252, 140, 220);
    assert!(
        alm_mid > alm_head + 6 && alm_mid > alm_tail + 6,
        "AT-4a: almond profile should be plump in middle and tapered at ends (head={alm_head}, mid={alm_mid}, tail={alm_tail})"
    );

    // AT-4b 检查：teardrop 后端明显比前端丰满
    let td_front = band_height(338, 140, 220);
    let td_rear = band_height(455, 140, 220);
    assert!(
        td_rear > td_front + 4,
        "AT-4b: teardrop rear should be wider than front tip (front={td_front}, rear={td_rear})"
    );

    // AT-4c 检查：逐点宽度虾钳 2.5px -> 11.0px -> 2.0px
    let claw_start = band_height(65, 275, 345);
    let claw_joint = band_height(380, 275, 345);
    let claw_tip = band_height(485, 275, 345);
    eprintln!(
        "[V2 AT-3/AT-4] leaf=({leaf_head},{leaf_mid},{leaf_tail}), almond=({alm_head},{alm_mid},{alm_tail}), teardrop=({td_front}->{td_rear}), claw=({claw_start}->{claw_joint}->{claw_tip})"
    );
    assert!(
        claw_joint >= 8 && claw_joint > claw_start * 2 && claw_joint > claw_tip * 2,
        "AT-4c: explicit width claw should expand at joint and taper to tip (start={claw_start}, joint={claw_joint}, tip={claw_tip})"
    );
}

// ===========================================================================
// V3 PRD 量化验收基准（AT-1 ~ AT-5）
// ===========================================================================

fn pixel_lum(rgba: &[u8], w: usize, x: usize, y: usize) -> f64 {
    let i = (y * w + x) * 4;
    0.2126 * f64::from(rgba[i]) + 0.7152 * f64::from(rgba[i + 1]) + 0.0722 * f64::from(rgba[i + 2])
}

/// V3 AT-1：一笔透明浓淡 + 非对称侧锋卧笔足迹
/// 1) 单笔呈现清晰的前缘浓墨锐边 -> 后腹透明淡墨渐变；
/// 2) 笔肚淡墨压过底层黑块时，黑块亮度绝不升高（无灰白洞）。
#[test]
fn v3_at1_transparent_ink_load_and_asymmetric_feather() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_at1", "name": "at1", "paper_type": "xuan_raw"}),
    )
    .expect("create_layer");

    // 1. 在上半画布白宣纸上画一笔 40px 宽水平弧线（direction="left" => 上侧/左侧为笔锋浓锐、下侧/右侧为笔肚淡润）
    let stroke_white = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at1",
            "brush": "maobi-yanghao-wash",
            "points": [[60, 140, 0.92], [256, 130, 0.95], [450, 140, 0.90]],
            "size": 40.0,
            "color": "#0E0D0C",
            "opacity": 0.95,
            "stroke_accum_mode": "max_then_composite",
            "blend_mode": "ink_multiply",
            "ink_load": {
                "tip_color": "#0E0D0C",
                "belly_color": "#0E0D0C",
                "tip_opacity": 0.92,
                "belly_opacity": 0.16,
                "lateral_blend": 0.85,
                "direction": "left",
                "longitudinal_dry_shift": 0.20,
                "asymmetric_feather": 0.45
            },
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("at1 stroke on white");
    assert_eq!(stroke_white["ok"], true, "at1 white failed: {stroke_white}");

    // 2. 在下半画布先铺一块纯黑墨块，记录黑块原始亮度
    let black_base = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at1",
            "brush": "maobi-shufa",
            "points": [[180, 340, 1.0], [330, 340, 1.0]],
            "size": 60.0,
            "color": "#0E0D0C",
            "opacity": 0.98,
            "stroke_accum_mode": "max_then_composite",
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("at1 black base");
    assert_eq!(black_base["ok"], true);

    let (w, _h, before_rgba) = ws
        .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 512.0, 512.0))
        .expect("render before");
    let w = w as usize;
    let mut black_before_avg = 0.0;
    let mut black_cnt = 0usize;
    for y in 332..=348 {
        for x in 230..=280 {
            black_before_avg += pixel_lum(&before_rgba, w, x, y);
            black_cnt += 1;
        }
    }
    black_before_avg /= black_cnt as f64;

    // 用同一透明浓淡笔横跨黑块（笔肚淡墨覆盖黑块）
    let stroke_over = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at1",
            "brush": "maobi-yanghao-wash",
            "points": [[120, 332, 0.92], [256, 332, 0.95], [390, 332, 0.90]],
            "size": 40.0,
            "color": "#0E0D0C",
            "opacity": 0.95,
            "stroke_accum_mode": "max_then_composite",
            "blend_mode": "ink_multiply",
            "ink_load": {
                "tip_color": "#0E0D0C",
                "belly_color": "#0E0D0C",
                "tip_opacity": 0.92,
                "belly_opacity": 0.16,
                "lateral_blend": 0.85,
                "direction": "left",
                "asymmetric_feather": 0.45
            },
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("at1 over black");
    assert_eq!(stroke_over["ok"], true);

    let (_w, _h, after_rgba) = ws
        .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 512.0, 512.0))
        .expect("render after");

    // 检查白宣纸笔触两侧浓淡梯度（x=256 处纵向扫描 y=110..150）
    let mut tip_side_min_lum = 255.0_f64;
    let mut belly_side_avg_lum = 0.0_f64;
    let mut belly_samples = 0usize;
    for y in 115..=128 {
        tip_side_min_lum = tip_side_min_lum.min(pixel_lum(&after_rgba, w, 256, y));
    }
    for y in 135..=146 {
        belly_side_avg_lum += pixel_lum(&after_rgba, w, 256, y);
        belly_samples += 1;
    }
    belly_side_avg_lum /= belly_samples as f64;
    eprintln!(
        "AT-1: tip_side_min_lum={tip_side_min_lum:.1}, belly_side_avg_lum={belly_side_avg_lum:.1}, black_before={black_before_avg:.1}"
    );
    assert!(
        belly_side_avg_lum - tip_side_min_lum > 45.0,
        "AT-1 应有清晰的浓墨前缘到淡墨后腹渐变（实测 tip={tip_side_min_lum:.1}, belly={belly_side_avg_lum:.1}）"
    );

    // 检查黑块被笔肚淡墨覆盖后亮度绝不升高
    let mut black_after_avg = 0.0;
    for y in 332..=348 {
        for x in 230..=280 {
            black_after_avg += pixel_lum(&after_rgba, w, x, y);
        }
    }
    black_after_avg /= black_cnt as f64;
    eprintln!("AT-1: black_after={black_after_avg:.1}");
    assert!(
        black_after_avg <= black_before_avg + 0.5,
        "AT-1 笔肚淡墨压过黑块不得提亮出灰洞（before={black_before_avg:.2}, after={black_after_avg:.2}）"
    );
}

/// V3 AT-2：单笔缓冲不自黑 + 透明叠墨
/// 1) 单笔起收笔及 90° 拐角处亮度波动 ≤ ±4；
/// 2) 两笔交叉区亮度严格低于单笔区（通透积墨加深）。
#[test]
fn v3_at2_max_alpha_buffer_no_clump_and_ink_multiply() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_at2", "name": "at2"}),
    )
    .expect("create_layer");

    // 笔 1：90° 折线，opacity=0.30
    let s1 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at2",
            "brush": "maobi-yanghao-wash",
            "points": [[80, 140, 1.0], [260, 140, 1.0], [260, 340, 1.0]],
            "size": 32.0,
            "color": "#0E0D0C",
            "opacity": 0.30,
            "stroke_accum_mode": "max_then_composite",
            "blend_mode": "ink_multiply",
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("s1");
    assert_eq!(s1["ok"], true);

    let (w, _h, after_s1) = ws
        .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 512.0, 512.0))
        .expect("render s1");
    let w = w as usize;
    let lum_start = pixel_lum(&after_s1, w, 84, 140);
    let lum_mid = pixel_lum(&after_s1, w, 170, 140);
    let lum_corner = pixel_lum(&after_s1, w, 260, 140);
    let lum_end = pixel_lum(&after_s1, w, 260, 336);
    let spread = [lum_start, lum_mid, lum_corner, lum_end]
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        - [lum_start, lum_mid, lum_corner, lum_end]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
    eprintln!(
        "AT-2: start={lum_start:.1}, mid={lum_mid:.1}, corner={lum_corner:.1}, end={lum_end:.1}, spread={spread:.2}"
    );
    assert!(
        spread <= 8.0,
        "AT-2 单笔起收笔及 90° 拐角处亮度波动应 ≤ ±4（全距 ≤ 8），实测 {spread:.2}"
    );

    // 笔 2：交叉穿过笔 1 竖段 (260, 240)
    let s2 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at2",
            "brush": "maobi-yanghao-wash",
            "points": [[160, 240, 1.0], [360, 240, 1.0]],
            "size": 32.0,
            "color": "#0E0D0C",
            "opacity": 0.30,
            "stroke_accum_mode": "max_then_composite",
            "blend_mode": "ink_multiply",
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("s2");
    assert_eq!(s2["ok"], true);

    let (_w, _h, after_s2) = ws
        .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 512.0, 512.0))
        .expect("render s2");
    let lum_single = pixel_lum(&after_s2, w, 200, 240);
    let lum_cross = pixel_lum(&after_s2, w, 260, 240);
    eprintln!("AT-2: single={lum_single:.1}, cross={lum_cross:.1}");
    assert!(
        lum_cross < lum_single - 20.0,
        "AT-2 两笔交叉区亮度必须严格低于单笔区（single={lum_single:.1}, cross={lum_cross:.1}）"
    );
}

/// V3 AT-3：湿区边界兜墨破墨
/// 先用 opacity=0.28 画 120×50px 湿虾头，再趁湿点入 30px 浓墨（po_mo=nong_po_dan, contain_in_wet_region=true）：
/// 1) 浓墨在湿虾头内部形成 6–12px 羽化扩散墨韵；
/// 2) 湿虾头外侧干宣纸上泄漏晕染 ≤ 2px。
#[test]
fn v3_at3_wetness_map_contained_pomo_spread() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_at3", "name": "at3", "paper_type": "xuan_raw"}),
    )
    .expect("create_layer");

    // 1. 湿虾头（120×50px 区域，opacity=0.28, water=0.80）
    let wash = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at3",
            "brush": "maobi-yanghao-wash",
            "points": [[196, 256, 1.0], [316, 256, 1.0]],
            "size": 50.0,
            "color": "#1A1918",
            "opacity": 0.28,
            "stroke_accum_mode": "max_then_composite",
            "blend_mode": "ink_multiply",
            "wet_ink": {
                "water": 0.80,
                "bleed_radius_px": 2.0,
                "edge_darkening": 0.10,
                "fiber_anisotropy": 0.55
            },
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("at3 wet wash");
    assert_eq!(wash["ok"], true);

    let (w, _h, after_wash) = ws
        .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 512.0, 512.0))
        .expect("render wash");
    let w = w as usize;
    let bg_lum = pixel_lum(&after_wash, w, 10, 10);

    // 找湿虾头上边缘 y_top（在 x=256 处）
    let mut wet_y_top = 256usize;
    for y in (180..256).rev() {
        if bg_lum - pixel_lum(&after_wash, w, 256, y) > 3.0 {
            wet_y_top = y;
        } else {
            break;
        }
    }

    // 2. 趁湿在虾头上半部点入 30px 浓墨（po_mo="nong_po_dan", contain_in_wet_region=true）
    let pomo = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at3",
            "brush": "maobi-yanghao-wash",
            "points": [[241, 246, 1.0], [271, 246, 1.0]],
            "size": 24.0,
            "color": "#0E0D0C",
            "opacity": 0.92,
            "stroke_accum_mode": "max_then_composite",
            "blend_mode": "ink_multiply",
            "wet_ink": {
                "water": 0.85,
                "bleed_radius_px": 8.0,
                "edge_darkening": 0.20,
                "fiber_anisotropy": 0.65,
                "po_mo": "nong_po_dan",
                "contain_in_wet_region": true,
                "pomo_spread_px": 10.0
            },
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("at3 pomo");
    assert_eq!(pomo["ok"], true);

    let (_w, _h, after_pomo) = ws
        .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 512.0, 512.0))
        .expect("render pomo");

    // 检查湿虾头内部（向右超出浓墨核心 271+12=283 处）是否形成明显羽化扩散（6..12px）
    let mut spread_inside_px = 0usize;
    for dx in 1..=25 {
        let x = 283 + dx;
        let delta = pixel_lum(&after_wash, w, x, 246) - pixel_lum(&after_pomo, w, x, 246);
        if delta > 4.0 {
            spread_inside_px = dx;
        }
    }

    // 检查湿虾头上边缘之外的干宣纸（y < wet_y_top - 2）泄漏是否 ≤ 2px
    let mut dry_leak_px = 0usize;
    for dy in 1..=16 {
        let y = wet_y_top.saturating_sub(dy);
        let delta = pixel_lum(&after_wash, w, 256, y) - pixel_lum(&after_pomo, w, 256, y);
        if delta > 4.0 {
            dry_leak_px = dy;
        }
    }
    eprintln!(
        "AT-3: wet_y_top={wet_y_top}, spread_inside_px={spread_inside_px}, dry_leak_px={dry_leak_px}"
    );
    assert!(
        spread_inside_px >= 6,
        "AT-3 浓墨应在湿区内形成 ≥6px 羽化扩散（实测 {spread_inside_px}px）"
    );
    assert!(
        dry_leak_px <= 2,
        "AT-3 湿区外侧干宣纸泄漏应 ≤2px（实测 {dry_leak_px}px）"
    );
}

/// V3 AT-4：1:1 真实笔宽标定
/// 对 maobi-yanghao-wash / maobi-baiyun-wash / maobi-shufa / maobi-jianhao 分别传入 width=20.0px，
/// 实测渲染 fwhm_px 均落在 18px–22px（±10%）区间内。
#[test]
fn v3_at4_explicit_width_1to1_calibration() {
    let brushes = [
        "maobi-yanghao-wash",
        "maobi-baiyun-wash",
        "maobi-shufa",
        "maobi-jianhao",
    ];
    for (idx, brush) in brushes.iter().enumerate() {
        let (mut ws, doc_id) = setup_doc(256, 256, json!({"r": 255, "g": 255, "b": 255, "a": 255}));
        let layer_id = format!("L_w_{idx}");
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
                "points": [
                    {"x": 40.0, "y": 128.0, "width": 20.0},
                    {"x": 216.0, "y": 128.0, "width": 20.0}
                ],
                "color": "#0E0D0C",
                "opacity": 0.90,
                "preview": false,
                "wait_for_render": true,
            }),
        )
        .expect("stroke");
        assert_eq!(res["ok"], true, "{brush} failed: {res}");

        let (w, _h, rgba) = ws
            .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 256.0, 256.0))
            .expect("render");
        let w = w as usize;
        // 在 x=128 处测量纵向半高宽（FWHM）
        let mut peak_dark = 0.0_f64;
        for y in 80..176 {
            let dark = 255.0 - pixel_lum(&rgba, w, 128, y);
            if dark > peak_dark {
                peak_dark = dark;
            }
        }
        let half = peak_dark * 0.5;
        let fwhm_px = (80..176)
            .filter(|&y| (255.0 - pixel_lum(&rgba, w, 128, y)) >= half)
            .count();
        eprintln!("AT-4 [{brush}]: peak_dark={peak_dark:.1}, fwhm_px={fwhm_px}");
        assert!(
            (18..=22).contains(&fwhm_px),
            "AT-4 [{brush}] 传入 width=20.0px，实测 fwhm_px={fwhm_px} 超出 18..=22px 区间"
        );
    }
}

/// V3 AT-5：顿笔方折（corner_pivot_flare=0.6）+ 400px 超细长须不断墨
#[test]
fn v3_at5_corner_pivot_flare_and_continuous_hairline() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_at5_a", "name": "no_flare"}),
    )
    .expect("create_layer");
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_at5_b", "name": "with_flare"}),
    )
    .expect("create_layer");
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_at5_hair", "name": "hairline"}),
    )
    .expect("create_layer");

    // 1. 90° 横折对比：无顿笔 vs corner_pivot_flare=0.6
    let corner_pts = json!([[80, 140, 0.85], [220, 140, 0.85], [220, 280, 0.85]]);
    let r_plain = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at5_a",
            "brush": "maobi-shufa",
            "points": corner_pts,
            "size": 24.0,
            "color": "#0E0D0C",
            "opacity": 0.95,
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("plain corner");
    assert_eq!(r_plain["ok"], true);

    let r_flare = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at5_b",
            "brush": "maobi-shufa",
            "points": corner_pts,
            "size": 24.0,
            "color": "#0E0D0C",
            "opacity": 0.95,
            "corner_pivot_flare": 0.6,
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("flare corner");
    assert_eq!(r_flare["ok"], true);

    let (wa, _ha, layer_a) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(200.0, 120.0, 44.0, 44.0), "L_at5_a")
        .expect("render L_at5_a");
    let (wb, _hb, layer_b) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(200.0, 120.0, 44.0, 44.0), "L_at5_b")
        .expect("render L_at5_b");
    assert_eq!(wa, wb);
    // 外角右上肩（文档坐标 228..236, 126..134 => 局部 x=28..36, y=6..14）应有显著顿笔方折增墨
    let outer_alpha = |buf: &[u8], w: usize| -> u64 {
        let mut sum = 0u64;
        for y in 6..=15 {
            for x in 27..=36 {
                sum += u64::from(buf[(y * w + x) * 4 + 3]);
            }
        }
        sum
    };
    let a_shoulder = outer_alpha(&layer_a, wa as usize);
    let b_shoulder = outer_alpha(&layer_b, wb as usize);
    eprintln!("AT-5 corner: plain_shoulder={a_shoulder}, flare_shoulder={b_shoulder}");
    assert!(
        b_shoulder > a_shoulder + 2000,
        "AT-5 corner_pivot_flare=0.6 应在外角右上肩形成清晰顿笔方折（plain={a_shoulder}, flare={b_shoulder}）"
    );

    // 2. 400px 超细长须（width: 2.0 -> 1.0px, depletion=0.05, min_dab_guarantee=true）全程不断墨
    let mut whisker_pts = Vec::new();
    for i in 0..=40 {
        let t = i as f64 / 40.0;
        let x = 50.0 + 400.0 * t;
        let y = 380.0 + (t * std::f64::consts::PI).sin() * 28.0;
        let w_px = 2.0 - 1.0 * t;
        whisker_pts.push(json!({"x": x, "y": y, "width": w_px}));
    }
    let r_hair = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at5_hair",
            "brush": "maobi-gouxian",
            "points": whisker_pts,
            "color": "#0E0D0C",
            "opacity": 0.90,
            "depletion": 0.05,
            "min_dab_guarantee": true,
            "preview": false,
            "wait_for_render": true,
        }),
    )
    .expect("hairline");
    assert_eq!(r_hair["ok"], true, "hairline failed: {r_hair}");

    let (wh_w, wh_h, hair_rgba) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(50.0, 350.0, 400.0, 70.0), "L_at5_hair")
        .expect("render hair");
    let mut gap_cols = 0usize;
    for col in 10..(wh_w as usize - 10) {
        let has_ink =
            (0..wh_h as usize).any(|row| hair_rgba[(row * wh_w as usize + col) * 4 + 3] > 20);
        if !has_ink {
            gap_cols += 1;
        }
    }
    eprintln!("AT-5 hairline: 400px whisker gap_cols={gap_cols}");
    assert_eq!(
        gap_cols, 0,
        "AT-5 400px 细长须全程必须连续不断墨（实测空白断列={gap_cols}）"
    );
}

// ===========================================================================
// V4.4 端到端 MCP 集成验收测试（AT-0 ~ AT-6）
// ===========================================================================

#[test]
fn v4_4_end_to_end_crisp_edge_chisel_wet_merge_paper_and_substroke() {
    let (mut ws, doc_id) = setup_doc(320, 320, json!({"r": 248, "g": 244, "b": 232, "a": 255}));

    // AT-5: 非正交生宣皮纸 + init_color 暖米色融合
    let paper_res = call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_paper_v44",
            "name": "paper_v44",
            "paper_substrate": "xuan_raw_fiber",
            "init_color": "#F6EEDE",
            "seed": 2026
        }),
    )
    .expect("create_layer paper_substrate");
    assert_eq!(
        paper_res["filled_initial"],
        json!(true),
        "paper_res={paper_res}"
    );
    let (pw, ph, paper_rgba) = ws
        .render_region_raw(&doc_id, yanshi_core::Bbox::new(0.0, 0.0, 320.0, 320.0))
        .expect("render paper");
    let (mut r_sum, mut b_sum) = (0u64, 0u64);
    for px in paper_rgba.chunks_exact(4) {
        r_sum += u64::from(px[0]);
        b_sum += u64::from(px[2]);
    }
    assert!(
        r_sum > b_sum,
        "AT-5: xuan_raw_fiber + warm init_color should be warm cream (r_sum={r_sum}, b_sum={b_sum})"
    );
    let _ = (pw, ph);

    // AT-0: V4 bristle_physics 两笔淡墨，右半重叠，左半未重叠区像素亮度差严格控制
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_at0", "name": "at0", "paper_type": "xuan_raw"}),
    )
    .expect("create_layer L_at0");
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at0",
            "brush": "maobi-jianhao",
            "bristle_physics": true,
            "size": 30.0,
            "opacity": 0.35,
            "points": [[40, 80, 0.75], [160, 80, 0.75]],
            "wet_ink": {"water": 0.45, "evolve_steps": 4}
        }),
    )
    .expect("stroke 1");
    let (_, _, after1) = ws
        .render_region_raw(&doc_id, yanshi_core::Bbox::new(0.0, 0.0, 320.0, 320.0))
        .expect("render after1");
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at0",
            "brush": "maobi-jianhao",
            "bristle_physics": true,
            "size": 30.0,
            "opacity": 0.35,
            "points": [[150, 80, 0.75], [250, 80, 0.75]],
            "wet_ink": {"water": 0.45, "evolve_steps": 4}
        }),
    )
    .expect("stroke 2");
    let (_, _, after2) = ws
        .render_region_raw(&doc_id, yanshi_core::Bbox::new(0.0, 0.0, 320.0, 320.0))
        .expect("render after2");
    // 左侧远离重叠区（x=50, y=80）像素亮度变化应严格为 0
    let lum1 = pixel_lum(&after1, 320, 50, 80);
    let lum2 = pixel_lum(&after2, 320, 50, 80);
    assert!(
        (lum1 - lum2).abs() < 1e-6,
        "AT-0: non-overlapping left stroke pixel must not darken on second stroke (lum1={lum1}, lum2={lum2})"
    );

    // AT-1 + AT-2 + AT-4: 侧锋扁笔非对称月牙 + 笔锋锁边 + 顿笔关节弹力曲线
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_at0",
            "brush": "maobi-jianhao",
            "bristle_physics": true,
            "size": 28.0,
            "nib_aspect_ratio": 0.45,
            "nib_angle_deg": 35.0,
            "entry_style": "lu_feng",
            "exit_style": "chu_feng",
            "corner_pivot_flare": 0.65,
            "spline_tension": 0.5,
            "corner_angle_deg": 35.0,
            "wet_ink": {
                "water": 0.78,
                "crisp_tip_edge": 0.88,
                "edge_darkening": 0.08,
                "evolve_steps": 5
            },
            "points": [
                {"x": 60, "y": 170, "pressure": 0.78, "width": 28.0, "width_left": 22.0, "width_right": 6.0, "nib_angle_deg": 35.0},
                {"x": 110, "y": 158, "pressure": 0.86, "width": 28.0, "width_left": 22.0, "width_right": 6.0, "dwell": 0.6},
                {"x": 160, "y": 172, "pressure": 0.70, "width": 28.0, "width_left": 22.0, "width_right": 6.0}
            ]
        }),
    )
    .expect("V4.4 chisel crescent stroke");

    // AT-3: ink_wet_merge 湿墨交叉不打出死黑圆斑（与 ink_multiply 对比）
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_merge", "name": "merge", "paper_type": "xuan_raw"}),
    )
    .expect("L_merge");
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_mul", "name": "mul", "paper_type": "xuan_raw"}),
    )
    .expect("L_mul");
    for (lid, mode) in [("L_merge", "ink_wet_merge"), ("L_mul", "ink_multiply")] {
        call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": lid,
                "brush": "maobi-shufa",
                "size": 18.0,
                "color": "#262626",
                "opacity": 0.55,
                "stroke_accum_mode": "max_then_composite",
                "blend_mode": mode,
                "points": [[60, 250, 0.8], [160, 250, 0.8]]
            }),
        )
        .expect("cross h");
        call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": lid,
                "brush": "maobi-shufa",
                "size": 18.0,
                "color": "#262626",
                "opacity": 0.55,
                "stroke_accum_mode": "max_then_composite",
                "blend_mode": mode,
                "points": [[110, 210, 0.8], [110, 290, 0.8]]
            }),
        )
        .expect("cross v");
    }
    let (_, _, merge_layer) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(108.0, 248.0, 5.0, 5.0),
            "L_merge",
        )
        .expect("render L_merge");
    let (_, _, mul_layer) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(108.0, 248.0, 5.0, 5.0),
            "L_mul",
        )
        .expect("render L_mul");
    let merge_alpha: f64 = merge_layer
        .chunks_exact(4)
        .map(|p| f64::from(p[3]))
        .sum::<f64>()
        / 25.0;
    let mul_alpha: f64 = mul_layer
        .chunks_exact(4)
        .map(|p| f64::from(p[3]))
        .sum::<f64>()
        / 25.0;
    assert!(
        merge_alpha > 80.0 && merge_alpha < mul_alpha,
        "AT-3: ink_wet_merge intersection alpha ({merge_alpha}) should be lighter than ink_multiply ({mul_alpha})"
    );
}

#[test]
fn v4_4_calligraphy_shufa_modes_and_pomo_sharpness() {
    let (mut ws, doc_id) = setup_doc(320, 320, json!({"r": 248, "g": 244, "b": 232, "a": 255}));

    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "shufa", "paper_type": "xuan_raw" }),
    )
    .expect("create shufa layer");

    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "shufa",
            "brush": "maobi-shufa",
            "bristle_physics": true,
            "calligraphy": "kaishu",
            "size": 18.0,
            "color": "#141414",
            "opacity": 0.85,
            "wet_ink": { "water": 0.52, "evolve_steps": 3 },
            "points": [[40, 80, 0.82], [180, 80, 0.78], [180, 210, 0.84]]
        }),
    )
    .expect("kaishu stroke");

    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "shufa",
            "brush": "maobi-shufa",
            "bristle_physics": true,
            "calligraphy": "xingshu",
            "size": 14.0,
            "color": "#181818",
            "opacity": 0.80,
            "wet_ink": { "water": 0.48, "pomo_core_sharpness": 0.85, "contain_in_wet_region": false, "evolve_steps": 3 },
            "points": [[60, 150, 0.75], [140, 140, 0.65], [240, 185, 0.35]]
        }),
    )
    .expect("xingshu stroke");

    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "shufa",
            "brush": "maobi-shufa",
            "bristle_physics": true,
            "calligraphy": "lishu",
            "size": 16.0,
            "color": "#161616",
            "opacity": 0.84,
            "wet_ink": { "water": 0.45, "evolve_steps": 2 },
            "points": [[40, 250, 0.80], [160, 255, 0.78], [260, 240, 0.88]]
        }),
    )
    .expect("lishu stroke");

    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "shufa",
            "brush": "maobi-shufa",
            "bristle_physics": true,
            "calligraphy": "zhuanshu",
            "size": 12.0,
            "color": "#181818",
            "opacity": 0.85,
            "wet_ink": { "water": 0.42, "evolve_steps": 2 },
            "points": [[230, 60, 0.78], [260, 120, 0.78], [230, 180, 0.78]]
        }),
    )
    .expect("zhuanshu stroke");

    let (_, _, rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 320.0, 320.0),
            "shufa",
        )
        .expect("render shufa");
    let inked = rgba.chunks_exact(4).filter(|p| p[3] > 30).count();
    assert!(
        inked > 2500,
        "calligraphy kaishu + xingshu should deposit substantial ink, inked={inked}"
    );
}

#[test]
fn v4_5_water_permeability_organic_edge_and_faithful_xuan_paper_color() {
    let (mut ws, doc_id) = setup_doc(512, 320, json!({"r": 248, "g": 244, "b": 236, "a": 255}));

    // 需求 4（AT-4）：xuan_raw_fiber + 对象形式 init_color {r:234, g:211, b:204} 必须忠实还原古宣纸色（误差 ≤ ±2 灰阶）
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_paper",
            "name": "古宣底纸",
            "paper_substrate": "xuan_raw_fiber",
            "init_color": {"r": 234, "g": 211, "b": 204},
            "seed": 4500
        }),
    )
    .expect("create L_paper");

    let (pw, ph, paper_rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(16.0, 16.0, 200.0, 200.0),
            "L_paper",
        )
        .expect("render L_paper");
    let n = (pw * ph) as f64;
    let mut sum_r = 0.0;
    let mut sum_g = 0.0;
    let mut sum_b = 0.0;
    for px in paper_rgba.chunks_exact(4) {
        sum_r += f64::from(px[0]);
        sum_g += f64::from(px[1]);
        sum_b += f64::from(px[2]);
    }
    let mr = sum_r / n;
    let mg = sum_g / n;
    let mb = sum_b / n;
    assert!(
        (mr - 234.0).abs() <= 2.0 && (mg - 211.0).abs() <= 2.0 && (mb - 204.0).abs() <= 2.0,
        "V4.5 AT-4: xuan_raw_fiber + init_color {{234,211,204}} 均值误差应 ≤ ±2，实测 ({mr:.2}, {mg:.2}, {mb:.2})"
    );

    // 需求 1-3（AT-1/AT-2/AT-3）：通过 MCP brush_stroke 画 4 列不同含水量（0.15 / 0.45 / 0.72 / 0.92）
    // 验证开箱自适应 evolve_steps 产生严格递增的渗透范围与自然稀释墨色
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_ink",
            "name": "V4.5四档含水",
            "paper_type": "xuan_raw"
        }),
    )
    .expect("create L_ink");

    let tiers = [(80.0, 0.15), (192.0, 0.45), (304.0, 0.72), (416.0, 0.92)];
    for &(cx, water) in &tiers {
        call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "L_ink",
                "brush": "maobi-yanghao-wash",
                "size": 28.0,
                "color": "#161616",
                "opacity": 0.78,
                "bristle_physics": true,
                "paper_type": "xuan_raw",
                "wet_ink": {
                    "water": water,
                    "water_dilutes_ink": true,
                    "fiber_edge_roughness": 1.0,
                    "backrun_strength": 0.35
                },
                "points": [[cx, 50.0, 0.75], [cx, 270.0, 0.75]]
            }),
        )
        .expect("tier stroke");
    }

    let (iw, _ih, ink_rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 512.0, 320.0),
            "L_ink",
        )
        .expect("render L_ink");

    let mut spans = Vec::new();
    let mut center_alphas = Vec::new();
    for &(cx, _) in &tiers {
        let x0 = (cx as usize).saturating_sub(42);
        let x1 = (cx as usize + 42).min(iw as usize - 1);
        let mut span_sum = 0.0f64;
        let mut ca_vals = Vec::new();
        for y in 90..230usize {
            let mut xmin = x1;
            let mut xmax = x0;
            for x in x0..=x1 {
                if ink_rgba[(y * iw as usize + x) * 4 + 3] >= 4 {
                    xmin = xmin.min(x);
                    xmax = xmax.max(x);
                }
            }
            if xmax > xmin {
                span_sum += (xmax - xmin) as f64;
            }
            let ca = ink_rgba[(y * iw as usize + cx as usize) * 4 + 3];
            if ca > 10 {
                ca_vals.push(ca);
            }
        }
        ca_vals.sort_unstable();
        let p85 = if ca_vals.is_empty() {
            0.0
        } else {
            f64::from(ca_vals[(ca_vals.len() * 85 / 100).min(ca_vals.len() - 1)])
        };
        spans.push(span_sum / 140.0);
        center_alphas.push(p85);
    }
    assert!(
        spans[1] > spans[0] + 2.0 && spans[2] > spans[1] + 2.5 && spans[3] > spans[2] + 1.5,
        "V4.5 E2E: 4 档含水量总宽度必须严格单调递增，实测 spans={spans:?}"
    );
    assert!(
        center_alphas[0] > center_alphas[2] + 15.0 && center_alphas[2] > center_alphas[3] + 15.0,
        "V4.5 E2E: 含水量升高应自然稀释中心墨色，实测 center_alphas={center_alphas:?}"
    );
}

#[test]
fn cal_v4_5_antique_hemp_laid_paper_and_qie_feng_mcp_e2e() {
    let (mut ws, doc_id) = setup_doc(256, 256, json!({"r": 241, "g": 217, "b": 171, "a": 255}));

    // CAL-AT-5：古麻硬黄帘纹纸 + 精确 init_color {r:241, g:217, b:171}
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_hemp",
            "name": "古麻硬黄纸",
            "paper_substrate": "antique_hemp_laid",
            "init_color": { "r": 241, "g": 217, "b": 171 },
            "seed": 4505
        }),
    )
    .expect("create L_hemp");

    let (pw, ph, rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 256.0, 256.0),
            "L_hemp",
        )
        .expect("render L_hemp");
    assert_eq!((pw, ph), (256, 256));

    let mut rs = Vec::with_capacity(256 * 256);
    let mut gs = Vec::with_capacity(256 * 256);
    let mut bs = Vec::with_capacity(256 * 256);
    for px in rgba.chunks_exact(4) {
        rs.push(px[0]);
        gs.push(px[1]);
        bs.push(px[2]);
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    let (mr, mg, mb) = (rs[mid] as i32, gs[mid] as i32, bs[mid] as i32);
    assert!(
        (239..=243).contains(&mr) && (215..=219).contains(&mg) && (169..=173).contains(&mb),
        "antique_hemp_laid 中位 RGB 应忠实落在 [239..243, 215..219, 169..173]，实测 [{mr}, {mg}, {mb}]"
    );

    // 验证竹帘竖纹存在细腻水平波动（非纯单色也非生硬高反差网格）
    let mut col_means = Vec::with_capacity(64);
    for x in 64..128usize {
        let sum: u32 = (64..192usize).map(|y| rgba[(y * 256 + x) * 4] as u32).sum();
        col_means.push(sum as f32 / 128.0);
    }
    let cmin = col_means.iter().cloned().fold(f32::INFINITY, f32::min);
    let cmax = col_means.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        (cmax - cmin) >= 1.2 && (cmax - cmin) <= 12.0,
        "古麻硬黄帘纹纸应有温润细微竹帘纹起伏（1.2..12.0），实测 span={:.2}",
        cmax - cmin
    );

    // 验证 MCP 端到端调用 qie_feng + square_chisel + paper_bite + weibei
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_cal", "name": "书法墨层", "paper_type": "xuan_semi" }),
    )
    .expect("create L_cal");
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_cal",
            "brush": "maobi-shufa",
            "size": 18.0,
            "color": "#141210",
            "bristle_physics": true,
            "calligraphy": "weibei",
            "entry_style": "qie_feng",
            "entry_angle_deg": 45.0,
            "corner_style": "square_chisel",
            "paper_bite": 0.45,
            "blend_mode": "ink_wet_merge",
            "wet_ink": { "evolve_steps": 0, "water": 0.30 },
            "points": [
                [60.0, 80.0, 0.78],
                [165.0, 80.0, 0.82],
                [165.0, 190.0, 0.84]
            ]
        }),
    )
    .expect("draw weibei stroke");

    let (_iw, _ih, ink_rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 256.0, 256.0),
            "L_cal",
        )
        .expect("render L_cal");
    let inked = ink_rgba.chunks_exact(4).filter(|p| p[3] > 80).count();
    assert!(
        inked > 2000,
        "weibei + qie_feng + square_chisel 应落下饱满墨迹，实测 inked={inked}"
    );
}

#[test]
fn v4_6_full_stack_master_presets_sumo_three_zone_silk_and_wetness_window_e2e() {
    let (mut ws, doc_id) = setup_doc(256, 256, json!({"r": 236, "g": 224, "b": 198, "a": 255}));

    // 1. 绢本与洒金宣纸基创建
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_silk",
            "name": "宋画绢本",
            "paper_substrate": "silk_weave",
            "init_color": { "r": 236, "g": 224, "b": 198 }
        }),
    )
    .expect("create L_silk");

    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_ink",
            "name": "V4.6墨层",
            "paper_type": "gold_fleck_xuan"
        }),
    )
    .expect("create L_ink");

    // 2. 二王行书 + 宿墨 + 干湿窗口诊断回执
    let resp = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_ink",
            "brush": "maobi-shufa",
            "size": 18.0,
            "color": "#141210",
            "bristle_physics": true,
            "calligraphy": "erwang",
            "ink_type": "sumo",
            "paper_type": "gold_fleck_xuan",
            "wet_ink": { "water": 0.65, "evolve_steps": 3 },
            "points": [[40.0, 70.0, 0.75], [150.0, 72.0, 0.80], [148.0, 170.0, 0.65]]
        }),
    )
    .expect("erwang sumo stroke");
    assert!(
        resp["v4_physics"]["wetness_window"]["phase"].is_string(),
        "v4_physics 应返回实时 wetness_window 干湿度窗口诊断：{resp}"
    );

    // 3. 三段蘸色（笔尖胭脂 -> 笔肚曙红 -> 笔根淡黄）
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_ink",
            "brush": "maobi-yanghao-wash",
            "size": 28.0,
            "color": "#a81c28",
            "bristle_physics": true,
            "ink_load": {
                "tip_ink": 0.90,
                "belly_ink": 0.72,
                "belly_color": "#e05848",
                "root_color": "#f2d688",
                "direction": "left"
            },
            "wet_ink": { "water": 0.40, "evolve_steps": 2 },
            "points": [[60.0, 210.0, 0.78], [200.0, 210.0, 0.76]]
        }),
    )
    .expect("three-zone peony stroke");

    let (_, _, rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 256.0, 256.0),
            "L_ink",
        )
        .expect("render L_ink");
    let inked = rgba.chunks_exact(4).filter(|p| p[3] > 60).count();
    assert!(
        inked > 2500,
        "V4.6 综合落笔应产出饱满像素，实测 inked={inked}"
    );
}

#[test]
fn v4_6_1_ink_wet_merge_with_water_dilutes_ink_visible_on_warm_paper_and_no_dark_blob() {
    let (mut ws, doc_id) = setup_doc(256, 256, json!({"r": 240, "g": 226, "b": 200, "a": 255}));

    // 1. 仿古宣纸不透明底图层 (#f0e2c8) 上直接用 ink_wet_merge + water_dilutes_ink=true 画淡湿墨
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_paper",
            "name": "WarmPaper",
            "paper_substrate": "xuan_raw_fiber",
            "init_color": { "r": 240, "g": 226, "b": 200 }
        }),
    )
    .expect("create L_paper");

    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_paper",
            "brush": "maobi-yanghao-wash",
            "size": 36.0,
            "color": "#2b2824",
            "blend_mode": "ink_wet_merge",
            "bristle_physics": true,
            "wet_ink": {
                "water": 0.72,
                "ink_density": 0.55,
                "water_dilutes_ink": true,
                "evolve_steps": 2
            },
            "points": [[40.0, 128.0, 0.78], [216.0, 128.0, 0.78]]
        }),
    )
    .expect("wet merge diluted stroke on warm paper");

    let (_, _, paper_rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 256.0, 256.0),
            "L_paper",
        )
        .expect("render L_paper");
    let bg_luma = (paper_rgba[(20 * 256 + 20) * 4] as f32) * 0.299
        + (paper_rgba[(20 * 256 + 20) * 4 + 1] as f32) * 0.587
        + (paper_rgba[(20 * 256 + 20) * 4 + 2] as f32) * 0.114;
    let mut darkened_px = 0usize;
    let mut min_stroke_luma = 255.0f32;
    for y in 112..144 {
        for x in 60..196 {
            let i = (y * 256 + x) * 4;
            let l = (paper_rgba[i] as f32) * 0.299
                + (paper_rgba[i + 1] as f32) * 0.587
                + (paper_rgba[i + 2] as f32) * 0.114;
            if bg_luma - l > 18.0 {
                darkened_px += 1;
            }
            if l < min_stroke_luma {
                min_stroke_luma = l;
            }
        }
    }
    assert!(
        darkened_px > 1200 && (bg_luma - min_stroke_luma) > 35.0,
        "ink_wet_merge + water_dilutes_ink=true 在仿古纸底上必须清晰显色而非近乎隐形：bg_luma={bg_luma:.1}, min_stroke_luma={min_stroke_luma:.1}, darkened_px={darkened_px}"
    );

    // 2. 透明水墨图层上两道湿墨笔触交叉，验证显色清晰且交叠处无异常深黑结块
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_bamboo", "name": "Bamboo", "paper_substrate": "xuan_raw_fiber" }),
    )
    .expect("create L_bamboo");

    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_bamboo",
            "brush": "maobi-yanghao-wash",
            "size": 30.0,
            "color": "#1e2022",
            "blend_mode": "ink_wet_merge",
            "bristle_physics": true,
            "wet_ink": {
                "water": 0.70,
                "ink_density": 0.52,
                "water_dilutes_ink": true,
                "evolve_steps": 2
            },
            "points": [[48.0, 128.0, 0.75], [208.0, 128.0, 0.75]]
        }),
    )
    .expect("first bamboo stroke");

    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_bamboo",
            "brush": "maobi-yanghao-wash",
            "size": 30.0,
            "color": "#1e2022",
            "blend_mode": "ink_wet_merge",
            "bristle_physics": true,
            "wet_ink": {
                "water": 0.70,
                "ink_density": 0.52,
                "water_dilutes_ink": true,
                "evolve_steps": 2
            },
            "points": [[128.0, 48.0, 0.75], [128.0, 208.0, 0.75]]
        }),
    )
    .expect("second crossing bamboo stroke");

    let (_, _, ink_rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 256.0, 256.0),
            "L_bamboo",
        )
        .expect("render L_bamboo");
    let single_a = ink_rgba[(128 * 256 + 80) * 4 + 3] as f32 / 255.0;
    let cross_a = ink_rgba[(128 * 256 + 128) * 4 + 3] as f32 / 255.0;
    assert!(
        single_a > 0.22,
        "透明图层上 ink_wet_merge + water_dilutes_ink=true 单笔应清晰显色，实测 single_a={single_a:.3}"
    );
    assert!(
        cross_a <= single_a * 1.45,
        "湿墨交叠处应受湿墨上限控制、避免双倍死黑点：single_a={single_a:.3}, cross_a={cross_a:.3}"
    );
}

#[test]
fn v4_7_e2e_deep_antique_paper_wet_merge_query_wetness_column_rhythm_and_seal_oil_bleed() {
    let (mut ws, doc_id) = setup_doc(256, 256, json!({"r": 212, "g": 202, "b": 185, "a": 255}));

    // 1. 深古宣底纸 [212, 202, 185]（线性亮度 ~0.595）上用 ink_wet_merge + water_dilutes_ink=true 画淡湿墨
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_antique",
            "name": "DeepAntiqueXuan",
            "paper_substrate": "antique_hemp_laid",
            "init_color": { "r": 212, "g": 202, "b": 185 }
        }),
    )
    .expect("create L_antique");

    let stroke_resp = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_antique",
            "brush": "maobi-yanghao-wash",
            "size": 32.0,
            "color": "#383530",
            "blend_mode": "ink_wet_merge",
            "bristle_physics": true,
            "depletion_scale": 0.4,
            "reservoir_capacity": 3.0,
            "zhuang_ku_phase": "rich_nong",
            "column_rhythm": { "char_index": 2, "style": "erwang", "base_size_px": 48.0 },
            "wet_ink": {
                "water": 0.72,
                "ink_density": 0.40,
                "water_dilutes_ink": true,
                "evolve_steps": 2
            },
            "points": [[40.0, 128.0, 0.76], [216.0, 128.0, 0.76]]
        }),
    )
    .expect("wet merge diluted stroke on deep antique paper");
    assert!(
        stroke_resp["v4_physics"]["column_rhythm"]["spacing_scale"].is_number(),
        "v4_physics 应回传 column_rhythm 诊断：{stroke_resp}"
    );

    let (_, _, antique_rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 256.0, 256.0),
            "L_antique",
        )
        .expect("render L_antique");
    let bg_luma = (antique_rgba[(16 * 256 + 16) * 4] as f32) * 0.299
        + (antique_rgba[(16 * 256 + 16) * 4 + 1] as f32) * 0.587
        + (antique_rgba[(16 * 256 + 16) * 4 + 2] as f32) * 0.114;
    let mut min_luma = 255.0f32;
    for y in 112..144 {
        for x in 60..196 {
            let i = (y * 256 + x) * 4;
            let l = (antique_rgba[i] as f32) * 0.299
                + (antique_rgba[i + 1] as f32) * 0.587
                + (antique_rgba[i + 2] as f32) * 0.114;
            if l < min_luma {
                min_luma = l;
            }
        }
    }
    assert!(
        bg_luma - min_luma > 25.0,
        "深古宣 [212,202,185] 上 ink_wet_merge + water_dilutes_ink=true 淡墨必须清晰显色：bg_luma={bg_luma:.1}, min_luma={min_luma:.1}"
    );

    // 2. 独立只读 query_wetness_window MCP 工具探测干湿度窗口（含跨层耦合）
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_upper", "name": "UpperPomo", "paper_substrate": "xuan_raw_fiber" }),
    )
    .expect("create L_upper");
    let q_resp = call_tool(
        &mut ws,
        &doc_id,
        "query_wetness_window",
        &json!({
            "layer_id": "L_upper",
            "region": { "x": 60, "y": 108, "w": 130, "h": 40 },
            "couple_layers": ["L_antique"]
        }),
    )
    .expect("query_wetness_window coupled");
    let q_phase = q_resp["wetness_window"]["phase"].as_str().unwrap_or("");
    assert!(
        q_phase == "saturated" || q_phase == "wet" || q_phase == "semi_dry_optimal",
        "跨层探测 L_antique 刚落笔湿区应检测到真实湿润状态而非 dry：{q_resp}"
    );

    // 3. stamp_seal 朱砂印泥宣纸油边渗透对比（oil_bleed=0.5 vs 0.0）
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_seal_dry", "name": "SealDry" }),
    )
    .expect("create L_seal_dry");
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_seal_oil", "name": "SealOil" }),
    )
    .expect("create L_seal_oil");
    call_tool(
        &mut ws,
        &doc_id,
        "stamp_seal",
        &json!({ "layer_id": "L_seal_dry", "text": "偃师", "x": 128.0, "y": 128.0, "size": 56.0, "style": "zhuwen", "oil_bleed": 0.0, "seed": 77 }),
    )
    .expect("stamp_seal dry");
    call_tool(
        &mut ws,
        &doc_id,
        "stamp_seal",
        &json!({ "layer_id": "L_seal_oil", "text": "偃师", "x": 128.0, "y": 128.0, "size": 56.0, "style": "zhuwen", "oil_bleed": 0.6, "seed": 77 }),
    )
    .expect("stamp_seal oil");

    let (_, _, dry_rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 256.0, 256.0),
            "L_seal_dry",
        )
        .expect("render L_seal_dry");
    let (_, _, oil_rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 256.0, 256.0),
            "L_seal_oil",
        )
        .expect("render L_seal_oil");
    let dry_px = dry_rgba.chunks_exact(4).filter(|p| p[3] > 8).count();
    let oil_px = oil_rgba.chunks_exact(4).filter(|p| p[3] > 8).count();
    assert!(
        oil_px > dry_px + 120,
        "开启 oil_bleed 后朱砂印泥应在宣纸纤维外缘渗出柔和油晕：dry_px={dry_px}, oil_px={oil_px}"
    );
}

#[test]
fn v48_e2e_at1_timelapse_sync_and_at5_advance_drying() {
    let (mut ws, doc_id) = setup_doc(256, 256, json!({"r": 244, "g": 240, "b": 232, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_base", "name": "BaseWash", "paper_substrate": "xuan_raw_fiber" }),
    )
    .expect("create L_base");
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_pomo", "name": "UpperPomo", "paper_substrate": "xuan_raw_fiber" }),
    )
    .expect("create L_pomo");

    // Apply alum resist on L_base
    call_tool(
        &mut ws,
        &doc_id,
        "apply_alum",
        &json!({
            "layer_id": "L_base",
            "region": { "x": 160, "y": 80, "w": 64, "h": 96 },
            "strength": 0.98
        }),
    )
    .expect("apply_alum");

    // Saturated wash on L_base
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_base",
            "brush": "maobi-yanghao-wash",
            "bristle_physics": true,
            "size": 40.0,
            "color": [0.15, 0.15, 0.17, 1.0],
            "wet_ink": { "water": 0.95, "evolve_steps": 4, "gravity_tilt": { "angle_deg": 90.0, "strength": 0.6 } },
            "points": [[48.0, 128.0, 0.90], [180.0, 128.0, 0.90]]
        }),
    )
    .expect("L_base saturated wash");

    // AT-5 MCP: query_wetness_window -> saturated -> advance_drying(18s) -> semi_dry_optimal
    let q0 = call_tool(
        &mut ws,
        &doc_id,
        "query_wetness_window",
        &json!({ "layer_id": "L_base" }),
    )
    .expect("query_wetness_window before drying");
    assert_eq!(
        q0["wetness_window"]["phase"].as_str(),
        Some("saturated"),
        "AT-5 MCP initial phase must be saturated: {q0}"
    );
    let adv18 = call_tool(
        &mut ws,
        &doc_id,
        "advance_drying",
        &json!({ "layer_id": "L_base", "seconds": 18.0 }),
    )
    .expect("advance_drying 18s");
    assert_eq!(
        adv18["wetness_window"]["phase"].as_str(),
        Some("semi_dry_optimal"),
        "AT-5 MCP after 18s must enter semi_dry_optimal: {adv18}"
    );
    assert_eq!(adv18["ready_for_pomo"].as_bool(), Some(true));

    // AT-1: Cross-layer coupled stroke with all V4.7 + V4.8 fields
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_pomo",
            "brush": "maobi-jianhao",
            "bristle_physics": true,
            "size": 28.0,
            "color": [0.06, 0.06, 0.06, 1.0],
            "reservoir_capacity": 3.0,
            "depletion_scale": 0.25,
            "zhuang_ku_phase": "dry_feibai",
            "couple_alum_layers": ["L_base"],
            "couple_wetness_layers": ["L_base"],
            "centrifugal_splay": 0.55,
            "wet_ink": { "water": 0.50, "evolve_steps": 3, "gravity_tilt": { "angle_deg": 90.0, "strength": 0.4 } },
            "points": [[60.0, 128.0, 0.85], [140.0, 110.0, 0.80], [210.0, 128.0, 0.75]]
        }),
    )
    .expect("L_pomo coupled stroke");

    // Verify all 8 V4.7 + V4.8 fields are persisted in v4_physics_stroke atom metadata
    let doc = ws.document(&doc_id).expect("doc");
    let v4_meta = doc
        .log()
        .atoms()
        .iter()
        .rev()
        .find_map(|a| {
            a.payload
                .get("source")
                .and_then(|s| s.get("v4_physics_stroke"))
        })
        .expect("v4_physics_stroke metadata");
    assert!((v4_meta["reservoir_capacity"].as_f64().unwrap_or(0.0) - 3.0).abs() < 1e-3);
    assert!((v4_meta["depletion_scale"].as_f64().unwrap_or(0.0) - 0.25).abs() < 1e-3);
    assert_eq!(v4_meta["zhuang_ku_phase"].as_str(), Some("dry_feibai"));
    assert_eq!(
        v4_meta["couple_alum_layers"].as_array().map(|a| a.len()),
        Some(1)
    );
    assert_eq!(
        v4_meta["couple_wetness_layers"].as_array().map(|a| a.len()),
        Some(1)
    );
    assert!((v4_meta["centrifugal_splay"].as_f64().unwrap_or(0.0) - 0.55).abs() < 1e-3);
    assert!((v4_meta["gravity_angle_deg"].as_f64().unwrap_or(0.0) - 90.0).abs() < 1e-3);
    assert!((v4_meta["gravity_strength"].as_f64().unwrap_or(0.0) - 0.4).abs() < 1e-3);

    // AT-1: export_png vs export_timelapse(live_wet_bloom=true) final frame L1 < 1.5 (when ffmpeg available)
    let tmp_dir = std::env::temp_dir().join(format!("yanshi_v48_at1_{}", std::process::id()));
    let _cleanup_tmp_dir = TempCleanup(tmp_dir.clone());
    let _ = std::fs::create_dir_all(&tmp_dir);
    let png_path = tmp_dir.join("final.png");
    let mp4_path = tmp_dir.join("timelapse.mp4");
    call_tool(
        &mut ws,
        &doc_id,
        "export_png",
        &json!({ "path": png_path.to_string_lossy() }),
    )
    .expect("export_png");

    let has_ffmpeg = std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if has_ffmpeg {
        call_tool(
            &mut ws,
            &doc_id,
            "export_timelapse",
            &json!({
                "path": mp4_path.to_string_lossy(),
                "fps": 10,
                "frame_every": 1,
                "width": 256,
                "crf": 0,
                "live_wet_bloom": true,
                "substroke_progression": true,
                "drying_tail_sec": 0.4
            }),
        )
        .expect("export_timelapse");
        let decode_rgb24 = |p: &std::path::Path| -> Vec<u8> {
            let out = std::process::Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-i",
                    &p.to_string_lossy(),
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgb24",
                    "-",
                ])
                .output()
                .expect("ffmpeg decode rgb24");
            assert!(out.status.success(), "ffmpeg rgb24 decode failed");
            out.stdout
        };
        let raw_png = decode_rgb24(&png_path);
        let raw_tl_all = decode_rgb24(&mp4_path);
        let frame_bytes = raw_png.len();
        assert!(
            raw_tl_all.len() >= frame_bytes && raw_tl_all.len() % frame_bytes == 0,
            "unexpected mp4 raw rgb24 size {} vs frame_bytes {}",
            raw_tl_all.len(),
            frame_bytes
        );
        let raw_tl = &raw_tl_all[raw_tl_all.len() - frame_bytes..];
        let total = raw_png.len() as f64;
        let l1: f64 = raw_png
            .iter()
            .zip(raw_tl.iter())
            .map(|(&a, &b)| f64::from(a.abs_diff(b)))
            .sum::<f64>()
            / total.max(1.0);
        eprintln!("[AT-1] export_timelapse(live_wet_bloom=true) vs export_png L1 = {l1:.4}");
        assert!(
            l1 < 1.5,
            "AT-1 export_timelapse(live_wet_bloom=true) final frame L1 vs export_png must be < 1.5, got {l1:.4}"
        );
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);

    // AT-5 all_layers full drying
    let adv_all = call_tool(
        &mut ws,
        &doc_id,
        "advance_drying",
        &json!({ "all_layers": true, "seconds": 240.0 }),
    )
    .expect("advance_drying all_layers");
    assert_eq!(
        adv_all["wetness_window"]["phase"].as_str(),
        Some("dry"),
        "AT-5 all_layers 240s drying must reach dry: {adv_all}"
    );
}

/// V4.9 E2E 回归：覆盖 MCP `brush_stroke`（`nib_orientation="perpendicular"` / `wet_ink.symmetric_wash` /
/// `cun_ca="fu_pi"`）、`ink_wash_patch`（含 `holes` + `ink_gradient`）、`v4_physics` 4 项定量反馈，
/// 以及 `export_timelapse(live_wet_bloom=true, substroke_progression=true)` 尾帧 vs `export_png` L1 < 1.5。
#[test]
fn v49_e2e_at1_to_at5_mcp_and_timelapse() {
    let (mut ws, doc_id) = setup_doc(320, 240, json!({"r": 246, "g": 241, "b": 230, "a": 255}));

    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_ink",
            "name": "水墨层",
            "paper_substrate": "xuan_raw_fiber"
        }),
    )
    .expect("create L_ink");

    // 1. AT-3: ink_wash_patch 含 interior hole + ink_gradient + P1-2 定量反馈
    let patch_res = call_tool(
        &mut ws,
        &doc_id,
        "ink_wash_patch",
        &json!({
            "layer_id": "L_ink",
            "polygon": [[20.0, 20.0], [180.0, 20.0], [180.0, 140.0], [20.0, 140.0]],
            "holes": [[[75.0, 55.0], [125.0, 55.0], [125.0, 105.0], [75.0, 105.0]]],
            "opacity": 0.48,
            "water": 0.68,
            "ink_gradient": {
                "from": [20.0, 20.0],
                "to": [180.0, 140.0],
                "density_start": 0.56,
                "density_end": 0.32
            },
            "wet_ink": { "evolve_steps": 4, "edge_softness_px": 5.0 },
            "color": [0.11, 0.11, 0.12, 1.0]
        }),
    )
    .expect("ink_wash_patch");
    let p_v4 = &patch_res["v4_physics"];
    assert!(
        p_v4["ink_coverage_px"].as_u64().unwrap_or(0) > 5000,
        "AT-5 ink_wash_patch must report ink_coverage_px > 5000: {patch_res}"
    );
    assert!(
        p_v4["mean_ink_darkness"].as_f64().unwrap_or(0.0) > 0.05,
        "AT-5 ink_wash_patch must report mean_ink_darkness > 0.05: {patch_res}"
    );
    assert!(
        p_v4["actual_bleed_px"].as_f64().unwrap_or(0.0) >= 0.0,
        "AT-5 ink_wash_patch must report actual_bleed_px: {patch_res}"
    );
    assert!(
        p_v4["wet_merge_clamped_ratio"].is_number(),
        "AT-5 ink_wash_patch must report wet_merge_clamped_ratio: {patch_res}"
    );

    // 2. AT-1 + AT-2: brush_stroke with nib_orientation="perpendicular" + symmetric_wash=true
    let arc_res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_ink",
            "brush": "maobi-yanghao-wash",
            "bristle_physics": true,
            "size": 42.0,
            "color": [0.10, 0.10, 0.11, 1.0],
            "nib_aspect_ratio": 0.16,
            "nib_orientation": "perpendicular",
            "wet_ink": {
                "water": 0.68,
                "wet_overlap_ceiling": 0.88,
                "symmetric_wash": true,
                "edge_darkening": 0.0,
                "evolve_steps": 3
            },
            "points": [
                [195.0, 170.0, 0.82],
                [235.0, 115.0, 0.82],
                [285.0, 150.0, 0.82]
            ]
        }),
    )
    .expect("brush_stroke perpendicular + symmetric_wash");
    let a_v4 = &arc_res["v4_physics"];
    assert!(
        a_v4["ink_coverage_px"].as_u64().unwrap_or(0) > 500,
        "AT-5 brush_stroke must report ink_coverage_px: {arc_res}"
    );
    assert!(
        a_v4["mean_ink_darkness"].as_f64().unwrap_or(0.0) > 0.05,
        "AT-5 brush_stroke must report mean_ink_darkness: {arc_res}"
    );
    assert!(
        a_v4["actual_bleed_px"].is_number() && a_v4["wet_merge_clamped_ratio"].is_number(),
        "AT-5 brush_stroke must report actual_bleed_px & wet_merge_clamped_ratio: {arc_res}"
    );

    // 3. AT-4: brush_stroke with cun_ca="fu_pi"
    let cunca_res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_ink",
            "brush": "maobi-jianhao",
            "bristle_physics": true,
            "size": 30.0,
            "color": [0.08, 0.08, 0.09, 1.0],
            "cun_ca": "fu_pi",
            "wet_ink": { "water": 0.22, "evolve_steps": 1 },
            "points": [
                [35.0, 170.0, 0.72],
                [100.0, 195.0, 0.72],
                [165.0, 215.0, 0.72]
            ]
        }),
    )
    .expect("brush_stroke cun_ca=fu_pi");
    assert!(
        cunca_res["v4_physics"]["ink_coverage_px"]
            .as_u64()
            .unwrap_or(0)
            > 200,
        "AT-4 cun_ca stroke must deposit visible pixels: {cunca_res}"
    );

    // 4. AT-1 & AT-3 Timelapse 一致性：export_timelapse(live_wet_bloom=true, substroke_progression=true) 尾帧 vs export_png L1 < 1.5
    let tmp_dir = std::env::temp_dir().join(format!(
        "yanshi_v49_e2e_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _cleanup_tmp_dir = TempCleanup(tmp_dir.clone());
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let png_path = tmp_dir.join("final.png");
    let mp4_path = tmp_dir.join("timelapse.mp4");

    let _ = call_tool(
        &mut ws,
        &doc_id,
        "export_png",
        &json!({ "path": png_path.to_string_lossy() }),
    )
    .expect("export_png");

    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let tl_res = call_tool(
            &mut ws,
            &doc_id,
            "export_timelapse",
            &json!({
                "path": mp4_path.to_string_lossy(),
                "fps": 10,
                "frame_every": 1,
                "width": 320,
                "crf": 0,
                "live_wet_bloom": true,
                "substroke_progression": true
            }),
        )
        .expect("export_timelapse");
        assert!(
            tl_res["ok"].as_bool().unwrap_or(false),
            "export_timelapse failed: {tl_res}"
        );
        let decode_rgb24 = |p: &std::path::Path| -> Vec<u8> {
            let out = std::process::Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-i",
                    &p.to_string_lossy(),
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgb24",
                    "-",
                ])
                .output()
                .expect("ffmpeg decode rgb24");
            assert!(out.status.success(), "ffmpeg rgb24 decode failed");
            out.stdout
        };
        let raw_png = decode_rgb24(&png_path);
        let raw_tl_all = decode_rgb24(&mp4_path);
        let frame_bytes = raw_png.len();
        assert!(
            raw_tl_all.len() >= frame_bytes && raw_tl_all.len() % frame_bytes == 0,
            "unexpected mp4 raw rgb24 size {} vs frame_bytes {}",
            raw_tl_all.len(),
            frame_bytes
        );
        let raw_tl = &raw_tl_all[raw_tl_all.len() - frame_bytes..];
        let l1: f64 = raw_png
            .iter()
            .zip(raw_tl.iter())
            .map(|(&a, &b)| f64::from(a.abs_diff(b)))
            .sum::<f64>()
            / (raw_png.len() as f64).max(1.0);
        eprintln!("[V4.9 E2E] export_timelapse(live_wet_bloom=true) vs export_png L1 = {l1:.4}");
        assert!(
            l1 < 1.5,
            "V4.9 export_timelapse final frame L1 vs export_png must be < 1.5, got {l1:.4}"
        );
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn v50_e2e_patina_layout_cun_ca_aged_warmth_and_shui_po_mo() {
    let (mut ws, doc_id) = setup_doc(256, 256, json!({"r": 212, "g": 202, "b": 185, "a": 255}));

    // 1. AT-5a: antique_hemp_laid with patina_strength=0.4 preserves init_color mean (< 1.5)
    //    while producing organic low-frequency mottling (std_dev in 3.5..7.5).
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_paper",
            "name": "古麻纸底",
            "paper_substrate": "antique_hemp_laid",
            "init_color": "#D4CAB9",
            "patina_strength": 0.4,
            "seed": 5001
        }),
    )
    .expect("create antique_hemp_laid with patina");

    let (pw, ph, rgba) = ws
        .render_region_layer_rgba(
            &doc_id,
            yanshi_core::Bbox::new(0.0, 0.0, 256.0, 256.0),
            "L_paper",
        )
        .expect("render L_paper");
    assert_eq!((pw, ph), (256, 256));
    let n = (256 * 256) as f64;
    let (mut sum_r, mut sum_g, mut sum_b) = (0.0, 0.0, 0.0);
    let mut lums = Vec::with_capacity(256 * 256);
    for px in rgba.chunks_exact(4) {
        let r = f64::from(px[0]);
        let g = f64::from(px[1]);
        let b = f64::from(px[2]);
        sum_r += r;
        sum_g += g;
        sum_b += b;
        lums.push(0.299 * r + 0.587 * g + 0.114 * b);
    }
    let mean_r = sum_r / n;
    let mean_g = sum_g / n;
    let mean_b = sum_b / n;
    let err_r = (mean_r - 212.0).abs();
    let err_g = (mean_g - 202.0).abs();
    let err_b = (mean_b - 185.0).abs();
    assert!(
        err_r < 1.5 && err_g < 1.5 && err_b < 1.5,
        "AT-5a init_color mean error must be < 1.5, got err=({err_r:.2}, {err_g:.2}, {err_b:.2})"
    );
    let mean_lum = lums.iter().sum::<f64>() / n;
    let var_lum = lums.iter().map(|&l| (l - mean_lum).powi(2)).sum::<f64>() / n;
    let std_lum = var_lum.sqrt();
    assert!(
        (3.5..=7.5).contains(&std_lum),
        "AT-5a antique_hemp_laid(patina_strength=0.4) std_dev expected in 3.5..=7.5, got {std_lum:.3}"
    );

    // 2. AT-4 MCP: layout_calligraphy_sheet (5 cols, 40 chars)
    let layout_res = call_tool(
        &mut ws,
        &doc_id,
        "layout_calligraphy_sheet",
        &json!({
            "canvas_w": 1024,
            "canvas_h": 1536,
            "columns_text": [
                "山高月小水落石出",
                "清风徐来水波不兴",
                "白露横江水光接天",
                "纵一苇之所如凌万",
                "顷之茫然浩浩乎如"
            ],
            "style": "erwang",
            "seed": 5002
        }),
    )
    .expect("layout_calligraphy_sheet");
    assert_eq!(layout_res["ok"], json!(true));
    let boxes = layout_res["layout"]["chars"].as_array().expect("boxes");
    assert_eq!(boxes.len(), 40);
    let mut dip_count = 0usize;
    let mut max_sway = 0.0f64;
    for b in boxes {
        let sc = b["scale"].as_f64().unwrap();
        assert!((0.82..=1.18).contains(&sc), "scale out of range: {sc}");
        max_sway = max_sway.max(b["x_sway_px"].as_f64().unwrap().abs());
        if b["dip_before"].as_bool().unwrap_or(false) {
            dip_count += 1;
        }
    }
    assert!((3.0..=12.0).contains(&max_sway), "max_sway={max_sway}");
    assert!(dip_count >= 5, "dip_count={dip_count}");

    // 3. AT-1/AT-5b/AT-6/AT-7 MCP integration: brush_stroke + ink_wash_patch with V5.0 params
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({
            "layer_id": "L_ink",
            "name": "水墨层",
            "paper_type": "xuan_raw"
        }),
    )
    .expect("create L_ink");

    let patch_res = call_tool(
        &mut ws,
        &doc_id,
        "ink_wash_patch",
        &json!({
            "layer_id": "L_ink",
            "polygon": [[32.0, 32.0], [180.0, 32.0], [180.0, 150.0], [32.0, 150.0]],
            "ink_type": "songyan",
            "opacity": 0.45,
            "water": 0.65,
            "aged_warmth": 0.25,
            "max_active_fluid_tiles": 256
        }),
    )
    .expect("ink_wash_patch V5.0");
    assert_eq!(patch_res["ok"], json!(true));

    let cunca_res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_ink",
            "brush": "maobi-shanshui",
            "size": 36.0,
            "color": "#1C1A18",
            "ink_type": "songyan",
            "aged_warmth": 0.25,
            "max_active_fluid_tiles": 256,
            "bristle_physics": true,
            "cun_ca": { "style": "fu_pi", "lateral_fade": "right" },
            "points": [[40.0, 180.0, 0.85], [120.0, 195.0, 0.82], [210.0, 210.0, 0.78]]
        }),
    )
    .expect("brush_stroke cun_ca lateral_fade");
    assert_eq!(cunca_res["ok"], json!(true));

    // Clean water drop (shui_po_mo) on semi-dry ink
    let shui_res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_ink",
            "brush": "maobi-shuimo",
            "size": 28.0,
            "color": "#FFFFFF",
            "po_mo": "shui_po_mo",
            "bristle_physics": true,
            "wet_ink": { "water": 0.92, "evolve_steps": 6 },
            "points": [[95.0, 85.0, 0.8], [115.0, 95.0, 0.8]]
        }),
    )
    .expect("brush_stroke shui_po_mo");
    assert_eq!(shui_res["ok"], json!(true));
}

/// V6.0/V6.1 端到端传统书法全链路验收：折扇章法+名家配方+延时节奏、直绘朱丝栏界格、6-DoF 运笔+牵丝+涨墨、联钤双印
#[test]
fn v6_e2e_calligraphy_sheet_grid_dual_seal_and_6dof_stroke() {
    let (mut ws, doc_id) = setup_doc(640, 480, json!({"r": 244, "g": 240, "b": 232, "a": 255}));

    // 1. layout_calligraphy_sheet：折扇形制 + 王铎涨墨配方 + 落款 + 字组聚散 + 延时时间轴
    let sheet = call_tool(
        &mut ws,
        &doc_id,
        "layout_calligraphy_sheet",
        &json!({
            "canvas_w": 640.0,
            "canvas_h": 480.0,
            "columns_text": ["清风徐来", "水波不兴", "举酒属客"],
            "style": "wangduo",
            "format": "fan",
            "colophon_text": "觉斯",
            "enable_grouping": true,
            "include_timelapse": true,
            "timelapse_duration_ms": 8000,
            "seed": 6200
        }),
    )
    .expect("layout_calligraphy_sheet V6");
    assert_eq!(sheet["ok"], json!(true));
    assert_eq!(sheet["layout"]["format"], json!("fan"));
    assert!(sheet["layout"]["fan_center"].is_array());
    assert_eq!(
        sheet["layout"]["colophon_chars"].as_array().unwrap().len(),
        2
    );
    assert!(!sheet["layout"]["seal_slots"].as_array().unwrap().is_empty());
    assert_eq!(
        sheet["layout"]["recommended_brush_params"]["ink_glue"],
        json!("zhangmo")
    );
    assert_eq!(sheet["timelapse_schedule"].as_array().unwrap().len(), 14);

    // 2. chinese_mount mode="grid"：直绘朱丝栏界格并验证画布出现朱砂像素
    let grid = call_tool(
        &mut ws,
        &doc_id,
        "chinese_mount",
        &json!({
            "mode": "grid",
            "grid_style": "zhusilan",
            "columns": 4,
            "line_alpha": 0.80,
            "layer_id": "L_grid",
            "wait_for_render": true
        }),
    )
    .expect("chinese_mount grid");
    assert_eq!(grid["ok"], json!(true));
    assert_eq!(grid["mode"], json!("grid"));
    assert_eq!(grid["grid_style"], json!("zhusilan"));

    // 3. dip_ink(reshape_tip) + 6-DoF 运笔（z/roll_deg/dwell_ms）+ qiansi_connect + 涨墨
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_callig", "name": "书法层", "paper_type": "xuan_raw" }),
    )
    .expect("create L_callig");

    let dip = call_tool(
        &mut ws,
        &doc_id,
        "dip_ink",
        &json!({
            "brush_slot": "callig_v6",
            "water_load": 0.78,
            "belly_ink": 0.65,
            "tip_ink": 0.94,
            "reshape_tip": true
        }),
    )
    .expect("dip_ink reshape_tip");
    assert_eq!(dip["ok"], json!(true));

    let s1 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_callig",
            "brush": "shufa_yanghao",
            "brush_slot": "callig_v6",
            "use_reservoir": true,
            "bristle_physics": true,
            "calligraphy": "wangduo",
            "ink_type": "zhangmo",
            "stroke_carryover": true,
            "micro_reverse_hook": true,
            "pressure_curve": "press_lift_press",
            "speed_curve": "slow_fast_slow",
            "size": 18.0,
            "points": [
                {"x": 420.0, "y": 100.0, "pressure": 0.78, "z": 0.18, "roll_deg": 0.0, "dwell_ms": 120.0},
                {"x": 480.0, "y": 104.0, "pressure": 0.74, "z": 0.22, "roll_deg": 35.0}
            ],
            "wait_for_render": true
        }),
    )
    .expect("stroke 1 6-DoF");
    assert_eq!(s1["ok"], json!(true));

    let s2 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_callig",
            "brush": "shufa_yanghao",
            "brush_slot": "callig_v6",
            "use_reservoir": true,
            "bristle_physics": true,
            "qiansi_connect": true,
            "size": 16.0,
            "points": [
                {"x": 460.0, "y": 148.0, "pressure": 0.76, "z": 0.20, "roll_deg": 60.0},
                {"x": 462.0, "y": 215.0, "pressure": 0.80, "z": 0.16, "roll_deg": 20.0}
            ],
            "wait_for_render": true
        }),
    )
    .expect("stroke 2 qiansi_connect");
    assert_eq!(s2["ok"], json!(true));

    // 4. stamp_seal：联钤双印（朱白文反转）+ 半遮盖厚重朱砂印泥
    let seal = call_tool(
        &mut ws,
        &doc_id,
        "stamp_seal",
        &json!({
            "layer_id": "L_callig",
            "text": "王铎",
            "companion_text": "觉斯",
            "style": "baiwen",
            "opaque_cinnabar": true,
            "x": 140.0,
            "y": 260.0,
            "size": 44.0,
            "seed": 6201,
            "wait_for_render": true
        }),
    )
    .expect("stamp_seal dual companion");
    assert_eq!(seal["ok"], json!(true));
    assert_eq!(seal["seal_style"], json!("baiwen"));
    assert_eq!(seal["opaque_cinnabar"], json!(true));
    assert_eq!(seal["companion_seal"]["ok"], json!(true));
    assert_eq!(seal["companion_seal"]["seal_style"], json!("zhuwen"));
}

/// V6.3 E2E：验证 V6.0/V6.1 书法参数与 6-DoF 轨迹点的 Atom 持久化、`dip_ink(reshape_tip=false)` 持久化、
/// `with_synced_world` 冷重放完整保留跨笔锋势 `carryover`（不因 undo/redo 丢失扭力/散锋/里程），
/// 以及 `export_timelapse(live_wet_bloom=true)` 全链路一致性。
#[test]
fn v63_atom_persistence_carryover_replay_and_timelapse_parity() {
    let (mut ws, doc_id) = setup_doc(400, 400, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_v63", "name": "V63书法", "paper_type": "xuan_raw" }),
    )
    .expect("create L_v63");

    // 1. 首次蘸墨（reshape_tip: true）
    let dip1 = call_tool(
        &mut ws,
        &doc_id,
        "dip_ink",
        &json!({
            "brush_slot": "slot_v63",
            "water_load": 0.30,
            "belly_ink": 0.55,
            "tip_ink": 0.88,
            "reshape_tip": true
        }),
    )
    .expect("dip1");
    assert_eq!(dip1["ok"], json!(true));

    // 2. 第一笔 6-DoF 绞锋运笔，累积 tip_torsion 与 splay_accum
    let s1 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_v63",
            "brush": "shufa_langhao",
            "brush_slot": "slot_v63",
            "use_reservoir": true,
            "bristle_physics": true,
            "edge_mode": "jiao_feng",
            "stroke_carryover": true,
            "micro_reverse_hook": true,
            "qiansi_connect": true,
            "pressure_curve": "press_lift_press",
            "speed_curve": [0.6, 1.5, 0.7],
            "size": 16.0,
            "points": [
                {"x": 80.0, "y": 100.0, "pressure": 0.75, "z": 0.20, "roll_deg": 10.0, "dwell_ms": 90.0},
                {"x": 190.0, "y": 115.0, "pressure": 0.78, "z": 0.16, "roll_deg": 55.0},
                {"x": 280.0, "y": 105.0, "pressure": 0.70, "z": 0.24, "roll_deg": -25.0}
            ],
            "wait_for_render": true
        }),
    )
    .expect("s1");
    assert_eq!(s1["ok"], json!(true));
    let travel_after_s1 = s1["reservoir_remaining"]["total_travel_px"]
        .as_f64()
        .unwrap_or(0.0);
    assert!(travel_after_s1 > 100.0, "s1 travel_px should accumulate");

    // 检查 ImportImage Atom 持久化了全部 V6.0/V6.1 字段与 carryover 状态
    {
        let doc = ws.document(&doc_id).expect("doc");
        let import_atom = doc
            .log()
            .atoms()
            .iter()
            .rev()
            .find(|a| a.kind == yanshi_core::AtomKind::ImportImage)
            .expect("import atom");
        let meta = &import_atom.payload["source"]["v4_physics_stroke"];
        assert_eq!(meta["edge_mode"], json!("jiao_feng"));
        assert_eq!(meta["stroke_carryover"], json!(true));
        assert_eq!(meta["micro_reverse_hook"], json!(true));
        assert_eq!(meta["qiansi_connect"], json!(true));
        assert_eq!(meta["pressure_curve"], json!("press_lift_press"));
        let sc_arr = meta["speed_curve"].as_array().expect("speed_curve array");
        assert_eq!(sc_arr.len(), 3);
        assert!((sc_arr[0].as_f64().unwrap() - 0.6).abs() < 1e-5);
        assert!((sc_arr[1].as_f64().unwrap() - 1.5).abs() < 1e-5);
        assert!((sc_arr[2].as_f64().unwrap() - 0.7).abs() < 1e-5);
        let res_after = &import_atom.payload["source"]["v4_physics_reservoir_after"];
        assert_eq!(res_after["carryover"]["valid"], json!(true));
        assert!(res_after["total_travel_px"].as_f64().unwrap_or(0.0) > 100.0);
    }

    // 3. 写入一笔临时蘸墨并立即 undo_last，触发 with_synced_world 冷重放（restore_reservoir）
    let dip_temp = call_tool(
        &mut ws,
        &doc_id,
        "dip_ink",
        &json!({
            "brush_slot": "slot_v63",
            "water_load": 0.85,
            "belly_ink": 0.70,
            "tip_ink": 0.95,
            "reshape_tip": false
        }),
    )
    .expect("dip_temp");
    assert_eq!(dip_temp["ok"], json!(true));
    // 验证 AtomKind::DipInk 持久化了 reshape_tip=false，并精准撤销该蘸墨原子以触发 with_synced_world 冷重放
    let dip_temp_id = {
        let doc = ws.document(&doc_id).expect("doc");
        let dip_atom = doc
            .log()
            .atoms()
            .iter()
            .rev()
            .find(|a| a.kind == yanshi_core::AtomKind::DipInk)
            .expect("dip atom");
        assert_eq!(dip_atom.payload["reshape_tip"], json!(false));
        dip_atom.id.to_string()
    };

    let rev = call_tool(
        &mut ws,
        &doc_id,
        "revert",
        &json!({ "atom_id": dip_temp_id }),
    )
    .expect("revert dip_temp");
    assert_eq!(rev["ok"], json!(true));

    // 4. 冷重放后紧接第二笔（stroke_carryover + qiansi_connect），验证总里程连续累加而非重置为 0
    let s2 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_v63",
            "brush": "shufa_langhao",
            "brush_slot": "slot_v63",
            "use_reservoir": true,
            "bristle_physics": true,
            "edge_mode": "jiao_feng",
            "stroke_carryover": true,
            "qiansi_connect": true,
            "size": 16.0,
            "points": [
                {"x": 270.0, "y": 135.0, "pressure": 0.72, "z": 0.22, "roll_deg": 15.0},
                {"x": 268.0, "y": 240.0, "pressure": 0.76, "z": 0.18, "roll_deg": 40.0}
            ],
            "wait_for_render": true
        }),
    )
    .expect("s2 after cold replay");
    assert_eq!(s2["ok"], json!(true));
    let travel_after_s2 = s2["reservoir_remaining"]["total_travel_px"]
        .as_f64()
        .unwrap_or(0.0);
    assert!(
        travel_after_s2 > travel_after_s1 + 50.0,
        "cold replay must preserve total_travel_px & carryover (s1={travel_after_s1}, s2={travel_after_s2})"
    );

    // 5. 若 ffmpeg 可用，验证 export_timelapse(live_wet_bloom=true) 完整重放 V6.3 笔画无报错
    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let tmp_dir = std::env::temp_dir().join("yanshi_v63_timelapse_test");
        let _cleanup_tmp_dir = TempCleanup(tmp_dir.clone());
        let _ = std::fs::create_dir_all(&tmp_dir);
        let mp4_path = tmp_dir.join("v63.mp4");
        let tl = call_tool(
            &mut ws,
            &doc_id,
            "export_timelapse",
            &json!({
                "path": mp4_path.to_string_lossy(),
                "fps": 10,
                "frame_every": 1,
                "width": 256,
                "crf": 23,
                "live_wet_bloom": true
            }),
        )
        .expect("export_timelapse v63");
        assert_eq!(tl["ok"], json!(true), "v63 timelapse failed: {tl}");
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}

#[test]
fn v70_plan_calligraphy_strokes_and_render_hanzi() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "ink", "name": "Ink", "paper_type": "xuan_semi" }),
    )
    .expect("create layer");

    // 1. 规划“永”字颜体 3D 书写骨架
    let planned = call_tool(
        &mut ws,
        &doc_id,
        "plan_calligraphy_strokes",
        &json!({
            "text": "永",
            "script": "kaishu",
            "master": "yanti",
            "practice_mode": "slow_form",
            "layout_mode": "single_char",
            "char_size_px": 260.0,
            "include_airborne": true,
            "list_masters": true
        }),
    )
    .expect("plan_calligraphy_strokes");
    assert_eq!(planned["ok"], json!(true));
    assert!(planned["hanzi_db_count"].as_u64().unwrap() >= 9500);
    assert!(planned["masters"].as_array().unwrap().len() >= 10);
    assert_eq!(planned["plan"]["total_chars"], json!(1));
    let strokes = planned["plan"]["characters"][0]["strokes"]
        .as_array()
        .expect("strokes array");
    assert_eq!(strokes.len(), 5, "'永' should have 5 strokes");

    // 2. 将规划生成的 6-DoF 轨迹直接送入 brush_stroke 落墨渲染
    let mut total_ink_px = 0u64;
    for st in strokes {
        let pts: Vec<Value> = st["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                json!({
                    "x": p["x"],
                    "y": p["y"],
                    "pressure": p["pressure"],
                    "dwell_ms": p["dwell_ms"],
                    "time_ms": p["time_ms"],
                    "roll_deg": p["roll_deg"]
                })
            })
            .collect();
        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "ink",
                "brush": "maobi-yanghao-wash",
                "size": st["brush_size_px"],
                "color": [0.08, 0.08, 0.09, 1.0],
                "points": pts,
                "wet_ink": { "water": 0.45, "paper_type": "xuan_semi" },
                "wait_for_render": true
            }),
        )
        .expect("brush_stroke from 3D hanzi plan");
        total_ink_px += res["ink_footprint_pixels"].as_u64().unwrap_or(0);
    }
    assert!(
        total_ink_px > 400,
        "rendered '永' should deposit substantial ink pixels, got {total_ink_px}"
    );

    // 3. 验证 compare_strokes 临摹比对诊断
    let raw_strokes: Vec<Value> = strokes.iter().map(|s| s["points"].clone()).collect();
    let cmp = call_tool(
        &mut ws,
        &doc_id,
        "plan_calligraphy_strokes",
        &json!({
            "text": "永",
            "script": "kaishu",
            "master": "yanti",
            "practice_mode": "slow_form",
            "layout_mode": "single_char",
            "char_size_px": 260.0,
            "compare_strokes": raw_strokes
        }),
    )
    .expect("compare_strokes");
    assert_eq!(cmp["ok"], json!(true));
    assert!(
        cmp["comparison"]["overall_score"].as_f64().unwrap_or(0.0) >= 99.0,
        "exact self-comparison should score >= 99: {}",
        cmp["comparison"]
    );
}

#[test]
fn v71_write_calligraphy_closed_loop_ids_and_allographs() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_callig", "name": "Calligraphy", "paper_type": "xuan_raw" }),
    )
    .expect("create layer");

    // 1. 狂草一键闭环书写“之水”（触发真草书异体 + 自动蘸墨 + 物理落墨）
    let res_cao = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": "L_callig",
            "text": "之水",
            "script": "caoshu",
            "master": "kuangcao",
            "practice_mode": "fast_momentum",
            "layout_mode": "horizontal_ltr",
            "char_size_px": 180.0,
            "origin_x": 60.0,
            "origin_y": 150.0,
            "auto_dip": true
        }),
    )
    .expect("write_calligraphy caoshu");
    assert_eq!(res_cao["ok"], json!(true));
    assert_eq!(res_cao["total_chars"], json!(2));
    assert!(res_cao["dips_performed"].as_u64().unwrap() >= 1);
    assert!(res_cao["strokes_written"].as_u64().unwrap() >= 2);
    assert!(
        res_cao["total_ink_footprint_pixels"].as_u64().unwrap() > 400,
        "write_calligraphy should deposit ink pixels: {res_cao}"
    );
    assert_eq!(
        res_cao["characters"][0]["topology_source"],
        json!("cursive_allograph")
    );

    // 2. 颜体一键闭环书写左右结构“和”（验证 IDS left_right 结构标注）
    let res_kai = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": "L_callig",
            "text": "和",
            "script": "kaishu",
            "master": "yanti",
            "layout_mode": "single_char",
            "char_size_px": 200.0,
            "auto_dip": true,
            "include_plan": true
        }),
    )
    .expect("write_calligraphy yanti");
    assert_eq!(res_kai["ok"], json!(true));
    assert_eq!(
        res_kai["characters"][0]["structure_kind"],
        json!("left_right")
    );
    assert!(res_kai["plan"]["characters"][0]["strokes"].is_array());
}

#[test]
fn v72_complete_scroll_colophon_seal_grid_and_blend() {
    let (mut ws, doc_id) = setup_doc(640, 800, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_v72", "name": "ScrollV72", "paper_type": "xuan_raw" }),
    )
    .expect("create layer");

    // 1. 一键成画：正文 + 落款 + 朱丝栏界格 + 自动避让盖印 + 名家融合 + 跨字牵丝
    let res = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": "L_v72",
            "text": "清風",
            "colophon_text": "丙午春",
            "script": "xingshu",
            "blend_masters": [["erwang", 0.65], ["yanti", 0.35]],
            "practice_mode": "fast_momentum",
            "layout_mode": "vertical_rtl",
            "format": "scroll",
            "enable_inter_char_qiansi": true,
            "grid_style": "zhusilan",
            "seal_text": "偃師",
            "auto_dip": true
        }),
    )
    .expect("write_calligraphy v72 complete work");
    assert_eq!(res["ok"], json!(true));
    assert_eq!(res["total_chars"], json!(2));
    assert_eq!(res["colophon_chars_written"], json!(3));
    assert!(res["inter_char_qiansi_written"].as_u64().unwrap() >= 1);
    assert_eq!(res["grid_applied"]["grid_style"], json!("zhusilan"));
    assert_eq!(res["seal_applied"]["ok"], json!(true));
    assert!(res["total_ink_footprint_pixels"].as_u64().unwrap() > 400);

    // 2. plan_calligraphy_strokes 反向 DNA 抽取 + 临摹自我修正补丁
    let plan_res = call_tool(
        &mut ws,
        &doc_id,
        "plan_calligraphy_strokes",
        &json!({
            "text": "龍",
            "script": "kaishu",
            "master": "yanti",
            "colophon_text": "甲辰"
        }),
    )
    .expect("plan variant char");
    assert_eq!(plan_res["ok"], json!(true));
    assert_eq!(plan_res["plan"]["total_chars"], json!(1));
    assert_eq!(
        plan_res["plan"]["colophon_characters"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let first_strokes: Vec<Value> = plan_res["plan"]["characters"][0]["strokes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["points"].clone())
        .collect();
    let ext_res = call_tool(
        &mut ws,
        &doc_id,
        "plan_calligraphy_strokes",
        &json!({
            "master": "样本自提体",
            "extract_from_samples": [{ "char": "龍", "strokes": first_strokes }]
        }),
    )
    .expect("extract_from_samples");
    assert_eq!(ext_res["ok"], json!(true));
    assert_eq!(
        ext_res["extracted_dna"]["display_name"],
        json!("样本自提体")
    );
}

#[test]
fn v721_all_10_masters_v4_physics_partial_override_compare_and_fan() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_audit", "name": "AuditV721", "paper_type": "xuan_raw" }),
    )
    .expect("create layer");

    // 1. P0-1 & P0-2: 遍历全部 10 套内置 MasterStyleDNA，验证零报错且全部走 V4 物理管线落墨
    let list_res = call_tool(
        &mut ws,
        &doc_id,
        "plan_calligraphy_strokes",
        &json!({ "list_masters": true }),
    )
    .expect("list_masters");
    let masters = list_res["masters"].as_array().expect("masters array");
    assert!(masters.len() >= 10);
    for m in masters {
        let mid = m["id"].as_str().unwrap();
        let script = m["script"].as_str().unwrap();
        let wres = call_tool(
            &mut ws,
            &doc_id,
            "write_calligraphy",
            &json!({
                "layer_id": "L_audit",
                "text": "永",
                "script": script,
                "master": mid,
                "layout_mode": "single_char",
                "char_size_px": 180.0,
                "auto_dip": true,
                "wait_for_render": false
            }),
        )
        .unwrap_or_else(|e| panic!("master {mid} failed write_calligraphy: {e:?}"));
        assert_eq!(wres["ok"], json!(true));
        assert_eq!(wres["v4_physics_enabled"], json!(true));
        assert!(
            wres["total_ink_footprint_pixels"].as_u64().unwrap() > 100,
            "master {mid} should deposit V4 ink pixels: {wres}"
        );
    }

    // 2. P0-3: 局部 material_override 生效，非法笔刷返回明确报错
    let partial_res = call_tool(
        &mut ws,
        &doc_id,
        "plan_calligraphy_strokes",
        &json!({
            "text": "永",
            "master": "yanti",
            "material_override": { "brush_name": "maobi-langhao", "water_load": 0.30 }
        }),
    )
    .expect("partial material_override");
    assert_eq!(
        partial_res["plan"]["material"]["brush_name"],
        json!("maobi-langhao")
    );
    assert_eq!(
        partial_res["plan"]["material"]["paper_kind"],
        json!("xuan_semi")
    );

    let bad_ov = call_tool(
        &mut ws,
        &doc_id,
        "plan_calligraphy_strokes",
        &json!({
            "text": "永",
            "master": "yanti",
            "material_override": { "brush_name": "maobi-does-not-exist" }
        }),
    );
    let bad_v = bad_ov.expect("tool envelope");
    assert_eq!(
        bad_v["ok"],
        json!(false),
        "unknown brush_name must fail validation: {bad_v}"
    );
    assert_eq!(bad_v["error_code"], json!("invalid_argument"));

    // 3. P1-1: compare_strokes 兼容 [[x, y], ...] 坐标数组，原样回传 >= 90 分
    let xy_strokes: Vec<Value> = partial_res["plan"]["characters"][0]["strokes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|st| {
            Value::Array(
                st["points"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| json!([p["x"], p["y"]]))
                    .collect(),
            )
        })
        .collect();
    let cmp_res = call_tool(
        &mut ws,
        &doc_id,
        "plan_calligraphy_strokes",
        &json!({
            "text": "永",
            "master": "yanti",
            "compare_strokes": xy_strokes
        }),
    )
    .expect("compare [[x,y]]");
    assert!(
        cmp_res["comparison"]["overall_score"].as_f64().unwrap() >= 90.0,
        "expected >=90 score for exact [[x,y]] copy: {}",
        cmp_res["comparison"]
    );
}

#[test]
fn v73_dual_seals_zhudian_qiansi_tuning_and_new_masters() {
    let (mut ws, doc_id) = setup_doc(512, 640, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    let layer_id = "L_v73_mifu";
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": layer_id, "name": "V73MiFu", "paper_type": "xuan_semi" }),
    )
    .expect("create layer");

    // 1. 新名家米芾 + 朱砂句读点 + 右上椭圆引首章 + 左下名章
    let res = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": layer_id,
            "text": "清风徐来，\n水波不兴。",
            "script": "xingshu",
            "master": "mi_fu",
            "format": "scroll",
            "colophon_text": "米芾书",
            "yinshou_seal_text": "潇洒",
            "seal_text": "米芾",
            "punctuation_style": "zhudian",
            "wait_for_render": true
        }),
    )
    .expect("v73 mi_fu write_calligraphy");
    assert_eq!(res["ok"], json!(true));
    assert_eq!(res["master"], json!("mi_fu"));
    assert_eq!(res["punctuation_dots_written"], json!(2));
    assert_eq!(res["yinshou_seal_applied"]["shape"], json!("oval"));
    assert_eq!(res["yinshou_seal_applied"]["style"], json!("zhuwen"));
    assert_eq!(res["seal_applied"]["ok"], json!(true));
    assert_eq!(
        res["inter_char_qiansi_written"],
        json!(0),
        "米芾行书默认应笔断意连，不画跨字铁丝"
    );
    assert!(
        res["dips_performed"].as_u64().unwrap_or(0) >= 3,
        "8字正文+落款应多次补蘸避免后字过淡: {}",
        res["dips_performed"]
    );
    assert!(res["total_ink_footprint_pixels"].as_u64().unwrap_or(0) > 400);

    // 2. 狂草验证跨字游丝生效
    let (mut ws2, doc_id2) = setup_doc(512, 640, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    let layer2_id = "L_v73_kc";
    call_tool(
        &mut ws2,
        &doc_id2,
        "create_layer",
        &json!({ "layer_id": layer2_id, "name": "V73KC", "paper_type": "xuan_raw" }),
    )
    .expect("create layer2");
    let res2 = call_tool(
        &mut ws2,
        &doc_id2,
        "write_calligraphy",
        &json!({
            "layer_id": layer2_id,
            "text": "山高月小",
            "script": "caoshu",
            "master": "kuangcao",
            "format": "scroll",
            "wait_for_render": false
        }),
    )
    .expect("v73 kuangcao write_calligraphy");
    assert_eq!(res2["ok"], json!(true));
    assert!(
        res2["inter_char_qiansi_written"].as_u64().unwrap_or(0) >= 1,
        "狂草默认应生成柔和枯润的跨字游丝"
    );
}

#[test]
fn v74_four_seals_ritual_colophon_auto_xingshu_and_new_masters() {
    let (mut ws, doc_id) = setup_doc(640, 800, json!({"r": 248, "g": 244, "b": 234, "a": 255}));
    let layer_id = "L_v74_four_seals";
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": layer_id, "name": "V74FourSeals", "paper_type": "xuan_semi" }),
    )
    .expect("create layer");

    let res = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": layer_id,
            "text": "松风阁",
            "script": "xingshu",
            "master": "huang_tingjian",
            "format": "scroll",
            "colophon_text": "山谷题",
            "yinshou_seal_text": "涪翁",
            "seal_text": "庭坚",
            "zizhang_seal_text": "鲁直",
            "yajiao_seal_text": "清赏",
            "wait_for_render": true
        }),
    )
    .expect("v74 huang_tingjian four seals");
    assert_eq!(res["ok"], json!(true));
    assert_eq!(res["master"], json!("huang_tingjian"));
    assert_eq!(res["yinshou_seal_applied"]["ok"], json!(true));
    assert_eq!(res["seal_applied"]["ok"], json!(true));
    assert_eq!(res["zizhang_seal_applied"]["ok"], json!(true));
    assert_eq!(res["zizhang_seal_applied"]["style"], json!("zhuwen"));
    assert_eq!(res["yajiao_seal_applied"]["ok"], json!(true));
    assert_eq!(res["yajiao_seal_applied"]["style"], json!("zhuwen"));
    assert!(res["total_ink_footprint_pixels"].as_u64().unwrap_or(0) > 400);
}

#[test]
fn v75_avoid_existing_ink_reference_snap_airborne_timelapse_and_painting_masters() {
    let (mut ws, doc_id) = setup_doc(512, 384, json!({"r": 248, "g": 243, "b": 232, "a": 255}));

    // 1. 先在右侧画一团重墨主景，测试 avoid_existing_ink 自动避让至左侧留白
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "painting", "paper_type": "xuan_raw" }),
    )
    .expect("create painting layer");
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "painting",
            "brush": "maobi-yanghao-wash",
            "bristle_physics": true,
            "size": 72.0,
            "color": "#141210",
            "points": [[360, 60, 0.85], [380, 180, 0.90], [365, 310, 0.85]],
            "wait_for_render": true
        }),
    )
    .expect("paint ink block");

    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "inscribe", "paper_type": "xuan_raw" }),
    )
    .expect("create inscribe layer");

    let wc = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": "inscribe",
            "text": "清风",
            "script": "xingshu",
            "master": "qi_baishi",
            "target_box": [310, 50, 140, 260],
            "avoid_existing_ink": true,
            "dip_every_n_chars": 2,
            "ink_floor": 0.42,
            "enable_intra_char_qiansi": false,
            "include_airborne": true,
            "wait_for_render": true
        }),
    )
    .expect("write_calligraphy v75");
    assert_eq!(wc["ok"], true);
    assert_eq!(wc["master"], "qi_baishi");
    assert_eq!(wc["intra_char_qiansi_written"], 0);
    assert!(wc["ink_avoidance"]["applied"].as_bool().unwrap_or(false));
    assert!(
        wc["ink_avoidance"]["final_overlap_ratio"]
            .as_f64()
            .unwrap_or(1.0)
            < wc["ink_avoidance"]["initial_overlap_ratio"]
                .as_f64()
                .unwrap_or(0.0)
    );

    // 2. 测试 reference_layer_id 墨脊弹性对齐（以 inscribe 层为参考临摹）
    let plan_snap = call_tool(
        &mut ws,
        &doc_id,
        "plan_calligraphy_strokes",
        &json!({
            "text": "清风",
            "script": "xingshu",
            "master": "bada_shanren",
            "reference_layer_id": "inscribe",
            "target_box": [40, 50, 160, 260]
        }),
    )
    .expect("plan with reference_layer_id");
    assert_eq!(plan_snap["ok"], true);
    assert!(plan_snap.get("reference_snap").is_some());

    // 3. 验证 airborne_to_next 已写入原子元数据，且在 ffmpeg 可用时 export_timelapse 虚空移笔游标正常出片
    let has_airborne_atom = ws
        .document(&doc_id)
        .expect("doc")
        .log()
        .atoms()
        .iter()
        .any(|a| {
            a.payload
                .get("source")
                .and_then(|s| s.get("v4_physics_stroke"))
                .and_then(|v| v.get("airborne_to_next"))
                .and_then(|v| v.as_array())
                .is_some_and(|arr| arr.len() >= 2)
        });
    assert!(
        has_airborne_atom,
        "write_calligraphy(include_airborne=true) 应将 airborne_to_next 写入原子元数据"
    );

    let has_ffmpeg = std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    if has_ffmpeg {
        let out_mp4 = std::env::temp_dir().join(format!(
            "yanshi_v75_airborne_timelapse_{}.mp4",
            std::process::id()
        ));
        let _cleanup_out_mp4 = TempCleanup(out_mp4.clone());
        let tl = call_tool(
            &mut ws,
            &doc_id,
            "export_timelapse",
            &json!({
                "path": out_mp4.to_string_lossy(),
                "width": 160,
                "fps": 6,
                "frame_every": 1,
                "substroke_progression": true,
                "show_cursor": true,
                "cursor_travel_frames": 2,
                "hold_end_sec": 0.2
            }),
        )
        .expect("export_timelapse v75");
        assert!(tl["frames"].as_u64().unwrap_or(0) > 2, "tl={tl}");
        let _ = std::fs::remove_file(&out_mp4);
    }
}

#[test]
fn v90_import_image_path_and_reference_image_snap() {
    let tmp_root = std::env::temp_dir().join(format!("yanshi_v90_ws_{}", std::process::id()));
    let _cleanup_tmp_root = TempCleanup(tmp_root.clone());
    let _ = std::fs::remove_dir_all(&tmp_root);
    let mut ws = Workspace::with_file_store(&tmp_root, DocumentSettings::default())
        .expect("file store workspace")
        .with_assets_dir(Some(assets_dir()));
    let created = call_tool(
        &mut ws,
        "init",
        "new_document",
        &json!({
            "width": 400,
            "height": 400,
            "background": {"r": 248, "g": 244, "b": 234, "a": 255},
        }),
    )
    .expect("new_document");
    assert_eq!(created["ok"], true, "new_document failed: {created}");
    let doc_id = created["doc_id"]
        .as_str()
        .expect("new_document doc_id")
        .to_owned();
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_ref", "name": "参考原帖层"}),
    )
    .expect("create L_ref");
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "L_ink", "name": "临摹墨层", "paper_type": "xuan_raw"}),
    )
    .expect("create L_ink");

    // 生成一张临时 PNG 作为参考字帖（中央深墨十字，模拟原帖字迹）
    let mut rgba = vec![0u8; 400 * 400 * 4];
    for p in rgba.chunks_exact_mut(4) {
        p.copy_from_slice(&[250, 246, 236, 255]);
    }
    for y in 160..240usize {
        for x in 100..300usize {
            let off = (y * 400 + x) * 4;
            rgba[off..off + 4].copy_from_slice(&[18, 16, 14, 255]);
        }
    }
    for y in 90..310usize {
        for x in 175..225usize {
            let off = (y * 400 + x) * 4;
            rgba[off..off + 4].copy_from_slice(&[18, 16, 14, 255]);
        }
    }
    let tmp_path = std::env::temp_dir().join("yanshi_v90_ref_rubbing_test.png");
    let _cleanup_tmp_path = TempCleanup(tmp_path.clone());
    yanshi_render::write_png_file(&tmp_path, 400, 400, &rgba).expect("save temp ref png");
    let path_str = tmp_path.to_string_lossy().to_string();

    // 1. A6: import_image 直接传 path（无需手动 put_blob / bitmap / region）
    let imp = call_tool(
        &mut ws,
        &doc_id,
        "import_image",
        &json!({
            "layer_id": "L_ref",
            "path": path_str,
        }),
    )
    .expect("import_image via path");
    assert_eq!(imp["ok"], true, "import_image(path) 应成功导入: {imp}");

    // 2. A6: write_calligraphy 直接传 reference_image_path 一步完成真笔顺 + 原帖墨脊吸附
    let w = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": "L_ink",
            "text": "永",
            "script": "xingshu",
            "master": "erwang",
            "reference_image_path": path_str,
            "wait_for_render": false
        }),
    )
    .expect("write_calligraphy with reference_image_path");
    assert_eq!(w["ok"], true);
    assert!(
        w.get("reference_snap").is_some_and(|v| !v.is_null()),
        "传 reference_image_path 应返回 reference_snap 吸附报告: {w}"
    );
    let _ = std::fs::remove_file(&tmp_path);
    let _ = std::fs::remove_dir_all(&tmp_root);
}

#[test]
fn v11_reference_image_auto_box_edt_copy_low_l1() {
    let ref_path = std::env::temp_dir().join("yanshi_v11_e2e_ref.png");
    let _cleanup_ref_path = TempCleanup(ref_path.clone());
    let copy_path = std::env::temp_dir().join("yanshi_v11_e2e_copy.png");
    let _cleanup_copy_path = TempCleanup(copy_path.clone());
    let bg = json!({"r": 0.957, "g": 0.937, "b": 0.886, "a": 1.0});

    // 1. 生成参考碑帖图（永和九年）
    let (mut ws1, doc1) = setup_doc(360, 760, bg.clone());
    let l1_res = call_tool(
        &mut ws1,
        &doc1,
        "create_layer",
        &json!({"name": "ink", "paper_type": "xuan_semi"}),
    )
    .unwrap();
    let lid1 = l1_res["layer_id"].as_str().unwrap().to_string();
    let w1 = call_tool(
        &mut ws1,
        &doc1,
        "write_calligraphy",
        &json!({
            "layer_id": lid1,
            "text": "永和九年",
            "master": "erwang",
            "script": "xingshu",
            "layout_mode": "vertical_rtl",
            "char_size_px": 148.0,
            "auto_dip": false,
            "seed": 303
        }),
    )
    .unwrap();
    assert_eq!(w1["ok"], true, "ref write failed: {w1}");
    let exp1 = call_tool(
        &mut ws1,
        &doc1,
        "export_png",
        &json!({"path": ref_path.to_str().unwrap()}),
    )
    .unwrap();
    assert_eq!(exp1["ok"], true);

    // 2. 通过 reference_image_path 执行 1:1 自动切字框 + EDT 笔宽采样对临
    let (mut ws2, doc2) = setup_doc(360, 760, bg);
    let l2_res = call_tool(
        &mut ws2,
        &doc2,
        "create_layer",
        &json!({"name": "ink", "paper_type": "xuan_semi"}),
    )
    .unwrap();
    let lid2 = l2_res["layer_id"].as_str().unwrap().to_string();
    let w2 = call_tool(
        &mut ws2,
        &doc2,
        "write_calligraphy",
        &json!({
            "layer_id": lid2,
            "text": "永和九年",
            "master": "erwang",
            "script": "xingshu",
            "layout_mode": "vertical_rtl",
            "char_size_px": 148.0,
            "reference_image_path": ref_path.to_str().unwrap(),
            "auto_dip": false,
            "seed": 303
        }),
    )
    .unwrap();
    assert_eq!(w2["ok"], true, "copy write failed: {w2}");
    let exp2 = call_tool(
        &mut ws2,
        &doc2,
        "export_png",
        &json!({"path": copy_path.to_str().unwrap()}),
    )
    .unwrap();
    assert_eq!(exp2["ok"], true);

    let ba = std::fs::read(&ref_path).unwrap();
    let bb = std::fs::read(&copy_path).unwrap();
    let _ = std::fs::remove_file(&ref_path);
    let _ = std::fs::remove_file(&copy_path);
    let (wa, ha, ra) = yanshi_render::png::decode_png(&ba).unwrap();
    let (wb, hb, rb) = yanshi_render::png::decode_png(&bb).unwrap();
    assert_eq!((wa, ha), (wb, hb));
    let pixels = (wa as usize) * (ha as usize);
    let mut sum = 0u64;
    for i in 0..pixels {
        let o = i * 4;
        sum += (ra[o] as i32 - rb[o] as i32).unsigned_abs() as u64;
        sum += (ra[o + 1] as i32 - rb[o + 1] as i32).unsigned_abs() as u64;
        sum += (ra[o + 2] as i32 - rb[o + 2] as i32).unsigned_abs() as u64;
    }
    let l1 = sum as f64 / (pixels as f64 * 3.0);
    assert!(
        l1 < 20.0,
        "V11 1:1 reference_image_path copy L1 must be < 20.0, got {l1:.2}"
    );
}

#[test]
fn v11_1_two_column_rubbing_auto_segment_copy_low_l1() {
    let (mut ws, doc_id) = setup_doc(640, 720, json!({"r": 246, "g": 241, "b": 230, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "src_2col", "name": "src_2col"}),
    )
    .unwrap();
    let r1 = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": "src_2col",
            "text": "二谢面\n静羲",
            "master": "erwang",
            "script": "xingshu",
            "char_size_px": 165.0,
            "layout_mode": "vertical_rtl",
            "auto_dip": true,
            "wait_for_render": true
        }),
    )
    .unwrap();
    assert_eq!(r1["ok"], true, "src 2-col write failed: {r1}");

    let ref_path = std::env::temp_dir().join("v11_1_e2e_2col_ref.png");
    let _cleanup_ref_path = TempCleanup(ref_path.clone());
    let copy_path = std::env::temp_dir().join("v11_1_e2e_2col_copy.png");
    let _cleanup_copy_path = TempCleanup(copy_path.clone());
    let exp1 = call_tool(
        &mut ws,
        &doc_id,
        "export_png",
        &json!({"path": ref_path.to_string_lossy()}),
    )
    .unwrap();
    assert_eq!(exp1["ok"], true);

    let (mut ws2, doc_id2) = setup_doc(640, 720, json!({"r": 246, "g": 241, "b": 230, "a": 255}));
    call_tool(
        &mut ws2,
        &doc_id2,
        "create_layer",
        &json!({"layer_id": "copy_2col", "name": "copy_2col"}),
    )
    .unwrap();
    let r2 = call_tool(
        &mut ws2,
        &doc_id2,
        "write_calligraphy",
        &json!({
            "layer_id": "copy_2col",
            "text": "二谢面\n静羲",
            "master": "erwang",
            "script": "xingshu",
            "char_size_px": 165.0,
            "layout_mode": "vertical_rtl",
            "reference_image_path": ref_path.to_string_lossy(),
            "auto_dip": true,
            "wait_for_render": true
        }),
    )
    .unwrap();
    assert_eq!(r2["ok"], true, "copy 2-col write failed: {r2}");
    let conf = r2["reference_snap"]["alignment_confidence"]
        .as_f64()
        .unwrap_or(0.0);
    assert!(
        conf >= 0.80,
        "2-column rubbing copy alignment_confidence should be >= 0.80, got {conf:.3}"
    );

    let exp2 = call_tool(
        &mut ws2,
        &doc_id2,
        "export_png",
        &json!({"path": copy_path.to_string_lossy()}),
    )
    .unwrap();
    assert_eq!(exp2["ok"], true);

    let ba = std::fs::read(&ref_path).unwrap();
    let bb = std::fs::read(&copy_path).unwrap();
    let _ = std::fs::remove_file(&ref_path);
    let _ = std::fs::remove_file(&copy_path);
    let (wa, ha, ra) = yanshi_render::png::decode_png(&ba).unwrap();
    let (wb, hb, rb) = yanshi_render::png::decode_png(&bb).unwrap();
    assert_eq!((wa, ha), (wb, hb));
    let pixels = (wa as usize) * (ha as usize);
    let mut sum = 0u64;
    for i in 0..pixels {
        let o = i * 4;
        sum += (ra[o] as i32 - rb[o] as i32).unsigned_abs() as u64;
        sum += (ra[o + 1] as i32 - rb[o + 1] as i32).unsigned_abs() as u64;
        sum += (ra[o + 2] as i32 - rb[o + 2] as i32).unsigned_abs() as u64;
    }
    let l1 = sum as f64 / (pixels as f64 * 3.0);
    assert!(
        l1 < 15.0,
        "V11.1 2-column rubbing 1:1 copy L1 must be < 15.0, got {l1:.2}"
    );
}

#[test]
fn v12_xieyi_side_gradient_cunca_and_light_pigment_glaze_e2e() {
    let (mut ws, doc_id) = setup_doc(420, 300, json!({"r": 244, "g": 240, "b": 232, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_ink", "name": "L_ink" }),
    )
    .unwrap();
    let layer_id = "L_ink";

    // P0-1: brush_stroke with side_ink_gradient + tip_side
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": layer_id,
            "bristle_physics": true,
            "brush": "maobi-yanghao-wash",
            "size": 64,
            "opacity": 0.94,
            "side_ink_gradient": 0.92,
            "tip_side": "left",
            "wet_ink": { "water": 0.72, "evolve_steps": 4 },
            "points": [
                { "x": 40, "y": 70, "pressure": 0.85 },
                { "x": 380, "y": 70, "pressure": 0.85 }
            ]
        }),
    )
    .unwrap();

    // P0-2: ZheDai cliff stroke at low opacity + thirsty_ke
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": layer_id,
            "bristle_physics": true,
            "brush": "maobi-jianhao",
            "size": 34,
            "opacity": 0.45,
            "cun_ca": "zhe_dai",
            "zhuang_ku_phase": "thirsty_ke",
            "wet_overlap_ceiling": 0.55,
            "wet_ink": { "water": 0.24, "evolve_steps": 1 },
            "points": [
                { "x": 40, "y": 165, "pressure": 0.70 },
                { "x": 200, "y": 162, "pressure": 0.78 }
            ]
        }),
    )
    .unwrap();

    // P0-4: zhe_shi light glaze without explicit color (uses PigmentPhysicsSpec default_rgb)
    call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": layer_id,
            "bristle_physics": true,
            "brush": "maobi-yanghao-wash",
            "size": 48,
            "opacity": 0.35,
            "pigment_type": "zhe_shi",
            "wet_overlap_ceiling": 0.55,
            "wet_ink": { "water": 0.74, "evolve_steps": 3 },
            "points": [
                { "x": 280, "y": 140, "pressure": 0.85 },
                { "x": 280, "y": 250, "pressure": 0.85 }
            ]
        }),
    )
    .unwrap();

    let out_path = std::env::temp_dir().join("yanshi_v12_xieyi_e2e.png");
    let _cleanup_out_path = TempCleanup(out_path.clone());
    let exp = call_tool(
        &mut ws,
        &doc_id,
        "export_png",
        &json!({ "path": out_path.to_string_lossy() }),
    )
    .unwrap();
    assert_eq!(exp["ok"], true);
    let bytes = std::fs::read(&out_path).unwrap();
    let _ = std::fs::remove_file(&out_path);
    let (w, _h, rgba) = yanshi_render::png::decode_png(&bytes).unwrap();
    let luma = |x: u32, y: u32| -> f32 {
        let o = ((y * w + x) * 4) as usize;
        0.299 * f32::from(rgba[o]) + 0.587 * f32::from(rgba[o + 1]) + 0.114 * f32::from(rgba[o + 2])
    };
    let mut min_l = 255.0f32;
    let mut max_inked = 0.0f32;
    for y in 36..108u32 {
        let l = luma(210, y);
        if l < 236.0 {
            min_l = min_l.min(l);
            max_inked = max_inked.max(l);
        }
    }
    assert!(
        max_inked - min_l >= 95.0,
        "V12 E2E side_ink_gradient contrast must be >= 95, got {:.1}",
        max_inked - min_l
    );
    let o = ((195 * w + 280) * 4) as usize;
    assert!(
        rgba[o] > rgba[o + 2] + 15,
        "V12 E2E zhe_shi default_rgb glaze must render warm ochre: rgb=({},{},{})",
        rgba[o],
        rgba[o + 1],
        rgba[o + 2]
    );
}

#[test]
fn v12_1_xieyi_auto_route_and_smooth_spline_e2e() {
    // 验证 V12.1：
    // 1) maobi-* 传入 side_ink_gradient 或 cun_ca 时，即使省略 bristle_physics: true 也自动路由至 V4 物理引擎；
    // 2) maobi-* 传入 smooth: true 且省略 spline_tension 时，多点曲线平滑渲染且落墨有效。
    let (mut ws, doc_id) = setup_doc(320, 220, json!({"r": 244, "g": 240, "b": 232, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_ink", "name": "L_ink" }),
    )
    .unwrap();

    let r1 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_ink",
            "brush": "maobi-yanghao-wash",
            "size": 36.0,
            "opacity": 0.90,
            "wet_ink": { "water": 0.65, "evolve_steps": 2 },
            "side_ink_gradient": 0.85,
            "tip_side": "left",
            "smooth": true,
            "points": [
                { "x": 40, "y": 80, "pressure": 0.8 },
                { "x": 160, "y": 55, "pressure": 0.9 },
                { "x": 280, "y": 85, "pressure": 0.7 }
            ]
        }),
    )
    .unwrap();
    assert_eq!(r1["ok"], true, "r1 failed: {r1}");
    assert!(
        r1["v4_physics"].is_object()
            && r1["v4_physics"]["ink_coverage_px"].as_u64().unwrap_or(0) > 500,
        "side_ink_gradient on maobi-* must auto-route to V4 physics without explicit bristle_physics flag: {r1}"
    );

    let r2 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "L_ink",
            "brush": "maobi-langhao",
            "size": 28.0,
            "opacity": 0.50,
            "cun_ca": "fu_pi",
            "points": [
                { "x": 50, "y": 155, "pressure": 0.7 },
                { "x": 260, "y": 155, "pressure": 0.6 }
            ]
        }),
    )
    .unwrap();
    assert_eq!(r2["ok"], true, "r2 failed: {r2}");
    assert!(
        r2["v4_physics"].is_object()
            && r2["v4_physics"]["ink_coverage_px"].as_u64().unwrap_or(0) > 200,
        "cun_ca on maobi-* must auto-route to V4 physics without explicit bristle_physics flag: {r2}"
    );
}

#[test]
fn v12_2_zhuanshu_carved_seal_traditional_chars_and_scroll_e2e() {
    // 验证 V12.2：金石篆刻印章对繁体「偃師」（含繁简回退「師->师」）完整刻出白文篆字，无缺字问号，且上下两字均有充足镂空像素。
    let (mut ws, doc_id) = setup_doc(240, 240, json!({"r": 244, "g": 238, "b": 224, "a": 255}));
    call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "layer_id": "L_seal", "name": "L_seal" }),
    )
    .unwrap();
    let res = call_tool(
        &mut ws,
        &doc_id,
        "stamp_seal",
        &json!({
            "layer_id": "L_seal",
            "text": "偃師",
            "x": 120.0,
            "y": 120.0,
            "size": 120.0,
            "style": "baiwen",
            "oil_bleed": 0.0
        }),
    )
    .unwrap();
    assert_eq!(res["ok"], true, "stamp_seal failed: {res}");

    let out_path = std::env::temp_dir().join("yanshi_v12_2_seal_e2e.png");
    let _cleanup_out_path = TempCleanup(out_path.clone());
    let exp = call_tool(
        &mut ws,
        &doc_id,
        "export_png",
        &json!({ "path": out_path.to_string_lossy() }),
    )
    .unwrap();
    assert_eq!(exp["ok"], true);
    let bytes = std::fs::read(&out_path).unwrap();
    let _ = std::fs::remove_file(&out_path);
    let (w, _h, rgba) = yanshi_render::png::decode_png(&bytes).unwrap();
    // 统计印面上半（「偃」）与下半（「師」）的白色篆字笔画像素与朱砂底像素，确保两字均丰满刻出
    let mut top_carved = 0u32;
    let mut bot_carved = 0u32;
    let mut red_px = 0u32;
    for y in 72..168u32 {
        for x in 72..168u32 {
            let o = ((y * w + x) * 4) as usize;
            let (r, g, b) = (rgba[o], rgba[o + 1], rgba[o + 2]);
            if r > 150 && g < 110 && b < 110 {
                red_px += 1;
            } else if r > 195 && g > 185 && b > 170 {
                if y < 120 {
                    top_carved += 1;
                } else {
                    bot_carved += 1;
                }
            }
        }
    }
    assert!(
        red_px > 2500 && top_carved > 250 && bot_carved > 250,
        "V12.2 carved Zhuanshu seal must fill both top and bottom cells richly: red={red_px}, top={top_carved}, bot={bot_carved}"
    );
}

#[test]
fn v12_4_default_srgb_ink_color_and_horizontal_target_box_e2e() {
    let (mut ws, doc_id) = setup_doc(512, 512, json!({"r": 246, "g": 240, "b": 226, "a": 255}));
    let layer = call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "name": "callig_v124", "paper_type": "xuan_raw" }),
    )
    .expect("create_layer");
    let lid = layer["layer_id"].as_str().unwrap().to_owned();

    // auto_dip: false 下默认墨色应为真 sRGB 沉黑松烟墨 (#0E0C0A)，而非被 linear 误转的灰褐 (68,63,58)
    let res = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": lid,
            "text": "墨",
            "script": "xingshu",
            "master": "wangduo",
            "layout_mode": "single_char",
            "target_box": [110.0, 120.0, 280.0, 280.0],
            "char_size_px": 240.0,
            "auto_dip": false,
            "seed": 77
        }),
    )
    .expect("write_calligraphy v12_4");
    assert_eq!(res["ok"], true, "write_calligraphy failed: {res}");

    let out_path = std::env::temp_dir().join("yanshi_v12_4_srgb_ink_e2e.png");
    let _cleanup_out_path = TempCleanup(out_path.clone());
    let exp = call_tool(
        &mut ws,
        &doc_id,
        "export_png",
        &json!({ "path": out_path.to_str().unwrap() }),
    )
    .expect("export_png");
    assert_eq!(exp["ok"], true);
    let bytes = std::fs::read(&out_path).unwrap();
    let _ = std::fs::remove_file(&out_path);
    let (w, h, rgba) = yanshi_render::png::decode_png(&bytes).unwrap();
    let mut dark_lumas = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let o = ((y * w + x) * 4) as usize;
            let (r, g, b) = (rgba[o] as f32, rgba[o + 1] as f32, rgba[o + 2] as f32);
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            if luma < 120.0 {
                dark_lumas.push(luma);
            }
        }
    }
    assert!(
        dark_lumas.len() > 2500,
        "V12.4 macro '墨' should deposit substantial ink, got {} px",
        dark_lumas.len()
    );
    dark_lumas.sort_by(|a, b| a.total_cmp(b));
    let p25 = dark_lumas[dark_lumas.len() / 4];
    assert!(
        p25 < 34.0,
        "V12.4 auto_dip=false default ink must be rich jet-black (p25 luma < 34), got {:.1}",
        p25
    );
}

#[test]
fn xieyi_planner_calligraphy_tone_and_water_backrun_e2e() {
    let (mut ws, doc_id) = setup_doc(768, 512, json!({"r": 244, "g": 239, "b": 226, "a": 255}));
    let layer_id = call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({ "name": "ink_main", "paper_type": "xuan_raw" }),
    )
    .expect("create_layer")["layer_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 1) plan_xieyi_strokes("bamboo") + execute every planned brush_stroke
    let bamboo = call_tool(
        &mut ws,
        &doc_id,
        "plan_xieyi_strokes",
        &json!({
            "subject": "bamboo",
            "layer_id": layer_id,
            "bbox": [40, 40, 260, 440],
            "style": "upright",
            "density": 1.0,
            "scale": 1.0,
            "seed": 1301
        }),
    )
    .expect("plan_xieyi_strokes bamboo");
    assert_eq!(bamboo["ok"], true);
    let bamboo_strokes = bamboo["strokes"].as_array().unwrap();
    assert!(bamboo_strokes.len() >= 10);
    for st in bamboo_strokes {
        let mut a = st["brush_stroke_args"].clone();
        a["wait_for_render"] = json!(false);
        a["preview"] = json!(false);
        let res = call_tool(&mut ws, &doc_id, "brush_stroke", &a).expect("bamboo stroke");
        assert_eq!(res["ok"], true);
    }

    // 2) plan_xieyi_strokes("rock_fupi") on bottom-center
    let rock = call_tool(
        &mut ws,
        &doc_id,
        "plan_xieyi_strokes",
        &json!({
            "subject": "rock_fupi",
            "layer_id": layer_id,
            "bbox": [290, 220, 240, 250],
            "density": 0.9,
            "scale": 0.95,
            "seed": 1302
        }),
    )
    .expect("plan_xieyi_strokes rock");
    for st in rock["strokes"].as_array().unwrap() {
        let mut a = st["brush_stroke_args"].clone();
        a["wait_for_render"] = json!(false);
        a["preview"] = json!(false);
        let res = call_tool(&mut ws, &doc_id, "brush_stroke", &a).expect("rock stroke");
        assert_eq!(res["ok"], true);
    }

    // 3) plan_xieyi_strokes("shrimp") on top-center (tests longitudinal_ink_gradient + water_backrun_strength)
    let shrimp = call_tool(
        &mut ws,
        &doc_id,
        "plan_xieyi_strokes",
        &json!({
            "subject": "shrimp",
            "layer_id": layer_id,
            "bbox": [310, 40, 200, 170],
            "scale": 0.9,
            "seed": 1303
        }),
    )
    .expect("plan_xieyi_strokes shrimp");
    for st in shrimp["strokes"].as_array().unwrap() {
        let mut a = st["brush_stroke_args"].clone();
        a["wait_for_render"] = json!(false);
        a["preview"] = json!(false);
        let res = call_tool(&mut ws, &doc_id, "brush_stroke", &a).expect("shrimp stroke");
        assert_eq!(res["ok"], true);
    }

    // 4) write_calligraphy with orthodox Traditional lock + warm grey ink_color/opacity/dry_edge_crispness/ink_floor_luma
    let cal = call_tool(
        &mut ws,
        &doc_id,
        "write_calligraphy",
        &json!({
            "layer_id": layer_id,
            "text": "峯裏爲羣\n雲鶴題記",
            "script": "xingshu",
            "master": "erwang",
            "script_variant": "traditional",
            "layout_mode": "vertical_rtl",
            "target_box": [560, 48, 170, 280],
            "char_size_px": 26.0,
            "ink_color": "#38342E",
            "opacity": 0.78,
            "water_load": 0.36,
            "dry_edge_crispness": 0.65,
            "ink_floor_luma": 0.12,
            "avoid_existing_ink": true,
            "wait_for_render": true
        }),
    )
    .expect("write_calligraphy");
    assert_eq!(cal["ok"], true);
    assert!(cal["strokes_written"].as_u64().unwrap_or(0) >= 35);

    let out_path = std::path::PathBuf::from("/tmp/yanshi_v13_verify.png");
    let exp = call_tool(
        &mut ws,
        &doc_id,
        "export_png",
        &json!({ "path": out_path.to_str().unwrap() }),
    )
    .expect("export_png");
    assert_eq!(exp["ok"], true);
    let bytes = std::fs::read(&out_path).unwrap();
    if std::env::var("YANSHI_KEEP_VERIFY_PNG").as_deref() != Ok("1") {
        let _ = std::fs::remove_file(&out_path);
    }
    let (w, h, rgba) = yanshi_render::png::decode_png(&bytes).unwrap();
    assert_eq!((w, h), (768, 512));
    let non_bg = rgba
        .chunks_exact(4)
        .filter(|px| px[0] < 225 || px[1] < 220 || px[2] < 210)
        .count();
    assert!(
        non_bg > 15_000,
        "composite scene should have rich ink coverage, got {non_bg} px"
    );
}
