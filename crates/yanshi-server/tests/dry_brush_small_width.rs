//! **`dry_brush` 在小笔宽下必须真的飞白**（报告 1.md #12；映射层绝对像素下限）。
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, Profile, ToolContext, ToolRegistry, Workspace};

/// **跑完即删临时目录**（与 `ink_pixels`／`brush_receipt_export_caliber` 同款）。
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const BG: (u8, u8, u8) = (215, 198, 168);
const CANVAS_W: u32 = 128;
const CANVAS_H: u32 = 64;

/// 一笔水平线（y=32，x 8→120）的量测：足迹宽、核心带露底率、`ink_mass`。
struct Measure {
    footprint_width: u32,
    band_gap: f64,
    ink_mass: f64,
}

fn setup(tag: &str) -> (Workspace, Cleanup) {
    let root = std::env::temp_dir().join(format!("yanshi_drybrush_{tag}_{}", std::process::id()));
    let cleanup = Cleanup(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建根");
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets");
    assert!(assets.is_dir(), "找不到资产根：{}", assets.display());
    let mut workspace = Workspace::with_file_store(root, DocumentSettings::default())
        .expect("落盘工作区")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(
            NewDocument::new("doc_drybrush", CANVAS_W, CANVAS_H)
                .with_background(json!({"r": BG.0, "g": BG.1, "b": BG.2, "a": 255})),
            "human:1",
            "s",
        )
        .expect("create_document");
    (workspace, cleanup)
}

fn call(workspace: &mut Workspace, tool: &str, args: serde_json::Value) -> serde_json::Value {
    let mut ctx = ToolContext::new(workspace, "doc_drybrush", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    ToolRegistry::with_profiles(&Profile::ALL).call(&mut ctx, tool, &args)
}

fn stroke_measure(workspace: &mut Workspace, tag: &str, size: f64, dry_brush: f64) -> Measure {
    let receipt = call(
        workspace,
        "brush_stroke",
        json!({
            "layer_id": "layer_default", "object_id": "o_dry",
            "brush": "8B_Pencil#1",
            "points": [[8.0, 32.0, 1.0], [120.0, 32.0, 1.0]],
            "size": size, "dry_brush": dry_brush,
            "color": {"r": 200, "g": 20, "b": 20, "a": 255},
        }),
    );
    assert_eq!(receipt["ok"], json!(true), "{receipt}");
    assert!(
        receipt["painted_pixels"].as_u64().unwrap_or(0) > 0,
        "这笔必须真的落墨，否则量测是空洞的：{receipt}"
    );
    let ink_mass = receipt["ink_mass"].as_f64().expect("ink_mass 必须是数值");
    let path =
        std::env::temp_dir().join(format!("yanshi_drybrush_{tag}_{}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let exported = call(
        workspace,
        "export_png",
        json!({ "path": path.to_string_lossy() }),
    );
    assert_eq!(exported["ok"], json!(true), "{exported}");
    let (width, height, rgba) =
        yanshi_render::png::decode_png(&std::fs::read(&path).expect("导出 PNG 必须落盘"))
            .expect("导出必须是能解码的 PNG");
    let _ = std::fs::remove_file(&path);
    assert_eq!(
        (width, height),
        (CANVAS_W, CANVAS_H),
        "导出尺寸必须是画布尺寸"
    );
    let is_bg = |i: usize| rgba[i] == BG.0 && rgba[i + 1] == BG.1 && rgba[i + 2] == BG.2;
    let mut total = 0u64;
    let mut gaps = 0u64;
    for y in 30..35 {
        for x in 16..113 {
            total += 1;
            if is_bg(((y * width + x) * 4) as usize) {
                gaps += 1;
            }
        }
    }
    let mut min_row = CANVAS_H;
    let mut max_row = 0u32;
    for y in 0..CANVAS_H {
        for x in 16..113 {
            if !is_bg(((y * width + x) * 4) as usize) {
                min_row = min_row.min(y);
                max_row = max_row.max(y);
            }
        }
    }
    Measure {
        footprint_width: max_row + 1 - min_row,
        band_gap: gaps as f64 / total as f64,
        ink_mass,
    }
}

#[test]
fn small_width_dry_brush_leaves_visible_gaps_and_large_width_stays_solid() {
    let (mut ws3, _c3) = setup("s3");
    let m3 = stroke_measure(&mut ws3, "s3", 3.0, 0.6);
    let (mut ws4a, _c4a) = setup("s4a");
    let m4a = stroke_measure(&mut ws4a, "s4a", 4.0, 0.05);
    let (mut ws4b, _c4b) = setup("s4b");
    let m4b = stroke_measure(&mut ws4b, "s4b", 4.0, 0.6);
    let (mut ws6, _c6) = setup("s6");
    let m6 = stroke_measure(&mut ws6, "s6", 6.0, 0.6);
    let (mut ws30, _c30) = setup("s30");
    let m30 = stroke_measure(&mut ws30, "s30", 30.0, 0.35);
    println!(
        "足迹宽：s3/v0.6={}，s4/v0.05={}，s4/v0.6={}，s6/v0.6={}，s30/v0.35={}；\
         s4 ink_mass 比 0.6/0.05={:.3}；s30 带露底率={:.3}",
        m3.footprint_width,
        m4a.footprint_width,
        m4b.footprint_width,
        m6.footprint_width,
        m30.footprint_width,
        m4b.ink_mass / m4a.ink_mass,
        m30.band_gap
    );
    assert!(
        m3.footprint_width >= 8,
        "size 3、dry_brush 0.6 的足迹宽必须 ≥8，实测 {}",
        m3.footprint_width
    );
    assert!(
        m4b.footprint_width >= 9,
        "size 4、dry_brush 0.6 的足迹宽必须 ≥9，实测 {}",
        m4b.footprint_width
    );
    assert!(
        m6.footprint_width >= 10,
        "size 6、dry_brush 0.6 的足迹宽必须 ≥10，实测 {}",
        m6.footprint_width
    );
    assert!(
        m30.band_gap <= 0.01,
        "size 30、dry_brush 0.35 的核心带露底率必须 ≤0.01（实心），实测 {:.3}",
        m30.band_gap
    );
    assert!(
        m4b.ink_mass < m4a.ink_mass * 0.85,
        "size 4 时 dry_brush 0.6 的 ink_mass 必须 < 0.05 的 0.85 倍，实测 {:.0} vs {:.0}",
        m4b.ink_mass,
        m4a.ink_mass
    );
}
