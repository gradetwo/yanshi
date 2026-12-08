//! **`brush_stroke` 必须区分"印章面积"与"真正落墨"**（第 784 轮；外部 `qoder` D139 的可测量部分）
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
    let root = std::env::temp_dir().join(format!("yanshi_inkpx_{tag}_{}", std::process::id()));
    let _cleanup = Cleanup(root.clone());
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
        .create_document(NewDocument::new("doc_inkpx", 64, 64), "human:1", "s")
        .expect("create_document");
    workspace
}

fn stroke(workspace: &mut Workspace, object_id: &str, size: f64) -> serde_json::Value {
    let registry = ToolRegistry::with_profiles(&Profile::ALL);
    let mut ctx = ToolContext::new(workspace, "doc_inkpx", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "layer_default", "object_id": object_id,
            "brush": "8B_Pencil#1",
            "points": [[8.0, 8.0, 1.0], [40.0, 40.0, 1.0]],
            "size": size,
            "color": {"r": 200, "g": 20, "b": 20, "a": 255},
        }),
    )
}

#[test]
fn ink_pixels_never_exceeds_the_stamp_area_and_is_positive_for_an_opaque_stroke() {
    let mut workspace = setup("main");
    let thick = stroke(&mut workspace, "o_thick", 6.0);
    assert_eq!(thick["ok"], json!(true), "{thick}");
    let painted = thick["painted_pixels"].as_u64().expect("painted_pixels");
    let ink = thick["ink_footprint_pixels"]
        .as_u64()
        .expect("ink_footprint_pixels 必须存在（名字要量它真正量的东西）");
    assert_eq!(
        thick["ink_pixels"], thick["ink_footprint_pixels"],
        "`ink_pixels` 只是兼容别名，值必须与 `ink_footprint_pixels` 相同"
    );
    assert!(
        ink >= 1,
        "不透明的一笔 `ink_pixels` 必须 ≥1，实测 {ink}：{thick}"
    );
    assert!(
        ink <= painted,
        "`ink_pixels`({ink}) 不可能超过 `painted_pixels`({painted})：{thick}"
    );

    let thin = stroke(&mut workspace, "o_thin", 1.5);
    assert_eq!(thin["ok"], json!(true), "{thin}");
    let thin_painted = thin["painted_pixels"].as_u64().expect("painted_pixels");
    let thin_ink = thin["ink_footprint_pixels"]
        .as_u64()
        .expect("ink_footprint_pixels");
    assert!(
        thin_painted < painted,
        "细笔的印章面积应当更小（{thin_painted} vs {painted}）⇒ 两个字段都要随 size 动：{thin}"
    );
    assert!(
        thin_ink <= thin_painted,
        "`ink_pixels`({thin_ink}) 不可能超过 `painted_pixels`({thin_painted})：{thin}"
    );
}

/// **`color.a` 乘进整笔 opacity** ✓（P-19，paint-fix 期 7）。
#[test]
fn colour_alpha_multiplies_into_opacity() {
    let mut ws_opaque = setup("alpha_a255");
    let mut ws_no_alpha = setup("alpha_no_a");
    let mut ws_half = setup("alpha_a110");
    let mut ws_half_arr = setup("alpha_a110_arr");
    let mut ws_zero = setup("alpha_a0");
    let mut ws_grad = setup("alpha_grad");
    let registry = ToolRegistry::with_profiles(&Profile::ALL);
    let sample =
        |workspace: &mut Workspace, object: &str, color: serde_json::Value| -> serde_json::Value {
            let mut ctx = ToolContext::new(workspace, "doc_inkpx", "human:1", "s")
                .with_owner(true)
                .with_wait_for_render(true, 4_000);
            let out = registry.call(
                &mut ctx,
                "brush_stroke",
                &json!({
                    "layer_id": "layer_default", "object_id": object,
                    "brush": "8B_Pencil#1",
                    "points": [[8.0, 8.0, 1.0], [40.0, 40.0, 1.0]],
                    "size": 6.0,
                    "color": color,
                }),
            );
            assert_eq!(
                out["ok"],
                json!(true),
                "半透明也是合法请求（{object}）：{out}"
            );
            out
        };
    let opaque = sample(
        &mut ws_opaque,
        "o_a255",
        json!({"r": 200, "g": 20, "b": 20, "a": 255}),
    );
    let no_alpha = sample(
        &mut ws_no_alpha,
        "o_no_a",
        json!({"r": 200, "g": 20, "b": 20}),
    );
    for field in [
        "painted_pixels",
        "ink_footprint_pixels",
        "ink_mass",
        "max_channel_delta",
    ] {
        assert_eq!(
            opaque[field], no_alpha[field],
            "a=255 必须与不给 a 逐项相同（{field}）：{opaque} vs {no_alpha}"
        );
    }
    let half = sample(
        &mut ws_half,
        "o_a110",
        json!({"r": 200, "g": 20, "b": 20, "a": 110}),
    );
    assert_eq!(
        half["region"], opaque["region"],
        "半透明只改透明度，不改印章几何：{half} vs {opaque}"
    );
    let painted_opaque = opaque["painted_pixels"].as_u64().expect("painted_pixels");
    let painted_half = half["painted_pixels"].as_u64().expect("painted_pixels");
    assert!(
        painted_half <= painted_opaque && painted_opaque - painted_half <= 2,
        "半透明的 painted_pixels 只允许掩膜量化差（≤2），实测 {painted_half} vs {painted_opaque}：{half}"
    );
    let mass_opaque = opaque["ink_mass"].as_u64().expect("ink_mass");
    let mass_half = half["ink_mass"].as_u64().expect("ink_mass");
    assert!(
        mass_half > 0 && mass_half < mass_opaque,
        "a=110 的墨量应在 0 与不透明之间，实测 {mass_half} vs {mass_opaque}：{half}"
    );
    let delta_opaque = opaque["max_channel_delta"]
        .as_u64()
        .expect("max_channel_delta");
    let delta_half = half["max_channel_delta"]
        .as_u64()
        .expect("max_channel_delta");
    assert!(
        delta_half > 0 && delta_half < delta_opaque,
        "a=110 的色差应在 0 与不透明之间，实测 {delta_half} vs {delta_opaque}：{half}"
    );
    let half_array = sample(&mut ws_half_arr, "o_a110_arr", json!([200, 20, 20, 110]));
    assert_eq!(
        half_array["ink_mass"], half["ink_mass"],
        "数组式 a=110 的墨量应与对象式相同：{half_array} vs {half}"
    );
    let stroke_log_total = |workspace: &mut Workspace| -> u64 {
        let mut ctx = ToolContext::new(workspace, "doc_inkpx", "human:1", "s")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        registry.call(
            &mut ctx,
            "get_stroke_log",
            &json!({"doc_id": "doc_inkpx", "limit": 1}),
        )["total"]
            .as_u64()
            .unwrap_or(0)
    };
    let total_before = stroke_log_total(&mut ws_zero);
    let mut ctx = ToolContext::new(&mut ws_zero, "doc_inkpx", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    let clear = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "layer_default", "object_id": "o_a0",
            "brush": "8B_Pencil#1",
            "points": [[8.0, 8.0, 1.0], [40.0, 40.0, 1.0]],
            "size": 6.0,
            "color": {"r": 200, "g": 20, "b": 20, "a": 0},
        }),
    );
    assert_eq!(clear["ok"], json!(false), "a=0 的笔不应成功落下：{clear}");
    assert_eq!(
        clear["error_code"],
        json!("precondition_failed"),
        "a=0 应按零墨规矩拒绝：{clear}"
    );
    let detail = clear["context"]["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("opacity 是 0"),
        "a=0 的拒绝文案要说清是 opacity 为 0，不能误导去加长路径：{clear}"
    );
    assert_eq!(
        stroke_log_total(&mut ws_zero),
        total_before,
        "被拒的 a=0 笔不应留原子：{clear}"
    );
    if let Some(warnings) = half["warnings"].as_array() {
        assert!(
            warnings
                .iter()
                .all(|note| !note.as_str().unwrap_or_default().contains("被忽略")),
            "color.a 已生效，不应再报被忽略：{half}"
        );
    }
    let mut ctx = ToolContext::new(&mut ws_grad, "doc_inkpx", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    let gradient = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "layer_default", "object_id": "o_grad_a",
            "brush": "8B_Pencil#1",
            "points": [[8.0, 8.0, 1.0], [40.0, 40.0, 1.0]],
            "size": 6.0,
            "color": {"r": 200, "g": 20, "b": 20, "a": 255},
            "color_to": {"r": 20, "g": 20, "b": 200, "a": 0},
        }),
    );
    assert_eq!(gradient["ok"], json!(true), "{gradient}");
    let warnings = gradient["warnings"].as_array().cloned().unwrap_or_default();
    assert!(
        warnings
            .iter()
            .any(|note| note.as_str().unwrap_or_default().contains("color_to.a")),
        "color_to.a 仍被忽略，必须警告：{gradient}"
    );
}

/// **`max_channel_delta` 必须说清自己在哪个 regime 下量的**（第 808 轮；外部 `qoder` D193）
#[test]
fn max_channel_delta_names_the_regime_it_was_measured_in() {
    let mut workspace = setup("regime");
    let registry = ToolRegistry::with_profiles(&Profile::ALL);
    let mut ctx = ToolContext::new(&mut workspace, "doc_inkpx", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    let out = registry.call(
        &mut ctx,
        "brush_stroke",
        &json!({
            "layer_id": "layer_default", "object_id": "o_regime",
            "brush": "8B_Pencil#1",
            "points": [[8.0, 8.0, 1.0], [40.0, 40.0, 1.0]],
            "size": 6.0,
            "color": {"r": 200, "g": 20, "b": 20, "a": 255},
        }),
    );
    assert_eq!(out["ok"], json!(true), "{out}");
    let regime = out["delta_regime"].as_str().unwrap_or_default();
    let fed = out["fed_base"].as_bool().unwrap_or(false);
    let expected = if fed {
        "canvas_base"
    } else {
        "document_background_base"
    };
    assert_eq!(
        regime, expected,
        "`delta_regime` 必须与 `fed_base` 一致（fed_base={fed}）⇒ 否则调用方会把"
    );
    assert!(
        !regime.is_empty(),
        "`max_channel_delta` 旁边必须有 `delta_regime`（这是它唯一的 regime 说明）：{out}"
    );
}

/// **`max_channel_delta` 在没有基准时必须比**文档背景**，不是恒白 255**（第 809 轮）
#[test]
fn the_channel_delta_compares_against_the_document_background() {
    for (tag, doc, color, expect_low, weight_of_expectation) in [
        (
            "white_on_grey",
            "doc_bg_white",
            json!({"r": 255, "g": 255, "b": 255, "a": 255}),
            120u64,
            "纯白笔在灰底上必须报出真实改变",
        ),
        (
            "grey_on_grey",
            "doc_bg_grey",
            json!({"r": 128, "g": 128, "b": 128, "a": 255}),
            0u64,
            "同色笔必须报「没改变」",
        ),
    ] {
        let root = std::env::temp_dir().join(format!("yanshi_bg_{tag}_{}", std::process::id()));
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
                NewDocument::new(doc, 64, 64)
                    .with_background(json!({"r": 128, "g": 128, "b": 128, "a": 255})),
                "human:1",
                "s",
            )
            .expect("create_document");
        let registry = ToolRegistry::with_profiles(&Profile::ALL);
        let mut ctx = ToolContext::new(&mut workspace, doc, "human:1", "s")
            .with_owner(true)
            .with_wait_for_render(true, 4_000);
        let out = registry.call(
            &mut ctx,
            "brush_stroke",
            &json!({
                "layer_id": "layer_default", "object_id": format!("o_{tag}"),
                "brush": "8B_Pencil#1",
                "points": [[8.0, 8.0, 1.0], [40.0, 40.0, 1.0]],
                "size": 6.0,
                "color": color,
            }),
        );
        assert_eq!(out["ok"], json!(true), "{out}");
        let delta = out["max_channel_delta"]
            .as_u64()
            .expect("max_channel_delta");
        if expect_low == 0 {
            assert!(
                delta <= 2,
                "与背景同色的笔**什么都没改变**，delta 必须接近 0，实测 {delta} ⇒ {weight_of_expectation}: {out}"
            );
        } else {
            assert!(
                delta >= expect_low,
                "纯白笔在 128 灰底上真实改变约 127，delta 必须 ≥ {expect_low}，实测 {delta} ⇒ {weight_of_expectation}: {out}"
            );
        }
    }
}

/// **预览回执与提交回执用同一套字段**（第 832 轮；外部 §7 第 10 条"没有公共词汇"）
#[test]
fn swatch_items_carry_the_same_ink_fields_as_a_committed_stroke() {
    let mut workspace = setup("swatch_ink");
    let registry = ToolRegistry::with_profiles(&Profile::ALL);
    let mut ctx = ToolContext::new(&mut workspace, "doc_inkpx", "human:1", "s")
        .with_owner(true)
        .with_wait_for_render(true, 4_000);
    let out = registry.call(
        &mut ctx,
        "swatch_brush_strokes",
        &json!({
            "brushes": ["8B_Pencil#1", "oil-06-paint"],
            "size": 12.0,
            "colors": [{"r": 200, "g": 20, "b": 20, "a": 255}],
            "preview_size": "64",
        }),
    );
    assert_eq!(
        out["ok"],
        json!(true),
        "swatch 必须成功：{}",
        out["context"]["detail"]
    );
    let items = out["swatches"].as_array().expect("回执里必须有 swatches");
    assert!(!items.is_empty(), "{out}");
    let mut checked = 0;
    for item in items {
        if item["ok"] != json!(true) {
            continue;
        }
        checked += 1;
        let footprint = item["ink_footprint_pixels"]
            .as_u64()
            .unwrap_or_else(|| panic!("swatch 项缺 ink_footprint_pixels：{item}"));
        let alias = item["ink_pixels"]
            .as_u64()
            .unwrap_or_else(|| panic!("swatch 项缺 ink_pixels 别名：{item}"));
        assert_eq!(footprint, alias, "别名必须与主字段同值：{item}");
        let regime = item["delta_regime"].as_str().unwrap_or_default();
        assert!(
            ["canvas_base", "document_background_base", "white_base"].contains(&regime),
            "swatch 项的 delta_regime 必须是三值之一，实测 {regime:?}：{item}"
        );
        if let Some(painted) = item["painted_pixels"].as_u64() {
            assert!(
                footprint <= painted,
                "足迹不可能超过印章面积（footprint={footprint}, painted={painted}）：{item}"
            );
        }
        assert!(
            footprint > 0,
            "不透明的笔刷预览里，足迹必须 > 0（否则这个字段是恒零的安慰剂）：{item}"
        );
    }
    assert!(
        checked > 0,
        "至少要有一项成功，否则这条判据什么也没验：{out}"
    );
}
