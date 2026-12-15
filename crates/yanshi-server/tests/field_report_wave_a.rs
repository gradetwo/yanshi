use serde_json::json;
use yanshi_server::tools::{ToolContext, ToolRegistry};
use yanshi_server::{DocumentSettings, Workspace};

fn setup_doc(width: u32, height: u32) -> (Workspace, String) {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut workspace =
        Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(assets));
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut workspace, "doc-wave-a", "actor-a", "session-a");
    let created = registry.call(
        &mut ctx,
        "new_document",
        &json!({
            "doc_id": "doc-wave-a",
            "width": width,
            "height": height,
            "background": {"r": 248, "g": 244, "b": 236, "a": 255}
        }),
    );
    assert_eq!(created["ok"], true, "create_document: {created}");
    let layer = registry.call(
        &mut ctx,
        "create_layer",
        &json!({ "layer_id": "L1", "name": "paint" }),
    );
    assert_eq!(layer["ok"], true, "create_layer: {layer}");
    (workspace, "doc-wave-a".to_owned())
}

#[test]
fn b01_smudge_along_canvas_edge_does_not_create_white_halo() {
    let (mut workspace, doc_id) = setup_doc(200, 200);
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut workspace, &doc_id, "actor-a", "session-a");

    // 1. Lay down an opaque dark navy base across the entire transparent layer L1
    let fill = registry.call(
        &mut ctx,
        "draw_shape",
        &json!({
            "layer_id": "L1",
            "data": {
                "geometry": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 200.0, "h": 200.0}},
                "fill": {"r": 30, "g": 50, "b": 90, "a": 255}
            }
        }),
    );
    assert_eq!(fill["ok"], true, "fill base: {fill}");

    // 2. Smudge directly along the left edge (x = 4) with large size = 80 (radius 40 extends 36px outside x=0)
    let stroke = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "L1",
            "brush": "100%_Opaque.myb",
            "size": 80.0,
            "color": "#1E325A",
            "opacity": 0.85,
            "brush_params": { "smudge": 0.5, "smudge_length": 0.5 },
            "points": [[4.0, 20.0, 0.8], [4.0, 100.0, 0.8], [4.0, 180.0, 0.8]]
        }),
    );
    assert_eq!(stroke["ok"], true, "edge smudge failed: {stroke}");

    // 3. Render the left edge strip [0..16, 40..160] and verify NO bright white halo (R/G/B stay near dark navy)
    let (_, _, rgba) = workspace
        .render_region_raw(&doc_id, yanshi_core::Bbox::new(0.0, 40.0, 16.0, 120.0))
        .expect("render edge strip");
    let max_r = rgba.chunks_exact(4).map(|p| p[0]).max().unwrap_or(0);
    let min_a = rgba.chunks_exact(4).map(|p| p[3]).min().unwrap_or(0);
    assert!(
        max_r < 80,
        "B-01 regression: bright white halo detected along left edge (max_r={max_r}, expected < 80)"
    );
    assert_eq!(
        min_a, 255,
        "B-01 regression: alpha diluted along left edge (min_a={min_a})"
    );
}

#[test]
fn b02_and_b05_brush_presets_have_smooth_wash_and_visible_charcoal() {
    let (mut workspace, doc_id) = setup_doc(300, 200);
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut workspace, &doc_id, "actor-a", "session-a");

    // B-05: charcoal-01 at opacity 0.40 on light paper must be clearly visible
    let charcoal = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "L1",
            "brush": "charcoal-01.myb",
            "size": 14.0,
            "color": "#222222",
            "opacity": 0.40,
            "points": [[30.0, 100.0, 0.7], [150.0, 100.0, 0.8], [260.0, 100.0, 0.7]]
        }),
    );
    assert_eq!(charcoal["ok"], true, "charcoal stroke failed: {charcoal}");
    let max_delta = charcoal["max_channel_delta"]
        .as_u64()
        .or_else(|| charcoal["max_delta"].as_u64())
        .unwrap_or(0);
    assert!(
        max_delta >= 40,
        "B-05 regression: charcoal-01 at opacity 0.40 too faint (max_delta={max_delta}, resp={charcoal})"
    );

    // Opt-4: brush_params_report flags curve-modulated keys in base mode and clears them in force mode
    let base_res = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "L1",
            "brush": "WateryFlatbrush.myb",
            "size": 96.0,
            "color": "#336699",
            "opacity": 0.5,
            "brush_params": { "dabs_per_actual_radius": 5.0, "smudge": 0.0 },
            "points": [[40.0, 60.0, 0.7], [150.0, 60.0, 0.8], [250.0, 60.0, 0.7]]
        }),
    );
    assert_eq!(base_res["ok"], true, "base mode stroke: {base_res}");
    assert_eq!(base_res["brush_params_report"]["override_mode"], "base");
    let modulated = base_res["brush_params_report"]["curve_modulated_keys"]
        .as_array()
        .expect("curve_modulated_keys array");
    assert!(
        modulated
            .iter()
            .any(|v| v.as_str() == Some("dabs_per_actual_radius")),
        "expected dabs_per_actual_radius in curve_modulated_keys: {modulated:?}"
    );

    let force_res = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "L1",
            "brush": "WateryFlatbrush.myb",
            "size": 96.0,
            "color": "#336699",
            "opacity": 0.5,
            "override_mode": "force",
            "brush_params": { "dabs_per_actual_radius": 5.0, "smudge": 0.0 },
            "points": [[40.0, 140.0, 0.7], [150.0, 140.0, 0.8], [250.0, 140.0, 0.7]]
        }),
    );
    assert_eq!(force_res["ok"], true, "force mode stroke: {force_res}");
    assert_eq!(force_res["brush_params_report"]["override_mode"], "force");
    assert_eq!(
        force_res["brush_params_report"]["curve_modulated_keys"]
            .as_array()
            .map(|a| a.len()),
        Some(0)
    );
}

#[test]
fn b04_batch_failure_summary_groups_reasons_with_indices() {
    let (mut workspace, doc_id) = setup_doc(200, 200);
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut workspace, &doc_id, "actor-a", "session-a");

    let res = registry.call(
        &mut ctx,
        "batch",
        &json!({
            "calls": [
                {
                    "tool": "brush_stroke",
                    "arguments": {
                        "layer_id": "L1",
                        "brush": "100%_Opaque.myb",
                        "size": 12.0,
                        "color": "#111111",
                        "points": [[20.0, 20.0, 0.8], [80.0, 20.0, 0.8]]
                    }
                },
                {
                    "tool": "brush_stroke",
                    "arguments": {
                        "layer_id": "L1",
                        "brush": "nonexistent_brush_xyz.myb",
                        "size": 12.0,
                        "color": "#111111",
                        "points": [[20.0, 40.0, 0.8], [80.0, 40.0, 0.8]]
                    }
                },
                {
                    "tool": "brush_stroke",
                    "arguments": {
                        "layer_id": "L1",
                        "brush": "nonexistent_brush_xyz.myb",
                        "size": 12.0,
                        "color": "#111111",
                        "points": [[20.0, 60.0, 0.8], [80.0, 60.0, 0.8]]
                    }
                }
            ]
        }),
    );

    assert_eq!(res["ok"], false);
    assert_eq!(res["ok_count"], 1);
    assert_eq!(res["fail_count"], 2);
    let failed = res["failed_calls"].as_array().expect("failed_calls");
    assert_eq!(failed.len(), 2);
    assert_eq!(failed[0]["index"], 1);
    assert!(!failed[0]["reason"].as_str().unwrap_or("").is_empty());
    let by_reason = res["failed_reasons"].as_array().expect("by_reason array");
    assert_eq!(by_reason.len(), 1);
    assert_eq!(by_reason[0]["count"], 2);
    assert_eq!(by_reason[0]["indices"], json!([1, 2]));
}
