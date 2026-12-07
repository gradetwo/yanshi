//! **`.myb` 笔刷落笔** ✓（用户裁定采纳 Hokusai ✓；这是把 196 支现成笔刷接进来的那一步 ✓）。
//!
//! **为什么要单独测** ✓：这是**第二条笔触引擎** ✓与我们自己的介质插件 ABI 并列 ✓；
//! 两者都汇进**同一个提交路径**（`store().put` → `import_image` ✓）⇒ 提交语义只有一份 ✓，
//! 但**点 → 墨**这一段是 Hokusai 的事 ✓ ⇒ 必须有我们自己的断言把它钉住 ✓。

mod common;
use common::{registry};
use serde_json::json;
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

/// **跑完即删临时目录** ✓（第 817 轮；`/tmp` 是 1.9 GB tmpfs ✓，夹具留着会写满 ✓）
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}


fn temp_dir(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("yanshi_brush_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

/// 落盘工作区 + 内置资产目录指向**仓库里的 `assets/`** ✓（测的就是**真会发出去的那批笔刷** ✓）。
fn workspace(root: &std::path::Path) -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("落盘工作区应当能建")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(
            NewDocument::new("doc_brush", 400, 200),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

fn call(workspace: &mut Workspace, tool: &str, args: serde_json::Value) -> serde_json::Value {
    let mut ctx = ToolContext::new(workspace, "doc_brush", "human:1", "session:test");
    registry().call(&mut ctx, tool, &args)
}

/// **一笔 .myb 笔刷真的落下墨** ✓，而且**稀疏控制点之间被补间了** ✓
#[test]
fn a_sparse_myb_stroke_paints_a_continuous_band() {
    let root = temp_dir("continuous");
    let _cleanup_1 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let made = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "b1", "brush": "2B_pencil", "size": 24,
            "points": [[40.0, 60.0, 0.4], [200.0, 120.0, 0.9], [360.0, 70.0, 0.4]]
        }),
    );
    assert_eq!(made["ok"], json!(true), "{made}");
    let steps = made["steps"].as_u64().unwrap_or(0);
    assert!(steps > 100, "稀疏三点应当被细分成很多步：{made}");
    let painted = made["painted_pixels"].as_u64().unwrap_or(0);
    assert!(painted > 1000, "应当落下可观的像素：{made}");
    let region = &made["region"];
    assert!(
        region["w"].as_i64().unwrap_or(0) > 300,
        "区域应当横跨整条控制点：{made}"
    );
}

/// **同一笔两次 ⇒ 逐字节相同** ✓（确定性 ✓ —— 这是本项目的硬要求 ✓）。
#[test]
fn the_same_stroke_is_byte_identical_twice() {
    let root = temp_dir("determinism");
    let _cleanup_2 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let args = json!({
        "layer_id": "L", "brush": "2B_pencil", "size": 20,
        "points": [[30.0, 50.0, 0.5], [170.0, 90.0, 0.8]]
    });
    let first = call(&mut workspace, "brush_stroke", args.clone());
    let mut second_args = args.clone();
    second_args["object_id"] = json!("b2");
    let second = call(&mut workspace, "brush_stroke", second_args);
    assert_eq!(first["ok"], json!(true), "{first}");
    assert_eq!(second["ok"], json!(true), "{second}");
    assert_eq!(
        first["region"], second["region"],
        "同参数的落笔区域应当一致"
    );
    assert_eq!(
        first["painted_pixels"], second["painted_pixels"],
        "同参数的落笔像素数应当一致（Hokusai 是确定性的 ✓）"
    );
}

/// **找不到笔刷时，要列出可用的名字** ✓（调用方靠错误文本自我纠正 ✓）。
#[test]
fn an_unknown_brush_lists_what_is_available() {
    let root = temp_dir("unknown");
    let _cleanup_3 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    let got = call(
        &mut workspace,
        "brush_stroke",
        json!({ "layer_id": "L", "brush": "no_such_brush", "points": [[10.0, 10.0, 0.5]] }),
    );
    assert_eq!(got["ok"], json!(false), "{got}");
    assert_eq!(got["error_code"], json!("reference_not_found"), "{got}");
    let detail = got["context"]["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("2B_pencil") || detail.contains(".myb"),
        "要列出可用笔刷：{detail}"
    );
}

/// **用户导入的笔刷要能覆盖内置的** ✓（缓存优先 ✓ —— 与列举时的优先级一致 ✓）。
#[test]
fn a_brush_imported_into_the_cache_shadows_the_bundled_one() {
    let root = temp_dir("shadow");
    let _cleanup_4 = Cleanup(root.clone());
    let source = root.join("incoming");
    std::fs::create_dir_all(&source).unwrap();
    let origin =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/brushes/2B_pencil.myb");
    std::fs::copy(&origin, source.join("mine.myb")).unwrap();
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let imported = call(
        &mut workspace,
        "import_asset",
        json!({ "kind": "brush", "name": "mine.myb", "path": source.join("mine.myb").display().to_string() }),
    );
    assert_eq!(imported["ok"], json!(true), "{imported}");
    let made = call(
        &mut workspace,
        "brush_stroke",
        json!({ "layer_id": "L", "brush": "mine", "size": 18, "points": [[20.0, 30.0, 0.6], [120.0, 60.0, 0.6]] }),
    );
    assert_eq!(made["ok"], json!(true), "导入的笔刷应当能直接落笔：{made}");
    assert_eq!(made["brush"], json!("mine.myb"), "{made}");
}

/// **关于"某些笔刷画不出来"这条旧测试** ✓ —— 它被**证据推翻了** ✗，所以删掉 ✓。
///
#[test]
fn a_smudge_brush_is_deterministic_and_works_over_paint() {
    //
    let run = |name: &str| -> (u64, Vec<u8>) {
        let root = temp_dir(name);
        let _cleanup_5 = Cleanup(root.clone());
        let mut workspace = workspace(&root);
        assert_eq!(
            call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
            json!(true)
        );
        let base = call(
            &mut workspace,
            "brush_stroke",
            json!({
                "layer_id": "L", "object_id": "base1", "brush": "classic-knife", "size": 40,
                "points": [[40.0, 60.0, 0.9], [200.0, 60.0, 0.9]]
            }),
        );
        assert_eq!(base["ok"], json!(true), "{base}");
        let smudged = call(
            &mut workspace,
            "brush_stroke",
            json!({
                "layer_id": "L", "object_id": "smudge1", "brush": "ramon-Knife", "size": 40,
                "points": [[60.0, 60.0, 0.9], [180.0, 66.0, 0.9]]
            }),
        );
        assert_eq!(
            smudged["ok"],
            json!(true),
            "有东西可抹时涂抹必须能用：{smudged}"
        );
        let painted = smudged["painted_pixels"].as_u64().unwrap_or(0);
        assert!(painted > 0, "涂抹应当真的改动像素：{smudged}");
        let (_w, _h, pixels) = workspace
            .document_mut("doc_brush")
            .unwrap()
            .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 400.0, 200.0))
            .expect("区域渲染应成功");
        (painted, pixels)
    };
    let (first_painted, first_pixels) = run("smudge_det_a");
    let (second_painted, second_pixels) = run("smudge_det_b");
    assert_eq!(
        first_pixels, second_pixels,
        "同样的输入必须给出**逐字节相同**的画面（涂抹是确定性的 ✓，不是随机噪声 ✗）"
    );
    assert_eq!(
        first_painted, second_painted,
        "同样的输入必须改动同样多的像素（确定性 ✓）"
    );
}

/// **`brush_stroke` 能设颜色** ✓（AI 实测报的 P0 缺口 ✓）—— **判据必须是"两色不同"** ✗。
///
#[test]
fn brush_stroke_accepts_a_colour_and_two_colours_differ() {
    let root = temp_dir("colour");
    let _cleanup_6 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let paint =
        |workspace: &mut Workspace, object: &str, colour: serde_json::Value| -> (f64, f64, f64) {
            let layer = format!("L_{object}");
            assert_eq!(
                call(workspace, "create_layer", json!({ "layer_id": layer }))["ok"],
                json!(true)
            );
            let made = call(
                workspace,
                "brush_stroke",
                json!({
                    "layer_id": layer, "object_id": object, "brush": "100%_Opaque", "size": 30,
                    "color": colour,
                    "points": [[30.0, 40.0, 0.9], [150.0, 40.0, 0.9]]
                }),
            );
            assert_eq!(made["ok"], json!(true), "带 color 的一笔应当成功：{made}");
            let path = root.join(format!("{object}.png"));
            assert_eq!(
                call(
                    workspace,
                    "export_png",
                    json!({ "path": path.display().to_string(), "layer_id": layer })
                )["ok"],
                json!(true)
            );
            let (_w, _h, rgba) =
                yanshi_render::png::decode_png(&std::fs::read(&path).unwrap()).unwrap();
            let (mut r, mut g, mut b, mut count) = (0f64, 0f64, 0f64, 0f64);
            for pixel in rgba.chunks(4) {
                if pixel[0] == 255 && pixel[1] == 255 && pixel[2] == 255 {
                    continue; // **白底会把均值拉平** ✗（老坑 ✓）
                }
                r += f64::from(pixel[0]);
                g += f64::from(pixel[1]);
                b += f64::from(pixel[2]);
                count += 1.0;
            }
            assert!(count > 0.0, "这一笔应当留下像素（{object}）");
            (r / count, g / count, b / count)
        };
    let warm = paint(
        &mut workspace,
        "warm",
        json!({"r": 220, "g": 30, "b": 30, "a": 255}),
    );
    let cool = paint(
        &mut workspace,
        "cool",
        json!({"r": 30, "g": 30, "b": 220, "a": 255}),
    );
    eprintln!(
        "  颜色口径：红笔 R={:.1} G={:.1} B={:.1} ／ 蓝笔 R={:.1} G={:.1} B={:.1}",
        warm.0, warm.1, warm.2, cool.0, cool.1, cool.2
    );
    let difference = (warm.0 - cool.0).abs() + (warm.2 - cool.2).abs();
    assert!(
        difference > 60.0,
        "红笔与蓝笔必须明显不同 ✗（实测差 {difference:.1} ⇒ 颜色没被采纳 ✗）"
    );
    assert!(
        warm.0 > warm.2 + 60.0,
        "红笔的 R 应当最大 ✓（实测 {:?}）",
        warm
    );
    assert!(
        cool.2 > cool.0 + 60.0,
        "蓝笔的 B 应当最大 ✓（实测 {:?}）",
        cool
    );
}

/// **`color` 与 `size` 相互独立** ✓ —— **只给颜色、不给 `size`** 时颜色也必须生效 ✓。
///
/// ⇒ 只给 `color` 不给 `size` 时颜色被**静默丢掉** ✗：返回 `ok` ✓、画面用的是 `.myb` 自带色 ✗
/// —— 正是"返回 ok 却没有效果" ✓。判据与上一条同形 ✓：
///
#[test]
fn brush_stroke_colours_without_a_size() {
    let root = temp_dir("colour_no_size");
    let _cleanup_7 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    let paint =
        |workspace: &mut Workspace, object: &str, colour: serde_json::Value| -> (usize, usize) {
            let layer = format!("L_{object}");
            assert_eq!(
                call(workspace, "create_layer", json!({ "layer_id": layer }))["ok"],
                json!(true)
            );
            let made = call(
                workspace,
                "brush_stroke",
                json!({
                    "layer_id": layer, "object_id": object, "brush": "100%_Opaque",
                    "color": colour,
                    "points": [[30.0, 40.0, 0.9], [150.0, 40.0, 0.9]]
                }),
            );
            assert_eq!(
                made["ok"],
                json!(true),
                "只给颜色不给 size 也应当成功：{made}"
            );
            let (_w, _h, rgba) = workspace
                .render_region_raw_layer(
                    "doc_brush",
                    yanshi_core::Bbox::new(0.0, 0.0, 400.0, 200.0),
                    &layer,
                )
                .expect("区域渲染应成功");
            let (mut red_ink, mut blue_ink) = (0usize, 0usize);
            for pixel in rgba.chunks_exact(4) {
                let (r, g, b) = (
                    i32::from(pixel[0]),
                    i32::from(pixel[1]),
                    i32::from(pixel[2]),
                );
                if r > g + 40 && r > b + 40 {
                    red_ink += 1;
                }
                if b > r + 40 && b > g + 40 {
                    blue_ink += 1;
                }
            }
            (red_ink, blue_ink)
        };
    let (warm_red, warm_blue) = paint(&mut workspace, "nosize_warm", json!("#dc1e1e"));
    let (cool_red, cool_blue) = paint(&mut workspace, "nosize_cool", json!("#1e1edc"));
    eprintln!(
        "  不给 size 的颜色口径：红笔 偏红像素={warm_red} 偏蓝像素={warm_blue} ／ \
         蓝笔 偏红像素={cool_red} 偏蓝像素={cool_blue}"
    );
    assert!(
        warm_red > 0 && cool_blue > 0,
        "两种颜色都应当真的落到画面上 ✗（红笔偏红 {warm_red} ✓、蓝笔偏蓝 {cool_blue} ✓）"
    );
    assert_eq!(
        (warm_blue, cool_red),
        (0, 0),
        "方向不对：红笔里出现了偏蓝像素 {warm_blue} ✗ / 蓝笔里出现了偏红像素 {cool_red} ✗"
    );
}

/// **笔触不许把"区域矩形"烘进对象** ✓ —— 用户报的「`Flat2#1` 画叶子出矩形 artifact」的确切形状 ✓。
///
#[test]
fn a_stroke_does_not_bake_its_region_rectangle_into_the_object() {
    let root = temp_dir("no_bake");
    let _cleanup_8 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    assert_eq!(
        call(
            &mut workspace,
            "draw_shape",
            json!({
                "layer_id": "L", "object_id": "bar1",
                "data": {
                    "geometry": {"kind": "rect", "bbox": {"x": 60, "y": 33, "w": 80, "h": 2}},
                    "color": {"r": 0, "g": 255, "b": 0, "a": 255}
                }
            })
        )["ok"],
        json!(true)
    );
    let made = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "pen1", "brush": "2B_pencil", "size": 6,
            "points": [[50.0, 40.0, 0.9], [150.0, 40.0, 0.9]]
        }),
    );
    assert_eq!(made["ok"], json!(true), "{made}");

    let area =
        made["region"]["w"].as_f64().unwrap_or(0.0) * made["region"]["h"].as_f64().unwrap_or(0.0);
    let painted = made["painted_pixels"].as_f64().unwrap_or(0.0);
    assert!(
        painted < area,
        "整个区域都被背进了对象 ✗（painted={painted} 区域面积={area}）\
         —— 那正是「矩形 artifact」的来源 ✓"
    );

    assert_eq!(
        call(
            &mut workspace,
            "delete_object",
            json!({ "object_id": "bar1" })
        )["ok"],
        json!(true)
    );
    let (_w, _h, rgba) = workspace
        .document_mut("doc_brush")
        .unwrap()
        .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 400.0, 200.0))
        .expect("区域渲染应成功");
    let mut barish = 0;
    for y in 33..35 {
        for x in 60..140 {
            let at = (y * 400 + x) * 4;
            let (r, g, b, a) = (
                rgba[at] as i32,
                rgba[at + 1] as i32,
                rgba[at + 2] as i32,
                rgba[at + 3],
            );
            if a > 40 && r.abs() <= 8 && (g - 255).abs() <= 8 && b.abs() <= 8 {
                barish += 1;
            }
        }
    }
    assert!(
        barish * 10 <= 160,
        "底下的绿条被复制成了**矩形幽灵** ✗（原本 160 个绿像素里还剩 {barish} 个 ✓）\
         —— 笔触对象里背着一份底图 ✓"
    );
}

/// **靠近画布边缘的涂抹必须照样能用** ✓ —— 区域越界时要**裁到画布内** ✓，而不是整块跳过 ✗。
///
#[test]
fn a_smudge_brush_works_at_the_canvas_edge_too() {
    let root = temp_dir("smudge_edge");
    let _cleanup_9 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let base = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "base_edge", "brush": "classic-knife", "size": 30,
            "points": [[60.0, 8.0, 0.9], [200.0, 8.0, 0.9]]
        }),
    );
    assert_eq!(base["ok"], json!(true), "{base}");
    let edge = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "smudge_edge", "brush": "ramon-Knife", "size": 30,
            "points": [[70.0, 8.0, 0.9], [190.0, 12.0, 0.9]]
        }),
    );
    assert_eq!(
        edge["ok"],
        json!(true),
        "贴边的涂抹也必须能用（不许因为区域越界就跳过底图 ✗）：{edge}"
    );
    let edge_painted = edge["painted_pixels"].as_u64().unwrap_or(0);
    assert!(edge_painted > 0, "贴边的涂抹应当真的改动像素：{edge}");

    let base_middle = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "base_middle", "brush": "classic-knife", "size": 30,
            "points": [[60.0, 100.0, 0.9], [200.0, 100.0, 0.9]]
        }),
    );
    assert_eq!(base_middle["ok"], json!(true), "{base_middle}");
    let middle = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "smudge_middle", "brush": "ramon-Knife", "size": 30,
            "points": [[70.0, 100.0, 0.9], [190.0, 104.0, 0.9]]
        }),
    );
    assert_eq!(middle["ok"], json!(true), "{middle}");
    assert!(
        middle["painted_pixels"].as_u64().unwrap_or(0) > 0,
        "画布中间的涂抹应当真的改动像素：{middle}"
    );
    for value in [&edge, &middle] {
        let region = &value["region"];
        assert!(
            region["x"].as_f64().unwrap_or(-1.0) >= 0.0
                && region["y"].as_f64().unwrap_or(-1.0) >= 0.0,
            "对象区域不许越出画布左上角：{value}"
        );
    }
}

/// **一笔多色（Loaded Brush）** ✓ —— 用户："一笔一色，花瓣渐变只能分两笔，交界硬" ✗。
///
#[test]
fn brush_stroke_ramps_from_one_colour_to_another() {
    let root = temp_dir("ramp");
    let _cleanup_10 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let ramped = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "ramp1", "brush": "100%_Opaque", "size": 24,
            "color": {"r": 255, "g": 0, "b": 0, "a": 255},
            "color_to": {"r": 0, "g": 0, "b": 255, "a": 255},
            "points": [[40.0, 60.0, 0.9], [360.0, 60.0, 0.9]]
        }),
    );
    assert_eq!(ramped["ok"], json!(true), "{ramped}");
    let objects = call(&mut workspace, "list_objects", json!({}));
    assert_eq!(
        objects["count"],
        json!(1),
        "一笔多色必须还是**一个**对象：{objects}"
    );

    let (_w, _h, pixels) = workspace
        .document_mut("doc_brush")
        .unwrap()
        .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 400.0, 200.0))
        .expect("区域渲染应成功");
    let mut reds = Vec::new();
    let mut blues = Vec::new();
    for band in 0..8 {
        let x0 = 40 + band * 40;
        let (mut r_sum, mut b_sum, mut count) = (0f64, 0f64, 0f64);
        for y in 0..200 {
            for x in x0..(x0 + 40).min(400) {
                let at = (y * 400 + x) * 4;
                let (r, g, b, a) = (pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]);
                if a < 40 || (r > 245 && g > 245 && b > 245) {
                    continue; // 透明 / 白底都不算墨 ✓。
                }
                r_sum += f64::from(r);
                b_sum += f64::from(b);
                count += 1.0;
            }
        }
        assert!(count > 0.0, "第 {band} 段应当有墨 ✓");
        reds.push(r_sum / count);
        blues.push(b_sum / count);
    }
    eprintln!("  一笔多色 红分量: {reds:?}");
    eprintln!("  一笔多色 蓝分量: {blues:?}");
    let falling = (0..7).filter(|i| reds[*i] > reds[i + 1] + 1.0).count();
    let rising = (0..7).filter(|i| blues[i + 1] > blues[*i] + 1.0).count();
    assert!(
        falling >= 4 && rising >= 4,
        "整笔必须**沿长度从红走到蓝** ✗（实测 红下降 {falling}/7 ✓、蓝上升 {rising}/7 ✓）"
    );

    let plain = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "plain1", "brush": "100%_Opaque", "size": 24,
            "color": {"r": 255, "g": 0, "b": 0, "a": 255},
            "points": [[40.0, 120.0, 0.9], [360.0, 120.0, 0.9]]
        }),
    );
    assert_eq!(plain["ok"], json!(true), "{plain}");
    let again = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "plain2", "brush": "100%_Opaque", "size": 24,
            "color": {"r": 255, "g": 0, "b": 0, "a": 255},
            "points": [[40.0, 120.0, 0.9], [360.0, 120.0, 0.9]]
        }),
    );
    assert_eq!(again["ok"], json!(true), "{again}");
    assert_eq!(
        plain["painted_pixels"], again["painted_pixels"],
        "同一条单色笔触两次必须一致（默认路径没被多色改坏 ✓）"
    );
}

/// **只给 `color_to`、不给 `color` ⇒ 明确拒绝** ✓（起点色**不猜** ✗ —— 猜错就是"界面与画面不一致" ✓）。
#[test]
fn brush_stroke_refuses_colour_to_without_colour() {
    let root = temp_dir("ramp_no_from");
    let _cleanup_11 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let refused = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "brush": "100%_Opaque", "size": 20,
            "color_to": {"r": 0, "g": 0, "b": 255, "a": 255},
            "points": [[40.0, 60.0, 0.9], [200.0, 60.0, 0.9]]
        }),
    );
    assert_eq!(refused["ok"], json!(false), "只给末端色必须拒绝：{refused}");
    let detail = refused["context"]["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("color_to") && detail.contains("color"),
        "错误要说清「必须同时给 color」：{detail}"
    );
}

/// **半透明笔触必须存"纯色 + 低 alpha"** ✓ —— 不许把颜色按覆盖度**预乘**进 RGB ✗。
///
#[test]
fn a_semi_transparent_stroke_stores_the_pure_colour_not_a_premultiplied_one() {
    let root = temp_dir("premultiply");
    let _cleanup_12 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    let probe = |workspace: &mut Workspace, object: &str, size: f64| -> (u8, u8, u8, u8) {
        assert_eq!(
            call(workspace, "create_layer", json!({ "layer_id": object }))["ok"],
            json!(true)
        );
        let made = call(
            workspace,
            "brush_stroke",
            json!({
                "layer_id": object, "object_id": object, "brush": "Round", "size": size,
                "color": {"r": 255, "g": 0, "b": 0, "a": 255},
                "points": [[40.0, 60.0, 1.0], [120.0, 60.0, 1.0]]
            }),
        );
        assert_eq!(made["ok"], json!(true), "{made}");
        let got = call(workspace, "get_object", json!({ "object_id": object }));
        let blob = got["data"]["bitmap"]["blob_hash"]
            .as_str()
            .expect("画笔笔触应当带 bitmap.blob_hash")
            .to_owned();
        let hash: yanshi_core::BlobHash = blob.parse().expect("blob 地址应当能解析");
        let pixels = workspace.store().get(&hash).expect("对象 blob 应当取得到");
        let mut best = (0i32, 0u8, [0u8; 3]);
        for pixel in pixels.chunks_exact(4) {
            let (r, g, b, a) = (pixel[0], pixel[1], pixel[2], pixel[3]);
            let saturation = i32::from(r.max(g).max(b)) - i32::from(r.min(g).min(b));
            if a > 0 && saturation >= best.0 {
                best = (saturation, a, [r, g, b]);
            }
        }
        (best.2[0], best.2[1], best.2[2], best.1)
    };
    let (r1, g1, b1, a1) = probe(&mut workspace, "thin", 24.0);
    let (r2, g2, b2, a2) = probe(&mut workspace, "thick", 60.0);
    eprintln!("  半透明笔触最饱和像素：细 {r1},{g1},{b1} a={a1} ／ 粗 {r2},{g2},{b2} a={a2}");
    for (r, g, b, a, label) in [(r1, g1, b1, a1, "细"), (r2, g2, b2, a2, "粗")] {
        assert!(
            r > 240 && g < 16 && b < 16,
            "{label}笔最饱和的像素应当是**纯红** ✗（实测 rgb=({r},{g},{b}) alpha={a} ⇒ 颜色被预乘进 RGB 了 ✓）"
        );
    }
    assert!(
        a1 > 0 && a2 > 0,
        "两条笔触都应当有墨 ✓（实测 alpha {a1} / {a2}）"
    );
}

/// **`brush_stroke` 的 `opacity` / `hardness` 真的进到引擎** ✓ ——
///
/// **判据（两条都能红 ✓，都不看"返回 ok"✗）**：
#[test]
fn brush_stroke_opacity_and_hardness_reach_the_engine() {
    let root = temp_dir("opacity_hardness");
    let _cleanup_13 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    let probe = |workspace: &mut Workspace, object: &str, extra: serde_json::Value| -> f64 {
        assert_eq!(
            call(workspace, "create_layer", json!({ "layer_id": object }))["ok"],
            json!(true)
        );
        let mut args = json!({
            "layer_id": object, "object_id": object, "brush": "100%_Opaque", "size": 40,
            "color": {"r": 255, "g": 0, "b": 0, "a": 255},
            "points": [[40.0, 60.0, 1.0], [160.0, 60.0, 1.0]]
        });
        for (key, value) in extra.as_object().cloned().unwrap_or_default() {
            args[key] = value;
        }
        let made = call(workspace, "brush_stroke", args);
        assert_eq!(made["ok"], json!(true), "{made}");
        let got = call(workspace, "get_object", json!({ "object_id": object }));
        let hash: yanshi_core::BlobHash = got["data"]["bitmap"]["blob_hash"]
            .as_str()
            .expect("画笔笔触应当带 bitmap.blob_hash")
            .parse()
            .expect("blob 地址应当能解析");
        let pixels = workspace.store().get(&hash).expect("对象 blob 应当取得到");
        let mut total = 0f64;
        let mut count = 0f64;
        for pixel in pixels.chunks_exact(4) {
            if pixel[3] > 0 {
                total += f64::from(pixel[3]);
                count += 1.0;
            }
        }
        total / count.max(1.0)
    };
    let opaque = probe(&mut workspace, "full", json!({"opacity": 1.0}));
    let faint = probe(&mut workspace, "quarter", json!({"opacity": 0.25}));
    eprintln!("  opacity：1.0 ⇒ 平均 alpha {opaque:.1} ／ 0.25 ⇒ {faint:.1}");
    assert!(
        faint < opaque * 0.9,
        "opacity 0.25 必须明显淡于 1.0 ✗（实测 {opaque:.1} ⇒ {faint:.1}）"
    );
    let hard = probe(&mut workspace, "hard", json!({"hardness": 1.0}));
    let soft = probe(&mut workspace, "soft", json!({"hardness": 0.3}));
    eprintln!("  hardness：1.0 ⇒ 平均 alpha {hard:.1} ／ 0.3 ⇒ {soft:.1}");
    assert!(
        soft < hard,
        "软边（hardness 0）的平均 alpha 应当低于硬边 ✗（实测 {hard:.1} ⇒ {soft:.1}）"
    );
}

/// **落笔位置就是调用方要的位置** ✓ —— 外部 MCP 报告连着两轮说"坐标非线性偏移"✗，
///
#[test]
fn a_stroke_lands_exactly_where_the_caller_asked() {
    let root = temp_dir("lands_where_asked");
    let _cleanup_14 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let made = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "placed", "brush": "Round", "size": 40,
            "color": {"r": 0, "g": 0, "b": 0},
            "points": [[150.0, 100.0, 1.0], [170.0, 100.0, 1.0], [190.0, 100.0, 1.0]]
        }),
    );
    assert_eq!(made["ok"], json!(true), "{made}");
    let document = workspace.document_mut("doc_brush").unwrap();
    let (width, height, pixels) = document
        .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, 400.0, 200.0))
        .expect("区域渲染应成功");
    assert_eq!((width, height), (400, 200));
    let mut count = 0f64;
    let mut sum_x = 0f64;
    let mut sum_y = 0f64;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (index, pixel) in pixels.chunks_exact(4).enumerate() {
        let (r, g, b, a) = (pixel[0], pixel[1], pixel[2], pixel[3]);
        if a <= 32 || (r > 245 && g > 245 && b > 245) {
            continue;
        }
        let (x, y) = ((index % 400) as f64, (index / 400) as f64);
        count += 1.0;
        sum_x += x;
        sum_y += y;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    assert!(count > 0.0, "这一笔应当真的落下墨 ✓");
    let (cx, cy) = (sum_x / count, sum_y / count);
    eprintln!(
        "  落笔位置：质心 ({cx:.1}, {cy:.1})，包围盒 [{min_x:.0},{min_y:.0}]–[{max_x:.0},{max_y:.0}]，墨 {count:.0} 像素"
    );
    assert!(
        (cx - 170.0).abs() <= 3.0 && (cy - 100.0).abs() <= 3.0,
        "墨的质心必须落在 (170,100) ± 3px ✗（实测 ({cx:.1}, {cy:.1})）"
    );
    assert!(
        min_x >= 130.0 && max_x <= 215.0 && min_y >= 80.0 && max_y <= 122.0,
        "墨的包围盒必须落在笔迹 ± 半个笔尖之内 ✗（实测 [{min_x:.0},{min_y:.0}]–[{max_x:.0},{max_y:.0}]）"
    );
}

/// **整条笔迹在画布外 ⇒ 必须报"坐标在画布外"，不许报"换一支笔刷"** ✗。
///
#[test]
fn a_stroke_entirely_outside_the_canvas_says_so_instead_of_blaming_the_brush() {
    let root = temp_dir("outside_canvas");
    let _cleanup_15 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let made = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "outside", "brush": "Round", "size": 24,
            "color": {"r": 0, "g": 0, "b": 0},
            "points": [[600.0, 400.0, 1.0], [700.0, 400.0, 1.0]]
        }),
    );
    let detail = made["context"]["detail"].as_str().unwrap_or("").to_owned();
    eprintln!("  画布外落笔的错误：{detail}");
    assert_eq!(made["ok"], json!(false), "整条在画布外不该静默成功：{made}");
    assert!(
        detail.contains("400") && detail.contains("200"),
        "错误里必须写出**画布尺寸**（400×200）✗：{detail}"
    );
    assert!(
        detail.contains("范围") && detail.contains("坐标"),
        "错误里必须写出**笔迹范围**并点明这是坐标问题（让调用方一眼能改 ✓）：{detail}"
    );
    assert!(
        !detail.contains("换一支笔刷"),
        "不许把「坐标在画布外」说成「这支笔刷画不出来」✗ —— 那正是把外部 agent 引偏的那句话 ✓：{detail}"
    );
}

/// **`classic-knife` 在全硬度／全不透明下必须真的落墨，且硬度必须被读**（第 1098 轮；外部 `qoder` 的 D12）
///   ① `painted > 0` ⇒ 防「合法参数 + 成功回执 + 零产出」这种**静默失败** ✗
#[test]
fn classic_knife_paints_at_full_hardness_and_reads_hardness() {
    let root = temp_dir("d12_knife");
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let stroke = |workspace: &mut Workspace, object_id: &str, hardness: f64, y: f64| {
        call(
            workspace,
            "brush_stroke",
            json!({
                "layer_id": "L", "object_id": object_id, "brush": "classic-knife", "size": 40,
                "hardness": hardness, "opacity": 1.0,
                "points": [[40.0, y, 0.9], [200.0, y, 0.9]]
            }),
        )
    };
    let hard = stroke(&mut workspace, "k1", 1.0, 60.0);
    assert_eq!(hard["ok"], json!(true), "{hard}");
    let hard_px = hard["painted_pixels"].as_u64().unwrap_or(0);
    assert!(
        hard_px > 0,
        "全硬度／全不透明下必须落墨（零产出却 ok=true 就是静默失败）：{hard}"
    );
    let soft = stroke(&mut workspace, "k2", 0.2, 200.0);
    assert_eq!(soft["ok"], json!(true), "{soft}");
    let soft_px = soft["painted_pixels"].as_u64().unwrap_or(0);
    assert!(
        soft_px < hard_px,
        "`hardness` 必须真的被读：{hard_px}（1.0）与 {soft_px}（0.2）相等 ⇒ 参数被忽略 ✗"
    );
}

/// **诊断（不是判据）**：`painted_pixels == 0` 时，回执**有没有**说明原因？
#[test]
fn d139_silent_zero_coverage_grid() {
    let root = temp_dir("d139_grid");
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    for size in [0.5_f64, 1.0, 2.0] {
        for (label, colour) in [
            ("green", json!({"r": 0, "g": 255, "b": 0, "a": 255})),
            ("white", json!({"r": 255, "g": 255, "b": 255, "a": 255})),
        ] {
            let object_id = format!("g_{size}_{label}");
            let r = call(
                &mut workspace,
                "brush_stroke",
                json!({
                    "layer_id": "L", "object_id": object_id, "brush": "classic-knife",
                    "size": size, "color": colour,
                    "points": [[20.0, 20.0, 0.9], [40.0, 40.0, 0.9]]
                }),
            );
            let keys: Vec<&str> = r
                .as_object()
                .map(|m| m.keys().map(String::as_str).collect())
                .unwrap_or_default();
            println!(
                "D139：size={size} {label} painted={:?} ok={:?} keys={keys:?}",
                r["painted_pixels"], r["ok"]
            );
        }
    }
}

/// **★ 退化成一枚点的笔触必须是「圆斑」而不是「竖条」✗ ★**（外部第 12 轮 · 缺陷 H ✓）
///
#[test]
fn a_degenerate_dot_is_a_round_blob_rather_than_a_vertical_brick() {
    let root = temp_dir("dot_shape");
    let _cleanup_dot = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "D" }))["ok"],
        json!(true)
    );
    let (cx, cy) = (200.0, 100.0);
    let made = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "D", "brush": "2B_pencil", "size": 24,
            "color": {"r": 20, "g": 20, "b": 20, "a": 255},
            "points": [[cx, cy, 1.0]]
        }),
    );
    assert_eq!(made["ok"], json!(true), "画点应当成功：{made}");
    assert!(
        made["painted_pixels"].as_u64().unwrap_or(0) > 0,
        "这一笔必须落下像素：{made}"
    );
    let path = root.join("dot.png");
    assert_eq!(
        call(
            &mut workspace,
            "export_png",
            json!({ "path": path.display().to_string(), "layer_id": "D" })
        )["ok"],
        json!(true)
    );
    let (width, _height, rgba) =
        yanshi_render::png::decode_png(&std::fs::read(&path).unwrap()).unwrap();
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    let mut ink = 0usize;
    for (idx, pixel) in rgba.chunks(4).enumerate() {
        if pixel[0] == 255 && pixel[1] == 255 && pixel[2] == 255 {
            continue; // 白底不是墨 ✓
        }
        let x = (idx % width as usize) as u32;
        let y = (idx / width as usize) as u32;
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
        ink += 1;
    }
    assert!(ink > 0, "导出图里必须找得到墨迹");
    let w = x1 - x0 + 1;
    let h = y1 - y0 + 1;
    eprintln!(
        "  点的外框 {w}×{h}（比例 {:.2}）中心 ({:.1}, {:.1}) 墨 {}px",
        f64::from(h) / f64::from(w),
        (x0 + x1) as f64 / 2.0,
        (y0 + y1) as f64 / 2.0,
        ink
    );
    assert!(
        f64::from(h) / f64::from(w) <= 1.35,
        "一枚「点」的外框必须近似正方 ✓（实测 {w}×{h} ⇒ 横向被压成一条竖线 ✗ 这是乐高积木的形状）"
    );
    let (mx, my) = ((x0 + x1) as f64 / 2.0, (y0 + y1) as f64 / 2.0);
    assert!(
        (mx - cx).abs() <= 3.0 && (my - cy).abs() <= 3.0,
        "点心必须在请求坐标 ±3px 内 ✓（实测心 ({mx:.1}, {my:.1}) vs 要求 ({cx}, {cy})）"
    );
    assert!(
        made["steps"].as_u64().unwrap_or(0) >= 20,
        "展开后的路径必须仍然撑得起 dab 间距 ✓（实测 {made}）"
    );
}

/// **P2-8：`#RRGGBBAA` 的半透明 alpha 被静默丢掉**（期 2 块 2）
///
#[test]
fn hex_alpha_warns_only_when_semi_transparent() {
    let root = temp_dir("hex_alpha");
    let _cleanup_1 = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let stroke = |workspace: &mut Workspace, color: serde_json::Value| {
        call(
            workspace,
            "brush_stroke",
            json!({
                "layer_id": "L", "brush": "2B_pencil", "size": 24,
                "points": [[40.0, 60.0, 0.8], [200.0, 60.0, 0.8]],
                "color": color, "preview": false, "wait_for_render": false,
            }),
        )
    };
    let has_alpha_note = |result: &serde_json::Value| {
        result["warnings"]
            .as_array()
            .map(|items| {
                items.iter().any(|item| {
                    item.as_str()
                        .map(|text| text.contains("alpha") && text.contains("被忽略"))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    };
    let semi = stroke(&mut workspace, json!("#ff000080"));
    assert_eq!(semi["ok"], json!(true), "{semi}");
    assert!(
        has_alpha_note(&semi),
        "半透明 #RRGGBBAA 必须进 warnings（alpha 被忽略）：{semi}"
    );
    let opaque = stroke(&mut workspace, json!("#ff0000ff"));
    assert_eq!(opaque["ok"], json!(true), "{opaque}");
    assert!(
        !has_alpha_note(&opaque),
        "不透明 FF 没丢信息，不许报 alpha 警告：{opaque}"
    );
    let hex6 = stroke(&mut workspace, json!("#ff0000"));
    assert_eq!(hex6["ok"], json!(true), "{hex6}");
    assert!(
        !has_alpha_note(&hex6),
        "6 位 hex 没有 alpha，不许报 alpha 警告：{hex6}"
    );
}

/// **反馈期 4（5.2 涂抹自动拆分）的测试脚手架** ✓：与本文件既有 `workspace()` 同形，
/// 只把画布尺寸参数化（既有 helper 写死 400×200，拆分测试要 9000 宽的长笔）。
fn workspace_sized(root: &std::path::Path, width: u32, height: u32) -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("落盘工作区应当能建")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(
            NewDocument::new("doc_brush", width, height),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

/// **整幅渲染** ✓（返回 `(宽, 高, RGBA)`；与既有涂抹测试同一调用）。
fn render_all(workspace: &mut Workspace, width: f64, height: f64) -> Vec<u8> {
    let (_w, _h, pixels) = workspace
        .document_mut("doc_brush")
        .unwrap()
        .render_region_raw(yanshi_core::Bbox::new(0.0, 0.0, width, height))
        .expect("区域渲染应成功");
    pixels
}

/// **两幅图在 x 区间内不同的像素数** ✓（只比 RGB，alpha 不计）。
fn zone_diff_count(a: &[u8], b: &[u8], canvas_w: usize, x0: usize, x1: usize) -> usize {
    assert_eq!(a.len(), b.len());
    let mut count = 0usize;
    for (i, (pa, pb)) in a.chunks(4).zip(b.chunks(4)).enumerate() {
        let x = i % canvas_w;
        if x >= x0 && x < x1 && (pa[0] != pb[0] || pa[1] != pb[1] || pa[2] != pb[2]) {
            count += 1;
        }
    }
    count
}

/// **反馈期 4（5.2）**：超预算长涂抹自动拆成一段组、一次 `revert_group` 全收回、
/// 素 `undo_last` 只撤最后一段（不是整组撤销的等价物）、后段喂得到前段的墨。
/// 几何（`ramon-Knife`：`smudge = 1.0`、`smudge_length = 0.5`）：
/// 直线 200→8900（8700px）⇒ 预测 8700 × 100² × 3.5e-4 = 30,450ms > 30,000ms 预算 ⇒
/// 本测试跑两遍等长涂抹（拆分一次 + 手动分段一次），墙钟约一分钟，属定向测试。
#[test]
fn over_budget_smudge_splits_into_one_group_and_reverts_as_a_whole() {
    let root = temp_dir("smudge_split");
    let _cleanup = Cleanup(root.clone());
    let mut workspace = workspace_sized(&root, 9000, 300);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    for (object, colour, x0, x1) in [
        (
            "base_r",
            json!({"r": 220, "g": 30, "b": 30, "a": 255}),
            0.0,
            4500.0,
        ),
        (
            "base_b",
            json!({"r": 30, "g": 30, "b": 220, "a": 255}),
            4500.0,
            9000.0,
        ),
    ] {
        let made = call(
            &mut workspace,
            "brush_stroke",
            json!({
                "layer_id": "L", "object_id": object, "brush": "classic-knife", "size": 200,
                "color": colour, "points": [[x0, 150.0, 0.9], [x1, 150.0, 0.9]]
            }),
        );
        assert_eq!(made["ok"], json!(true), "底笔应当成功：{made}");
    }
    let base = render_all(&mut workspace, 9000.0, 300.0);
    let split = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "brush": "ramon-Knife", "size": 200, "group_id": "split_e2e",
            "points": [[200.0, 150.0, 0.9], [8900.0, 150.0, 0.9]]
        }),
    );
    assert_eq!(
        split["ok"],
        json!(true),
        "超预算涂抹应当拆分后成功：{split}"
    );
    assert_eq!(split["split"], json!(true), "必须明说拆分了：{split}");
    assert_eq!(
        split["split_segments"],
        json!(2),
        "8700px ÷ 7714px 应当是 2 段：{split}"
    );
    assert_eq!(
        split["split_group_id"],
        json!("split_e2e"),
        "调用方组 id 必须沿用：{split}"
    );
    let costs = split["segment_costs_ms"].as_array().expect("段成本数组");
    assert_eq!(costs.len(), 2);
    for cost in costs {
        let ms = cost.as_f64().unwrap_or(-1.0);
        assert!(
            ms > 0.0 && ms <= 30_000.0,
            "每段成本必须在预算内（实测 {ms} ms）：{split}"
        );
    }
    let lengths = split["segment_path_lengths_px"]
        .as_array()
        .expect("段弧长数组");
    let total_len: f64 = lengths.iter().map(|v| v.as_f64().unwrap_or(0.0)).sum();
    assert!(
        (total_len - 8700.0).abs() < 1.0,
        "各段弧长之和应当等于整笔 8700px（实测 {total_len}）：{split}"
    );
    assert_eq!(
        split["reach_cap_px"],
        json!(512),
        "可达上限必须是期 2 新值 512：{split}"
    );
    assert!(
        split["undo_note"]
            .as_str()
            .unwrap_or_default()
            .contains("revert_group"),
        "回执必须明说整组撤销走 revert_group：{split}"
    );
    assert_eq!(
        split["segment_atom_ids"].as_array().map(|a| a.len()),
        Some(2),
        "两段各有一个提交原子：{split}"
    );
    let split_pixels = render_all(&mut workspace, 9000.0, 300.0);
    // 涂抹确实改动了红蓝交界区（非空转：两段都真的抹了颜色）。
    assert!(
        zone_diff_count(&base, &split_pixels, 9000, 4300, 4700) > 100,
        "交界区应当被涂抹改动（拆分不是空转）"
    );
    let undone = call(&mut workspace, "undo_last", json!({ "count": 1 }));
    assert_eq!(undone["ok"], json!(true), "undo_last 应当成功：{undone}");
    let reverted = call(
        &mut workspace,
        "revert_group",
        json!({ "group_id": "split_e2e" }),
    );
    assert_eq!(
        reverted["ok"],
        json!(true),
        "revert_group 应当成功：{reverted}"
    );
    assert_eq!(
        reverted["reverted_count"],
        json!(1),
        "undo_last 已撤一段，组里应当只剩 1 段可撤（素 undo 不是整组撤销）：{reverted}"
    );
    let restored = render_all(&mut workspace, 9000.0, 300.0);
    assert_eq!(restored, base, "整组撤完后画面应当回到涂抹前（逐字节）");
    // 自动拆分的后段喂到底图里确实含前段的墨（不是各抹各的底）。
    for (a, b) in [(200.0, 4550.0), (4550.0, 8900.0)] {
        let made = call(
            &mut workspace,
            "brush_stroke",
            json!({
                "layer_id": "L", "brush": "ramon-Knife", "size": 200,
                "points": [[a, 150.0, 0.9], [b, 150.0, 0.9]]
            }),
        );
        assert_eq!(made["ok"], json!(true), "手动分段应当成功：{made}");
        assert!(
            made.get("split").is_none(),
            "预算内分段不许带拆分字段：{made}"
        );
    }
    let manual_pixels = render_all(&mut workspace, 9000.0, 300.0);
    assert_eq!(
        manual_pixels, split_pixels,
        "手动分段与自动拆分的画面应当逐字节相同（后段喂得到前段的墨）"
    );
}

/// **反馈期 4（5.2）**：没给组 id 时服务端生成 `split_` 组 id，一次 `revert_group` 收回两段。
#[test]
fn over_budget_smudge_without_group_id_gets_server_split_group() {
    let root = temp_dir("smudge_split_generated");
    let _cleanup = Cleanup(root.clone());
    let mut workspace = workspace_sized(&root, 9000, 300);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let base = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "base1", "brush": "classic-knife", "size": 200,
            "points": [[0.0, 150.0, 0.9], [9000.0, 150.0, 0.9]]
        }),
    );
    assert_eq!(base["ok"], json!(true), "{base}");
    let split = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "brush": "ramon-Knife", "size": 200,
            "points": [[200.0, 150.0, 0.9], [8900.0, 150.0, 0.9]]
        }),
    );
    assert_eq!(
        split["ok"],
        json!(true),
        "超预算涂抹应当拆分后成功：{split}"
    );
    assert_eq!(split["split_segments"], json!(2), "{split}");
    let group_id = split["split_group_id"]
        .as_str()
        .expect("服务端必须生成组 id")
        .to_owned();
    assert!(
        group_id.starts_with("split_"),
        "服务端生成的组 id 应当以 split_ 开头（实测 {group_id}）"
    );
    let reverted = call(
        &mut workspace,
        "revert_group",
        json!({ "group_id": group_id }),
    );
    assert_eq!(reverted["ok"], json!(true), "{reverted}");
    assert_eq!(
        reverted["reverted_count"],
        json!(2),
        "一次 revert_group 必须收回全部 2 段：{reverted}"
    );
}

/// **反馈期 4（5.2）**：预算内短笔行为不变（不拆分、不带拆分字段）。
#[test]
fn in_budget_smudge_stroke_is_not_split() {
    let root = temp_dir("smudge_split_short");
    let _cleanup = Cleanup(root.clone());
    let mut workspace = workspace(&root);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let base = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "base1", "brush": "classic-knife", "size": 40,
            "points": [[40.0, 60.0, 0.9], [200.0, 60.0, 0.9]]
        }),
    );
    assert_eq!(base["ok"], json!(true), "{base}");
    let made = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "object_id": "smudge1", "brush": "ramon-Knife", "size": 40,
            "points": [[60.0, 60.0, 0.9], [180.0, 66.0, 0.9]]
        }),
    );
    assert_eq!(made["ok"], json!(true), "{made}");
    assert!(
        made.get("split").is_none(),
        "预算内短笔不许带拆分字段：{made}"
    );
    assert!(
        made["painted_pixels"].as_u64().unwrap_or(0) > 0,
        "短笔仍应正常落墨：{made}"
    );
}

/// **反馈期 4（5.2）**：可达超限仍走原 Err（不拆分、不跑光栅，快拒）。
/// 500px 路径预测 43,750ms > 30,000ms 预算 ⇒ 原预算 Err（不是拆分错）。
#[test]
fn reach_over_cap_smudge_still_errors_without_splitting() {
    let root = temp_dir("smudge_split_reach");
    let _cleanup = Cleanup(root.clone());
    let mut workspace = workspace_sized(&root, 1200, 1200);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let got = call(
        &mut workspace,
        "brush_stroke",
        json!({
            "layer_id": "L", "brush": "ramon-Knife", "size": 1000,
            "points": [[100.0, 600.0, 0.9], [600.0, 600.0, 0.9]]
        }),
    );
    assert_eq!(got["ok"], json!(false), "可达超限的笔必须被拒：{got}");
    assert_eq!(got["error_code"], json!("invalid_argument"), "{got}");
    let detail = got["context"]["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("预算 30 秒"),
        "可达超限应当走原预算 Err（实测：{detail}）"
    );
    assert!(got.get("split").is_none(), "被拒的笔不许带拆分字段：{got}");
}

/// **反馈期 4（5.2）**：段数超上限仍走原 Err（不拆分、不跑光栅，快拒）。
#[test]
fn too_many_segments_smudge_still_errors_without_splitting() {
    let root = temp_dir("smudge_split_too_many");
    let _cleanup = Cleanup(root.clone());
    let mut workspace = workspace_sized(&root, 1000, 1000);
    assert_eq!(
        call(&mut workspace, "create_layer", json!({ "layer_id": "L" }))["ok"],
        json!(true)
    );
    let mut points = Vec::with_capacity(651);
    for i in 0..651 {
        let x = if i % 2 == 0 { 100.0 } else { 900.0 };
        let y = 100.0 + (i % 9) as f64 * 100.0;
        points.push(json!([x, y, 0.9]));
    }
    let got = call(
        &mut workspace,
        "brush_stroke",
        json!({ "layer_id": "L", "brush": "ramon-Knife", "size": 200, "points": points }),
    );
    assert_eq!(got["ok"], json!(false), "段数超上限的笔必须被拒：{got}");
    assert_eq!(got["error_code"], json!("invalid_argument"), "{got}");
    let detail = got["context"]["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("预算 30 秒"),
        "段数超上限应当走原预算 Err（实测：{detail}）"
    );
    assert!(got.get("split").is_none(), "被拒的笔不许带拆分字段：{got}");
}
