//! 实战评估报告 Wave C 集成测试：
//! - Feat-2: `list_brushes` 结构化自省元数据
//! - Feat-3: `preview_canvas` 轻量预览快照 & `inspect_region` 区域覆盖率与亮度分布
//! - Opt-3: `replay_jsonl` 流式 JSONL 批量执行

use std::path::PathBuf;

use serde_json::json;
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

fn setup_doc(w: u32, h: u32) -> (Workspace, String) {
    let mut ws =
        Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(assets_dir()));
    let registry = ToolRegistry::full();
    let actor = "test";
    let session = "s-wave-c";
    let mut ctx = ToolContext::new(&mut ws, "init", actor, session);
    let created = registry.call(
        &mut ctx,
        "new_document",
        &json!({
            "width": w,
            "height": h,
            "background": {"r": 250, "g": 248, "b": 242, "a": 255}
        }),
    );
    let doc_id = created["doc_id"]
        .as_str()
        .expect("new_document must return doc_id")
        .to_owned();
    (ws, doc_id)
}

#[test]
fn feat_2_list_brushes_includes_introspection_metadata() {
    let (mut ws, doc_id) = setup_doc(128, 128);
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id.as_str(), "test", "s-feat2");

    let res = registry.call(&mut ctx, "list_brushes", &json!({"limit": 20}));
    let brushes = res["brushes"]
        .as_array()
        .expect("list_brushes must return brushes array");
    assert!(!brushes.is_empty(), "expected built-in brushes");

    for entry in brushes {
        let name = entry["name"].as_str().unwrap_or("<unnamed>");
        assert!(
            entry["medium"].as_str().is_some_and(|s| !s.is_empty()),
            "brush {name} missing medium"
        );
        assert!(
            entry["tip_shape"].as_str().is_some_and(|s| !s.is_empty()),
            "brush {name} missing tip_shape"
        );
        let vis = entry["effective_visibility"]
            .as_f64()
            .unwrap_or_else(|| panic!("brush {name} missing effective_visibility"));
        assert!(
            (0.0..=1.0).contains(&vis),
            "brush {name} effective_visibility out of [0,1]: {vis}"
        );
        assert!(
            matches!(
                entry["visibility_tier"].as_str(),
                Some("high" | "medium" | "low")
            ),
            "brush {name} unexpected visibility_tier: {:?}",
            entry["visibility_tier"]
        );
        assert!(
            entry["smooth_smudge"].is_boolean(),
            "brush {name} missing smooth_smudge bool"
        );
        let range = entry["recommended_size_range"]
            .as_array()
            .unwrap_or_else(|| panic!("brush {name} missing recommended_size_range"));
        assert_eq!(range.len(), 2, "brush {name} size range len != 2");
        assert!(
            entry["recommended_dabs_per_actual_radius"]
                .as_f64()
                .is_some(),
            "brush {name} missing recommended_dabs_per_actual_radius"
        );
    }
}

#[test]
fn feat_3_preview_canvas_and_inspect_region() {
    let (mut ws, doc_id) = setup_doc(400, 200);
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id.as_str(), "test", "s-feat3");

    let layers = registry.call(&mut ctx, "list_layers", &json!({}));
    let layer_id = layers["layers"][0]["layer_id"]
        .as_str()
        .expect("default layer_id")
        .to_owned();

    // Paint a dark rectangle on the left half (0..200, 0..200)
    let shape_res = registry.call(
        &mut ctx,
        "draw_shape",
        &json!({
            "layer_id": layer_id,
            "data": {
                "geometry": {"kind": "rect", "bbox": {"x": 0.0, "y": 0.0, "w": 200.0, "h": 200.0}},
                "fill": {"r": 30, "g": 40, "b": 50, "a": 255}
            }
        }),
    );
    assert!(
        shape_res.get("error").is_none(),
        "draw_shape failed: {shape_res}"
    );

    // preview_canvas scaled down to width=100 (preserving 2:1 aspect -> 100x50)
    let preview = registry.call(&mut ctx, "preview_canvas", &json!({"width": 100}));
    assert!(
        preview.get("error").is_none(),
        "preview_canvas failed: {preview}"
    );
    assert_eq!(preview["width"], 100);
    assert_eq!(preview["height"], 50);
    assert_eq!(preview["source_width"], 400);
    assert_eq!(preview["source_height"], 200);
    assert!(preview["bytes"].as_u64().unwrap_or(0) > 50);
    assert!(preview["data_url"]
        .as_str()
        .is_some_and(|s| s.starts_with("data:image/png;base64,")));

    // inspect_region on full canvas: ~50% covered
    let full_inspect = registry.call(&mut ctx, "inspect_region", &json!({}));
    assert!(
        full_inspect.get("error").is_none(),
        "inspect_region failed: {full_inspect}"
    );
    let cov = full_inspect["coverage_ratio"].as_f64().unwrap();
    let empty = full_inspect["empty_ratio"].as_f64().unwrap();
    assert!(
        (0.45..=0.55).contains(&cov),
        "expected ~50% coverage, got {cov}"
    );
    assert!(((cov + empty) - 1.0).abs() < 0.01);
    assert!(full_inspect["luminance"]["p05"].as_u64().unwrap() < 80);
    assert!(full_inspect["luminance"]["p95"].as_u64().unwrap() > 200);

    // inspect_region on right half only (empty)
    let right_inspect = registry.call(
        &mut ctx,
        "inspect_region",
        &json!({"bbox": {"x": 210, "y": 0, "width": 190, "height": 200}}),
    );
    assert_eq!(right_inspect["coverage_ratio"].as_f64().unwrap(), 0.0);
    assert_eq!(right_inspect["empty_ratio"].as_f64().unwrap(), 1.0);
}

#[test]
fn opt_3_replay_jsonl_streams_and_reports_failures() {
    let tmp_dir = std::env::temp_dir().join(format!("yanshi_wave_c_replay_{}", std::process::id()));
    let _guard = TempCleanup(tmp_dir.clone());
    let _ = std::fs::create_dir_all(&tmp_dir);
    let mut ws = Workspace::with_file_store(&tmp_dir, DocumentSettings::default())
        .expect("open workspace")
        .with_assets_dir(Some(assets_dir()));
    let registry = ToolRegistry::full();
    let doc_id = {
        let mut ctx = ToolContext::new(&mut ws, "init", "test", "s-opt3");
        let res = registry.call(
            &mut ctx,
            "new_document",
            &json!({"width": 200, "height": 200}),
        );
        res["doc_id"].as_str().expect("doc_id").to_owned()
    };
    let mut ctx = ToolContext::new(&mut ws, doc_id.as_str(), "test", "s-opt3");

    let layers = registry.call(&mut ctx, "list_layers", &json!({}));
    let layer_id = layers["layers"][0]["layer_id"]
        .as_str()
        .expect("default layer_id")
        .to_owned();

    let tmp_path = tmp_dir.join("replay.jsonl");
    let lines = [
        "# comment line should be ignored".to_owned(),
        "".to_owned(),
        json!({
            "tool": "brush_stroke",
            "arguments": {
                "layer_id": layer_id,
                "brush": "100%_Opaque.myb",
                "color": "#112233",
                "size": 12.0,
                "points": [[20.0, 20.0, 0.8], [60.0, 40.0, 0.8], [100.0, 60.0, 0.8]]
            }
        })
        .to_string(),
        json!({
            "tool": "nonexistent_tool_xyz",
            "arguments": {}
        })
        .to_string(),
        json!({
            "tool": "brush_stroke",
            "arguments": {
                "layer_id": layer_id,
                "brush": "100%_Opaque.myb",
                "color": "#334455",
                "size": 12.0,
                "points": [[30.0, 120.0, 0.8], [80.0, 120.0, 0.8], [140.0, 120.0, 0.8]]
            }
        })
        .to_string(),
    ];
    std::fs::write(&tmp_path, lines.join("\n")).expect("write temp jsonl");

    let res = registry.call(
        &mut ctx,
        "replay_jsonl",
        &json!({
            "path": tmp_path.to_string_lossy(),
            "flush_every": 1
        }),
    );
    let _ = std::fs::remove_file(&tmp_path);

    assert!(res.get("error").is_none(), "replay_jsonl error: {res}");
    assert_eq!(res["total_lines"], 3);
    assert_eq!(res["executed"], 3);
    assert_eq!(res["ok_count"], 2);
    assert_eq!(res["fail_count"], 1);
    assert_eq!(res["all_ok"], false);
    assert!(res["failed_reasons"]
        .as_array()
        .is_some_and(|arr| arr.len() == 1));
    assert_eq!(res["failed_samples"][0]["index"], 4);

    // Verify strokes actually landed on canvas via inspect_region
    let inspected = registry.call(&mut ctx, "inspect_region", &json!({}));
    assert!(
        inspected["coverage_ratio"].as_f64().unwrap() > 0.01,
        "expected strokes from replay_jsonl to cover >1% of canvas, got {inspected}"
    );
}
