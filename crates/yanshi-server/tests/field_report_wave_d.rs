//! 实战评估报告 Wave D 集成测试：
//! - Feat-1: 水彩/宣纸物理湿画模型（含水量场扩散、水痕沉淀边、干笔飞白）
//! - Feat-4: 原生 Alpha Lock 透明像素锁定 & 原生留白液 `protect_highlights` 高光保护

use std::path::PathBuf;

use serde_json::json;
use yanshi_medium_host::{paint_stroke_over, StrokeSettings};
use yanshi_server::tools::{ToolContext, ToolRegistry};
use yanshi_server::{DocumentSettings, Workspace};

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("assets")
}

fn setup_doc(w: u32, h: u32) -> (Workspace, String) {
    let mut ws =
        Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(assets_dir()));
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, "init", "test", "s-wave-d");
    let created = registry.call(
        &mut ctx,
        "new_document",
        &json!({
            "width": w,
            "height": h,
            "background": {"r": 252, "g": 250, "b": 246, "a": 255}
        }),
    );
    let doc_id = created["doc_id"]
        .as_str()
        .expect("new_document must return doc_id")
        .to_owned();
    (ws, doc_id)
}

#[test]
fn feat_1_watercolor_wet_diffusion_backrun_and_dry_flying_white() {
    let pts = vec![(40.0, 40.0, 0.85), (70.0, 40.0, 0.85), (100.0, 40.0, 0.85)];

    // 1. Wet wash vs. neutral wash: wet physics diffuses pigment into a wider soft halo
    let (_, wet_rgba) = paint_stroke_over(
        "watercolor",
        &pts,
        StrokeSettings {
            size: 28.0,
            color: [0.25, 0.45, 0.78, 1.0],
            load: 0.9,
            wetness: 0.85,
            texture: 0.5,
            point_colors: None,
        },
        None,
    )
    .expect("wet watercolor stroke");
    let (_, mid_rgba) = paint_stroke_over(
        "watercolor",
        &pts,
        StrokeSettings {
            size: 28.0,
            color: [0.25, 0.45, 0.78, 1.0],
            load: 0.9,
            wetness: 0.10,
            texture: 0.0,
            point_colors: None,
        },
        None,
    )
    .expect("low-wetness watercolor stroke");

    let wet_nonzero = wet_rgba.chunks_exact(4).filter(|p| p[3] > 0).count();
    let mid_nonzero = mid_rgba.chunks_exact(4).filter(|p| p[3] > 0).count();
    assert!(
        wet_nonzero > mid_nonzero,
        "wet-on-wet capillary diffusion should expand painted footprint: wet={wet_nonzero} vs mid={mid_nonzero}"
    );

    // Backrun edge darkening: wet wash should contain darker edge pixels than the pure dab color (R=64, G=115, B=199)
    let has_backrun_darkening = wet_rgba.chunks_exact(4).any(|p| p[3] > 20 && p[2] < 190);
    assert!(
        has_backrun_darkening,
        "wet watercolor wash should exhibit backrun edge darkening"
    );

    // 2. Dry-brush flying-white (wetness=0.05, texture=0.95): should produce broken tooth gaps (fewer opaque pixels)
    let (_, dry_rgba) = paint_stroke_over(
        "watercolor",
        &pts,
        StrokeSettings {
            size: 28.0,
            color: [0.15, 0.15, 0.18, 1.0],
            load: 0.9,
            wetness: 0.02,
            texture: 0.95,
            point_colors: None,
        },
        None,
    )
    .expect("dry-brush watercolor stroke");
    let dry_alpha_sum: u64 = dry_rgba.chunks_exact(4).map(|p| u64::from(p[3])).sum();
    let mid_alpha_sum: u64 = mid_rgba.chunks_exact(4).map(|p| u64::from(p[3])).sum();
    assert!(
        dry_alpha_sum < mid_alpha_sum,
        "dry-brush flying-white should leave paper tooth breaks: dry_sum={dry_alpha_sum} vs mid_sum={mid_alpha_sum}"
    );
}

#[test]
fn feat_4_alpha_lock_prevents_painting_transparent_pixels() {
    let (mut ws, doc_id) = setup_doc(200, 120);
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id.as_str(), "test", "s-alpha-lock");

    // Create a fresh transparent raster layer
    let layer = registry.call(
        &mut ctx,
        "create_layer",
        &json!({"name": "LockedLayer", "type": "raster"}),
    );
    let layer_id = layer["layer_id"].as_str().expect("layer_id").to_owned();

    // Paint an opaque shape ONLY on the left half [0..100, 0..120]
    let shape = registry.call(
        &mut ctx,
        "draw_shape",
        &json!({
            "layer_id": layer_id,
            "data": {
                "geometry": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 100.0, "h": 120.0}},
                "fill": {"r": 180, "g": 180, "b": 180, "a": 255}
            }
        }),
    );
    assert!(shape.get("error").is_none(), "draw_shape failed: {shape}");

    // Enable alpha_lock on the layer
    let locked = registry.call(
        &mut ctx,
        "update_layer",
        &json!({"layer_id": layer_id, "patch": {"alpha_lock": true}}),
    );
    assert!(
        locked.get("error").is_none(),
        "update_layer failed: {locked}"
    );

    // Brush straight across from x=20 to x=180 in red
    let stroke = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": layer_id,
            "brush": "100%_Opaque.myb",
            "color": "#CC2222",
            "size": 30.0,
            "opacity": 1.0,
            "points": [[20.0, 60.0, 0.9], [100.0, 60.0, 0.9], [180.0, 60.0, 0.9]]
        }),
    );
    assert!(
        stroke.get("error").is_none(),
        "brush_stroke failed: {stroke}"
    );

    // Right half [110..190, 0..120] of LockedLayer must still be 100% transparent!
    let right_inspect = registry.call(
        &mut ctx,
        "inspect_region",
        &json!({
            "layer_id": layer_id,
            "bbox": {"x": 110, "y": 0, "width": 80, "height": 120}
        }),
    );
    assert_eq!(
        right_inspect["coverage_ratio"].as_f64().unwrap(),
        0.0,
        "alpha_lock must block brush strokes on transparent pixels: {right_inspect}"
    );

    // Left half [20..80, 45..75] should have red pigment landed on top of the gray rect
    let left_inspect = registry.call(
        &mut ctx,
        "inspect_region",
        &json!({
            "layer_id": layer_id,
            "bbox": {"x": 20, "y": 45, "width": 60, "height": 30}
        }),
    );
    let mean_r = left_inspect["mean_rgb"][0].as_f64().unwrap();
    let mean_b = left_inspect["mean_rgb"][2].as_f64().unwrap();
    assert!(
        mean_r > mean_b + 15.0,
        "alpha_lock should still allow painting opaque pixels: {left_inspect}"
    );
}

#[test]
fn feat_4_protect_highlights_masks_bright_paper_areas() {
    let (mut ws, doc_id) = setup_doc(200, 120);
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id.as_str(), "test", "s-mask-fluid");

    let layers = registry.call(&mut ctx, "list_layers", &json!({}));
    let base_layer = layers["layers"][0]["layer_id"]
        .as_str()
        .expect("default layer")
        .to_owned();

    // Paint a mid-tone wash ONLY on the left half [0..100, 0..120]; right half remains bright paper (~0.98 lum)
    let shape = registry.call(
        &mut ctx,
        "draw_shape",
        &json!({
            "layer_id": base_layer,
            "data": {
                "geometry": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 100.0, "h": 120.0}},
                "fill": {"r": 120, "g": 120, "b": 120, "a": 255}
            }
        }),
    );
    assert!(shape.get("error").is_none(), "draw_shape failed: {shape}");

    // Paint across the whole canvas with protect_highlights=0.85
    let stroke = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": base_layer,
            "brush": "100%_Opaque.myb",
            "color": "#1A3366",
            "size": 32.0,
            "opacity": 1.0,
            "protect_highlights": 0.85,
            "protect_highlights_scope": "composite",
            "points": [[20.0, 60.0, 0.9], [100.0, 60.0, 0.9], [180.0, 60.0, 0.9]]
        }),
    );
    assert!(
        stroke.get("error").is_none(),
        "brush_stroke failed: {stroke}"
    );

    // Bright paper on the right half [115..185, 40..80] must remain untouched (coverage_ratio == 0)
    let right_inspect = registry.call(
        &mut ctx,
        "inspect_region",
        &json!({
            "bbox": {"x": 115, "y": 40, "width": 70, "height": 40}
        }),
    );
    assert_eq!(
        right_inspect["coverage_ratio"].as_f64().unwrap(),
        0.0,
        "protect_highlights=0.85 must preserve bright paper highlights: {right_inspect}"
    );

    // Mid-tone left half [20..80, 45..75] must receive the dark blue stroke (mean_r drops well below 120)
    let left_inspect = registry.call(
        &mut ctx,
        "inspect_region",
        &json!({
            "bbox": {"x": 20, "y": 45, "width": 60, "height": 30}
        }),
    );
    assert!(
        left_inspect["mean_rgb"][0].as_f64().unwrap() < 95.0,
        "protect_highlights should still paint darker regions: {left_inspect}"
    );
}
