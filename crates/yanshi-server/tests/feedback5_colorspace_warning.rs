//! **报告 5/6 第 6 项：`brush_stroke` 显式 linear 下渐变两端混写 warning**。
use serde_json::{json, Value};
use yanshi_core::Bbox;
use yanshi_server::{DocumentSettings, NewDocument, Profile, ToolContext, ToolRegistry, Workspace};

/// **跑完即删临时目录**（`/tmp` 是 tmpfs，夹具留着会写满）。
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn workspace(tag: &str) -> (Cleanup, Workspace) {
    let root = std::env::temp_dir().join(format!("yanshi_f5cs_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建根");
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets");
    assert!(assets.is_dir(), "找不到资产根：{}", assets.display());
    let mut workspace = Workspace::with_file_store(root.clone(), DocumentSettings::default())
        .expect("落盘工作区")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(NewDocument::new("doc_f5cs", 200, 200), "human:1", "s")
        .expect("create_document");
    let registry = ToolRegistry::with_profiles(&Profile::ALL);
    let mut ctx = ToolContext::new(&mut workspace, "doc_f5cs", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    let layer = registry.call(&mut ctx, "create_layer", &json!({"layer_id": "L"}));
    assert_eq!(layer["ok"], json!(true), "{layer}");
    let cleanup = Cleanup(root);
    (cleanup, workspace)
}

fn stroke(
    workspace: &mut Workspace,
    object_id: &str,
    color: Value,
    color_to: Option<Value>,
    color_space: Option<&str>,
) -> Value {
    let registry = ToolRegistry::with_profiles(&Profile::ALL);
    let mut ctx = ToolContext::new(workspace, "doc_f5cs", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    let mut args = json!({
        "layer_id": "L", "object_id": object_id, "brush": "2B_pencil", "size": 12.0,
        "points": [[40.0, 100.0, 0.8], [160.0, 100.0, 0.8]],
        "color": color,
    });
    if let Some(to) = color_to {
        args["color_to"] = to;
    }
    if let Some(space) = color_space {
        args["color_space"] = json!(space);
    }
    registry.call(&mut ctx, "brush_stroke", &args)
}

fn has_mixed_warning(out: &Value) -> bool {
    out["warnings"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .any(|item| item.as_str().unwrap_or_default().contains("混写"))
        })
        .unwrap_or(false)
}

fn mixed_note(out: &Value) -> String {
    out["warnings"]
        .as_array()
        .and_then(|items| {
            items.iter().find_map(|item| {
                let text = item.as_str().unwrap_or_default();
                text.contains("混写").then(|| text.to_owned())
            })
        })
        .unwrap_or_default()
}

#[test]
fn explicit_linear_gradient_mix_warns() {
    let (_cleanup, mut workspace) = workspace("mixed");
    let out = stroke(
        &mut workspace,
        "o_mixed",
        json!([0.47, 0.353, 0.235]),
        Some(json!({"r": 120, "g": 90, "b": 60})),
        Some("linear"),
    );
    assert_eq!(out["ok"], json!(true), "{out}");
    assert_eq!(
        out["applied"]["color_space"],
        json!("linear"),
        "回显仍应报 color 一端的 linear（既有字段不动）：{out}"
    );
    let note = mixed_note(&out);
    assert!(
        note.contains("混写") && note.contains("linear") && note.contains("同一写法"),
        "warning 文案必须同时说明混写、显式 linear 与统一写法的出路：{out}"
    );
}

#[test]
fn non_mixed_gradients_do_not_warn() {
    let (_cleanup, mut workspace) = workspace("nonmixed");
    let pure_linear = stroke(
        &mut workspace,
        "o_pure_linear",
        json!([0.47, 0.353, 0.235]),
        Some(json!([0.5, 0.2, 0.2])),
        Some("linear"),
    );
    assert_eq!(pure_linear["ok"], json!(true), "{pure_linear}");
    assert!(
        !has_mixed_warning(&pure_linear),
        "纯 linear 两端不应触发本 warning：{pure_linear}"
    );
    let pure_srgb = stroke(
        &mut workspace,
        "o_pure_srgb",
        json!({"r": 182, "g": 160, "b": 133}),
        Some(json!("#785A3C")),
        Some("linear"),
    );
    assert_eq!(pure_srgb["ok"], json!(true), "{pure_srgb}");
    assert!(
        !has_mixed_warning(&pure_srgb),
        "对象式＋hex 同为 sRGB 字节族，不应触发本 warning：{pure_srgb}"
    );
    let explicit_srgb = stroke(
        &mut workspace,
        "o_explicit_srgb",
        json!([0.47, 0.353, 0.235]),
        Some(json!({"r": 120, "g": 90, "b": 60})),
        Some("srgb"),
    );
    assert_eq!(explicit_srgb["ok"], json!(true), "{explicit_srgb}");
    assert!(
        !has_mixed_warning(&explicit_srgb),
        "显式 srgb 下两端同为 sRGB 字节，不应触发本 warning：{explicit_srgb}"
    );
    let defaulted = stroke(
        &mut workspace,
        "o_defaulted",
        json!([120, 90, 60]),
        Some(json!([0.5, 0.2, 0.2])),
        None,
    );
    assert_eq!(defaulted["ok"], json!(true), "{defaulted}");
    assert!(
        !has_mixed_warning(&defaulted),
        "不传空间时本 warning 不报（P4 的地盘）：{defaulted}"
    );
}

#[test]
fn mixed_pixels_equal_same_bytes_control() {
    let (_cleanup_a, mut mixed_ws) = workspace("mixed_px");
    let mixed = stroke(
        &mut mixed_ws,
        "o_a",
        json!([0.47, 0.353, 0.235]),
        Some(json!({"r": 120, "g": 90, "b": 60})),
        Some("linear"),
    );
    assert_eq!(mixed["ok"], json!(true), "{mixed}");
    assert!(has_mixed_warning(&mixed), "混写笔应带 warning：{mixed}");
    let (_cleanup_b, mut control_ws) = workspace("control_px");
    let control = stroke(
        &mut control_ws,
        "o_b",
        json!({"r": 182, "g": 160, "b": 133}),
        Some(json!({"r": 120, "g": 90, "b": 60})),
        Some("linear"),
    );
    assert_eq!(control["ok"], json!(true), "{control}");
    assert!(
        !has_mixed_warning(&control),
        "对照笔两端同族，不应带本 warning：{control}"
    );
    let pixels_a = mixed_ws
        .render_region_raw("doc_f5cs", Bbox::new(0.0, 0.0, 200.0, 200.0))
        .expect("渲染混写笔")
        .2;
    let pixels_b = control_ws
        .render_region_raw("doc_f5cs", Bbox::new(0.0, 0.0, 200.0, 200.0))
        .expect("渲染对照笔")
        .2;
    assert_eq!(
        pixels_a, pixels_b,
        "混写笔与端点字节相同的对照笔必须是同一解码：渲染像素逐字节相同"
    );
    assert!(
        mixed["painted_pixels"] == control["painted_pixels"]
            && mixed["ink_footprint_pixels"] == control["ink_footprint_pixels"]
            && mixed["max_channel_delta"] == control["max_channel_delta"],
        "像素派生回执量也应一致：{mixed} vs {control}"
    );
}
