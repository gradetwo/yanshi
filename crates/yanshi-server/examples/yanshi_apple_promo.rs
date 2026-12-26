#![recursion_limit = "512"]
//! 通过 `yanshi-server` 真实 MCP 工具链（`ToolRegistry::full()`）制作苹果公司（Apple.com Keynote / "Don't Blink"）风格品牌宣传片《什么是偃师？》。
//!
//! 设计语言：
//! - 彻底摒弃“左文右框”PPT 模板，采用 Apple.com 全出血电影构图、极端明暗对比（纯白 `#FBFBFD` / 纯黑 `#000000`）、超大字号动能排版与极简半透明浮层。
//! - 全部实拍素材均直接提取自仓库内高分辨率原生作品（4K 油画、1080p 延时成画、官方深色图标）。
//!
//! 8 幕分镜（1280×720 @ 24fps，约 35.5 秒 / 852 帧）：
//! - Shot 1 (132f): 「什么是偃师？」Apple "Don't Blink" 极简纯白动能快切 + 趣味误解红笔划除 + 反黑转场「答案，藏在三千年前。」
//! - Shot 2 (108f): 「偃师造人」暗金星盘精密圆环 + 体积光束 + 巨型思源粗宋史诗排版
//! - Shot 3 (102f): 「偃师是…… 自动暗房」全出血 16:9 电影人像 ProRAW 实时分屏擦除 + 极简 HUD 参数
//! - Shot 4 (102f): 「偃师是…… 高精 SVG」真像素锯齿 vs 无限矢量微距推镜 + 贝塞尔切线与锚点
//! - Shot 5 (102f): 「偃师是…… 物理水墨」生宣全屏极简留白 + Catmull-Rom 真流体 `ink_physics` 渐进落笔晕染 + 朱砂闲章
//! - Shot 6 (108f): 「偃师是…… 古典油画」全出血明暗厚涂油画微距推拉 + 博物馆暖光扫射
//! - Shot 7 (108f): 「ONE MORE THING」反转高潮——「甚至，你正在看的这部宣传片 / 也是由偃师逐帧渲染的。」+ 深色玻璃态专业多轨时间轴
//! - Shot 8 (90f):  品牌终幕——官方深色圆角图标 + 金属扫光 + 「偃师  Yanshi」+ 标语与官网

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use yanshi_server::document::{DocumentSettings, NewDocument};
use yanshi_server::service::Workspace;
use yanshi_server::tools::{ToolContext, ToolRegistry};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;

fn mcp(registry: &ToolRegistry, ctx: &mut ToolContext<'_>, tool: &str, args: Value) -> Value {
    let res = registry.call(ctx, tool, &args);
    if res.get("ok").and_then(Value::as_bool) == Some(false) {
        panic!(
            "MCP 工具 `{tool}` 调用失败:\n{}\n参数:\n{}",
            res, args
        );
    }
    res
}

fn run_ffmpeg(args: &[&str]) {
    let status = Command::new("ffmpeg")
        .arg("-y")
        .arg("-v")
        .arg("error")
        .args(args)
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success(), "ffmpeg 预处理素材失败: {:?}", args);
}

/// 预处理高清 16:9 全出血素材与真像素化对照图到 `/tmp/yanshi_promo_assets_hd/`。
fn prepare_hd_assets(repo_root: &Path, dst_dir: &Path) -> (String, String, String, String, String, String) {
    std::fs::create_dir_all(dst_dir).expect("mkdir assets_hd");

    // 1. 从 1152x1536 高清延时视频末尾提取原生高分人像，并智能裁剪为 1280x720 全出血暗房原片
    let portrait_mp4 = repo_root.join("web/showcase/painting-teal-portrait.mp4");
    let portrait_16x9 = dst_dir.join("portrait_fullbleed_16x9.png");
    run_ffmpeg(&[
        "-sseof", "-0.5",
        "-i", portrait_mp4.to_str().unwrap(),
        "-frames:v", "1",
        "-vf", "scale=1280:-2,crop=1280:720:0:210",
        portrait_16x9.to_str().unwrap(),
    ]);

    // 2. 从 1080x1920 经典明暗古典油画延时视频末尾提取原生高分成画，裁剪为 1280x720 全出血油画微距构图
    let white_dress_mp4 = repo_root.join("web/showcase/painting-white-dress.mp4");
    let oil_fullbleed = dst_dir.join("oil_whitedress_16x9.png");
    run_ffmpeg(&[
        "-sseof", "-0.5",
        "-i", white_dress_mp4.to_str().unwrap(),
        "-frames:v", "1",
        "-vf", "scale=1280:-2,crop=1280:720:0:260",
        oil_fullbleed.to_str().unwrap(),
    ]);

    // 3. 官方深色模式圆角图标（256 -> 512 lanczos 平滑放大）+ 22x22 最近邻锯齿像素对照版
    let icon_dark_src = repo_root.join("assets/brand/png/yanshi-icon-dark-256.png");
    let icon_dark_hd = dst_dir.join("yanshi_icon_dark_512.png");
    let icon_vector_hd = dst_dir.join("yanshi_mark_vector_dark.png");
    let icon_raster_px = dst_dir.join("yanshi_mark_pixelated_dark.png");
    run_ffmpeg(&[
        "-i", icon_dark_src.to_str().unwrap(),
        "-vf", "scale=512:512:flags=lanczos",
        icon_dark_hd.to_str().unwrap(),
    ]);
    std::fs::copy(&icon_dark_hd, &icon_vector_hd).expect("copy vector dark mark");
    run_ffmpeg(&[
        "-i", icon_dark_src.to_str().unwrap(),
        "-vf", "scale=22:22:flags=area,scale=512:512:flags=neighbor",
        icon_raster_px.to_str().unwrap(),
    ]);

    let automaton_src = repo_root.join("assets/promo/yanshi-automaton-hand.jpg");
    assert!(automaton_src.exists(), "missing assets/promo/yanshi-automaton-hand.jpg");
    let automaton_hand = dst_dir.join("automaton_hand_16x9.jpg");
    std::fs::copy(&automaton_src, &automaton_hand).expect("copy automaton hand");

    (
        portrait_16x9.to_string_lossy().into_owned(),
        oil_fullbleed.to_string_lossy().into_owned(),
        icon_raster_px.to_string_lossy().into_owned(),
        icon_vector_hd.to_string_lossy().into_owned(),
        icon_dark_hd.to_string_lossy().into_owned(),
        automaton_hand.to_string_lossy().into_owned(),
    )
}

fn main() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();

    let out_dir = PathBuf::from(
        std::env::var("YANSHI_PROMO_OUT_DIR")
            .unwrap_or_else(|_| "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output".to_string()),
    );
    let qa_dir = out_dir.join("promo_qa");
    let assets_dir = PathBuf::from("/tmp/yanshi_promo_assets_hd");
    std::fs::create_dir_all(&qa_dir).expect("mkdir promo_qa");

    let (img_portrait_hd, img_oil_hd, img_mark_pixel, img_mark_vector, img_icon_dark, img_automaton_hd) =
        prepare_hd_assets(&repo_root, &assets_dir);

    let mut ws = Workspace::in_memory(DocumentSettings::default());
    let doc_id = "yanshi_apple_promo_dc";
    ws.create_document(NewDocument::new(doc_id, W, H), "director:1", "apple_dc")
        .expect("create doc");
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "director:1", "apple_dc");

    // =========================================================================
    // SHOT 1 (126f / 5.25s): 「什么是偃师？」— 瑞士平面色块动能蒙太奇
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_1_question",
        "title": "Shot 1 - What is Yanshi",
        "width": W, "height": H, "fps": FPS, "total_frames": 126,
        "background_rgba": [8, 9, 13, 255],
        "paper_lock": "world", "paper_grain_strength": 0.045,
        "post_process": {
            "contrast": 1.05,
            "bloom_strength": 0.14,
            "bloom_threshold": 0.78,
            "bloom_radius": 12,
            "vignette_strength": 0.24,
            "vignette_softness": 0.74
        },
        "tracks": [
            // ── Beat 0 (0..28f): 深邃曜黑影棚 + 铂金渐变巨型宋体发问 ──
            {
                "track_id": "s1_b0_light",
                "kind": "point_light", "z_index": 4, "blend_mode": "screen",
                "in_frame": 0, "out_frame": 28,
                "x": "50%", "y": "36%", "radius": 560,
                "color": [182, 196, 224, 90], "intensity": 0.56
            },
            {
                "track_id": "s1_b0_eyebrow",
                "kind": "text", "z_index": 18, "in_frame": 0, "out_frame": 28,
                "text": "PROLOGUE   ·   YANSHI 2026",
                "x": "50%", "y": 228, "font_size": 18, "font_family": "sans-bold",
                "color": [196, 202, 218, 225], "align": "center", "letter_spacing": 4.5,
                "keyframes": [
                    { "frame": 0, "opacity": 0.5 },
                    { "frame": 10, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 25, "opacity": 1.0 },
                    { "frame": 27, "opacity": 0.0 }
                ]
            },
            {
                "track_id": "s1_q_title",
                "kind": "text", "z_index": 20, "in_frame": 0, "out_frame": 28,
                "text": "什么是偃师？",
                "x": "50%", "y": 272, "font_size": 134, "font_family": "serif-bold",
                "color": [250, 250, 252, 255],
                "fill_gradient": [
                    { "pos": 0.0, "color": [255, 255, 255, 255] },
                    { "pos": 1.0, "color": [186, 192, 206, 255] }
                ],
                "gradient_angle_deg": 90.0,
                "align": "center", "letter_spacing": 6.0,
                "keyframes": [
                    { "frame": 0, "sx": 0.95, "sy": 0.95, "pivot_x": 640, "pivot_y": 344, "opacity": 0.88 },
                    { "frame": 10, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 344, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 24, "sx": 1.03, "sy": 1.03, "pivot_x": 640, "pivot_y": 344, "opacity": 1.0 },
                    { "frame": 27, "sx": 1.07, "sy": 1.07, "pivot_x": 640, "pivot_y": 344, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            },
            {
                "track_id": "s1_b0_rule",
                "kind": "static_shapes", "z_index": 20, "in_frame": 2, "out_frame": 28,
                "shapes": [
                    { "type": "polyline", "points": [[560, 444], [720, 444]], "width_start": 1.6, "width_end": 1.6, "color": [224, 190, 126, 215] }
                ],
                "effects": { "trim_start_frame": 2, "trim_end_frame": 14 }
            },

            // ── 贯穿 Beat 0..3 的极简瑞士出版物四角定位线（1px 建筑精度）──
            {
                "track_id": "s1_swiss_frame",
                "kind": "static_shapes", "z_index": 16, "in_frame": 0, "out_frame": 100,
                "shapes": [
                    // 左上角标尺
                    { "type": "polyline", "points": [[46, 62], [46, 40], [68, 40]], "width_start": 1.2, "width_end": 1.2, "color": [255, 255, 255, 72] },
                    // 右上角标尺
                    { "type": "polyline", "points": [[1212, 40], [1234, 40], [1234, 62]], "width_start": 1.2, "width_end": 1.2, "color": [255, 255, 255, 72] },
                    // 左下角标尺
                    { "type": "polyline", "points": [[46, 658], [46, 680], [68, 680]], "width_start": 1.2, "width_end": 1.2, "color": [255, 255, 255, 72] },
                    // 右下角标尺
                    { "type": "polyline", "points": [[1212, 680], [1234, 680], [1234, 658]], "width_start": 1.2, "width_end": 1.2, "color": [255, 255, 255, 72] }
                ]
            },

            // ── Beat 1 (28..52f): 深建筑钴蓝 (#07142B) 色块快切 + 巨型暗纹 01 + 胶囊否定章 ──
            {
                "track_id": "s1_c1_bg",
                "kind": "static_shapes", "z_index": 6, "in_frame": 28, "out_frame": 52,
                "shapes": [
                    { "type": "rect", "x": 0.0, "y": 0.0, "w": 1280.0, "h": 720.0, "fill": [7, 20, 43, 255] }
                ]
            },
            {
                "track_id": "s1_c1_light",
                "kind": "point_light", "z_index": 8, "blend_mode": "screen",
                "in_frame": 28, "out_frame": 52,
                "x": "78%", "y": "28%", "radius": 520,
                "color": [48, 122, 235, 92], "intensity": 0.58
            },
            {
                "track_id": "s1_c1_num",
                "kind": "text", "z_index": 10, "in_frame": 28, "out_frame": 52,
                "text": "01",
                "x": 52, "y": 178, "font_size": 276, "font_family": "sans-bold",
                "color": [255, 255, 255, 16], "align": "left"
            },
            {
                "track_id": "s1_c1_idx",
                "kind": "text", "z_index": 18, "in_frame": 28, "out_frame": 52,
                "text": "GUESS  01 / 03",
                "x": 86, "y": 52, "font_size": 16, "font_family": "sans-regular",
                "color": [152, 188, 245, 205], "align": "left", "letter_spacing": 4.0
            },
            {
                "track_id": "s1_w1",
                "kind": "text", "z_index": 20, "in_frame": 28, "out_frame": 52,
                "text": "修电器的老师傅？",
                "x": "50%", "y": 300, "font_size": 78, "font_family": "sans-bold",
                "color": [248, 250, 255, 255], "align": "center", "letter_spacing": 2.0,
                "keyframes": [
                    { "frame": 28, "ty": 18.0, "opacity": 0.0 },
                    { "frame": 33, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 38, "opacity": 0.28 },
                    { "frame": 51, "opacity": 0.28 }
                ]
            },
            {
                "track_id": "s1_slash1",
                "kind": "static_shapes", "z_index": 24, "in_frame": 35, "out_frame": 52,
                "shapes": [
                    { "type": "polyline", "points": [[338, 344], [942, 344]], "width_start": 3.5, "width_end": 3.5, "color": [255, 79, 68, 245] }
                ],
                "effects": { "trim_start_frame": 35, "trim_end_frame": 40 }
            },
            {
                "track_id": "s1_no1_pill",
                "kind": "static_shapes", "z_index": 25, "in_frame": 37, "out_frame": 52,
                "shapes": [
                    { "type": "rounded_rect", "x": 544.0, "y": 426.0, "w": 192.0, "h": 52.0, "rx": 26.0, "fill": [52, 14, 18, 236], "stroke": [255, 96, 86, 235], "stroke_width": 1.6 }
                ],
                "keyframes": [
                    { "frame": 37, "ty": 12.0, "opacity": 0.0 },
                    { "frame": 42, "ty": 0.0, "opacity": 1.0, "easing": "spring" }
                ]
            },
            {
                "track_id": "s1_no1",
                "kind": "text", "z_index": 26, "in_frame": 37, "out_frame": 52,
                "text": "×  不是",
                "x": "50%", "y": 438, "font_size": 25, "font_family": "sans-bold",
                "color": [255, 142, 134, 255], "align": "center", "letter_spacing": 2.5,
                "keyframes": [
                    { "frame": 37, "ty": 12.0, "opacity": 0.0 },
                    { "frame": 42, "ty": 0.0, "opacity": 1.0, "easing": "spring" }
                ]
            },

            // ── Beat 2 (52..76f): 深焙陶棕 (#24110B) 色块快切 + 巨型暗纹 02 ──
            {
                "track_id": "s1_c2_bg",
                "kind": "static_shapes", "z_index": 6, "in_frame": 52, "out_frame": 76,
                "shapes": [
                    { "type": "rect", "x": 0.0, "y": 0.0, "w": 1280.0, "h": 720.0, "fill": [36, 17, 11, 255] }
                ]
            },
            {
                "track_id": "s1_c2_light",
                "kind": "point_light", "z_index": 8, "blend_mode": "screen",
                "in_frame": 52, "out_frame": 76,
                "x": "24%", "y": "72%", "radius": 520,
                "color": [218, 128, 62, 86], "intensity": 0.55
            },
            {
                "track_id": "s1_c2_num",
                "kind": "text", "z_index": 10, "in_frame": 52, "out_frame": 76,
                "text": "02",
                "x": 52, "y": 178, "font_size": 276, "font_family": "sans-bold",
                "color": [255, 242, 228, 16], "align": "left"
            },
            {
                "track_id": "s1_c2_idx",
                "kind": "text", "z_index": 18, "in_frame": 52, "out_frame": 76,
                "text": "GUESS  02 / 03",
                "x": 86, "y": 52, "font_size": 16, "font_family": "sans-regular",
                "color": [235, 186, 148, 205], "align": "left", "letter_spacing": 4.0
            },
            {
                "track_id": "s1_w2",
                "kind": "text", "z_index": 20, "in_frame": 52, "out_frame": 76,
                "text": "新出的国风联名奶茶？",
                "x": "50%", "y": 300, "font_size": 76, "font_family": "sans-bold",
                "color": [252, 246, 238, 255], "align": "center", "letter_spacing": 2.0,
                "keyframes": [
                    { "frame": 52, "ty": 18.0, "opacity": 0.0 },
                    { "frame": 57, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 62, "opacity": 0.28 },
                    { "frame": 75, "opacity": 0.28 }
                ]
            },
            {
                "track_id": "s1_slash2",
                "kind": "static_shapes", "z_index": 24, "in_frame": 59, "out_frame": 76,
                "shapes": [
                    { "type": "polyline", "points": [[292, 344], [988, 344]], "width_start": 3.5, "width_end": 3.5, "color": [255, 112, 76, 245] }
                ],
                "effects": { "trim_start_frame": 59, "trim_end_frame": 64 }
            },
            {
                "track_id": "s1_no2_pill",
                "kind": "static_shapes", "z_index": 25, "in_frame": 61, "out_frame": 76,
                "shapes": [
                    { "type": "rounded_rect", "x": 534.0, "y": 426.0, "w": 212.0, "h": 52.0, "rx": 26.0, "fill": [56, 20, 12, 236], "stroke": [255, 134, 92, 235], "stroke_width": 1.6 }
                ],
                "keyframes": [
                    { "frame": 61, "ty": 12.0, "opacity": 0.0 },
                    { "frame": 66, "ty": 0.0, "opacity": 1.0, "easing": "spring" }
                ]
            },
            {
                "track_id": "s1_no2",
                "kind": "text", "z_index": 26, "in_frame": 61, "out_frame": 76,
                "text": "×  也不是",
                "x": "50%", "y": 438, "font_size": 25, "font_family": "sans-bold",
                "color": [255, 168, 134, 255], "align": "center", "letter_spacing": 2.5,
                "keyframes": [
                    { "frame": 61, "ty": 12.0, "opacity": 0.0 },
                    { "frame": 66, "ty": 0.0, "opacity": 1.0, "easing": "spring" }
                ]
            },

            // ── Beat 3 (76..100f): 暗绯曜石 (#1F070E) 色块快切 + 巨型暗纹 03 ──
            {
                "track_id": "s1_c3_bg",
                "kind": "static_shapes", "z_index": 6, "in_frame": 76, "out_frame": 100,
                "shapes": [
                    { "type": "rect", "x": 0.0, "y": 0.0, "w": 1280.0, "h": 720.0, "fill": [31, 7, 14, 255] }
                ]
            },
            {
                "track_id": "s1_c3_light",
                "kind": "point_light", "z_index": 8, "blend_mode": "screen",
                "in_frame": 76, "out_frame": 100,
                "x": "76%", "y": "68%", "radius": 520,
                "color": [214, 52, 88, 86], "intensity": 0.54
            },
            {
                "track_id": "s1_c3_num",
                "kind": "text", "z_index": 10, "in_frame": 76, "out_frame": 100,
                "text": "03",
                "x": 52, "y": 178, "font_size": 276, "font_family": "sans-bold",
                "color": [255, 232, 238, 16], "align": "left"
            },
            {
                "track_id": "s1_c3_idx",
                "kind": "text", "z_index": 18, "in_frame": 76, "out_frame": 100,
                "text": "GUESS  03 / 03",
                "x": 86, "y": 52, "font_size": 16, "font_family": "sans-regular",
                "color": [238, 152, 174, 205], "align": "left", "letter_spacing": 4.0
            },
            {
                "track_id": "s1_w3",
                "kind": "text", "z_index": 20, "in_frame": 76, "out_frame": 100,
                "text": "某种失传的古代暗器？",
                "x": "50%", "y": 300, "font_size": 76, "font_family": "sans-bold",
                "color": [252, 244, 246, 255], "align": "center", "letter_spacing": 2.0,
                "keyframes": [
                    { "frame": 76, "ty": 18.0, "opacity": 0.0 },
                    { "frame": 81, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 86, "opacity": 0.28 },
                    { "frame": 99, "opacity": 0.28 }
                ]
            },
            {
                "track_id": "s1_slash3",
                "kind": "static_shapes", "z_index": 24, "in_frame": 83, "out_frame": 100,
                "shapes": [
                    { "type": "polyline", "points": [[292, 344], [988, 344]], "width_start": 3.5, "width_end": 3.5, "color": [255, 68, 92, 245] }
                ],
                "effects": { "trim_start_frame": 83, "trim_end_frame": 88 }
            },
            {
                "track_id": "s1_no3_pill",
                "kind": "static_shapes", "z_index": 25, "in_frame": 85, "out_frame": 100,
                "shapes": [
                    { "type": "rounded_rect", "x": 534.0, "y": 426.0, "w": 212.0, "h": 52.0, "rx": 26.0, "fill": [56, 12, 22, 236], "stroke": [255, 96, 122, 235], "stroke_width": 1.6 }
                ],
                "keyframes": [
                    { "frame": 85, "ty": 12.0, "opacity": 0.0 },
                    { "frame": 90, "ty": 0.0, "opacity": 1.0, "easing": "spring" }
                ]
            },
            {
                "track_id": "s1_no3",
                "kind": "text", "z_index": 26, "in_frame": 85, "out_frame": 100,
                "text": "×  差远了",
                "x": "50%", "y": 438, "font_size": 25, "font_family": "sans-bold",
                "color": [255, 144, 162, 255], "align": "center", "letter_spacing": 2.5,
                "keyframes": [
                    { "frame": 85, "ty": 12.0, "opacity": 0.0 },
                    { "frame": 90, "ty": 0.0, "opacity": 1.0, "easing": "spring" }
                ]
            },

            // ── Beat 4 (100..126f): 归零纯黑影棚 + 暗金微光预兆 + 悬念落版 ──
            {
                "track_id": "s1_black_flip",
                "kind": "static_shapes", "z_index": 28, "in_frame": 100, "out_frame": 126,
                "shapes": [
                    { "type": "rect", "x": 0.0, "y": 0.0, "w": 1280.0, "h": 720.0, "fill": [2, 2, 4, 255] }
                ]
            },
            {
                "track_id": "s1_pivot_glow",
                "kind": "point_light", "z_index": 30, "blend_mode": "screen",
                "in_frame": 100, "out_frame": 126,
                "x": "78%", "y": "24%", "radius": 480,
                "color": [224, 176, 98, 72], "intensity": 0.42
            },
            {
                "track_id": "s1_pivot_rule",
                "kind": "static_shapes", "z_index": 31, "in_frame": 102, "out_frame": 126,
                "shapes": [
                    { "type": "polyline", "points": [[584, 304], [696, 304]], "width_start": 1.5, "width_end": 1.5, "color": [228, 192, 126, 220] }
                ],
                "effects": { "trim_start_frame": 102, "trim_end_frame": 112 }
            },
            {
                "track_id": "s1_pivot",
                "kind": "text", "z_index": 32, "in_frame": 100, "out_frame": 126,
                "text": "答案，藏在三千年前。",
                "x": "50%", "y": 326, "font_size": 66, "font_family": "serif-bold",
                "color": [248, 242, 230, 255],
                "fill_gradient": [
                    { "pos": 0.0, "color": [255, 250, 240, 255] },
                    { "pos": 1.0, "color": [224, 194, 140, 255] }
                ],
                "gradient_angle_deg": 90.0,
                "align": "center", "letter_spacing": 5.5,
                "keyframes": [
                    { "frame": 100, "sx": 0.96, "sy": 0.96, "pivot_x": 640, "pivot_y": 362, "opacity": 0.28 },
                    { "frame": 112, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 362, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 125, "sx": 1.03, "sy": 1.03, "pivot_x": 640, "pivot_y": 362, "opacity": 1.0 }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 2 (114f / 4.75s): 「偃师造人」— 博物馆级紫檀黄铜机关手雕塑 + 伦勃朗暖光
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_2_legend",
        "title": "Shot 2 - Legend of Yanshi",
        "width": W, "height": H, "fps": FPS, "total_frames": 114,
        "background_rgba": [0, 0, 0, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.06,
            "warmth": 0.04,
            "bloom_strength": 0.18,
            "bloom_threshold": 0.76,
            "bloom_radius": 14,
            "vignette_strength": 0.28,
            "vignette_softness": 0.74,
            "letterbox_ratio": 2.25
        },
        "tracks": [
            // 全出血博物馆雕塑级机关木手（向右微偏留出左侧纯黑负空间，缓慢微距推进）
            {
                "track_id": "s2_automaton",
                "z_index": 10,
                "image_path": img_automaton_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],
                "keyframes": [
                    { "frame": 0, "tx": 44.0, "sx": 1.04, "sy": 1.04, "pivot_x": 960, "pivot_y": 360, "opacity": 0.14 },
                    { "frame": 14, "tx": 38.0, "sx": 1.05, "sy": 1.05, "pivot_x": 960, "pivot_y": 360, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 113, "tx": 14.0, "sx": 1.13, "sy": 1.13, "pivot_x": 960, "pivot_y": 360, "opacity": 1.0, "easing": "ease_in_out_cubic" }
                ]
            },
            // 右上方伦勃朗暖金轮廓补光，呼应雕花紫檀与露出的黄铜齿轮
            {
                "track_id": "s2_rim_light",
                "kind": "point_light", "z_index": 14, "blend_mode": "screen",
                "x": "78%", "y": "22%", "radius": 440,
                "color": [244, 198, 120, 96], "intensity": 0.48,
                "flicker_hz": 0.6, "flicker_amp": 0.025
            },
            // 左侧纯黑负空间画廊排版（安全避开 2.25:1 宽银幕上下黑边与右侧木手指尖）
            {
                "track_id": "s2_eyebrow",
                "kind": "text", "z_index": 24,
                "text": "《列子 · 汤问》 · 公元前 10 世纪",
                "x": 82, "y": 166, "font_size": 19, "font_family": "sans-bold",
                "color": [234, 198, 134, 245], "align": "left", "letter_spacing": 3.0,
                "keyframes": [
                    { "frame": 4, "ty": 8.0, "opacity": 0.0 },
                    { "frame": 18, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s2_divider",
                "kind": "static_shapes", "z_index": 24, "in_frame": 8, "out_frame": 114,
                "shapes": [
                    { "type": "polyline", "points": [[82, 210], [154, 210]], "width_start": 1.6, "width_end": 1.6, "color": [224, 188, 122, 220] }
                ],
                "effects": { "trim_start_frame": 8, "trim_end_frame": 20 }
            },
            {
                "track_id": "s2_hero",
                "kind": "text", "z_index": 26,
                "text": "偃师造人",
                "x": 78, "y": 224, "font_size": 96, "font_family": "serif-bold",
                "color": [252, 248, 240, 255],
                "fill_gradient": [
                    { "pos": 0.0, "color": [255, 253, 247, 255] },
                    { "pos": 1.0, "color": [224, 202, 162, 255] }
                ],
                "gradient_angle_deg": 90.0,
                "align": "left", "letter_spacing": 6.0,
                "stagger_mode": "fade_up", "stagger_start_frame": 6, "stagger_delay_frames": 2.8
            },
            {
                "track_id": "s2_poem",
                "kind": "text", "z_index": 26,
                "text": "木革胶漆，巧夺天工。\n人类对「造物智能」最早的想象。",
                "x": 82, "y": 358, "font_size": 23, "font_family": "sans-regular",
                "color": [212, 216, 226, 242], "align": "left", "line_height": 1.68,
                "keyframes": [
                    { "frame": 18, "ty": 12.0, "opacity": 0.0 },
                    { "frame": 34, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s2_turn",
                "kind": "text", "z_index": 28, "in_frame": 58, "out_frame": 114,
                "text": "三千年后，偃师醒了。",
                "x": 82, "y": 486, "font_size": 34, "font_family": "sans-bold",
                "color": [250, 218, 152, 255], "align": "left", "letter_spacing": 3.0,
                "keyframes": [
                    { "frame": 58, "ty": 12.0, "opacity": 0.0 },
                    { "frame": 72, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 3 (102f / 4.25s): 「偃师是…… 自动暗房」— Apple ProRAW 全出血分屏
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_3_lightroom",
        "title": "Shot 3 - ProRAW Auto Darkroom",
        "width": W, "height": H, "fps": FPS, "total_frames": 102,
        "background_rgba": [0, 0, 0, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": { "contrast": 1.03, "vignette_strength": 0.20 },
        "tracks": [
            // 全出血底层：灰暗欠曝 RAW 原片（1280x720 铺满屏幕）
            {
                "track_id": "s3_raw",
                "z_index": 10,
                "image_path": img_portrait_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],
                "effects": {
                    "color_adjust": { "brightness": -0.20, "contrast": 0.66, "saturation": 0.22, "hue_shift_deg": 0.0 }
                }
            },
            // 全出血顶层：通透电影级精修片 + 全屏右扫擦除遮罩
            {
                "track_id": "s3_graded",
                "z_index": 14,
                "image_path": img_portrait_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],
                "effects": {
                    "color_adjust": { "brightness": -0.08, "contrast": 1.05, "saturation": 1.12, "hue_shift_deg": 0.0 }
                },
                "reveal_mask": {
                    "kind": "wipe_right",
                    "feather_px": 2.0,
                    "keyframes": [
                        { "frame": 0, "value": 0.18, "easing": "apple_ease" },
                        { "frame": 58, "value": 0.90, "easing": "apple_ease" },
                        { "frame": 96, "value": 0.84, "easing": "ease_in_out_cubic" }
                    ]
                }
            },
            // 全屏发光白色分屏滑块线（精确同步 0.22*1280=281.6 -> 0.86*1280=1100.8 -> 0.72*1280=921.6）
            {
                "track_id": "s3_wipe_line",
                "kind": "static_shapes", "z_index": 18,
                "shapes": [
                    { "type": "rect", "x": 229.4, "y": 0.0, "w": 2.0, "h": 720.0, "fill": [255, 255, 255, 235] },
                    { "type": "circle", "cx": 230.4, "cy": 330.0, "radius": 15.0, "fill": [255, 255, 255, 248], "stroke": [15, 18, 24, 180], "stroke_width": 2.5 }
                ],
                "keyframes": [
                    { "frame": 0, "tx": 0.0, "easing": "apple_ease" },
                    { "frame": 58, "tx": 921.6, "easing": "apple_ease" },
                    { "frame": 96, "tx": 844.8, "easing": "ease_in_out_cubic" }
                ]
            },
            // 底部渐变暗角压底，让 Apple 白色大标题悬浮在全出血画面上清晰锐利
            {
                "track_id": "s3_scrim",
                "kind": "gradient", "z_index": 22,
                "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [0, 0, 0, 0] },
                    { "pos": 0.56, "color": [0, 0, 0, 0] },
                    { "pos": 0.82, "color": [6, 8, 12, 188] },
                    { "pos": 1.0, "color": [6, 8, 12, 238] }
                ]
            },
            // 顶部极简毛玻璃角标
            {
                "track_id": "s3_top_bar",
                "kind": "static_shapes", "z_index": 25,
                "shapes": [
                    { "type": "rounded_rect", "x": 64.0, "y": 42.0, "w": 154.0, "h": 34.0, "rx": 17.0, "fill": [12, 14, 20, 168], "stroke": [255, 255, 255, 48], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 1126.0, "y": 42.0, "w": 90.0, "h": 34.0, "rx": 17.0, "fill": [12, 14, 20, 168], "stroke": [255, 255, 255, 48], "stroke_width": 1.0 }
                ]
            },
            {
                "track_id": "s3_tag_after",
                "kind": "text", "z_index": 26,
                "text": "AUTO GRADED",
                "x": 141, "y": 51, "font_size": 14, "font_family": "sans-bold",
                "color": [100, 210, 255, 255], "align": "center", "letter_spacing": 2.0
            },
            {
                "track_id": "s3_tag_raw",
                "kind": "text", "z_index": 26,
                "text": "RAW",
                "x": 1171, "y": 51, "font_size": 14, "font_family": "sans-bold",
                "color": [210, 214, 224, 230], "align": "center", "letter_spacing": 2.2
            },
            // 底部电影级浮层主标题
            {
                "track_id": "s3_kicker",
                "kind": "text", "z_index": 28,
                "text": "偃师是……",
                "x": 72, "y": 524, "font_size": 24, "font_family": "sans-bold",
                "color": [112, 214, 255, 255], "align": "left", "letter_spacing": 2.2
            },
            {
                "track_id": "s3_headline",
                "kind": "text", "z_index": 28,
                "text": "像 Lightroom 一样自动精修照片的暗房。",
                "x": 72, "y": 566, "font_size": 50, "font_family": "sans-bold",
                "color": [255, 255, 255, 255], "align": "left",
                "stagger_mode": "fade_up", "stagger_start_frame": 2, "stagger_delay_frames": 0.9
            },
            {
                "track_id": "s3_specs",
                "kind": "text", "z_index": 28,
                "text": "LINEAR RAW  ·  FILMIC TONE CURVE  ·  EXPOSURE +0.85 EV",
                "x": 72, "y": 642, "font_size": 20, "font_family": "sans-regular",
                "color": [206, 212, 226, 235], "align": "left", "letter_spacing": 1.6
            }
        ]
    }));

    // =========================================================================
    // SHOT 4 (102f / 4.25s): 「偃师是…… 高精 SVG」— 像素锯齿 vs 无限矢量微距推镜
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_4_svg",
        "title": "Shot 4 - Pixel to High-Precision SVG",
        "width": W, "height": H, "fps": FPS, "total_frames": 102,
        "background_rgba": [6, 11, 24, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.06,
            "bloom_strength": 0.16,
            "bloom_threshold": 0.76,
            "vignette_strength": 0.30
        },
        "tracks": [
            // 极细工程蓝图十字标尺与同心辅助圆（纯 Apple Design Lab 质感）
            {
                "track_id": "s4_blueprint",
                "kind": "static_shapes", "z_index": 6,
                "shapes": [
                    { "type": "polyline", "points": [[160, 320], [1120, 320]], "width_start": 1.0, "width_end": 1.0, "color": [88, 148, 255, 52] },
                    { "type": "polyline", "points": [[640, 56], [640, 584]], "width_start": 1.0, "width_end": 1.0, "color": [88, 148, 255, 52] },
                    { "type": "ring", "cx": 640.0, "cy": 320.0, "radius": 236.0, "thickness": 1.0, "color": [88, 148, 255, 64] },
                    { "type": "ring", "cx": 640.0, "cy": 320.0, "radius": 176.0, "thickness": 1.0, "color": [88, 148, 255, 42] }
                ]
            },
            // 底层：真实 22x22 锯齿像素化的偃师标志（Macro Pixelated）
            {
                "track_id": "s4_pixel_mark",
                "z_index": 12,
                "image_path": img_mark_pixel,
                "dst_rect": [448.0, 96.0, 384.0, 384.0],
                "keyframes": [
                    { "frame": 0, "sx": 0.96, "sy": 0.96, "pivot_x": 640, "pivot_y": 288 },
                    { "frame": 101, "sx": 1.12, "sy": 1.12, "pivot_x": 640, "pivot_y": 288, "easing": "ease_in_out_cubic" }
                ]
            },
            // 顶层：超清无损矢量版偃师标志 + 实时右扫对比擦除（左半像素 -> 右扫化为锐利矢量）
            {
                "track_id": "s4_vector_mark",
                "z_index": 15,
                "image_path": img_mark_vector,
                "dst_rect": [448.0, 96.0, 384.0, 384.0],
                "keyframes": [
                    { "frame": 0, "sx": 0.96, "sy": 0.96, "pivot_x": 640, "pivot_y": 288 },
                    { "frame": 101, "sx": 1.12, "sy": 1.12, "pivot_x": 640, "pivot_y": 288, "easing": "ease_in_out_cubic" }
                ],
                "reveal_mask": {
                    "kind": "wipe_right",
                    "feather_px": 1.5,
                    "keyframes": [
                        { "frame": 6, "value": 0.34, "easing": "apple_ease" },
                        { "frame": 66, "value": 0.68, "easing": "apple_ease" },
                        { "frame": 96, "value": 0.66, "easing": "ease_in_out_cubic" }
                    ]
                }
            },
            // 精密青色矢量分割线 + 贝塞尔锚点与切线控制手柄
            {
                "track_id": "s4_bezier_overlay",
                "kind": "static_shapes", "z_index": 20,
                "shapes": [
                    { "type": "polyline", "points": [[540, 198], [740, 198]], "width_start": 1.8, "width_end": 1.8, "color": [255, 196, 72, 235] },
                    { "type": "circle", "cx": 640.0, "cy": 198.0, "radius": 6.5, "fill": [255, 255, 255, 255], "stroke": [41, 151, 255, 255], "stroke_width": 2.5 },
                    { "type": "circle", "cx": 540.0, "cy": 198.0, "radius": 4.5, "fill": [255, 196, 72, 255] },
                    { "type": "circle", "cx": 740.0, "cy": 198.0, "radius": 4.5, "fill": [255, 196, 72, 255] },
                    { "type": "circle", "cx": 584.0, "cy": 212.0, "radius": 5.5, "fill": [10, 12, 16, 255], "stroke": [100, 232, 255, 255], "stroke_width": 2.2 },
                    { "type": "circle", "cx": 698.0, "cy": 212.0, "radius": 5.5, "fill": [10, 12, 16, 255], "stroke": [100, 232, 255, 255], "stroke_width": 2.2 }
                ],
                "keyframes": [
                    { "frame": 16, "opacity": 0.0 },
                    { "frame": 34, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            // 发光扫描线（跟随 wipe_right: 0.34*1280=435.2 -> 0.68*1280=870.4 -> 0.66*1280=844.8）
            {
                "track_id": "s4_scanline",
                "kind": "static_shapes", "z_index": 22,
                "shapes": [
                    { "type": "rect", "x": 434.2, "y": 98.0, "w": 2.0, "h": 444.0, "fill": [82, 212, 255, 240] }
                ],
                "keyframes": [
                    { "frame": 0, "tx": 0.0 },
                    { "frame": 6, "tx": 0.0, "easing": "apple_ease" },
                    { "frame": 66, "tx": 435.2, "easing": "apple_ease" },
                    { "frame": 96, "tx": 409.6, "easing": "ease_in_out_cubic" }
                ]
            },
            // 左右极简技术标注
            {
                "track_id": "s4_lbl_l",
                "kind": "text", "z_index": 24,
                "text": "SVG VECTOR · ∞ SCALE",
                "x": 224, "y": 304, "font_size": 20, "font_family": "sans-bold",
                "color": [100, 218, 255, 245], "align": "center", "letter_spacing": 2.2
            },
            {
                "track_id": "s4_lbl_r",
                "kind": "text", "z_index": 24,
                "text": "RASTER · 22×22 PX",
                "x": 1056, "y": 304, "font_size": 20, "font_family": "sans-bold",
                "color": [174, 182, 198, 235], "align": "center", "letter_spacing": 2.0
            },
            // 底部居中精炼大标题
            {
                "track_id": "s4_kicker",
                "kind": "text", "z_index": 28,
                "text": "偃师是……",
                "x": "50%", "y": 538, "font_size": 24, "font_family": "sans-bold",
                "color": [100, 218, 255, 255], "align": "center", "letter_spacing": 2.5
            },
            {
                "track_id": "s4_head",
                "kind": "text", "z_index": 28,
                "text": "将任意图像化为高精 SVG 的矢量引擎。",
                "x": "50%", "y": 574, "font_size": 50, "font_family": "sans-bold",
                "color": [250, 251, 255, 255], "align": "center",
                "stagger_mode": "fade_up", "stagger_start_frame": 2, "stagger_delay_frames": 0.9
            },
            {
                "track_id": "s4_sub",
                "kind": "text", "z_index": 28,
                "text": "三次贝塞尔精准拟合 · 放大一万倍，依然锐利如初。",
                "x": "50%", "y": 642, "font_size": 21, "font_family": "sans-regular",
                "color": [196, 204, 220, 240], "align": "center", "letter_spacing": 1.4
            }
        ]
    }));

    // =========================================================================
    // SHOT 5 (102f / 4.25s): 「偃师是…… 物理水墨」— 借鉴《一声北京·绢面团扇》翠绿底+生宣拱形构图 + 单遍无结节真流体水墨
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_5_ink",
        "title": "Shot 5 - Physical Fluid Ink Arch",
        "width": W, "height": H, "fps": FPS, "total_frames": 102,
        "background_rgba": [4, 42, 33, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.05,
            "warmth": 0.03,
            "vignette_strength": 0.30,
            "vignette_softness": 0.72
        },
        "tracks": [
            // 深翡翠影棚柔和顶部光晕
            {
                "track_id": "s5_emerald_glow",
                "kind": "point_light", "z_index": 4, "blend_mode": "screen",
                "x": "50%", "y": 260, "radius": 580,
                "color": [26, 138, 108, 120], "intensity": 0.65,
                "flicker_hz": 0.0, "flicker_amp": 0.0
            },
            // 借鉴《绢面团扇》：底部升起的温润生宣拱形画扇（带纤细暗金竹骨边线）
            {
                "track_id": "s5_fan_arch",
                "kind": "static_shapes", "z_index": 10,
                "shapes": [
                    { "type": "circle", "cx": 640.0, "cy": 1085.0, "radius": 745.0, "fill": [243, 237, 224, 255], "stroke": [196, 162, 104, 235], "stroke_width": 3.5 }
                ],
                "keyframes": [
                    { "frame": 0, "ty": 26.0 },
                    { "frame": 20, "ty": 0.0, "easing": "apple_ease" }
                ]
            },
            // 单遍连续真流体水墨（draw_frames: 1 彻底杜绝分段黑点结节 + wipe_right 如长卷徐徐展开 + live_wet_bloom 实时湿墨渗透！）
            {
                "track_id": "s5_ink_canvas",
                "kind": "ink_physics", "z_index": 14,
                "paper_kind": "xuan_raw",
                "seed": 202615,
                "live_wet_bloom": true,
                "bloom_substeps_per_frame": 2,
                "reveal_mask": {
                    "kind": "wipe_right",
                    "feather_px": 28.0,
                    "keyframes": [
                        { "frame": 4, "value": 0.05, "easing": "apple_ease" },
                        { "frame": 62, "value": 1.0, "easing": "ease_in_out_cubic" }
                    ]
                },
                "strokes": [
                    // 远山淡墨云烟（大羊毫饱水晕染，层次厚润）
                    {
                        "start_frame": 0, "draw_frames": 1,
                        "size_px": 92.0, "brush_name": "maobi-yanghao-wash",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [54, 64, 60], "belly_rgb": [146, 156, 150],
                        "tip_ink": 0.56, "belly_ink": 0.24, "water": 0.94, "evolve_steps": 6,
                        "points": [
                            [160, 635, 0.40], [360, 495, 0.88], [585, 540, 0.76],
                            [830, 435, 0.95], [1120, 590, 0.42]
                        ]
                    },
                    // 中景焦墨山脊（浓淡对比凸显宣纸渗化）
                    {
                        "start_frame": 0, "draw_frames": 1,
                        "size_px": 54.0, "brush_name": "maobi-yanghao-wash",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [16, 22, 20], "belly_rgb": [62, 72, 68],
                        "tip_ink": 0.86, "belly_ink": 0.44, "water": 0.84, "evolve_steps": 5,
                        "points": [
                            [220, 685, 0.48], [470, 558, 0.92], [720, 604, 0.80], [1030, 646, 0.42]
                        ]
                    },
                    // 近景孤峰点苔
                    {
                        "start_frame": 0, "draw_frames": 1,
                        "size_px": 26.0, "brush_name": "maobi-yanghao-wash",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [14, 18, 16], "belly_rgb": [42, 48, 46],
                        "tip_ink": 0.92, "belly_ink": 0.55, "water": 0.76, "evolve_steps": 4,
                        "points": [
                            [310, 692, 0.60], [450, 624, 0.86], [560, 668, 0.48]
                        ]
                    },
                    // 右侧斜出墨竹枝干
                    {
                        "start_frame": 0, "draw_frames": 1,
                        "size_px": 13.0, "brush_name": "maobi-langhao-line",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [18, 22, 20], "belly_rgb": [42, 48, 46],
                        "tip_ink": 0.90, "belly_ink": 0.54, "water": 0.68, "evolve_steps": 3,
                        "points": [
                            [920, 710, 0.85], [885, 580, 0.75], [835, 468, 0.58], [768, 396, 0.32]
                        ]
                    },
                    // 逸笔竹叶 1
                    {
                        "start_frame": 0, "draw_frames": 1,
                        "size_px": 14.0, "brush_name": "maobi-langhao-line",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [18, 22, 20], "belly_rgb": [46, 52, 50],
                        "tip_ink": 0.88, "belly_ink": 0.46, "water": 0.70, "evolve_steps": 3,
                        "points": [
                            [842, 476, 0.82], [755, 452, 0.55], [675, 482, 0.14]
                        ]
                    },
                    // 逸笔竹叶 2
                    {
                        "start_frame": 0, "draw_frames": 1,
                        "size_px": 13.0, "brush_name": "maobi-langhao-line",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [20, 24, 22], "belly_rgb": [48, 54, 52],
                        "tip_ink": 0.85, "belly_ink": 0.44, "water": 0.72, "evolve_steps": 3,
                        "points": [
                            [878, 558, 0.80], [958, 528, 0.54], [1038, 556, 0.14]
                        ]
                    }
                ]
            },
            // 拱形扇面右缘朱砂闲章
            {
                "track_id": "s5_seal",
                "kind": "static_shapes", "z_index": 24, "in_frame": 54, "out_frame": 102,
                "shapes": [
                    { "type": "rounded_rect", "x": 1018.0, "y": 438.0, "w": 36.0, "h": 36.0, "rx": 4.0, "fill": [182, 40, 32, 238] }
                ],
                "keyframes": [
                    { "frame": 54, "sx": 1.24, "sy": 1.24, "pivot_x": 1036, "pivot_y": 456, "opacity": 0.0 },
                    { "frame": 62, "sx": 1.0, "sy": 1.0, "pivot_x": 1036, "pivot_y": 456, "opacity": 1.0, "easing": "spring" }
                ]
            },
            {
                "track_id": "s5_seal_txt",
                "kind": "text", "z_index": 26, "in_frame": 56, "out_frame": 102,
                "text": "偃",
                "x": 1036, "y": 444, "font_size": 21, "font_family": "serif-bold",
                "color": [248, 243, 234, 255], "align": "center"
            },
            // 深翠天幕上方极简画廊宋体居中排版（致敬《一声北京》克制高级感）
            {
                "track_id": "s5_kicker",
                "kind": "text", "z_index": 28,
                "text": "偃师是……",
                "x": "50%", "y": 106, "font_size": 24, "font_family": "sans-bold",
                "color": [228, 194, 132, 248], "align": "center", "letter_spacing": 3.5
            },
            {
                "track_id": "s5_head",
                "kind": "text", "z_index": 28,
                "text": "懂生宣、懂水墨的流体画室。",
                "x": "50%", "y": 148, "font_size": 62, "font_family": "serif-bold",
                "color": [252, 248, 240, 255],
                "fill_gradient": [{ "pos": 0.0, "color": [255, 253, 248, 255] }, { "pos": 1.0, "color": [230, 214, 182, 255] }], "gradient_angle_deg": 90.0,
                "align": "center", "letter_spacing": 4.0,
                "stagger_mode": "fade_up", "stagger_start_frame": 2, "stagger_delay_frames": 1.2
            },
            {
                "track_id": "s5_sub",
                "kind": "text", "z_index": 28,
                "text": "生宣毛细渗墨  ·  实时物理流体渲染",
                "x": "50%", "y": 236, "font_size": 21, "font_family": "sans-regular",
                "color": [182, 218, 204, 235], "align": "center", "letter_spacing": 2.4
            }
        ]
    }));

    // =========================================================================
    // SHOT 6 (108f / 4.5s): 「偃师是…… 古典油画」— 全出血明暗厚涂微距推拉
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_6_oil",
        "title": "Shot 6 - Full-Bleed Classical Oil Studio",
        "width": W, "height": H, "fps": FPS, "total_frames": 108,
        "background_rgba": [8, 8, 10, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.06,
            "warmth": 0.06,
            "bloom_strength": 0.16,
            "bloom_threshold": 0.78,
            "vignette_strength": 0.34,
            "vignette_softness": 0.70
        },
        "tracks": [
            // 全出血 1280x720 原生高清古典油画 + 自身轨道慢速微距推镜（保证前景画廊文字绝对稳定不裁切）
            {
                "track_id": "s6_oil_full",
                "z_index": 10,
                "image_path": img_oil_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],

                "keyframes": [
                    { "frame": 0, "sx": 1.02, "sy": 1.02, "tx": 0.0, "ty": 0.0, "pivot_x": 640, "pivot_y": 300 },
                    { "frame": 107, "sx": 1.13, "sy": 1.13, "tx": -24.0, "ty": 10.0, "pivot_x": 640, "pivot_y": 300, "easing": "ease_in_out_cubic" }
                ]
            },
            // 缓慢掠过的博物馆暖聚光
            {
                "track_id": "s6_spot",
                "kind": "point_light", "z_index": 16, "blend_mode": "screen",
                "x": 580, "y": 240, "radius": 520,
                "color": [255, 224, 174, 110], "intensity": 0.50,
                "flicker_hz": 0.0, "flicker_amp": 0.0,
                "keyframes": [
                    { "frame": 0, "tx": -80.0 },
                    { "frame": 107, "tx": 140.0, "easing": "ease_in_out_cubic" }
                ]
            },
            // 底部电影暗角渐变
            {
                "track_id": "s6_scrim",
                "kind": "gradient", "z_index": 20,
                "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [0, 0, 0, 0] },
                    { "pos": 0.54, "color": [0, 0, 0, 0] },
                    { "pos": 0.80, "color": [6, 6, 8, 195] },
                    { "pos": 1.0, "color": [6, 6, 8, 242] }
                ]
            },
            {
                "track_id": "s6_kicker",
                "kind": "text", "z_index": 28,
                "text": "偃师是……",
                "x": 72, "y": 520, "font_size": 24, "font_family": "sans-bold",
                "color": [236, 200, 136, 255], "align": "left", "letter_spacing": 2.5
            },
            {
                "track_id": "s6_head",
                "kind": "text", "z_index": 28,
                "text": "有厚涂与罩染的古典油画工坊。",
                "x": 72, "y": 556, "font_size": 56, "font_family": "serif-bold",
                "color": [252, 248, 240, 255],
                "fill_gradient": [{ "pos": 0.0, "color": [255, 253, 247, 255] }, { "pos": 1.0, "color": [232, 208, 168, 255] }], "gradient_angle_deg": 90.0,
                "align": "left", "letter_spacing": 2.2,
                "stagger_mode": "fade_up", "stagger_start_frame": 2, "stagger_delay_frames": 1.1
            },
            {
                "track_id": "s6_sub",
                "kind": "text", "z_index": 28,
                "text": "画中每一笔油彩，皆由 AI 驱动偃师物理画笔逐笔绘制。",
                "x": 72, "y": 640, "font_size": 22, "font_family": "sans-regular",
                "color": [214, 216, 226, 242], "align": "left"
            }
        ]
    }));

    // =========================================================================
    // SHOT 7 (108f / 4.5s): 「ONE MORE THING」— Apple Keynote 反转 + 钛灰玻璃态时间轴
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_7_meta",
        "title": "Shot 7 - One More Thing Meta Reveal",
        "width": W, "height": H, "fps": FPS, "total_frames": 108,
        "background_rgba": [0, 0, 0, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.06,
            "bloom_strength": 0.20,
            "bloom_threshold": 0.72,
            "bloom_radius": 12,
            "vignette_strength": 0.30
        },
        "tracks": [
            // 克制的冷钛蓝影棚背光
            {
                "track_id": "s7_glow",
                "kind": "point_light", "z_index": 4, "blend_mode": "screen",
                "x": "50%", "y": 280, "radius": 520,
                "color": [88, 146, 255, 86], "intensity": 0.56,
                "flicker_hz": 0.0, "flicker_amp": 0.0
            },
            {
                "track_id": "s7_eyebrow",
                "kind": "text", "z_index": 24,
                "text": "ONE MORE THING",
                "x": "50%", "y": 102, "font_size": 22, "font_family": "sans-bold",
                "color": [88, 182, 255, 255], "align": "center", "letter_spacing": 5.5,
                "keyframes": [
                    { "frame": 0, "ty": 8.0, "opacity": 0.3 },
                    { "frame": 12, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s7_line1",
                "kind": "text", "z_index": 26,
                "text": "甚至，你正在看的这部宣传片",
                "x": "50%", "y": 168, "font_size": 58, "font_family": "sans-bold",
                "color": [245, 245, 247, 255], "align": "center",
                "stagger_mode": "fade_up", "stagger_start_frame": 4, "stagger_delay_frames": 1.2
            },
            {
                "track_id": "s7_line2",
                "kind": "text", "z_index": 28,
                "text": "也是由偃师逐帧渲染的。",
                "x": "50%", "y": 258, "font_size": 66, "font_family": "sans-bold",
                "color": [255, 255, 255, 255],
                "fill_gradient": [{ "pos": 0.0, "color": [72, 184, 255, 255] }, { "pos": 0.5, "color": [168, 132, 255, 255] }, { "pos": 1.0, "color": [248, 122, 182, 255] }], "gradient_angle_deg": 0.0,
                "align": "center",
                "keyframes": [
                    { "frame": 22, "ty": 18.0, "opacity": 0.0 },
                    { "frame": 38, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            // Final Cut Pro / macOS Pro 级极简深色玻璃态多轨时间轴（告别花哨糖果色）
            {
                "track_id": "s7_timeline_glass",
                "kind": "static_shapes", "z_index": 20, "in_frame": 36, "out_frame": 108,
                "shapes": [
                    // 主面板：深空玻璃底 + 1px 钛金细边
                    { "type": "rounded_rect", "x": 152.0, "y": 406.0, "w": 976.0, "h": 228.0, "rx": 18.0, "fill": [16, 18, 24, 242], "stroke": [255, 255, 255, 34], "stroke_width": 1.2 },
                    // 顶部时间标尺横线
                    { "type": "polyline", "points": [[152, 444], [1128, 444]], "width_start": 1.0, "width_end": 1.0, "color": [255, 255, 255, 22] },
                    // 轨道 1: KINETIC TYPE + 暗蓝精简片段
                    { "type": "rounded_rect", "x": 292.0, "y": 462.0, "w": 210.0, "h": 28.0, "rx": 6.0, "fill": [36, 98, 188, 215], "stroke": [110, 178, 255, 110], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 510.0, "y": 462.0, "w": 248.0, "h": 28.0, "rx": 6.0, "fill": [48, 86, 152, 210], "stroke": [110, 178, 255, 95], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 766.0, "y": 462.0, "w": 326.0, "h": 28.0, "rx": 6.0, "fill": [64, 72, 118, 215], "stroke": [158, 168, 224, 95], "stroke_width": 1.0 },
                    // 轨道 2: FLUID INK / OIL（克制琥珀金与钛青）
                    { "type": "rounded_rect", "x": 324.0, "y": 504.0, "w": 340.0, "h": 28.0, "rx": 6.0, "fill": [146, 108, 52, 210], "stroke": [232, 194, 128, 110], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 672.0, "y": 504.0, "w": 388.0, "h": 28.0, "rx": 6.0, "fill": [38, 112, 116, 210], "stroke": [112, 212, 216, 100], "stroke_width": 1.0 },
                    // 轨道 3: CAMERA & RIG（深钛灰长轨）
                    { "type": "rounded_rect", "x": 292.0, "y": 546.0, "w": 798.0, "h": 24.0, "rx": 6.0, "fill": [44, 48, 58, 225], "stroke": [132, 140, 158, 80], "stroke_width": 1.0 },
                    // 轨道 4: POST FX / LUT
                    { "type": "rounded_rect", "x": 292.0, "y": 584.0, "w": 712.0, "h": 24.0, "rx": 6.0, "fill": [32, 35, 44, 225], "stroke": [108, 116, 134, 70], "stroke_width": 1.0 }
                ],
                "keyframes": [
                    { "frame": 36, "ty": 32.0, "opacity": 0.0 },
                    { "frame": 50, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s7_tl_hdr",
                "kind": "text", "z_index": 24, "in_frame": 42, "out_frame": 108,
                "text": "YANSHI SEQUENCER  ·  1280×720  ·  24 FPS  ·  8 SHOTS",
                "x": 176, "y": 418, "font_size": 13, "font_family": "sans-regular",
                "color": [152, 160, 176, 220], "align": "left", "letter_spacing": 2.2
            },
            {
                "track_id": "s7_tl_tc",
                "kind": "text", "z_index": 24, "in_frame": 42, "out_frame": 108,
                "text": "00:00:31:18",
                "x": 1102, "y": 418, "font_size": 13, "font_family": "sans-bold",
                "color": [232, 236, 244, 235], "align": "right", "letter_spacing": 1.8
            },
            {
                "track_id": "s7_tl_labels",
                "kind": "text", "z_index": 24, "in_frame": 42, "out_frame": 108,
                "text": "TYPE & FX\nMEDIUMS\nCAMERA\nCOLOR LUT",
                "x": 176, "y": 466, "font_size": 13, "font_family": "sans-regular",
                "color": [168, 176, 192, 225], "align": "left", "line_height": 3.12, "letter_spacing": 1.6
            },
            // 锐利白色播放头（带红色顶端指示器，从左平滑扫向右）
            {
                "track_id": "s7_playhead",
                "kind": "static_shapes", "z_index": 28, "in_frame": 46, "out_frame": 108,
                "shapes": [
                    { "type": "rect", "x": 310.0, "y": 444.0, "w": 2.0, "h": 182.0, "fill": [255, 255, 255, 240] },
                    { "type": "rounded_rect", "x": 304.0, "y": 436.0, "w": 14.0, "h": 10.0, "rx": 3.0, "fill": [255, 69, 58, 255] }
                ],
                "keyframes": [
                    { "frame": 46, "tx": 0.0 },
                    { "frame": 107, "tx": 760.0, "easing": "ease_in_out_cubic" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 8 (90f / 3.75s): 品牌终幕 — 官方深色圆角图标 + 极简 Apple Keynote 收官
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_8_finale",
        "title": "Shot 8 - Yanshi Brand Finale",
        "width": W, "height": H, "fps": FPS, "total_frames": 90,
        "background_rgba": [0, 0, 0, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.05,
            "bloom_strength": 0.22,
            "bloom_threshold": 0.72,
            "bloom_radius": 14,
            "vignette_strength": 0.26
        },
        "tracks": [
            // 丝绒感双色影棚光晕（借鉴电影终幕克制色晕）
            {
                "track_id": "s8_glow_cool",
                "kind": "point_light", "z_index": 4, "blend_mode": "screen",
                "x": 520, "y": 258, "radius": 360,
                "color": [72, 148, 255, 76], "intensity": 0.52,
                "flicker_hz": 0.0, "flicker_amp": 0.0
            },
            {
                "track_id": "s8_glow_warm",
                "kind": "point_light", "z_index": 5, "blend_mode": "screen",
                "x": 760, "y": 258, "radius": 360,
                "color": [238, 182, 118, 82], "intensity": 0.54,
                "flicker_hz": 0.0, "flicker_amp": 0.0
            },
            // 官方深色模式 App 图标（无缝融入纯黑影棚 + 1px 微光边缘 + 斜向扫光）
            {
                "track_id": "s8_icon_rim",
                "kind": "static_shapes", "z_index": 16,
                "shapes": [
                    { "type": "rounded_rect", "x": 556.0, "y": 172.0, "w": 168.0, "h": 168.0, "rx": 38.0, "fill": [26, 27, 33, 255], "stroke": [255, 255, 255, 42], "stroke_width": 1.4 }
                ],
                "keyframes": [
                    { "frame": 0, "sx": 0.90, "sy": 0.90, "pivot_x": 640, "pivot_y": 256, "opacity": 0.22 },
                    { "frame": 16, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 256, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s8_icon",
                "z_index": 18,
                "image_path": img_icon_dark,
                "dst_rect": [558.0, 174.0, 164.0, 164.0],
                "effects": {
                    "light_sweep": { "angle_deg": 28.0, "width_px": 42.0, "intensity": 0.45, "start_frame": 18, "end_frame": 56, "repeat": false }
                },
                "keyframes": [
                    { "frame": 0, "sx": 0.90, "sy": 0.90, "pivot_x": 640, "pivot_y": 256, "opacity": 0.22 },
                    { "frame": 16, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 256, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s8_brand",
                "kind": "text", "z_index": 24,
                "text": "偃师  Yanshi",
                "x": "50%", "y": 380, "font_size": 64, "font_family": "sans-bold",
                "color": [252, 252, 255, 255],
                "fill_gradient": [{ "pos": 0.0, "color": [255, 255, 255, 255] }, { "pos": 1.0, "color": [206, 212, 226, 255] }], "gradient_angle_deg": 90.0,
                "align": "center", "letter_spacing": 4.2,
                "keyframes": [
                    { "frame": 12, "ty": 14.0, "opacity": 0.0 },
                    { "frame": 28, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s8_tagline",
                "kind": "text", "z_index": 24,
                "text": "为人类与 AI 共创而生的原生创作引擎",
                "x": "50%", "y": 470, "font_size": 26, "font_family": "sans-regular",
                "color": [214, 218, 230, 245], "align": "center", "letter_spacing": 2.2,
                "keyframes": [
                    { "frame": 22, "ty": 10.0, "opacity": 0.0 },
                    { "frame": 38, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s8_url",
                "kind": "text", "z_index": 24,
                "text": "yanshi-online.wangda.today",
                "x": "50%", "y": 552, "font_size": 21, "font_family": "sans-bold",
                "color": [96, 178, 255, 255], "align": "center", "letter_spacing": 2.2,
                "keyframes": [
                    { "frame": 32, "opacity": 0.0 },
                    { "frame": 48, "opacity": 1.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // 为每一幕导出 2x2 QA 联系表（使用真实的 render_animation_frame MCP 工具）
    // =========================================================================
    let shot_ids = [
        "shot_1_question",
        "shot_2_legend",
        "shot_3_lightroom",
        "shot_4_svg",
        "shot_5_ink",
        "shot_6_oil",
        "shot_7_meta",
        "shot_8_finale",
    ];
    for sid in &shot_ids {
        let sheet_path = qa_dir.join(format!("{sid}_sheet.png"));
        let (samples, cols) = if *sid == "shot_1_question" { (6, 3) } else { (4, 2) };
        mcp(&registry, &mut ctx, "render_animation_frame", json!({
            "doc_id": sid,
            "contact_sheet": true,
            "samples": samples,
            "cols": cols,
            "thumb_max_w": 440,
            "path": sheet_path.to_string_lossy(),
            "want_image": false
        }));
    }

    // =========================================================================
    // 通过 export_animation_video 的 shot_sequence 将 8 幕无缝串联并导出最终 MP4
    // =========================================================================
    let final_mp4 = out_dir.join("yanshi_apple_promo.mp4");
    let cache_dir = PathBuf::from("/tmp/yanshi_promo_shot_cache_v2");
    let _ = std::fs::create_dir_all(&cache_dir);

    let export_res = mcp(&registry, &mut ctx, "export_animation_video", json!({
        "path": final_mp4.to_string_lossy(),
        "format": "mp4",
        "cache_dir": cache_dir.to_string_lossy(),
        "shot_sequence": {
            "title": "Meet Yanshi - Apple Keynote Director's Cut",
            "shots": [
                { "shot_id": "s1", "doc_id": "shot_1_question",  "transition_out": { "kind": "fade_black",    "duration_frames": 8 } },
                { "shot_id": "s2", "doc_id": "shot_2_legend",    "transition_out": { "kind": "fade_black",    "duration_frames": 10 } },
                { "shot_id": "s3", "doc_id": "shot_3_lightroom", "transition_out": { "kind": "blur_slide",    "duration_frames": 8 } },
                { "shot_id": "s4", "doc_id": "shot_4_svg",       "transition_out": { "kind": "fade_paper",    "duration_frames": 10 } },
                { "shot_id": "s5", "doc_id": "shot_5_ink",       "transition_out": { "kind": "ink_wash_wipe", "duration_frames": 10 } },
                { "shot_id": "s6", "doc_id": "shot_6_oil",       "transition_out": { "kind": "fade_black",    "duration_frames": 10 } },
                { "shot_id": "s7", "doc_id": "shot_7_meta",      "transition_out": { "kind": "fade_black",    "duration_frames": 10 } },
                { "shot_id": "s8", "doc_id": "shot_8_finale" }
            ]
        }
    }));

    println!("=== PROMO DIRECTOR'S CUT EXPORT REPORT ===");
    println!("{}", serde_json::to_string_pretty(&export_res).unwrap());
}
