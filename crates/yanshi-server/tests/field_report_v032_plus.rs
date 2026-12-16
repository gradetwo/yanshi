//! 偃师（Yanshi）v0.3.2+ 自动化回归测试集（ENG-03）：
//! - Case 1 (BUG-01): 空白透明图层 override_mode: "force" + smudge > 0 无浅白漂白且保留笔形
//! - Case 2 (BUG-02): 浅米色纸底（lum ~0.93）上 protect_highlights 默认 painted_only 放行首轮铺底并保护已绘高光
//! - Case 3 (BUG-04/05, PERF-02/04, ENG-01/02, GAP-01/02/04/05):
//!   replay_jsonl 自适应 flush_every + progress_file + failed_reasons 聚合 ≤ 2KB、
//!   min_dab_guarantee、depletion + pickup_color、canvas_tooth_map、hatch_region、
//!   inspect_region 质量指标、list_brushes 防踩坑字段
//! - Case 4 (BUG-03, PERF-03, GAP-03, GAP-04):
//!   export_timelapse 分片 MP4 + resume: "auto" 续导 + cursor_style: "brush_silhouette" + cursor_jump_stats + progress_file

use std::path::PathBuf;
use std::process::Command;

use serde_json::json;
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

struct TempCleanup(std::path::PathBuf);
impl Drop for TempCleanup {
    fn drop(&mut self) {
        if self.0.is_dir() {
            let _ = std::fs::remove_dir_all(&self.0);
        } else {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

fn setup_doc(w: u32, h: u32, bg: (u8, u8, u8)) -> (Workspace, String) {
    let mut ws =
        Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(assets_dir()));
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, "init", "test", "s-v032-plus");
    let created = registry.call(
        &mut ctx,
        "new_document",
        &json!({
            "width": w,
            "height": h,
            "background": {"r": bg.0, "g": bg.1, "b": bg.2, "a": 255}
        }),
    );
    let doc_id = created["doc_id"]
        .as_str()
        .expect("new_document must return doc_id")
        .to_owned();
    (ws, doc_id)
}

#[test]
fn case_1_bug01_transparent_layer_force_override_smudge_no_bleach() {
    let (mut ws, doc_id) = setup_doc(400, 300, (240, 236, 228));
    let registry = ToolRegistry::full();

    // Create a fresh blank transparent raster layer
    let layer_id = {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-bug01");
        let res = registry.call(&mut ctx, "create_layer", &json!({"name": "L1_blank"}));
        res["layer_id"].as_str().expect("layer_id").to_owned()
    };

    // Paint deep cobalt blue with override_mode: "force" and smudge: 0.35 on empty alpha=0 layer
    {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-bug01");
        let res = registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "points": [[60, 150, 0.85], [180, 150, 0.90], [320, 150, 0.85]],
                "size": 48,
                "color": "#1E4B9A",
                "opacity": 0.9,
                "override_mode": "force",
                "brush_params": {"smudge": 0.35},
                "wait_for_render": true,
            }),
        );
        assert!(
            res.get("error").is_none(),
            "brush_stroke should succeed: {res}"
        );
    }

    // Verify rendered layer pixels around the stroke center are rich blue, NOT bleached white
    let (_, _, rgba) = ws
        .render_region_layer_rgba(&doc_id, Bbox::new(140.0, 130.0, 80.0, 40.0), &layer_id)
        .expect("render layer");
    let mut painted = 0usize;
    let mut r_sum = 0.0_f64;
    let mut b_sum = 0.0_f64;
    for px in rgba.chunks_exact(4) {
        if px[3] > 80 {
            painted += 1;
            r_sum += f64::from(px[0]);
            b_sum += f64::from(px[2]);
        }
    }
    assert!(painted > 200, "stroke must land solid paint on blank layer");
    let mean_r = r_sum / painted as f64;
    let mean_b = b_sum / painted as f64;
    assert!(
        mean_b > mean_r + 50.0 && mean_r < 90.0,
        "paint must stay deep cobalt blue without white bleaching: mean_r={mean_r:.1}, mean_b={mean_b:.1}"
    );
}

#[test]
fn case_2_bug02_protect_highlights_painted_only_vs_composite_on_light_paper() {
    // Light rice paper background (#EFECE4, lum ≈ 0.925)
    let (mut ws, doc_id) = setup_doc(320, 240, (239, 236, 228));
    let registry = ToolRegistry::full();
    let layer_id = {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-bug02");
        let res = registry.call(&mut ctx, "create_layer", &json!({"name": "L_wash"}));
        res["layer_id"].as_str().expect("layer_id").to_owned()
    };

    // 1. Default protect_highlights_scope ("painted_only") with threshold 0.82 MUST allow first-pass wash on blank light paper
    let wash_default = {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-bug02");
        registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "points": [[40, 60, 0.85], [140, 60, 0.85]],
                "size": 30,
                "color": "#3A5A78",
                "opacity": 0.75,
                "protect_highlights": 0.82,
                "wait_for_render": true,
            }),
        )
    };
    let footprint_default = wash_default["ink_footprint_pixels"].as_u64().unwrap_or(0);
    assert!(
        footprint_default > 500,
        "default painted_only must NOT reject first-pass wash on blank light paper: footprint={footprint_default}"
    );

    // 2. Explicit protect_highlights_scope: "composite" on blank paper (lum 0.925 >= 0.82) rejects wash
    let wash_composite = {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-bug02");
        registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "points": [[40, 180, 0.85], [140, 180, 0.85]],
                "size": 30,
                "color": "#3A5A78",
                "opacity": 0.75,
                "protect_highlights": 0.82,
                "protect_highlights_scope": "composite",
                "wait_for_render": true,
            }),
        )
    };
    let footprint_composite = wash_composite["ink_footprint_pixels"].as_u64().unwrap_or(0);
    assert_eq!(
        footprint_composite, 0,
        "composite scope should protect bright blank paper: footprint={footprint_composite}"
    );

    // 3. Paint a bright highlight patch (#FAF8F5) onto the layer, then verify default painted_only protects it
    {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-bug02");
        let _ = registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "points": [[220, 120, 0.9], [280, 120, 0.9]],
                "size": 40,
                "color": "#FAF8F5",
                "opacity": 1.0,
                "wait_for_render": true,
            }),
        );
    }
    let over_painted_hl = {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-bug02");
        registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "points": [[230, 120, 0.9], [270, 120, 0.9]],
                "size": 16,
                "color": "#111111",
                "opacity": 1.0,
                "protect_highlights": 0.85,
                "wait_for_render": true,
            }),
        )
    };
    assert_eq!(
        over_painted_hl["ink_footprint_pixels"]
            .as_u64()
            .unwrap_or(99),
        0,
        "painted_only must protect already-painted bright highlights on the layer"
    );
}

#[test]
fn case_3_replay_jsonl_diagnostics_min_dab_depletion_pickup_tooth_hatch_and_inspect() {
    let tmp_dir = std::env::temp_dir().join(format!("yanshi_v032_test_{}", std::process::id()));
    let _guard = TempCleanup(tmp_dir.clone());
    let _ = std::fs::create_dir_all(&tmp_dir);
    let mut ws = Workspace::with_file_store(&tmp_dir, DocumentSettings::default())
        .expect("open workspace")
        .with_assets_dir(Some(assets_dir()));
    let registry = ToolRegistry::full();
    let doc_id = {
        let mut ctx = ToolContext::new(&mut ws, "init", "test", "s-case3");
        let created = registry.call(
            &mut ctx,
            "new_document",
            &json!({
                "width": 480,
                "height": 360,
                "background": {"r": 245, "g": 242, "b": 236, "a": 255}
            }),
        );
        created["doc_id"].as_str().expect("doc_id").to_owned()
    };
    let layer_id = {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case3");
        let res = registry.call(&mut ctx, "create_layer", &json!({"name": "L_main"}));
        res["layer_id"].as_str().expect("layer_id").to_owned()
    };

    // 1. ENG-02: list_brushes returns anti-pitfall metadata
    {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case3");
        let res = registry.call(&mut ctx, "list_brushes", &json!({"limit": 10}));
        let brushes = res["brushes"].as_array().expect("brushes array");
        assert!(!brushes.is_empty());
        let first = &brushes[0];
        assert!(first["min_arc_to_size_ratio"].as_f64().is_some());
        assert!(first["safe_on_empty_alpha"].as_bool().is_some());
        assert!(first["relative_cost"].as_f64().is_some());
    }

    // 2. PERF-04: min_dab_guarantee ensures tiny tap stroke lands paint
    {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case3");
        let res = registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "points": [[60.0, 60.0, 0.85], [60.2, 60.1, 0.85]],
                "size": 18,
                "color": "#202020",
                "opacity": 0.9,
                "min_dab_guarantee": true,
                "wait_for_render": true,
            }),
        );
        assert!(
            res["ink_footprint_pixels"].as_u64().unwrap_or(0) > 0,
            "min_dab_guarantee should guarantee at least 1 dab on tiny tap: {res}"
        );
    }

    // 3. GAP-02 (depletion + pickup_color) & GAP-05 (canvas_tooth_map)
    {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case3");
        // Paint blue base
        let _ = registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "points": [[80, 120, 0.95], [140, 120, 0.95]],
                "size": 40,
                "color": "#0000FF",
                "opacity": 1.0,
                "wait_for_render": true,
            }),
        );
        // Paint red over blue with pickup_color + depletion + canvas_tooth_map
        let res = registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "points": [[100, 120, 0.9], [260, 120, 0.9], [400, 120, 0.9]],
                "size": 24,
                "color": "#FF0000",
                "opacity": 0.9,
                "pickup_color": 0.5,
                "depletion": 0.8,
                "canvas_tooth_map": {"preset": "rough", "strength": 0.5, "scale": 1.0, "seed": 7},
                "wait_for_render": true,
            }),
        );
        assert!(res["ink_footprint_pixels"].as_u64().unwrap_or(0) > 100);
    }

    // 4. GAP-01: hatch_region generates atomic brush_strokes
    {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case3");
        let res = registry.call(
            &mut ctx,
            "hatch_region",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "region": {"x": 80, "y": 180, "w": 180, "h": 120},
                "angle_deg": 45,
                "cross_angle_deg": -45,
                "spacing": 24,
                "size": 5,
                "color": "#2E2620",
                "opacity": 0.8,
                "seed": 42,
                "wait_for_render": true,
            }),
        );
        assert_eq!(res["ok"], true);
        assert_eq!(res["passes"], 2);
        assert!(res["strokes_succeeded"].as_u64().unwrap_or(0) >= 8);
        assert!(res["total_ink_footprint_pixels"].as_u64().unwrap_or(0) > 200);
    }

    // 5. GAP-04: inspect_region returns luminance_percentiles, saturation_mean, edge_fragmentation_ratio
    {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case3");
        let res = registry.call(
            &mut ctx,
            "inspect_region",
            &json!({"region": {"x": 60, "y": 100, "w": 240, "h": 200}}),
        );
        assert!(
            res["luminance_percentiles"]["p5"].as_f64().is_some(),
            "inspect_region returned: {res}"
        );
        assert!(res["luminance_percentiles"]["p50"].as_f64().is_some());
        assert!(res["luminance_percentiles"]["p95"].as_f64().is_some());
        assert!(res["saturation_mean"].as_f64().is_some());
        assert!(res["edge_fragmentation_ratio"].as_f64().is_some());
    }

    // 6. BUG-04, BUG-05, PERF-02, ENG-01: replay_jsonl with progress_file & aggregated failed_reasons <= 2KB
    let jsonl_path = tmp_dir.join("batch.jsonl");
    let progress_path = tmp_dir.join("progress.json");

    let mut lines = String::new();
    for i in 0..3 {
        let y = 200 + i * 25;
        lines.push_str(&format!(
            "{}\n",
            json!({
                "tool": "brush_stroke",
                "arguments": {
                    "layer_id": layer_id,
                    "brush": "100%_Opaque",
                    "points": [[300, y, 0.8], [420, y, 0.8]],
                    "size": 10,
                    "color": "#334455",
                    "opacity": 0.7,
                }
            })
        ));
    }
    // Add 30 intentional out-of-bounds failures to verify BUG-05 aggregation & <= 2KB cap
    for _ in 0..30 {
        lines.push_str(&format!(
            "{}\n",
            json!({
                "tool": "brush_stroke",
                "arguments": {
                    "layer_id": layer_id,
                    "brush": "100%_Opaque",
                    "points": [[-500, -500, 0.8], [-450, -450, 0.8]],
                    "size": 12,
                    "color": "#334455",
                }
            })
        ));
    }
    std::fs::write(&jsonl_path, lines).expect("write jsonl");

    let replay_res = {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case3");
        registry.call(
            &mut ctx,
            "replay_jsonl",
            &json!({
                "path": jsonl_path.to_string_lossy(),
                "compact_intermediate": true,
                "progress_file": progress_path.to_string_lossy(),
            }),
        )
    };
    assert_eq!(replay_res["ok_count"], 3, "replay_res={replay_res}");
    assert_eq!(replay_res["fail_count"], 30, "replay_res={replay_res}");
    assert!(replay_res["flush_every"].as_u64().unwrap_or(0) >= 1000);
    let failed_reasons_bytes =
        serde_json::to_vec(&replay_res["failed_reasons"]).expect("serialize failed_reasons");
    assert!(
        failed_reasons_bytes.len() <= 2048,
        "BUG-05: failed_reasons must be <= 2048 bytes, got {}",
        failed_reasons_bytes.len()
    );
    assert!(
        progress_path.exists(),
        "ENG-01: progress_file must be written"
    );
    let progress_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&progress_path).expect("read progress"))
            .expect("valid progress json");
    assert_eq!(progress_json["phase"], "completed");
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn case_4_bug03_perf03_gap03_timelapse_fragmented_resume_cursor_and_stats() {
    let ffmpeg_ok = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ffmpeg_ok {
        return;
    }

    let (mut ws, doc_id) = setup_doc(320, 240, (248, 245, 240));
    let registry = ToolRegistry::full();
    let layer_id = {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case4");
        let res = registry.call(&mut ctx, "create_layer", &json!({"name": "L_tl"}));
        res["layer_id"].as_str().expect("layer_id").to_owned()
    };

    for i in 0..8 {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case4");
        let y = 30.0 + i as f64 * 24.0;
        let _ = registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": layer_id,
                "brush": "100%_Opaque",
                "points": [[30.0, y, 0.8], [160.0, y + 6.0, 0.9], [280.0, y, 0.8]],
                "size": 14,
                "color": "#224466",
                "opacity": 0.85,
                "label": if i < 4 { "sketch" } else { "color" },
                "wait_for_render": false,
            }),
        );
    }

    let tmp_dir = std::env::temp_dir().join(format!("yanshi_tl_v032_{}", std::process::id()));
    let _guard = TempCleanup(tmp_dir.clone());
    let _ = std::fs::create_dir_all(&tmp_dir);
    let out_mp4 = tmp_dir.join("timelapse.mp4");
    let progress_json = tmp_dir.join("tl_progress.json");

    let tl_res = {
        let mut ctx = ToolContext::new(&mut ws, &doc_id, "test", "s-case4");
        registry.call(
            &mut ctx,
            "export_timelapse",
            &json!({
                "path": out_mp4.to_string_lossy(),
                "width": 320,
                "fps": 10,
                "max_frames": 12,
                "hold_end_sec": 0.5,
                "show_cursor": true,
                "cursor_style": "brush_silhouette",
                "resume": "auto",
                "streaming": true,
                "progress_file": progress_json.to_string_lossy(),
                "timeline_segments": [
                    {"tag": "sketch", "weight": 0.5},
                    {"layer_id": layer_id, "weight": 0.5}
                ],
            }),
        )
    };
    assert!(
        tl_res.get("error").is_none(),
        "export_timelapse failed: {tl_res}"
    );
    assert!(out_mp4.exists(), "output mp4 must exist; tl_res={tl_res}");
    assert!(
        tl_res["cursor_jump_stats"]["total_moves"]
            .as_u64()
            .is_some(),
        "GAP-04: cursor_jump_stats must be present: {tl_res}"
    );
    assert!(
        progress_json.exists(),
        "ENG-01: timelapse progress_file must exist"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
