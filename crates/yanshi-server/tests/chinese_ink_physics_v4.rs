//! 国画水墨物理引擎 V4 端到端集成测试：
//! 覆盖 `dip_ink` 蓄墨耗墨、`undo_last` 状态回滚、`apply_alum` / `medium_channel="alum"` 胶矾留白、
//! 重矿物质颜料沉降与 4K 画布稀疏瓦片 `< 48MB` 内存红线。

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

fn call_tool(ws: &mut Workspace, doc_id: &str, name: &str, args: &Value) -> Value {
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(ws, doc_id, "agent:test", "sess:ink_v4");
    registry.call(&mut ctx, name, args)
}

fn setup_doc(w: u32, h: u32) -> (Workspace, String) {
    let mut ws =
        Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(assets_dir()));
    let created = call_tool(
        &mut ws,
        "init",
        "new_document",
        &json!({
            "width": w,
            "height": h,
            "background": {"r": 0.9725, "g": 0.9608, "b": 0.9333, "a": 1.0}
        }),
    );
    let doc_id = created["doc_id"]
        .as_str()
        .expect("doc_id from new_document")
        .to_string();
    let layer = call_tool(
        &mut ws,
        &doc_id,
        "create_layer",
        &json!({"layer_id": "ink", "name": "水墨层"}),
    );
    assert_eq!(layer["ok"], true, "create_layer failed: {layer}");
    (ws, doc_id)
}

#[test]
fn v4_e2e_dip_ink_multi_stroke_reservoir_and_undo_last_rollback() {
    let (mut ws, doc_id) = setup_doc(512, 256);

    let dip = call_tool(
        &mut ws,
        &doc_id,
        "dip_ink",
        &json!({
            "brush_slot": "primary",
            "water_load": 0.80,
            "belly_ink": 0.30,
            "tip_ink": 0.95,
            "tip_color": "#0E0D0C",
            "belly_color": "#0E0D0C",
            "pigment_type": "pine_soot"
        }),
    );
    assert_eq!(dip["ok"], true, "dip_ink failed: {dip}");
    let init_tip = dip["reservoir_remaining"]["tip_ink"].as_f64().unwrap();
    assert!((init_tip - 0.95).abs() < 0.01);

    let mut tips = vec![init_tip];
    for i in 0..4 {
        let y = 40.0 + i as f64 * 48.0;
        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "ink",
                "brush": "maobi-langhao",
                "size": 24.0,
                "points": [
                    {"x": 40.0, "y": y, "pressure": 0.85, "tilt_x": 0.0, "tilt_y": 0.25},
                    {"x": 460.0, "y": y, "pressure": 0.80, "tilt_x": 0.0, "tilt_y": 0.25}
                ],
                "bristle_physics": true,
                "use_reservoir": true,
                "brush_slot": "primary",
                "paper_type": "xuan_raw",
                "wait_for_render": true
            }),
        );
        assert_eq!(res["ok"], true, "brush_stroke failed: {res}");
        let t = res["reservoir_remaining"]["tip_ink"].as_f64().unwrap();
        tips.push(t);
    }
    for w in tips.windows(2) {
        assert!(w[1] < w[0], "连续挥毫蓄墨应单调递减: {tips:?}");
    }

    // 撤销最后 2 笔（回到第 2 笔结束后的蓄墨状态）
    let undo = call_tool(&mut ws, &doc_id, "undo_last", &json!({"count": 2}));
    assert_eq!(undo["ok"], true, "undo_last failed: {undo}");

    // 再画第 3 笔，其耗墨后的 tip_ink 应与原第 3 笔一致（精确回滚，而非沿用第 4 笔余量！）
    let after_undo_stroke = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "ink",
            "brush": "maobi-langhao",
            "size": 24.0,
            "points": [
                {"x": 40.0, "y": 136.0, "pressure": 0.85, "tilt_x": 0.0, "tilt_y": 0.25},
                {"x": 460.0, "y": 136.0, "pressure": 0.80, "tilt_x": 0.0, "tilt_y": 0.25}
            ],
            "bristle_physics": true,
            "use_reservoir": true,
            "brush_slot": "primary",
            "paper_type": "xuan_raw",
            "wait_for_render": true
        }),
    );
    assert_eq!(
        after_undo_stroke["ok"], true,
        "stroke after undo failed: {after_undo_stroke}"
    );
    let tip_after_undo = after_undo_stroke["reservoir_remaining"]["tip_ink"]
        .as_f64()
        .unwrap();
    assert!(
        (tip_after_undo - tips[3]).abs() < 0.02,
        "undo_last 回滚后蓄墨状态必须精确还原: tip_after_undo={tip_after_undo:.4}, expected≈{:.4}, history={tips:?}",
        tips[3]
    );
}

#[test]
fn v4_e2e_apply_alum_and_medium_channel_resist_blocking() {
    let (mut ws, doc_id) = setup_doc(256, 256);

    // 1) 通过独立 apply_alum 工具涂布中心胶矾留白矩形
    let alum = call_tool(
        &mut ws,
        &doc_id,
        "apply_alum",
        &json!({
            "layer_id": "ink",
            "region": {"x": 100, "y": 90, "w": 56, "h": 76},
            "strength": 1.0,
            "paper_type": "xuan_raw"
        }),
    );
    assert_eq!(alum["ok"], true, "apply_alum failed: {alum}");

    // 2) 通过 brush_stroke(medium_channel="alum") 额外涂布一笔胶矾
    let alum2 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "ink",
            "brush": "maobi-jianhao",
            "bristle_physics": true,
            "size": 24.0,
            "points": [[60.0, 200.0], [180.0, 200.0]],
            "medium_channel": "alum",
            "alum_strength": 1.0
        }),
    );
    assert_eq!(alum2["ok"], true, "medium_channel alum failed: {alum2}");

    // 3) 用重矿物石青横扫整个画布（穿过胶矾区）
    let stroke = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "ink",
            "brush": "maobi-yanghao-wash",
            "size": 44.0,
            "color": "#2A5698",
            "points": [
                {"x": 30.0, "y": 128.0, "pressure": 0.9},
                {"x": 226.0, "y": 128.0, "pressure": 0.9}
            ],
            "bristle_physics": true,
            "pigment_type": "shi_qing",
            "paper_type": "xuan_raw",
            "wet_ink": {"water": 0.9, "evolve_steps": 8},
            "wait_for_render": true
        }),
    );
    assert_eq!(stroke["ok"], true, "mineral stroke failed: {stroke}");

    let (rw, rh, rgba) = ws
        .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 256.0, 256.0))
        .expect("render");
    assert_eq!((rw, rh), (256, 256));

    let lum_at = |x: usize, y: usize| -> f64 {
        let off = (y * 256 + x) * 4;
        0.299 * f64::from(rgba[off])
            + 0.587 * f64::from(rgba[off + 1])
            + 0.114 * f64::from(rgba[off + 2])
    };
    let center_lum = lum_at(128, 128);
    let left_lum = lum_at(64, 128);
    let right_lum = lum_at(192, 128);
    assert!(
        center_lum > 240.0,
        "胶矾保护区内部必须 100% 留白: center_lum={center_lum:.1}"
    );
    assert!(
        left_lum < 200.0 && right_lum < 200.0,
        "胶矾保护区两侧应正常着色: left_lum={left_lum:.1}, right_lum={right_lum:.1}"
    );
}

#[test]
fn v4_e2e_4k_canvas_rss_budget() {
    let (mut ws, doc_id) = setup_doc(3840, 2160);
    let res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "ink",
            "brush": "maobi-jianhao",
            "size": 30.0,
            "color": "#101010",
            "points": [
                {"x": 400.0, "y": 500.0, "pressure": 0.85},
                {"x": 900.0, "y": 580.0, "pressure": 0.75}
            ],
            "bristle_physics": true,
            "paper_type": "xuan_raw",
            "wait_for_render": false
        }),
    );
    assert_eq!(res["ok"], true, "4k stroke failed: {res}");
    let mem_bytes = res["v4_physics"]["estimated_memory_bytes"]
        .as_u64()
        .unwrap();
    assert!(
        mem_bytes < 48 * 1024 * 1024,
        "4K 单文档物理瓦片常驻内存必须 < 48MB，实测 {mem_bytes} bytes"
    );
}

#[test]
fn v4_2_e2e_analyze_ink_structure_and_new_brush_params() {
    let (mut ws, doc_id) = setup_doc(512, 512);
    // 1. 色墨同蘸 + 藏锋起笔 + 出锋收尖 + 仿古宣
    assert_eq!(
        call_tool(
            &mut ws,
            &doc_id,
            "dip_ink",
            &json!({
                "brush_slot": "shufa",
                "water_load": 0.65,
                "belly_ink": 0.45,
                "tip_ink": 0.96,
                "tip_color": "#0C0C0C",
                "belly_color": "#3A3A3A",
                "pigment_type": "pine_soot"
            }),
        )["ok"],
        true
    );
    let st1 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "ink",
            "brush": "maobi-shufa",
            "bristle_physics": true,
            "use_reservoir": true,
            "brush_slot": "shufa",
            "paper_type": "xuan_aged",
            "entry_style": "cang_feng",
            "exit_style": "chu_feng",
            "splay_boost": 0.25,
            "size": 34,
            "points": [[80, 200, 0.92], [240, 200, 0.88], [420, 200, 0.30]],
            "wait_for_render": true
        }),
    );
    assert_eq!(st1["ok"], true, "stroke 1 failed: {st1}");

    // 2. 撞水反冲
    let st2 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "ink",
            "brush": "maobi-yanghao-wash",
            "bristle_physics": true,
            "advection_mode": "zhuang_shui",
            "size": 24,
            "opacity": 0.0,
            "wet_ink": { "water": 0.92 },
            "points": [[220, 200, 0.85]],
            "wait_for_render": true
        }),
    );
    assert_eq!(st2["ok"], true, "zhuang_shui stroke failed: {st2}");

    // 3. 调用 ENH-6 analyze_ink_structure
    let analysis = call_tool(
        &mut ws,
        &doc_id,
        "analyze_ink_structure",
        &json!({ "doc_id": doc_id }),
    );
    assert_eq!(
        analysis["ok"], true,
        "analyze_ink_structure failed: {analysis}"
    );
    assert!(analysis["paper_base_color"]["hex"]
        .as_str()
        .unwrap()
        .starts_with('#'));
    assert!(analysis["primary_ink_color"]["hex"]
        .as_str()
        .unwrap()
        .starts_with('#'));
    assert!(
        analysis["five_ink_tones"]["jiao_mo"]["pct"]
            .as_f64()
            .unwrap()
            >= 0.0
    );
    assert!(analysis["orientation_field"]["recommended_brush"]
        .as_str()
        .is_some());
    assert!(
        yanshi_ink_physics::rhythm::human_rhythm_extra_frames("dip_ink", &json!({}), 30) >= 10,
        "dip_ink 人类节奏停顿应约 0.45s (>= 10 帧 @ 30fps)"
    );
}

#[test]
fn evaluate_stroke_candidates_incremental_parity_and_speed() {
    let (mut ws, doc_id) = setup_doc(1024, 1024);
    // 生成一张 1024x1024 参考图（宣纸底 + 一笔标准目标横画）
    let mut world = yanshi_ink_physics::InkPhysicsWorld::new(77, 1024, 1024);
    world.ensure_layer(
        "ref",
        yanshi_ink_physics::xuan_substrate::XuanPaperKind::XuanRaw,
    );
    let target_pts = vec![
        yanshi_ink_physics::bristle3d::StrokeSamplePoint {
            x: 400.0,
            y: 500.0,
            pressure: 0.82,
            ..Default::default()
        },
        yanshi_ink_physics::bristle3d::StrokeSamplePoint {
            x: 520.0,
            y: 500.0,
            pressure: 0.78,
            ..Default::default()
        },
        yanshi_ink_physics::bristle3d::StrokeSamplePoint {
            x: 640.0,
            y: 500.0,
            pressure: 0.72,
            ..Default::default()
        },
    ];
    world.apply_stroke(&yanshi_ink_physics::InkStrokeRequest {
        layer_id: "ref",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 22.0,
        points: &target_pts,
        use_reservoir: false,
        fallback_tip_rgb: [18, 16, 14],
        fallback_belly_rgb: [18, 16, 14],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.65,
        fallback_water: 0.55,
        pigment_type: "pine_soot",
        paper_kind: yanshi_ink_physics::xuan_substrate::XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        ..Default::default()
    });
    let base = yanshi_ink_physics::xuan_substrate::generate_xuan_paper_rgba(
        1024,
        1024,
        yanshi_ink_physics::xuan_substrate::XuanPaperKind::XuanRaw,
        77,
        0.35,
    );
    let mut ref_rgba = base.clone();
    world.layer("ref").unwrap().composite_rect_over_base(
        yanshi_ink_physics::tile_field::PixelRect {
            x0: 0,
            y0: 0,
            x1: 1024,
            y1: 1024,
        },
        1024,
        1024,
        &base,
        &mut ref_rgba,
    );
    let ref_path = std::env::temp_dir().join(format!("yanshi_eval_ref_{}.jpg", std::process::id()));
    let _cleanup_ref_path = TempCleanup(ref_path.clone());
    let rgb: Vec<u8> = ref_rgba
        .chunks_exact(4)
        .flat_map(|c| [c[0], c[1], c[2]])
        .collect();
    let img = image::RgbImage::from_raw(1024, 1024, rgb).unwrap();
    img.save(&ref_path).unwrap();

    // 构造 16 个候选笔触（其中索引 7 精确命中目标横画，其余偏位或偏细）
    let mut cands = Vec::new();
    for i in 0..48usize {
        let dy = (i as f64 - 7.0) * 14.0;
        cands.push(json!({
            "brush": "maobi-jianhao",
            "size": 22.0,
            "opacity": 0.90,
            "points": [
                [400.0, 500.0 + dy, 0.82],
                [520.0, 500.0 + dy, 0.78],
                [640.0, 500.0 + dy, 0.72]
            ]
        }));
    }
    let t0 = std::time::Instant::now();
    let res = call_tool(
        &mut ws,
        &doc_id,
        "evaluate_stroke_candidates",
        &json!({
            "reference_image_path": ref_path.to_str().unwrap(),
            "candidates": cands,
            "paper_type": "xuan_raw"
        }),
    );
    let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(res["ok"], true, "evaluate_stroke_candidates failed: {res}");
    let _ = std::fs::remove_file(&ref_path);
    // 同步验证 PNG 参考图解码路径正常（此前 image 仅启用 jpeg 特性会导致 PNG 报错）
    let png_path = std::env::temp_dir().join(format!("yanshi_eval_ref_{}.png", std::process::id()));
    let _cleanup_png_path = TempCleanup(png_path.clone());
    let png_bytes = yanshi_render::png::encode_png(1024, 1024, &ref_rgba).unwrap();
    std::fs::write(&png_path, &png_bytes).unwrap();
    let res_png = call_tool(
        &mut ws,
        &doc_id,
        "evaluate_stroke_candidates",
        &json!({
            "reference_image_path": png_path.to_str().unwrap(),
            "candidates": [cands[7].clone(), cands[0].clone()],
            "paper_type": "xuan_raw"
        }),
    );
    let _ = std::fs::remove_file(&png_path);
    assert_eq!(
        res_png["ok"], true,
        "PNG evaluate_stroke_candidates failed: {res_png}"
    );
    assert_eq!(res_png["best_index"].as_u64(), Some(0));

    assert_eq!(
        res["best_index"].as_u64(),
        Some(7),
        "expected candidate 7 to win: {res}"
    );
    eprintln!(
        "[BENCH] evaluate_stroke_candidates (1024x1024, 16 cands): total={:.2}ms | tool_elapsed={:.2}ms | base_loss={} | best_score={}",
        dt_ms,
        res["elapsed_ms"].as_f64().unwrap_or(0.0),
        res["base_loss"],
        res["best_score"]
    );
}

#[test]
fn test_engine_gaps_p0_to_p2_end_to_end() {
    let (mut ws, doc_id) = setup_doc(512, 512);
    let layer_id = "ink";

    // Gap 2: wet_ink.water_dilutes alias + ink_tone="jiao" + effective_ink_density receipt
    let jiao_res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": layer_id,
            "brush": "maobi-jianhao",
            "bristle_physics": true,
            "size": 24.0,
            "ink_tone": "jiao",
            "wet_ink": { "ink_load": {"water": 0.45}, "water_dilutes": false, "evolve_steps": 2 },
            "points": [
                [80.0, 120.0, 0.88],
                [260.0, 120.0, 0.85]
            ]
        }),
    );
    assert_eq!(jiao_res["ok"], true, "jiao stroke failed: {jiao_res}");
    let jiao_eff = jiao_res["v4_physics"]["effective_ink_density"]
        .as_f64()
        .unwrap_or(0.0);
    assert!(
        jiao_eff >= 0.85,
        "jiao ink with water_dilutes=false should report high effective_ink_density >= 0.85, got {jiao_eff}: {jiao_res}"
    );

    // Gap 3: maobi-yanghao-wash high opacity dark ink reaches deep saturated wet ink
    let wash_res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": layer_id,
            "brush": "maobi-yanghao-wash",
            "bristle_physics": true,
            "size": 52.0,
            "color": "#181614",
            "opacity": 0.92,
            "blend_mode": "ink_wet_merge",
            "points": [
                [80.0, 260.0, 0.85],
                [320.0, 260.0, 0.85]
            ]
        }),
    );
    assert_eq!(wash_res["ok"], true, "yanghao wash failed: {wash_res}");
    let wash_eff = wash_res["v4_physics"]["effective_ink_density"]
        .as_f64()
        .unwrap_or(0.0);
    assert!(
        wash_eff >= 0.72,
        "maobi-yanghao-wash opacity=0.92 should reach deep effective_ink_density >= 0.72, got {wash_eff}: {wash_res}"
    );

    // Gap 1 & 5: pomo_diffusion_radius_px / pomo_feather_softness + split_onset_t / split_cluster_variance wired
    let pomo_res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": layer_id,
            "brush": "maobi-jianhao",
            "size": 18.0,
            "color": "#141210",
            "opacity": 0.95,
            "po_mo": "nong_po_dan",
            "wet_ink": {
                "water": 0.68,
                "pomo_diffusion_radius_px": 12.0,
                "pomo_feather_softness": 0.80,
                "evolve_steps": 6
            },
            "split_onset_t": 0.45,
            "split_cluster_variance": 0.70,
            "points": [
                [140.0, 260.0, 0.80],
                [240.0, 260.0, 0.70]
            ]
        }),
    );
    assert_eq!(
        pomo_res["ok"], true,
        "pomo + split stroke failed: {pomo_res}"
    );

    // Gap 6a: plan_xieyi_strokes Qi Baishi 29-stroke shrimp (parameterized) + Xu Beihong horse
    let shrimp = call_tool(
        &mut ws,
        &doc_id,
        "plan_xieyi_strokes",
        &json!({
            "subject": "shrimp",
            "layer_id": layer_id,
            "bbox": [60.0, 80.0, 360.0, 340.0],
            "head_pos": [210.0, 150.0],
            "spine_curve": 0.35,
            "ink_tone_tier": "nong",
            "seed": 777
        }),
    );
    assert_eq!(shrimp["ok"], true, "shrimp plan failed: {shrimp}");
    assert_eq!(shrimp["subject"], "shrimp");
    assert_eq!(
        shrimp["total_strokes"].as_u64(),
        Some(29),
        "Qi Baishi shrimp blueprint should have exact 29 strokes: {shrimp}"
    );

    // Gap 8 & Appendix B: wet_ink + bristle_split + bristle_split_channel_depth end-to-end wiring
    let split_res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": layer_id,
            "brush": "maobi-jianhao",
            "size": 64.0,
            "color": "#141210",
            "opacity": 0.94,
            "bristle_split": 0.82,
            "dry_brush": 0.40,
            "split_onset_t": 0.28,
            "split_cluster_variance": 0.80,
            "bristle_split_channel_depth": 0.90,
            "wet_ink": { "enabled": true, "water": 0.56, "evolve_steps": 5 },
            "points": [
                [40.0, 360.0, 0.92],
                [200.0, 366.0, 0.78],
                [420.0, 372.0, 0.62]
            ]
        }),
    );
    assert_eq!(
        split_res["ok"], true,
        "wet_ink + bristle_split_channel_depth stroke failed: {split_res}"
    );
    assert!(
        split_res["v4_physics"]["ink_coverage_px"]
            .as_u64()
            .unwrap_or(0)
            > 0,
        "bristle_split_channel_depth should execute on V4 physics: {split_res}"
    );

    let horse = call_tool(
        &mut ws,
        &doc_id,
        "plan_xieyi_strokes",
        &json!({
            "subject": "horse",
            "layer_id": layer_id,
            "bbox": [60.0, 80.0, 400.0, 340.0],
            "spine_curve": 0.25,
            "seed": 888
        }),
    );
    assert_eq!(horse["ok"], true, "horse plan failed: {horse}");
    assert_eq!(horse["subject"], "horse");
    assert!(
        horse["total_strokes"].as_u64().unwrap_or(0) >= 16,
        "Xu Beihong horse blueprint should have >= 16 anatomical strokes: {horse}"
    );

    // Gap 6b: evaluate_stroke_candidates anti-fragment-patch constraint + base_strokes refinement
    let ref_path = std::env::temp_dir().join(format!("yanshi_gap6_ref_{}.png", std::process::id()));
    let _cleanup_ref_path = TempCleanup(ref_path.clone());
    let mut ref_rgba = vec![244u8; 256 * 256 * 4];
    for y in 118..138usize {
        for x in 48..208usize {
            let o = (y * 256 + x) * 4;
            ref_rgba[o] = 28;
            ref_rgba[o + 1] = 26;
            ref_rgba[o + 2] = 24;
            ref_rgba[o + 3] = 255;
        }
    }
    let png_bytes = yanshi_render::png::encode_png(256, 256, &ref_rgba).unwrap();
    std::fs::write(&ref_path, &png_bytes).unwrap();

    let eval_res = call_tool(
        &mut ws,
        &doc_id,
        "evaluate_stroke_candidates",
        &json!({
            "reference_image_path": ref_path.to_str().unwrap(),
            "reject_fragment_patches": true,
            "min_stroke_length_px": 40.0,
            "base_strokes": [{
                "brush": "maobi-jianhao",
                "size": 18.0,
                "opacity": 0.50,
                "points": [[48.0, 128.0, 0.75], [120.0, 128.0, 0.75]]
            }],
            "candidates": [
                {
                    "brush": "maobi-jianhao",
                    "size": 20.0,
                    "opacity": 0.90,
                    "points": [[120.0, 128.0, 0.85], [134.0, 128.0, 0.85]]
                },
                {
                    "brush": "maobi-jianhao",
                    "size": 20.0,
                    "opacity": 0.90,
                    "points": [[116.0, 128.0, 0.85], [206.0, 128.0, 0.85]]
                }
            ]
        }),
    );
    let _ = std::fs::remove_file(&ref_path);
    assert_eq!(eval_res["ok"], true, "eval_res failed: {eval_res}");
    assert_eq!(eval_res["base_stroke_count"].as_u64(), Some(1));
    assert_eq!(eval_res["rejected_count"].as_u64(), Some(1));
    assert_eq!(eval_res["scores"][0]["rejected"], true);
    assert_eq!(eval_res["scores"][0]["reject_reason"], "fragment_patch");
    assert_eq!(eval_res["scores"][1]["rejected"], false);
    assert_eq!(
        eval_res["best_index"].as_u64(),
        Some(1),
        "long structural stroke must beat rejected fragment patch: {eval_res}"
    );
}

#[test]
fn regression_engine_e1_to_e4_large_brush_density_wet_width_split_and_grain() {
    let setup_layer = |layer_id: &str| -> (Workspace, String) {
        let (mut ws, doc_id) = setup_doc(320, 320);
        let layer = call_tool(
            &mut ws,
            &doc_id,
            "create_layer",
            &json!({"layer_id": layer_id, "name": layer_id}),
        );
        assert_eq!(
            layer["ok"], true,
            "create_layer({layer_id}) failed: {layer}"
        );
        (ws, doc_id)
    };
    let render320 = |ws: &mut Workspace, doc_id: &str| -> Vec<u8> {
        let (rw, rh, rgba) = ws
            .render_region_raw(doc_id, Bbox::new(0.0, 0.0, 320.0, 320.0))
            .expect("render");
        assert_eq!((rw, rh), (320, 320));
        rgba
    };

    // E1: size=90, ink_multiply, ink_tone="jiao", ink_floor_luma=0.0 single-stroke center RGB <= [42, 40, 38]
    {
        let (mut ws, doc_id) = setup_layer("e1_jiao90");
        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "e1_jiao90",
                "brush": "maobi-jianhao",
                "size": 90.0,
                "opacity": 0.96,
                "ink_tone": "jiao",
                "blend_mode": "ink_multiply",
                "ink_floor_luma": 0.0,
                "wet_ink": false,
                "bristle_physics": true,
                "wait_for_render": true,
                "points": [
                    {"x": 60.0, "y": 160.0, "pressure": 0.85},
                    {"x": 160.0, "y": 160.0, "pressure": 0.90},
                    {"x": 260.0, "y": 160.0, "pressure": 0.85}
                ]
            }),
        );
        assert_eq!(res["ok"], true, "E1 brush_stroke failed: {res}");
        let rgba = render320(&mut ws, &doc_id);
        let mut r_sum = 0.0f64;
        let mut g_sum = 0.0f64;
        let mut b_sum = 0.0f64;
        let mut n = 0usize;
        for y in 154..=166usize {
            for x in 140..=180usize {
                let o = (y * 320 + x) * 4;
                r_sum += f64::from(rgba[o]);
                g_sum += f64::from(rgba[o + 1]);
                b_sum += f64::from(rgba[o + 2]);
                n += 1;
            }
        }
        let r_avg = r_sum / n as f64;
        let g_avg = g_sum / n as f64;
        let b_avg = b_sum / n as f64;
        println!("[E1] size=90 jiao ink_multiply center RGB=[{r_avg:.1}, {g_avg:.1}, {b_avg:.1}]");
        assert!(
            r_avg <= 42.0 && g_avg <= 40.0 && b_avg <= 38.0,
            "E1 failed: size=90 jiao ink_multiply center RGB=[{r_avg:.1}, {g_avg:.1}, {b_avg:.1}] exceeds [42,40,38]"
        );
    }
    // E1b: exact user repro WITHOUT bristle_physics: true on xuan_raw_fiber (ink_tone="jiao", ink_floor_luma=0.0, color="#0C0C0C", dry & wet)
    for (tag, wet_val) in [
        ("dry", json!(false)),
        ("wet", json!({"enabled": true, "water": 0.45})),
    ] {
        let lid = format!("e1b_jiao90_{tag}");
        let (mut ws, doc_id) = setup_doc(320, 320);
        let cl = call_tool(
            &mut ws,
            &doc_id,
            "create_layer",
            &json!({
                "layer_id": lid, "name": lid, "paper_substrate": "xuan_raw_fiber", "patina_strength": 0.0
            }),
        );
        assert_eq!(cl["ok"], true, "E1b create_layer failed: {cl}");
        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": lid,
                "brush": "maobi-jianhao",
                "size": 90.0,
                "color": "#0C0C0C",
                "opacity": 0.98,
                "paper_bite": 0.02,
                "dry_brush": 0.0,
                "ink_tone": "jiao",
                "blend_mode": "ink_multiply",
                "ink_floor_luma": 0.0,
                "wet_ink": wet_val,
                "wait_for_render": true,
                "points": [
                    {"x": 60.0, "y": 160.0, "pressure": 0.85},
                    {"x": 160.0, "y": 160.0, "pressure": 0.85},
                    {"x": 260.0, "y": 160.0, "pressure": 0.85}
                ]
            }),
        );
        assert_eq!(res["ok"], true, "E1b({tag}) brush_stroke failed: {res}");
        assert!(
            res.get("v4_physics").is_some(),
            "E1b({tag}) must auto-route to V4 physics"
        );
        let rgba = render320(&mut ws, &doc_id);
        let (mut rs, mut gs, mut bs, mut n) = (0.0, 0.0, 0.0, 0usize);
        for y in 154..=166usize {
            for x in 140..=180usize {
                let o = (y * 320 + x) * 4;
                rs += f64::from(rgba[o]);
                gs += f64::from(rgba[o + 1]);
                bs += f64::from(rgba[o + 2]);
                n += 1;
            }
        }
        let (ra, ga, ba) = (rs / n as f64, gs / n as f64, bs / n as f64);
        println!("[E1b-{tag}] no-bristle_physics size=90 jiao ink_multiply center RGB=[{ra:.1}, {ga:.1}, {ba:.1}]");
        assert!(
            ra <= 35.0 && ga <= 35.0 && ba <= 35.0,
            "E1b({tag}) failed: RGB=[{ra:.1}, {ga:.1}, {ba:.1}]"
        );
    }

    // E2: maobi-yanghao-wash retains close visual belly width under wet_ink=false vs wet_ink=true
    {
        let measure_width = |wet: bool, layer_id: &str| -> f64 {
            let (mut ws, doc_id) = setup_layer(layer_id);
            let res = call_tool(
                &mut ws,
                &doc_id,
                "brush_stroke",
                &json!({
                    "layer_id": layer_id,
                    "brush": "maobi-yanghao-wash",
                    "size": 90.0,
                    "opacity": 0.72,
                    "ink_tone": "zhong",
                    "wet_ink": wet,
                    "bristle_physics": true,
                    "wait_for_render": true,
                    "points": [
                        {"x": 60.0, "y": 160.0, "pressure": 0.85},
                        {"x": 160.0, "y": 160.0, "pressure": 0.85},
                        {"x": 260.0, "y": 160.0, "pressure": 0.85}
                    ]
                }),
            );
            assert_eq!(res["ok"], true, "E2 brush_stroke(wet={wet}) failed: {res}");
            let rgba = render320(&mut ws, &doc_id);
            let mut sum_w = 0.0f64;
            let mut cnt = 0usize;
            for x in 120..=200usize {
                let mut ymin = 320usize;
                let mut ymax = 0usize;
                for y in 40..280usize {
                    let o = (y * 320 + x) * 4;
                    let luma =
                        (u32::from(rgba[o]) + u32::from(rgba[o + 1]) + u32::from(rgba[o + 2])) / 3;
                    if luma < 228 {
                        ymin = ymin.min(y);
                        ymax = ymax.max(y);
                    }
                }
                if ymax > ymin {
                    sum_w += (ymax - ymin) as f64;
                    cnt += 1;
                }
            }
            sum_w / cnt.max(1) as f64
        };
        let w_wet = measure_width(true, "e2_wet_true");
        let w_dry = measure_width(false, "e2_wet_false");
        let ratio = w_dry / w_wet.max(1.0);
        println!("[E2] maobi-yanghao-wash width: wet_true={w_wet:.1}px, wet_false={w_dry:.1}px, ratio={ratio:.3}");
        assert!(
            ratio >= 0.72,
            "E2 failed: wet_ink=false shrank belly width too much: wet={w_wet:.1}px vs dry={w_dry:.1}px (ratio={ratio:.3})"
        );
    }

    // E3: Wide curved maobi-yanghao-wash with bristle_split_channel_depth=0.48 has smooth curve inner side & progressive split
    {
        let (mut ws, doc_id) = setup_layer("e3_split_arc");
        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "e3_split_arc",
                "brush": "maobi-yanghao-wash",
                "size": 76.0,
                "opacity": 0.88,
                "ink_tone": "nong",
                "wet_ink": {"water": 0.45},
                "bristle_split_channel_depth": 0.48,
                "split_transition_width": 0.45,
                "split_fan_spread": 0.50,
                "bristle_physics": true,
                "wait_for_render": true,
                "points": [
                    {"x": 60.0, "y": 230.0, "pressure": 0.85},
                    {"x": 110.0, "y": 140.0, "pressure": 0.88},
                    {"x": 180.0, "y": 95.0, "pressure": 0.82},
                    {"x": 260.0, "y": 130.0, "pressure": 0.65}
                ]
            }),
        );
        assert_eq!(res["ok"], true, "E3 brush_stroke failed: {res}");
        let rgba = render320(&mut ws, &doc_id);
        let mut dark_px = 0usize;
        for chunk in rgba.chunks_exact(4) {
            let l = (u32::from(chunk[0]) + u32::from(chunk[1]) + u32::from(chunk[2])) / 3;
            if l < 210 {
                dark_px += 1;
            }
        }
        println!("[E3] curved split stroke dark_px={dark_px}");
        assert!(
            dark_px > 4000,
            "E3 stroke must render continuous body, got dark_px={dark_px}"
        );
    }

    // E4: Low-water double overlap (water=0.42, wet_overlap_ceiling=0.98, ink_floor_luma=0.0, paper_bite=0.05) smooth wet belly center
    {
        let (mut ws, doc_id) = setup_layer("e4_jimo_grain");
        for pass in 0..2 {
            let res = call_tool(
                &mut ws,
                &doc_id,
                "brush_stroke",
                &json!({
                    "layer_id": "e4_jimo_grain",
                    "brush": "maobi-yanghao-wash",
                    "size": 84.0,
                    "opacity": 0.68,
                    "ink_tone": "zhong",
                    "blend_mode": "ink_multiply",
                    "wet_ink": {"water": 0.42},
                    "wet_overlap_ceiling": 0.98,
                    "ink_floor_luma": 0.0,
                    "paper_bite": 0.05,
                    "bristle_physics": true,
                    "wait_for_render": true,
                    "points": [
                        {"x": 60.0, "y": 160.0 + pass as f64 * 4.0, "pressure": 0.85},
                        {"x": 160.0, "y": 160.0 + pass as f64 * 4.0, "pressure": 0.85},
                        {"x": 260.0, "y": 160.0 + pass as f64 * 4.0, "pressure": 0.85}
                    ]
                }),
            );
            assert_eq!(res["ok"], true, "E4 pass {pass} failed: {res}");
        }
        let rgba = render320(&mut ws, &doc_id);
        let mut vals = Vec::new();
        for y in 150..=172usize {
            for x in 110..=210usize {
                let o = (y * 320 + x) * 4;
                let l =
                    (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
                vals.push(l);
            }
        }
        let mean = vals.iter().sum::<f64>() / vals.len() as f64;
        let std_dev =
            (vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / vals.len() as f64).sqrt();
        println!("[E4] water=0.42 double-overlap center mean={mean:.1}, std_dev={std_dev:.2}");
        assert!(
            mean < 190.0 && std_dev <= 6.5,
            "E4 failed: expected dark smooth wet belly center, got mean={mean:.1}, std_dev={std_dev:.2}"
        );
    }
}

#[test]
fn regression_large_multi_stroke_zero_64px_grid_seam() {
    let (mut ws, doc_id) = setup_doc(320, 320);
    // 复现 P0-1：大面积叠加 16 笔宽湿墨 + 浓墨（跨越 x=128/192、y=128/192 多个 64px 瓦片边界）
    for i in 0..16usize {
        let is_wet = i < 32;
        let y_base = 80.0 + (i % 5) as f64 * 36.0;
        let x_off = (i % 3) as f64 * 12.0;
        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "ink",
                "brush": if is_wet { "maobi-yanghao-wash" } else { "maobi-jianhao" },
                "size": 88.0,
                "ink_tone": if is_wet { "zhong" } else { "nong" },
                "color": if is_wet { "#3A3835" } else { "#1F1D1B" },
                "opacity": if is_wet { 0.56 } else { 0.82 },
                "blend_mode": if is_wet { "ink_wet_merge" } else { "ink_multiply" },
                "wet_ink": is_wet,
                "ink_floor_luma": 0.04,
                "dry_brush": 0.0,
                "backrun_rim_strength": if is_wet { 0.38 } else { 0.0 },
                "backrun_rim_width_px": 1.5,
                "paper_bite": if is_wet { 0.06 } else { 0.22 },
                "wait_for_render": true,
                "points": [
                    {"x": 50.0 + x_off, "y": y_base, "pressure": 0.9},
                    {"x": 160.0 + x_off, "y": y_base + 8.0, "pressure": 0.95},
                    {"x": 265.0 + x_off, "y": y_base - 4.0, "pressure": 0.88}
                ]
            }),
        );
        assert_eq!(res["ok"], true, "stroke {i} failed: {res}");
    }
    let (_rw, _rh, rgba) = ws
        .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 320.0, 320.0))
        .expect("render");
    let col_luma = |x: usize| -> f64 {
        let mut s = 0.0;
        let mut c = 0usize;
        for y in 96..224usize {
            let o = (y * 320 + x) * 4;
            s += (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
            c += 1;
        }
        s / c as f64
    };
    let row_luma = |y: usize| -> f64 {
        let mut s = 0.0;
        let mut c = 0usize;
        for x in 96..224usize {
            let o = (y * 320 + x) * 4;
            s += (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
            c += 1;
        }
        s / c as f64
    };
    let cols: Vec<(usize, f64)> = (124..=132).map(|x| (x, col_luma(x))).collect();
    let rows: Vec<(usize, f64)> = (124..=132).map(|y| (y, row_luma(y))).collect();
    let cols192: Vec<(usize, f64)> = (188..=196).map(|x| (x, col_luma(x))).collect();
    let rows192: Vec<(usize, f64)> = (188..=196).map(|y| (y, row_luma(y))).collect();
    println!("[SEAM x=128] {:?}", cols);
    println!("[SEAM y=128] {:?}", rows);
    println!("[SEAM x=192] {:?}", cols192);
    println!("[SEAM y=192] {:?}", rows192);
    let bg_x = (col_luma(124) + col_luma(132)) * 0.5;
    let max_seam_x = (126..=130)
        .map(|x| (col_luma(x) - bg_x).abs())
        .fold(0.0f64, f64::max);
    let bg_y = (row_luma(124) + row_luma(132)) * 0.5;
    let max_seam_y = (126..=130)
        .map(|y| (row_luma(y) - bg_y).abs())
        .fold(0.0f64, f64::max);
    println!("[SEAM delta] max_seam_x={max_seam_x:.2}, max_seam_y={max_seam_y:.2}");
    assert!(
        max_seam_x < 4.5 && max_seam_y < 4.5,
        "64px tile boundary seam detected! max_seam_x={max_seam_x:.2}, max_seam_y={max_seam_y:.2}"
    );
}

#[test]
fn regression_jianhao_dark_ink_parity_and_mist_fade_gradient_e2e() {
    // Issue 4: maobi-jianhao & maobi-langhao without ink_tone must reach deep black
    // matching maobi-yanghao-wash, not light gray RGB [166.7, 159.3, 150.6].
    for brush in ["maobi-jianhao", "maobi-langhao", "maobi-yanghao-wash"] {
        let (mut ws, doc_id) = setup_doc(240, 160);
        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "ink",
                "brush": brush,
                "size": 46.0,
                "color": "#0E0D0C",
                "opacity": 0.96,
                "blend_mode": "ink_multiply",
                "ink_floor_luma": 0.0,
                "wait_for_render": true,
                "points": [
                    {"x": 40.0, "y": 80.0, "pressure": 0.92},
                    {"x": 200.0, "y": 80.0, "pressure": 0.92}
                ]
            }),
        );
        assert_eq!(res["ok"], true, "{brush} stroke failed: {res}");
        let (_rw, _rh, rgba) = ws
            .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 240.0, 160.0))
            .expect("render");
        let mut s = 0.0f64;
        let mut c = 0usize;
        for y in 74..=86usize {
            for x in 80..=160usize {
                let o = (y * 240 + x) * 4;
                s += (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
                c += 1;
            }
        }
        let mean = s / c as f64;
        println!("[Issue4] {brush} (no ink_tone) center mean luma = {mean:.1}");
        assert!(
            mean < 45.0,
            "Issue 4 regression: {brush} without ink_tone degraded to light gray (mean={mean:.1})"
        );
    }

    // Issue 1 + Issue 2 E2E: longitudinal_ink_gradient=0.78 + exit_style=mist_fade + edge_soft=0.90
    let (mut ws, doc_id) = setup_doc(340, 180);
    let res = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "ink",
            "brush": "maobi-yanghao-wash",
            "size": 58.0,
            "ink_tone": "jiao",
            "color": "#0C0C0C",
            "opacity": 0.94,
            "blend_mode": "ink_multiply",
            "longitudinal_ink_gradient": 0.78,
            "exit_style": "mist_fade",
            "edge_soft": 0.90,
            "pomo_diffusion_radius_px": 6.5,
            "paper_bite": 0.18,
            "ink_floor_luma": 0.0,
            "wait_for_render": true,
            "points": [
                {"x": 40.0, "y": 90.0, "pressure": 0.92},
                {"x": 170.0, "y": 90.0, "pressure": 0.92},
                {"x": 300.0, "y": 90.0, "pressure": 0.88}
            ]
        }),
    );
    assert_eq!(res["ok"], true, "mist_fade gradient stroke failed: {res}");
    let (_rw, _rh, rgba) = ws
        .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 340.0, 180.0))
        .expect("render");
    let mut profile = Vec::new();
    for x in (64..=272).step_by(12) {
        let mut s = 0.0f64;
        let mut c = 0usize;
        for y in 84..=96usize {
            let o = (y * 340 + x) * 4;
            s += (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
            c += 1;
        }
        profile.push(s / c as f64);
    }
    let max_step = profile
        .windows(2)
        .map(|w2| (w2[1] - w2[0]).abs())
        .fold(0.0f64, f64::max);
    println!(
        "[Issue1+2 E2E] start={:.1}, end={:.1}, max_step={:.1}",
        profile[0],
        profile[profile.len() - 1],
        max_step
    );
    let monotonic = profile.windows(2).all(|w2| w2[1] + 2.5 >= w2[0]);
    assert!(
        profile[0] < 55.0
            && *profile.last().unwrap() > profile[0] + 100.0
            && monotonic
            && max_step < 36.0,
        "Issue 1+2 E2E failed: profile={profile:?}, max_step={max_step:.1}, monotonic={monotonic}"
    );
}

#[test]
fn module4_all_maobi_brushes_dark_ink_contract_and_fit_delta_e2e() {
    // 统一笔刷契约：所有 maobi-* 在相同深色/高不透明/ink_multiply/ink_floor_luma=0 下严禁静默退化浅灰
    let brushes = [
        "maobi-jianhao",
        "maobi-langhao",
        "maobi-yanghao",
        "maobi-yanghao-wash",
        "maobi-shufa",
        "maobi-baiyun-wash",
        "maobi-kubi",
        "maobi-gouxian",
    ];
    for brush in brushes {
        let (mut ws, doc_id) = setup_doc(220, 140);
        let res = call_tool(
            &mut ws,
            &doc_id,
            "brush_stroke",
            &json!({
                "layer_id": "ink",
                "brush": brush,
                "size": 36.0,
                "color": "#0E0D0C",
                "opacity": 0.96,
                "blend_mode": "ink_multiply",
                "ink_floor_luma": 0.0,
                "wait_for_render": true,
                "points": [
                    {"x": 36.0, "y": 70.0, "pressure": 0.92},
                    {"x": 184.0, "y": 70.0, "pressure": 0.92}
                ]
            }),
        );
        assert_eq!(res["ok"], true, "contract stroke failed for {brush}: {res}");
        let (_rw, _rh, rgba) = ws
            .render_region_raw(&doc_id, Bbox::new(0.0, 0.0, 220.0, 140.0))
            .expect("render");
        let mut min_luma = 255.0f64;
        for y in 66..=74usize {
            for x in 70..=150usize {
                let o = (y * 220 + x) * 4;
                let l =
                    (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
                if l < min_luma {
                    min_luma = l;
                }
            }
        }
        println!("[Contract] {brush:20} core min_luma = {min_luma:.1}");
        assert!(
            min_luma < 45.0,
            "Brush contract violated for {brush}: degraded to light gray (min_luma={min_luma:.1})"
        );
    }

    // E2E: 通过 MCP 工具调用 fit_delta_strokes 验证两帧增量反演与通用笔触 IR 输出
    let dir = std::env::temp_dir().join(format!("yanshi_fit_delta_e2e_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let prev_path = dir.join("prev.png");
    let target_path = dir.join("target.png");

    let (mut ws, doc_id) = setup_doc(240, 180);
    let r1 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "ink",
            "brush": "maobi-jianhao",
            "size": 24.0,
            "ink_tone": "nong",
            "color": "#141312",
            "opacity": 0.92,
            "blend_mode": "ink_multiply",
            "ink_floor_luma": 0.0,
            "wait_for_render": true,
            "points": [
                {"x": 36.0, "y": 50.0, "pressure": 0.90},
                {"x": 204.0, "y": 50.0, "pressure": 0.90}
            ]
        }),
    );
    assert_eq!(r1["ok"], true);
    let exp1 = call_tool(
        &mut ws,
        &doc_id,
        "export_png",
        &json!({ "path": prev_path.to_string_lossy() }),
    );
    assert_eq!(exp1["ok"], true, "export prev png failed: {exp1}");

    let r2 = call_tool(
        &mut ws,
        &doc_id,
        "brush_stroke",
        &json!({
            "layer_id": "ink",
            "brush": "maobi-yanghao-wash",
            "size": 34.0,
            "ink_tone": "jiao",
            "color": "#101010",
            "opacity": 0.94,
            "blend_mode": "ink_multiply",
            "longitudinal_ink_gradient": 0.72,
            "exit_style": "mist_fade",
            "ink_floor_luma": 0.0,
            "wait_for_render": true,
            "points": [
                {"x": 42.0, "y": 115.0, "pressure": 0.92},
                {"x": 122.0, "y": 135.0, "pressure": 0.88},
                {"x": 202.0, "y": 118.0, "pressure": 0.85}
            ]
        }),
    );
    assert_eq!(r2["ok"], true);
    let exp2 = call_tool(
        &mut ws,
        &doc_id,
        "export_png",
        &json!({ "path": target_path.to_string_lossy() }),
    );
    assert_eq!(exp2["ok"], true, "export target png failed: {exp2}");

    let delta_res = call_tool(
        &mut ws,
        &doc_id,
        "fit_delta_strokes",
        &json!({
            "prev_image": prev_path.to_string_lossy(),
            "target_image": target_path.to_string_lossy(),
            "layer_id": "ink",
            "stroke_budget": 3
        }),
    );
    assert_eq!(
        delta_res["ok"], true,
        "fit_delta_strokes failed: {delta_res}"
    );
    assert_eq!(
        delta_res["stroke_count"], 1,
        "expected 1 delta stroke: {delta_res}"
    );
    let st0 = &delta_res["strokes"][0];
    assert_eq!(st0["luma_curve"].as_array().unwrap().len(), 12);
    assert_eq!(st0["ink_curve"].as_array().unwrap().len(), 12);
    // P1-1: 验证顶层返回完整可逆配准矩阵与 pivot_xy
    assert_eq!(delta_res["output_in_prev_frame"], true);
    assert_eq!(delta_res["pivot_xy"].as_array().unwrap().len(), 2);
    assert_eq!(
        delta_res["prev_to_target_matrix"].as_array().unwrap().len(),
        6
    );
    assert_eq!(
        delta_res["target_to_prev_matrix"].as_array().unwrap().len(),
        6
    );

    // P0-1: 零改参直接投喂 brush_stroke 回放（不 pop 任何字段，验证输出即回放契约）
    assert!(
        st0["params"].get("is_chromatic").is_none(),
        "fit_delta_strokes params must not contain unknown key is_chromatic"
    );
    let replay_res = call_tool(&mut ws, &doc_id, "brush_stroke", &st0["params"]);
    assert_eq!(
        replay_res["ok"], true,
        "P0-1: feeding fit_delta_strokes params directly to brush_stroke failed: {replay_res}"
    );
    assert!(
        replay_res["v4_physics"]["ink_coverage_px"]
            .as_u64()
            .unwrap_or(0)
            > 100,
        "P0-1: direct replay stroke must land ink on canvas: {replay_res}"
    );
    println!(
        "[DeltaE2E] brush={} exit={} tip_taper={} ink_curve_head={} tail={} replay_ok=true",
        st0["brush"],
        st0["exit_style"],
        st0["tip_taper_ratio"],
        st0["ink_curve"][0],
        st0["ink_curve"][11]
    );
}
