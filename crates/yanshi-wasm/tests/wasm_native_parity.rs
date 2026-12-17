use std::path::PathBuf;

use serde_json::Value;
use yanshi_core::{Bbox, BlobHash};
use yanshi_wasm::Kernel;

const RGBA_MARKER: &str = "YANSHI_PARITY_NATIVE_RGBA=";
const PNG_MARKER: &str = "YANSHI_PARITY_NATIVE_PNG=";

fn scene_path() -> PathBuf {
    std::env::var("YANSHI_WASM_PARITY_SCENE").map_or_else(
        |_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/wasm_smoke_scene.json"),
        PathBuf::from,
    )
}

#[test]
fn native_digests_for_the_shared_smoke_scene() {
    let path = scene_path();
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取共用场景 {} 失败：{error}", path.display()));
    let scene: Value = serde_json::from_str(&text).expect("共用场景必须是 JSON 对象");

    let doc_id = scene["doc_id"].as_str().expect("场景缺少 doc_id");
    let tile_size = scene["tile_size"].as_u64().expect("场景缺少 tile_size") as u32;
    let width = scene["width"].as_u64().expect("场景缺少 width") as u32;
    let height = scene["height"].as_u64().expect("场景缺少 height") as u32;
    let memory_limit = scene["memory_limit"]
        .as_u64()
        .expect("场景缺少 memory_limit") as usize;
    let render = &scene["render"];
    let x = render["x"].as_f64().expect("场景缺少 render.x");
    let y = render["y"].as_f64().expect("场景缺少 render.y");
    let w = render["w"].as_f64().expect("场景缺少 render.w");
    let h = render["h"].as_f64().expect("场景缺少 render.h");

    let mut kernel = Kernel::new(doc_id, tile_size, width, height, memory_limit)
        .expect("构造内核失败（场景参数非法）");
    kernel
        .load_atoms_json(&scene["atoms"].to_string())
        .expect("装载共用场景的原子失败");

    let bbox = Bbox::new(x, y, w, h);
    let first = kernel.render_region(bbox).expect("区域渲染失败");
    assert_eq!(
        first.rgba8.len(),
        (w as usize) * (h as usize) * 4,
        "RGBA 长度与请求区域不符"
    );

    let second = kernel.render_region(bbox).expect("第二次区域渲染失败");
    assert_eq!(
        first.rgba8, second.rgba8,
        "同一输入两次渲染的 RGBA 必须逐字节相同"
    );
    assert_eq!(
        first.png, second.png,
        "同一输入两次渲染的 PNG 必须逐字节相同"
    );
    assert_eq!(&first.png[0..8], b"\x89PNG\r\n\x1a\n", "PNG 魔数不符");

    println!("{RGBA_MARKER}{}", BlobHash::from_bytes(&first.rgba8).hex());
    println!("{PNG_MARKER}{}", BlobHash::from_bytes(&first.png).hex());
}

#[test]
fn v4_ink_physics_deterministic_wasm_native_parity() {
    use yanshi_ink_physics::bristle3d::StrokeSamplePoint;
    use yanshi_ink_physics::reservoir::DipInkParams;
    use yanshi_ink_physics::tile_field::PixelRect;
    use yanshi_ink_physics::xuan_substrate::XuanPaperKind;
    use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

    let run = || {
        let mut world = InkPhysicsWorld::new(0x2026_0404, 128, 128);
        world.dip_ink(&DipInkParams {
            water_load: 0.78,
            belly_ink: 0.26,
            tip_ink: 0.92,
            ..DipInkParams::default()
        });
        let pts = vec![
            StrokeSamplePoint {
                x: 20.0,
                y: 64.0,
                pressure: 0.85,
                tilt_x: 0.0,
                tilt_y: 0.35,
                width: None,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 108.0,
                y: 64.0,
                pressure: 0.80,
                tilt_x: 0.0,
                tilt_y: 0.35,
                width: None,
                ..Default::default()
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "ink",
            atom_seq: 1,
            brush_name: "maobi-jianhao",
            brush_slot: "primary",
            size_px: 22.0,
            points: &pts,
            use_reservoir: true,
            fallback_tip_rgb: [14, 13, 12],
            fallback_belly_rgb: [14, 13, 12],
            fallback_tip_ink: 0.9,
            fallback_belly_ink: 0.26,
            fallback_water: 0.78,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            asymmetric_feather: 0.55,
            po_mo_wet_gate: false,
            evolve_steps: 6,
            entry_style: Default::default(),
            exit_style: Default::default(),
            splay_boost: 0.0,
            advection_mode: Default::default(),
            ink_load_direction: Default::default(),
            ..Default::default()
        });
        world.dry_all_layers(40);
        let base = vec![248u8; 128 * 128 * 4];
        let mut out = base.clone();
        world.layer("ink").unwrap().composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 128,
                y1: 128,
            },
            128,
            128,
            &base,
            &mut out,
        );
        out
    };

    let a = run();
    let b = run();
    assert_eq!(
        a, b,
        "V4 水墨物理引擎在无并行/wasm32 配置下必须逐字节确定一致"
    );
    let digest = BlobHash::from_bytes(&a);
    assert!(digest.as_str().starts_with("sha256:"));
}
