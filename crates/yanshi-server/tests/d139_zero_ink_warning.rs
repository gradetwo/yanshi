//! **D139：落了墨但画面没变 ⇒ 必须给警告**（第 811 轮；用 `qoder` 给的调用复现 ✓）
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, Profile, ToolContext, ToolRegistry, Workspace};
/// **测试结束即删掉临时目录** ✓（第 814 轮；`/tmp` 是 1.9 GB 的 tmpfs ✓）
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn setup(tag: &str) -> Workspace {
    let root = std::env::temp_dir().join(format!("yanshi_d139_{tag}_{}", std::process::id()));
    let _cleanup = Cleanup(root.clone());
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("建根");
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets");
    let mut workspace = Workspace::with_file_store(root, DocumentSettings::default())
        .expect("落盘工作区")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(
            NewDocument::new("doc_d139", 800, 800)
                .with_background(json!({"r": 128, "g": 128, "b": 128, "a": 255})),
            "human:1",
            "s",
        )
        .expect("create_document");
    workspace
}

#[test]
fn a_stroke_that_leaves_the_picture_untouched_says_so() {
    let mut workspace = setup("silent");
    let registry = ToolRegistry::with_profiles(&Profile::ALL);
    let mut ctx = ToolContext::new(&mut workspace, "doc_d139", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 8_000);
    let quiet = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "layer_default", "object_id": "o_d139",
            "brush": "oil-06-paint",
            "points": [[400.0, 400.0, 0.9], [400.5, 400.0, 0.8]],
            "size": 2.0,
            "color": {"r": 132, "g": 132, "b": 132, "a": 255},
            "color_to": {"r": 130, "g": 130, "b": 130, "a": 255},
            "opacity": 0.35,
            "hardness": 0.62,
            "humanize": false,
            "brush_params": {"dabs_per_actual_radius": 3.0, "dabs_per_basic_radius": 3.0},
        }),
    );
    assert_eq!(quiet["ok"], json!(true), "这组参数是合法的：{quiet}");
    assert!(
        quiet["ink_footprint_pixels"].as_u64().unwrap_or(0) > 0,
        "这一笔确实落了墨（足迹 > 0）：{quiet}"
    );
    assert_eq!(
        quiet["max_channel_delta"],
        json!(0),
        "而画面一个像素都没变（这正是静默零墨）：{quiet}"
    );
    let notes: Vec<String> = quiet["warnings"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let warning = notes.join(" / ");
    assert!(
        warning.contains("落了") && warning.contains("画面"),
        "落了墨但画面没变时必须给警告，且要说清这两件事：{quiet}"
    );

    let mut ctx = ToolContext::new(&mut workspace, "doc_d139", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 8_000);
    let loud = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "layer_default", "object_id": "o_loud",
            "brush": "8B_Pencil#1",
            "points": [[100.0, 100.0, 1.0], [200.0, 200.0, 1.0]],
            "size": 20.0,
            "color": {"r": 255, "g": 255, "b": 255},
        }),
    );
    assert_eq!(loud["ok"], json!(true), "{loud}");
    assert!(
        loud["max_channel_delta"].as_u64().unwrap_or(0) > 0,
        "对照笔必须真的改了画面：{loud}"
    );
    let loud_notes = loud["warnings"].as_array().map_or(0, Vec::len);
    assert_eq!(loud_notes, 0, "改了画面的一笔不许带这个警告：{loud}");
}
