mod common;
use common::{registry, workspace};
use serde_json::json;
use yanshi_core::Bbox;
use yanshi_server::{NewDocument, ToolContext, Workspace};

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_reg", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 8_000)
}

fn fresh(w: u32, h: u32) -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut workspace = workspace().with_assets_dir(Some(assets));
    workspace
        .create_document(NewDocument::new("doc_reg", w, h), "human:1", "session:test")
        .unwrap();
    let mut ctx = context(&mut workspace);
    registry().call(&mut ctx, "create_layer", &json!({ "layer_id": "L" }));
    workspace
}

fn render(workspace: &mut Workspace, w: u32, h: u32) -> Vec<u8> {
    workspace
        .render_region_raw("doc_reg", Bbox::new(0.0, 0.0, f64::from(w), f64::from(h)))
        .expect("render")
        .2
}

fn px(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * w + x) * 4) as usize;
    [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
}

fn luma(pixel: [u8; 4]) -> i32 {
    i32::from(pixel[0]) + i32::from(pixel[1]) + i32::from(pixel[2])
}

#[test]
fn overlapping_oil_strokes_do_not_leave_dark_brick_seams() {
    let mut ws = fresh(160, 120);
    for (i, y) in [30.0, 48.0, 66.0, 84.0].into_iter().enumerate() {
        let mut ctx = context(&mut ws);
        let made = registry().call(
            &mut ctx,
            "medium_stroke",
            &json!({
                "layer_id": "L",
                "object_id": format!("oil_{i}"),
                "medium": "oil",
                "points": [[20.0, y, 1.0], [140.0, y, 1.0]],
                "size": 28,
                "color": {"r": 180, "g": 90, "b": 40, "a": 255},
                "wetness": 0.2,
                "load": 1.0
            }),
        );
        assert_eq!(made["ok"], json!(true), "{made}");
    }
    let rgba = render(&mut ws, 160, 120);
    let core = luma(px(&rgba, 160, 80, 30));
    let overlap = luma(px(&rgba, 160, 80, 39));
    assert!(
        overlap + 24 >= core,
        "同色油画叠笔的重叠带不应明显暗于笔心（core {core} overlap {overlap}）"
    );
}

#[test]
fn medium_stroke_honours_clip_to_selection() {
    let mut ws = fresh(80, 80);
    let mut ctx = context(&mut ws);
    let sel = registry().call(
        &mut ctx,
        "create_selection",
        &json!({
            "selection_id": "box",
            "shape": {"kind": "rect", "bbox": {"x": 10.0, "y": 10.0, "w": 30.0, "h": 30.0}}
        }),
    );
    assert_eq!(sel["ok"], json!(true), "{sel}");
    let mut ctx = context(&mut ws);
    let made = registry().call(
        &mut ctx,
        "medium_stroke",
        &json!({
            "layer_id": "L",
            "medium": "oil",
            "points": [[20.0, 25.0, 1.0], [60.0, 25.0, 1.0]],
            "size": 16,
            "color": {"r": 20, "g": 20, "b": 200, "a": 255},
            "clip_to_selection": "box"
        }),
    );
    assert_eq!(made["ok"], json!(true), "{made}");
    let rgba = render(&mut ws, 80, 80);
    let inside = px(&rgba, 80, 22, 25);
    let outside = px(&rgba, 80, 55, 25);
    assert!(
        inside[2] > 80 && inside[0] < 200,
        "选区内应当落下介质墨：{inside:?}"
    );
    assert!(
        outside[0] > 240 && outside[1] > 240 && outside[2] > 240,
        "选区外不该被 medium_stroke 染色：{outside:?}"
    );
}

#[test]
fn radial_gradient_with_transparent_to_stays_circular() {
    let mut ws = fresh(80, 80);
    let mut ctx = context(&mut ws);
    let made = registry().call(
        &mut ctx,
        "gradient_fill",
        &json!({
            "layer_id": "L",
            "kind": "radial",
            "radius": 20,
            "center": {"x": 40, "y": 40},
            "from": {"r": 255, "g": 220, "b": 40, "a": 255},
            "to": {"r": 255, "g": 220, "b": 40, "a": 0}
        }),
    );
    assert_eq!(made["ok"], json!(true), "{made}");
    let rgba = render(&mut ws, 80, 80);
    let center = px(&rgba, 80, 40, 40);
    let corner = px(&rgba, 80, 0, 0);
    assert!(
        center[0] > 240 && center[1] > 200,
        "中心应是起点色：{center:?}"
    );
    assert!(
        corner[0] > 240 && corner[1] > 240 && corner[2] > 240,
        "to.a=0 时半径外应保持画布底色，而不是填成方块：{corner:?}"
    );
}

#[test]
fn short_deevad_and_flat_bar_paths_still_paint() {
    for brush in ["deevad-brush", "flat_bar_l"] {
        let mut ws = fresh(80, 80);
        let mut ctx = context(&mut ws);
        let made = registry().call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": "L",
                "brush": brush,
                "points": [[40.0, 40.0, 1.0], [42.0, 40.0, 1.0]],
                "size": 24,
                "color": {"r": 10, "g": 10, "b": 10, "a": 255},
                "humanize": false
            }),
        );
        assert_eq!(made["ok"], json!(true), "{brush} 短路径应当落墨：{made}");
        assert!(
            made["painted_pixels"].as_u64().unwrap_or(0) > 0,
            "{brush} 短路径 painted_pixels 应 > 0：{made}"
        );

        let mut ws = fresh(80, 80);
        let mut ctx = context(&mut ws);
        let tap = registry().call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": "L",
                "brush": brush,
                "points": [[40.0, 40.0, 1.0]],
                "size": 24,
                "color": {"r": 10, "g": 10, "b": 10, "a": 255},
                "humanize": false
            }),
        );
        assert_eq!(tap["ok"], json!(true), "{brush} 单点顿笔应当落墨：{tap}");
        assert!(
            tap["painted_pixels"].as_u64().unwrap_or(0) > 0,
            "{brush} 单点 painted_pixels 应 > 0：{tap}"
        );
    }
}

#[test]
fn opaque_brush_opacity_changes_stroke_darkness() {
    let mut dark = fresh(80, 80);
    let mut ctx = context(&mut dark);
    registry().call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "L",
            "brush": "100%_Opaque",
            "points": [[10.0, 40.0, 1.0], [70.0, 40.0, 1.0]],
            "size": 20,
            "color": {"r": 0, "g": 0, "b": 0, "a": 255},
            "opacity": 1.0,
            "humanize": false
        }),
    );
    let mut light = fresh(80, 80);
    let mut ctx = context(&mut light);
    registry().call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "L",
            "brush": "100%_Opaque",
            "points": [[10.0, 40.0, 1.0], [70.0, 40.0, 1.0]],
            "size": 20,
            "color": {"r": 0, "g": 0, "b": 0, "a": 255},
            "opacity": 0.15,
            "humanize": false
        }),
    );
    let dark_px = px(&render(&mut dark, 80, 80), 80, 40, 40);
    let light_px = px(&render(&mut light, 80, 80), 80, 40, 40);
    assert!(
        luma(light_px) > luma(dark_px) + 80,
        "100%_Opaque 的 opacity 必须改变笔心明度：1.0 => {dark_px:?}，0.15 => {light_px:?}"
    );
}

#[test]
fn smudge_across_a_colour_boundary_blends_instead_of_jumping() {
    let mut ws = fresh(80, 80);
    let mut ctx = context(&mut ws);
    registry().call(
        &mut ctx,
        "fill",
        &json!({"layer_id": "L", "data": {"color": {"r": 220, "g": 40, "b": 40, "a": 255}, "region": {"x": 0, "y": 0, "w": 40, "h": 80}}}),
    );
    let mut ctx = context(&mut ws);
    registry().call(
        &mut ctx,
        "fill",
        &json!({"layer_id": "L", "data": {"color": {"r": 40, "g": 40, "b": 220, "a": 255}, "region": {"x": 40, "y": 0, "w": 40, "h": 80}}}),
    );
    let mut ctx = context(&mut ws);
    let made = registry().call(
        &mut ctx,
        "smudge",
        &json!({
            "layer_id": "L",
            "points": [[20.0, 40.0], [60.0, 40.0]],
            "size": 18,
            "smudge_length": 10,
            "hardness": 0.6,
            "opacity": 1.0
        }),
    );
    assert_eq!(made["ok"], json!(true), "{made}");
    let rgba = render(&mut ws, 80, 80);
    let dragged = px(&rgba, 80, 44, 40);
    assert!(dragged[0] > 60, "涂抹应把红色拖过边界：{dragged:?}");
    let mut intermediates = 0usize;
    for x in 40..55 {
        let red = px(&rgba, 80, x, 40)[0];
        if red > 50 && red < 210 {
            intermediates += 1;
        }
    }
    assert!(
        intermediates >= 3,
        "边界附近应有过渡像素，而不是整段硬切：intermediates={intermediates}"
    );
}
