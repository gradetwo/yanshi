//! **区域作画量热力图 `stroke_heatmap`**（反馈报告 §5.6；分诊：无热力图工具，

mod common;
use common::{registry};
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

fn workspace() -> Workspace {
    let mut workspace = Workspace::in_memory(DocumentSettings::default());
    workspace
        .create_document(
            NewDocument::new("doc_f56", 200, 200),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

fn context<'a>(workspace: &'a mut Workspace) -> ToolContext<'a> {
    ToolContext::new(workspace, "doc_f56", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000)
}

fn call(workspace: &mut Workspace, tool: &str, args: serde_json::Value) -> serde_json::Value {
    let mut ctx = context(workspace);
    registry().call(&mut ctx, tool, &args)
}

fn draw(
    workspace: &mut Workspace,
    object_id: &str,
    points: serde_json::Value,
) -> serde_json::Value {
    let response = call(
        workspace,
        "draw_stroke",
        json!({
            "layer_id": "layer_default",
            "object_id": object_id,
            "data": {"points": points, "size": 5.0, "hardness": 1.0,
                     "color": {"r": 10, "g": 20, "b": 30, "a": 255}},
        }),
    );
    assert_eq!(response["ok"], json!(true), "{response}");
    response
}

fn heatmap(workspace: &mut Workspace, args: serde_json::Value) -> serde_json::Value {
    call(workspace, "stroke_heatmap", args)
}

fn cell(map: &serde_json::Value, col: u64, row: u64) -> &serde_json::Value {
    let cols = map["cols"].as_u64().unwrap();
    let index = (row * cols + col) as usize;
    &map["cells"][index]
}

fn two_strokes(workspace: &mut Workspace) {
    draw(workspace, "near", json!([[10.0, 10.0], [30.0, 10.0]]));
    draw(workspace, "far", json!([[150.0, 150.0], [170.0, 150.0]]));
}

#[test]
fn known_draw_strokes_land_in_the_right_cells_with_zero_ink() {
    let mut workspace = workspace();
    two_strokes(&mut workspace);

    let map = heatmap(
        &mut workspace,
        json!({"region": {"x": 0.0, "y": 0.0, "w": 100.0, "h": 100.0}, "cell_size": 50.0}),
    );
    assert_eq!(map["ok"], json!(true), "{map}");
    assert_eq!(map["cols"], json!(2), "{map}");
    assert_eq!(map["rows"], json!(2), "{map}");
    assert_eq!(map["cells"].as_array().unwrap().len(), 4, "{map}");
    assert_eq!(map["total_strokes"], json!(1), "{map}");
    assert_eq!(map["total_points"], json!(2), "{map}");
    assert_eq!(map["total_ink_mass"], json!(0), "{map}");
    assert_eq!(map["strokes_without_ink"], json!(1), "{map}");
    assert_eq!(cell(&map, 0, 0)["strokes"], json!(1), "{map}");
    assert_eq!(cell(&map, 0, 0)["points"], json!(2), "{map}");
    assert_eq!(cell(&map, 0, 0)["ink_mass"], json!(0), "{map}");
    for (col, row) in [(1, 0), (0, 1), (1, 1)] {
        assert_eq!(cell(&map, col, row)["strokes"], json!(0), "{map}");
        assert_eq!(cell(&map, col, row)["points"], json!(0), "{map}");
        assert_eq!(cell(&map, col, row)["ink_mass"], json!(0), "{map}");
    }
}

#[test]
fn a_stroke_across_cells_counts_once_in_total_but_once_per_cell() {
    let mut workspace = workspace();
    draw(&mut workspace, "wide", json!([[10.0, 10.0], [90.0, 10.0]]));

    let map = heatmap(
        &mut workspace,
        json!({"region": {"x": 0.0, "y": 0.0, "w": 100.0, "h": 100.0}, "cell_size": 50.0}),
    );
    assert_eq!(map["ok"], json!(true), "{map}");
    assert_eq!(cell(&map, 0, 0)["strokes"], json!(1), "{map}");
    assert_eq!(cell(&map, 0, 0)["points"], json!(1), "{map}");
    assert_eq!(cell(&map, 1, 0)["strokes"], json!(1), "{map}");
    assert_eq!(cell(&map, 1, 0)["points"], json!(1), "{map}");
    assert_eq!(map["total_strokes"], json!(1), "{map}");
    assert_eq!(map["total_points"], json!(2), "{map}");
    let cell_stroke_sum: u64 = map["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["strokes"].as_u64().unwrap())
        .sum();
    assert_eq!(
        cell_stroke_sum, 2,
        "一笔进两格 ⇒ 各格之和 2，大于去重合计 1：{map}"
    );
}

#[test]
fn region_outside_canvas_and_blank_cells_are_zero_not_error() {
    let mut workspace = workspace();
    two_strokes(&mut workspace);

    let outside = heatmap(
        &mut workspace,
        json!({"region": {"x": 300.0, "y": 300.0, "w": 50.0, "h": 50.0}}),
    );
    assert_eq!(outside["ok"], json!(true), "{outside}");
    assert_eq!(outside["total_strokes"], json!(0), "{outside}");
    assert_eq!(outside["total_points"], json!(0), "{outside}");
    assert_eq!(outside["total_ink_mass"], json!(0), "{outside}");
    assert!(
        outside["cells"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["strokes"] == json!(0) && c["ink_mass"] == json!(0)),
        "{outside}"
    );
}

#[test]
fn array_form_region_is_accepted_like_render_region() {
    let mut workspace = workspace();
    two_strokes(&mut workspace);

    let map = heatmap(
        &mut workspace,
        json!({"region": [0.0, 0.0, 100.0, 100.0], "cell_size": 50.0}),
    );
    assert_eq!(map["ok"], json!(true), "{map}");
    assert_eq!(map["total_strokes"], json!(1), "{map}");
    assert_eq!(map["total_points"], json!(2), "{map}");
}

#[test]
fn default_cell_size_is_64_and_edge_cells_are_clipped() {
    let mut workspace = workspace();
    two_strokes(&mut workspace);

    let map = heatmap(
        &mut workspace,
        json!({"region": {"x": 0.0, "y": 0.0, "w": 100.0, "h": 100.0}}),
    );
    assert_eq!(map["ok"], json!(true), "{map}");
    assert_eq!(map["cell_size"], json!(64.0), "{map}");
    assert_eq!(map["cols"], json!(2), "{map}");
    assert_eq!(map["rows"], json!(2), "{map}");
    assert_eq!(cell(&map, 1, 0)["x"], json!(64.0), "{map}");
    assert_eq!(cell(&map, 1, 0)["w"], json!(36.0), "{map}");
    assert_eq!(cell(&map, 1, 1)["y"], json!(64.0), "{map}");
    assert_eq!(cell(&map, 1, 1)["h"], json!(36.0), "{map}");
}

#[test]
fn malformed_region_and_cell_size_error_loudly_without_cells() {
    let mut workspace = workspace();
    two_strokes(&mut workspace);

    let malformed = [
        json!({"region": {"x": 0.0, "y": 0.0, "w": -10.0, "h": 50.0}}),
        json!({"region": {"x": 0.0, "y": 0.0, "w": 50.0, "h": 0.0}}),
        json!({"region": {"x": 0.0, "y": 0.0, "w": 50.0}}),
        json!({"region": {"x": 0.0, "y": 0.0, "w": "wide", "h": 50.0}}),
        json!({"region": [0.0, 0.0, 50.0]}),
        json!({"region": "top-left"}),
        json!({"region": {"x": 0.0, "y": 0.0, "w": 50.0, "h": 50.0}, "cell_size": 0.0}),
        json!({"region": {"x": 0.0, "y": 0.0, "w": 50.0, "h": 50.0}, "cell_size": -5.0}),
        json!({"region": {"x": 0.0, "y": 0.0, "w": 50.0, "h": 50.0}, "cell_size": "wide"}),
        json!({"region": {"x": 0.0, "y": 0.0, "w": 200.0, "h": 200.0}, "cell_size": 1.0}),
    ];
    for args in malformed {
        let map = heatmap(&mut workspace, args.clone());
        assert_eq!(
            map["ok"],
            json!(false),
            "畸形输入 {args} 被接受了 ⇒ 静默返回：{map}"
        );
        assert_eq!(
            map["error_code"],
            json!("invalid_argument"),
            "畸形输入 {args} 的错误码必须是 invalid_argument：{map}"
        );
        assert!(
            map.get("cells").is_none(),
            "报错时不应附带 cells（否则调用方可能误用）：{map}"
        );
    }
}

#[test]
fn reverted_stroke_is_excluded_like_get_stroke_log() {
    let mut workspace = workspace();
    draw(&mut workspace, "near", json!([[10.0, 10.0], [30.0, 10.0]]));
    let log = call(&mut workspace, "get_stroke_log", json!({}));
    assert_eq!(log["total"], json!(1), "{log}");
    let atom_id = log["entries"][0]["atom_id"].as_str().unwrap().to_owned();
    let undone = call(&mut workspace, "revert", json!({"atom_id": atom_id}));
    assert_eq!(undone["ok"], json!(true), "{undone}");

    let map = heatmap(
        &mut workspace,
        json!({"region": {"x": 0.0, "y": 0.0, "w": 100.0, "h": 100.0}, "cell_size": 50.0}),
    );
    assert_eq!(map["ok"], json!(true), "{map}");
    assert_eq!(map["total_strokes"], json!(0), "{map}");
    assert_eq!(map["total_points"], json!(0), "{map}");
    assert_eq!(map["strokes_without_ink"], json!(0), "{map}");
}

#[test]
fn imported_image_without_source_is_not_a_stroke() {
    let mut workspace = workspace();
    let created = call(&mut workspace, "create_layer", json!({"layer_id": "L"}));
    assert_eq!(created["ok"], json!(true), "{created}");
    let bytes: Vec<u8> = (0..16 * 16).flat_map(|_| [200u8, 30, 40, 255]).collect();
    let blob = workspace
        .store()
        .put(&bytes)
        .expect("blob 应能入库")
        .to_string();
    let imported = call(
        &mut workspace,
        "import_image",
        json!({"layer_id": "L", "object_id": "img1",
               "bitmap": {"blob_hash": blob, "size": 1024, "mime_type": "image/x-yanshi-raw"},
               "region": {"x": 0.0, "y": 0.0, "w": 16.0, "h": 16.0}}),
    );
    assert_eq!(imported["ok"], json!(true), "{imported}");

    let map = heatmap(
        &mut workspace,
        json!({"region": {"x": 0.0, "y": 0.0, "w": 100.0, "h": 100.0}, "cell_size": 50.0}),
    );
    assert_eq!(map["ok"], json!(true), "{map}");
    assert_eq!(
        map["total_strokes"],
        json!(0),
        "导入图没有 source ⇒ 不是笔，热力图必须为 0：{map}"
    );
    assert_eq!(map["total_ink_mass"], json!(0), "{map}");
}

#[test]
fn analyze_region_receipt_is_untouched() {
    let mut workspace = workspace();
    two_strokes(&mut workspace);

    let analyzed = call(
        &mut workspace,
        "analyze_region",
        json!({"region": {"x": 0.0, "y": 0.0, "w": 100.0, "h": 100.0}}),
    );
    assert_eq!(analyzed["ok"], json!(true), "{analyzed}");
    assert!(analyzed["dominant_colors"].is_array(), "{analyzed}");
    assert!(analyzed["avg_brightness"].is_number(), "{analyzed}");
    assert!(analyzed["warm_cool_ratio"].is_number(), "{analyzed}");
    assert!(analyzed["warm_pixels"].is_number(), "{analyzed}");
    assert!(analyzed["cool_pixels"].is_number(), "{analyzed}");
    assert!(
        analyzed.get("cells").is_none() && analyzed.get("total_strokes").is_none(),
        "analyze_region 不应沾上热力图字段：{analyzed}"
    );
}

/// **跑完即删临时目录**（第 817 轮；`/tmp` 是 1.9 GB tmpfs，夹具留着会写满）。
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn brush_workspace(root: &std::path::Path) -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("落盘工作区应当能建")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(
            NewDocument::new("doc_f56_brush", 400, 200),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

fn brush_call(workspace: &mut Workspace, tool: &str, args: serde_json::Value) -> serde_json::Value {
    let mut ctx = ToolContext::new(workspace, "doc_f56_brush", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    registry().call(&mut ctx, tool, &args)
}

#[test]
fn brush_strokes_report_exact_receipt_ink_per_cell() {
    let root = std::env::temp_dir().join(format!("yanshi_f56_brush_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _cleanup = Cleanup(root.clone());
    let mut workspace = brush_workspace(&root);
    let created = brush_call(&mut workspace, "create_layer", json!({"layer_id": "L"}));
    assert_eq!(created["ok"], json!(true), "{created}");
    let first = brush_call(
        &mut workspace,
        "brush_stroke",
        json!({"layer_id": "L", "object_id": "b1", "brush": "2B_pencil", "size": 24,
               "points": [[40.0, 60.0, 0.4], [60.0, 60.0, 0.9]]}),
    );
    assert_eq!(first["ok"], json!(true), "{first}");
    let ink_first = first["ink_mass"].as_u64().expect("笔刷回执应有 ink_mass");
    assert!(ink_first > 0, "笔刷应落下墨：{first}");
    let second = brush_call(
        &mut workspace,
        "brush_stroke",
        json!({"layer_id": "L", "object_id": "b2", "brush": "2B_pencil", "size": 24,
               "points": [[340.0, 150.0, 0.4], [360.0, 150.0, 0.9]]}),
    );
    assert_eq!(second["ok"], json!(true), "{second}");
    let ink_second = second["ink_mass"].as_u64().expect("笔刷回执应有 ink_mass");
    assert!(ink_second > 0, "笔刷应落下墨：{second}");

    let map = brush_call(
        &mut workspace,
        "stroke_heatmap",
        json!({"region": {"x": 0.0, "y": 0.0, "w": 400.0, "h": 200.0}, "cell_size": 100.0}),
    );
    assert_eq!(map["ok"], json!(true), "{map}");
    assert_eq!(map["cols"], json!(4), "{map}");
    assert_eq!(map["rows"], json!(2), "{map}");
    assert_eq!(map["total_strokes"], json!(2), "{map}");
    assert_eq!(map["strokes_without_ink"], json!(0), "{map}");
    assert_eq!(
        map["total_ink_mass"],
        json!(ink_first + ink_second),
        "全画布区域 ⇒ 热力图总墨量必须等于两笔回执之和：{map}"
    );
    assert_eq!(cell(&map, 0, 0)["ink_mass"], json!(ink_first), "{map}");
    assert_eq!(cell(&map, 0, 0)["strokes"], json!(1), "{map}");
    assert_eq!(cell(&map, 3, 1)["ink_mass"], json!(ink_second), "{map}");
    assert_eq!(cell(&map, 3, 1)["strokes"], json!(1), "{map}");
    for (col, row) in [(1, 0), (2, 0), (3, 0), (0, 1), (1, 1), (2, 1)] {
        assert_eq!(cell(&map, col, row)["strokes"], json!(0), "{map}");
        assert_eq!(cell(&map, col, row)["ink_mass"], json!(0), "{map}");
    }
    let cell_ink_sum: u64 = map["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["ink_mass"].as_u64().unwrap())
        .sum();
    assert_eq!(
        cell_ink_sum,
        map["total_ink_mass"].as_u64().unwrap(),
        "各格墨量之和必须等于合计：{map}"
    );
}
