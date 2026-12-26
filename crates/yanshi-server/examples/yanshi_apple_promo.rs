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
//! - Shot 6 (108f): 「偃师物理画笔」三幅真实延时成画视频同框联映（bitmap_sequence）+ 极简美术馆明朝字幕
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
const FONT_INTER_SEMI: &str = "/usr/share/fonts/opentype/inter/InterDisplay-SemiBold.otf";
const FONT_INTER_MED: &str = "/usr/share/fonts/opentype/inter/InterDisplay-Medium.otf";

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
fn prepare_hd_assets(repo_root: &Path, dst_dir: &Path) -> (String, String, String, String, String, String, String, String) {
    std::fs::create_dir_all(dst_dir).expect("mkdir assets_hd");

    // 1. 徕卡胶片质感真实电影人像（1280x720 全出血暗房原片）
    let portrait_src = repo_root.join("assets/promo/yanshi-darkroom-portrait.jpg");
    assert!(portrait_src.exists(), "missing assets/promo/yanshi-darkroom-portrait.jpg");
    let portrait_16x9 = dst_dir.join("portrait_leica_16x9.jpg");
    std::fs::copy(&portrait_src, &portrait_16x9).expect("copy leica portrait");

    // 2. 将仓库内三部真实绘画延时视频（夏夜少女、白裙古典油画、青绿肖像）变速合成为 108 帧三联画美术馆序列
    let triptych_dir = PathBuf::from("/tmp/yanshi_triptych_seq");
    let existing_frames = std::fs::read_dir(&triptych_dir)
        .map(|it| it.filter_map(|e| e.ok()).filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("jpg")).count())
        .unwrap_or(0);
    if existing_frames < 108 {
        let _ = std::fs::create_dir_all(&triptych_dir);
        let summer_mp4 = repo_root.join("web/showcase/painting-summer-girl.mp4");
        let white_dress_mp4 = repo_root.join("web/showcase/painting-white-dress.mp4");
        let teal_mp4 = repo_root.join("web/showcase/painting-teal-portrait.mp4");
        let filter_complex = concat!(
            "color=c=#08080A:s=1280x720:d=4.5:r=24[bg];",
            "[0:v]setpts=PTS*(4.5/29.5),fps=24,scale=346:490:force_original_aspect_ratio=increase,crop=346:490,trim=duration=4.5,setpts=PTS-STARTPTS[v0];",
            "[1:v]setpts=PTS*(4.5/27.833333),fps=24,scale=346:490:force_original_aspect_ratio=increase,crop=346:490,trim=duration=4.5,setpts=PTS-STARTPTS[v1];",
            "[2:v]setpts=PTS*(4.5/30.2),fps=24,scale=346:490:force_original_aspect_ratio=increase,crop=346:490,trim=duration=4.5,setpts=PTS-STARTPTS[v2];",
            "[bg][v0]overlay=92:68:shortest=1[t1];",
            "[t1][v1]overlay=467:68:shortest=1[t2];",
            "[t2][v2]overlay=842:68:shortest=1[out]"
        );
        let out_pat = triptych_dir.join("frame_%04d.jpg");
        run_ffmpeg(&[
            "-i", summer_mp4.to_str().unwrap(),
            "-i", white_dress_mp4.to_str().unwrap(),
            "-i", teal_mp4.to_str().unwrap(),
            "-filter_complex", filter_complex,
            "-map", "[out]",
            "-frames:v", "108",
            "-q:v", "3",
            out_pat.to_str().unwrap(),
        ]);
    }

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

    // 5. 开篇宣纸渗墨动态底纹序列（44 帧，取自真实水墨延时视频前段淡墨晕染）
    let open_ink_dir = PathBuf::from("/tmp/yanshi_open_ink_seq");
    let existing_open = std::fs::read_dir(&open_ink_dir)
        .map(|it| it.filter_map(|e| e.ok()).filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("jpg")).count())
        .unwrap_or(0);
    let yugezi_mp4 = repo_root.join("assets/promo/ink-zhangzhihe-yugezi.mp4");
    let shanju_mp4 = repo_root.join("assets/promo/ink-wangwei-shanju.mp4");
    let triptych_img = repo_root.join("assets/promo/ink-triptych-scrolls.jpg");
    if existing_open < 38 {
        let _ = std::fs::create_dir_all(&open_ink_dir);
        let open_pat = open_ink_dir.join("frame_%04d.jpg");
        run_ffmpeg(&[
            "-ss", "3.0", "-t", "12.0",
            "-i", yugezi_mp4.to_str().unwrap(),
            "-filter_complex",
            "color=c=#F4F1EA:s=1280x720:d=1.6:r=24[paper];[0:v]setpts=PTS*(1.6/12.0),fps=24,scale=1280:-2,crop=1280:720:0:460,gblur=sigma=1.5,format=rgba,colorchannelmixer=aa=0.22[ink];[paper][ink]overlay=0:0:shortest=1[out]",
            "-map", "[out]", "-frames:v", "38", "-q:v", "3",
            open_pat.to_str().unwrap(),
        ]);
    }

    // 6. 镜头 5 真实物理水墨三联立轴动态序列（王维《山居秋暝》+ 张志和《渔歌子》实拍延时 + 柳宗元《江雪》渐显）
    let ink_triptych_dir = PathBuf::from("/tmp/yanshi_ink_triptych_seq");
    let existing_ink = std::fs::read_dir(&ink_triptych_dir)
        .map(|it| it.filter_map(|e| e.ok()).filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("jpg")).count())
        .unwrap_or(0);
    if existing_ink < 114 {
        let _ = std::fs::create_dir_all(&ink_triptych_dir);
        let jiangxue_panel = dst_dir.join("ink_jiangxue_panel.png");
        run_ffmpeg(&[
            "-i", triptych_img.to_str().unwrap(),
            "-vf", "crop=312:555:687:21,scale=288:504:flags=lanczos",
            jiangxue_panel.to_str().unwrap(),
        ]);
        let ink_pat = ink_triptych_dir.join("frame_%04d.jpg");
        let fc = concat!(
            "color=c=#E4DED2:s=1280x720:d=4.75:r=24[bg];",
            "color=c=#EFE9DC:s=288x504:d=4.75:r=24[rpaper];",
            "[0:v]setpts=PTS*(4.0/33.2),fps=24,scale=288:504:flags=lanczos,tpad=stop_mode=clone:stop_duration=1.0,trim=duration=4.75,setpts=PTS-STARTPTS[v0];",
            "[1:v]setpts=PTS*(4.0/33.2),fps=24,scale=288:504:flags=lanczos,tpad=stop_mode=clone:stop_duration=1.0,trim=duration=4.75,setpts=PTS-STARTPTS[v1];",
            "[2:v]fps=24,format=rgba,fade=t=in:st=0.25:d=2.8:alpha=1[v2a];",
            "[rpaper][v2a]overlay=0:0:shortest=1[v2];",
            "[bg][v0]overlay=164:56:shortest=1[t1];",
            "[t1][v1]overlay=496:56:shortest=1[t2];",
            "[t2][v2]overlay=828:56:shortest=1[out]"
        );
        run_ffmpeg(&[
            "-i", shanju_mp4.to_str().unwrap(),
            "-i", yugezi_mp4.to_str().unwrap(),
            "-loop", "1", "-t", "4.75", "-i", jiangxue_panel.to_str().unwrap(),
            "-filter_complex", fc,
            "-map", "[out]", "-frames:v", "114", "-q:v", "3",
            ink_pat.to_str().unwrap(),
        ]);
    }

    (
        portrait_16x9.to_string_lossy().into_owned(),
        triptych_dir.to_string_lossy().into_owned(),
        icon_raster_px.to_string_lossy().into_owned(),
        icon_vector_hd.to_string_lossy().into_owned(),
        icon_dark_hd.to_string_lossy().into_owned(),
        automaton_hand.to_string_lossy().into_owned(),
        open_ink_dir.to_string_lossy().into_owned(),
        ink_triptych_dir.to_string_lossy().into_owned(),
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

    let (img_portrait_hd, triptych_seq_dir, img_mark_pixel, img_mark_vector, img_icon_dark, img_automaton_hd, open_ink_seq_dir, ink_triptych_seq_dir) =
        prepare_hd_assets(&repo_root, &assets_dir);

    let mut ws = Workspace::in_memory(DocumentSettings::default());
    let doc_id = "yanshi_apple_promo_dc";
    ws.create_document(NewDocument::new(doc_id, W, H), "director:1", "apple_dc")
        .expect("create doc");
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "director:1", "apple_dc");

    // =========================================================================
    // SHOT 1 (114f / 4.75s): 序幕 — 真实宣纸淡墨晕染发问 -> 瞬切电影黑引出《列子》典故
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_1_question",
        "title": "Shot 1 - Prologue",
        "width": W, "height": H, "fps": FPS, "total_frames": 114,
        "background_rgba": [244, 241, 234, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.02,
            "vignette_strength": 0.0
        },
        "tracks": [
            // ── Beat 0 (0..38f): 真实物理水墨淡墨晕染在温润宣纸上缓缓呼吸 ──
            {
                "track_id": "s1_ink_backdrop",
                "kind": "bitmap_sequence", "z_index": 5, "in_frame": 0, "out_frame": 38,
                "frames_dir": open_ink_seq_dir,
                "hold": 1,
                "loop_mode": "hold_last"
            },
            {
                "track_id": "s1_prologue_tag",
                "kind": "text", "z_index": 20, "in_frame": 0, "out_frame": 38,
                "text": "PROLOGUE",
                "x": "50%", "y": 274, "font_size": 12, "font_path": FONT_INTER_MED,
                "color": [134, 128, 118, 235], "align": "center", "letter_spacing": 5.2,
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 10, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 37, "opacity": 1.0 }
                ]
            },
            {
                "track_id": "s1_q_title",
                "kind": "text", "z_index": 22, "in_frame": 0, "out_frame": 38,
                "text": "什么是偃师？",
                "x": "50%", "y": 310, "font_size": 78, "font_family": "serif-regular",
                "color": [24, 23, 21, 255], "align": "center", "letter_spacing": 6.0,
                "keyframes": [
                    { "frame": 0, "ty": 10.0, "opacity": 0.25 },
                    { "frame": 12, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 37, "ty": 0.0, "opacity": 1.0 }
                ]
            },

            // ── Beat 1 (38..76f): 骤切深邃电影黑，一缕细金短线，直入三千年前典故 ──
            {
                "track_id": "s1_black_flip",
                "kind": "static_shapes", "z_index": 28, "in_frame": 38, "out_frame": 114,
                "shapes": [
                    { "type": "rect", "x": 0.0, "y": 0.0, "w": 1280.0, "h": 720.0, "fill": [6, 6, 8, 255] }
                ]
            },
            {
                "track_id": "s1_gold_rule",
                "kind": "static_shapes", "z_index": 30, "in_frame": 40, "out_frame": 114,
                "shapes": [
                    { "type": "polyline", "points": [[616, 294], [664, 294]], "width_start": 1.2, "width_end": 1.2, "color": [188, 164, 122, 210] }
                ],
                "keyframes": [
                    { "frame": 40, "opacity": 0.0 },
                    { "frame": 50, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s1_line1",
                "kind": "text", "z_index": 32, "in_frame": 40, "out_frame": 76,
                "text": "三千年前，周穆王西巡。",
                "x": "50%", "y": 324, "font_size": 46, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "center", "letter_spacing": 3.0,
                "keyframes": [
                    { "frame": 40, "ty": 8.0, "opacity": 0.0 },
                    { "frame": 50, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 69, "opacity": 1.0 },
                    { "frame": 75, "opacity": 0.0 }
                ]
            },
            {
                "track_id": "s1_cite",
                "kind": "text", "z_index": 32, "in_frame": 44, "out_frame": 76,
                "text": "《列子 · 汤问》",
                "x": "50%", "y": 396, "font_size": 19, "font_family": "serif-regular",
                "color": [142, 136, 126, 235], "align": "center", "letter_spacing": 3.0,
                "keyframes": [
                    { "frame": 44, "opacity": 0.0 },
                    { "frame": 54, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 69, "opacity": 1.0 },
                    { "frame": 75, "opacity": 0.0 }
                ]
            },

            // ── Beat 2 (76..114f): 静默衔接「偃师造人」主画面 ──
            {
                "track_id": "s1_line2",
                "kind": "text", "z_index": 32, "in_frame": 76, "out_frame": 114,
                "text": "一位工匠，以木革胶漆造出「人」。",
                "x": "50%", "y": 324, "font_size": 46, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "center", "letter_spacing": 2.6,
                "keyframes": [
                    { "frame": 76, "ty": 8.0, "opacity": 0.0 },
                    { "frame": 86, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 113, "opacity": 1.0 }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 2 (114f / 4.75s): 「偃师造人」— 紫檀黄铜机关手雕塑 + 极简画廊单层明朝排版
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_2_legend",
        "title": "Shot 2 - Legend of Yanshi",
        "width": W, "height": H, "fps": FPS, "total_frames": 114,
        "background_rgba": [0, 0, 0, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.05,
            "warmth": 0.03,
            "vignette_strength": 0.24,
            "vignette_softness": 0.78,
            "letterbox_ratio": 2.25
        },
        "tracks": [
            // 全出血博物馆雕塑级机关木手（缓慢克制微距推近）
            {
                "track_id": "s2_automaton",
                "z_index": 10,
                "image_path": img_automaton_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],
                "keyframes": [
                    { "frame": 0, "tx": 40.0, "sx": 1.03, "sy": 1.03, "pivot_x": 960, "pivot_y": 360, "opacity": 0.22 },
                    { "frame": 14, "tx": 34.0, "sx": 1.04, "sy": 1.04, "pivot_x": 960, "pivot_y": 360, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 113, "tx": 12.0, "sx": 1.11, "sy": 1.11, "pivot_x": 960, "pivot_y": 360, "opacity": 1.0, "easing": "ease_in_out_cubic" }
                ]
            },
            // 极简画廊排版（单层克制留白，摒弃堆叠多行说明与廉价金属渐变）
            {
                "track_id": "s2_eyebrow",
                "kind": "text", "z_index": 24,
                "text": "LIEZI   ·   10TH CENTURY BC",
                "x": 86, "y": 246, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [152, 146, 136, 225], "align": "left", "letter_spacing": 3.2,
                "keyframes": [
                    { "frame": 4, "opacity": 0.0 },
                    { "frame": 18, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s2_hero",
                "kind": "text", "z_index": 26,
                "text": "偃师造人",
                "x": 82, "y": 282, "font_size": 80, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "left", "letter_spacing": 6.0,
                "keyframes": [
                    { "frame": 2, "ty": 10.0, "opacity": 0.0 },
                    { "frame": 16, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            // 同一位置优雅置换：先点出典故，再收束至当下（绝不堆叠两段文字）
            {
                "track_id": "s2_line_a",
                "kind": "text", "z_index": 26, "in_frame": 14, "out_frame": 62,
                "text": "以木革胶漆，启造物智能之始。",
                "x": 86, "y": 404, "font_size": 24, "font_family": "serif-regular",
                "color": [174, 168, 158, 240], "align": "left", "letter_spacing": 1.6,
                "keyframes": [
                    { "frame": 14, "ty": 6.0, "opacity": 0.0 },
                    { "frame": 26, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 54, "opacity": 1.0 },
                    { "frame": 61, "opacity": 0.0 }
                ]
            },
            {
                "track_id": "s2_line_b",
                "kind": "text", "z_index": 26, "in_frame": 62, "out_frame": 114,
                "text": "今天，偃师以代码醒来。",
                "x": 86, "y": 404, "font_size": 24, "font_family": "serif-regular",
                "color": [218, 200, 166, 255], "align": "left", "letter_spacing": 2.0,
                "keyframes": [
                    { "frame": 62, "ty": 6.0, "opacity": 0.0 },
                    { "frame": 74, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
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
                    "color_adjust": { "brightness": -0.22, "contrast": 0.68, "saturation": 0.16, "hue_shift_deg": 0.0 }
                }
            },
            // 全出血顶层：通透电影级精修片 + 全屏右扫擦除遮罩
            {
                "track_id": "s3_graded",
                "z_index": 14,
                "image_path": img_portrait_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],
                "effects": {
                    "color_adjust": { "brightness": 0.02, "contrast": 1.06, "saturation": 1.10, "hue_shift_deg": 0.0 }
                },
                "reveal_mask": {
                    "kind": "wipe_right",
                    "feather_px": 2.0,
                    "keyframes": [
                        { "frame": 0, "value": 0.18, "easing": "apple_ease" },
                        { "frame": 58, "value": 0.80, "easing": "apple_ease" },
                        { "frame": 96, "value": 0.74, "easing": "ease_in_out_cubic" }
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
                    { "frame": 58, "tx": 793.6, "easing": "apple_ease" },
                    { "frame": 96, "tx": 716.8, "easing": "ease_in_out_cubic" }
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
                "x": 141, "y": 51, "font_size": 13, "font_path": FONT_INTER_SEMI,
                "color": [232, 202, 146, 255], "align": "center", "letter_spacing": 2.0
            },
            {
                "track_id": "s3_tag_raw",
                "kind": "text", "z_index": 26,
                "text": "RAW",
                "x": 1171, "y": 51, "font_size": 13, "font_path": FONT_INTER_SEMI,
                "color": [196, 200, 210, 225], "align": "center", "letter_spacing": 2.2
            },
            // 底部电影级浮层主标题
            {
                "track_id": "s3_kicker",
                "kind": "text", "z_index": 28,
                "text": "偃师是……",
                "x": 72, "y": 522, "font_size": 22, "font_family": "sans-bold",
                "color": [228, 198, 144, 245], "align": "left", "letter_spacing": 2.5
            },
            {
                "track_id": "s3_headline",
                "kind": "text", "z_index": 28,
                "text": "像 Lightroom 一样自动精修照片的暗房。",
                "x": 72, "y": 560, "font_size": 52, "font_family": "serif-bold",
                "color": [252, 250, 246, 255],
                "fill_gradient": [{ "pos": 0.0, "color": [255, 255, 255, 255] }, { "pos": 1.0, "color": [228, 224, 216, 255] }], "gradient_angle_deg": 90.0, "align": "left",
                "stagger_mode": "fade_up", "stagger_start_frame": 2, "stagger_delay_frames": 0.9
            },
            {
                "track_id": "s3_specs",
                "kind": "text", "z_index": 28,
                "text": "LINEAR RAW  ·  FILMIC TONE CURVE  ·  EXPOSURE +0.85 EV",
                "x": 72, "y": 642, "font_size": 15, "font_path": FONT_INTER_MED,
                "color": [186, 190, 200, 220], "align": "left", "letter_spacing": 2.4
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
        "background_rgba": [7, 8, 12, 255],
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
                    { "type": "polyline", "points": [[160, 320], [1120, 320]], "width_start": 1.0, "width_end": 1.0, "color": [210, 218, 232, 34] },
                    { "type": "polyline", "points": [[640, 56], [640, 584]], "width_start": 1.0, "width_end": 1.0, "color": [210, 218, 232, 34] },
                    { "type": "ring", "cx": 640.0, "cy": 320.0, "radius": 236.0, "thickness": 1.0, "color": [210, 218, 232, 42] },
                    { "type": "ring", "cx": 640.0, "cy": 320.0, "radius": 176.0, "thickness": 1.0, "color": [210, 218, 232, 28] }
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
                        { "frame": 56, "value": 0.64, "easing": "apple_ease" },
                        { "frame": 96, "value": 0.52, "easing": "ease_in_out_cubic" }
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
                    { "type": "rect", "x": 434.2, "y": 98.0, "w": 1.6, "h": 444.0, "fill": [232, 202, 146, 235] }
                ],
                "keyframes": [
                    { "frame": 0, "tx": 0.0 },
                    { "frame": 6, "tx": 0.0, "easing": "apple_ease" },
                    { "frame": 56, "tx": 384.0, "easing": "apple_ease" },
                    { "frame": 96, "tx": 230.4, "easing": "ease_in_out_cubic" }
                ]
            },
            // 左右极简技术标注
            {
                "track_id": "s4_lbl_l",
                "kind": "text", "z_index": 24,
                "text": "SVG VECTOR · ∞ SCALE",
                "x": 216, "y": 306, "font_size": 15, "font_path": FONT_INTER_SEMI,
                "color": [232, 202, 146, 240], "align": "center", "letter_spacing": 2.6
            },
            {
                "track_id": "s4_lbl_r",
                "kind": "text", "z_index": 24,
                "text": "RASTER · 22×22 PX",
                "x": 1064, "y": 306, "font_size": 15, "font_path": FONT_INTER_SEMI,
                "color": [156, 162, 174, 220], "align": "center", "letter_spacing": 2.6
            },
            // 底部居中精炼大标题
            {
                "track_id": "s4_kicker",
                "kind": "text", "z_index": 28,
                "text": "偃师是……",
                "x": "50%", "y": 536, "font_size": 22, "font_family": "sans-bold",
                "color": [228, 198, 144, 245], "align": "center", "letter_spacing": 2.8
            },
            {
                "track_id": "s4_head",
                "kind": "text", "z_index": 28,
                "text": "将任意图像化为高精 SVG 的矢量引擎。",
                "x": "50%", "y": 570, "font_size": 52, "font_family": "serif-bold",
                "color": [252, 250, 246, 255],
                "fill_gradient": [{ "pos": 0.0, "color": [255, 255, 255, 255] }, { "pos": 1.0, "color": [220, 224, 232, 255] }], "gradient_angle_deg": 90.0, "align": "center",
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
    // SHOT 5 (114f / 4.75s): 「物理水墨」— 真实三联立轴水墨与题诗延时联映（《山居秋暝》《渔歌子》《江雪》）
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_5_ink",
        "title": "Shot 5 - Live Fluid Ink & Calligraphy Triptych",
        "width": W, "height": H, "fps": FPS, "total_frames": 114,
        "background_rgba": [228, 222, 210, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.03,
            "vignette_strength": 0.0
        },
        "tracks": [
            // 三联立轴水墨动态延时序列（左：王维《山居秋暝》实时晕染题诗；中：张志和《渔歌子》实时晕染题诗；右：柳宗元《江雪》渐显）
            {
                "track_id": "s5_ink_triptych",
                "kind": "bitmap_sequence",
                "z_index": 10,
                "frames_dir": ink_triptych_seq_dir,
                "hold": 1,
                "loop_mode": "hold_last",
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 8, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 113, "opacity": 1.0 }
                ]
            },
            // 三联画轴极细 1px 绢裱边线
            {
                "track_id": "s5_scroll_borders",
                "kind": "static_shapes", "z_index": 16,
                "shapes": [
                    { "type": "rect", "x": 164.0, "y": 56.0, "w": 288.0, "h": 504.0, "stroke": [174, 166, 152, 210], "stroke_width": 1.0 },
                    { "type": "rect", "x": 496.0, "y": 56.0, "w": 288.0, "h": 504.0, "stroke": [174, 166, 152, 210], "stroke_width": 1.0 },
                    { "type": "rect", "x": 828.0, "y": 56.0, "w": 288.0, "h": 504.0, "stroke": [174, 166, 152, 210], "stroke_width": 1.0 }
                ],
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 10, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            // 底部克制居中美术馆签牌（浅色宣纸墙配深墨明朝）
            {
                "track_id": "s5_eyebrow",
                "kind": "text", "z_index": 26,
                "text": "FLUID INK  ·  CALLIGRAPHY TIMELAPSE",
                "x": "50%", "y": 588, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [126, 118, 106, 235], "align": "center", "letter_spacing": 3.4,
                "keyframes": [
                    { "frame": 4, "opacity": 0.0 },
                    { "frame": 16, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s5_head",
                "kind": "text", "z_index": 28,
                "text": "物理水墨，落笔生韵，题诗落款一气呵成。",
                "x": "50%", "y": 616, "font_size": 36, "font_family": "serif-regular",
                "color": [28, 27, 24, 255],
                "align": "center", "letter_spacing": 2.4,
                "keyframes": [
                    { "frame": 8, "ty": 8.0, "opacity": 0.0 },
                    { "frame": 22, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 6 (108f / 4.5s): 「三幅成画」— 仓库三部真实延时绘画视频同框三联画联映
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_6_oil",
        "title": "Shot 6 - Live Three-Video Painting Triptych",
        "width": W, "height": H, "fps": FPS, "total_frames": 108,
        "background_rgba": [8, 8, 10, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.04,
            "warmth": 0.03,
            "vignette_strength": 0.16,
            "vignette_softness": 0.82
        },
        "tracks": [
            // 真实三联画动态视频序列（从白纸炭稿到油彩成画同步演进）
            {
                "track_id": "s6_triptych_seq",
                "kind": "bitmap_sequence",
                "z_index": 10,
                "frames_dir": triptych_seq_dir,
                "hold": 1,
                "loop_mode": "hold_last",
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 8, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 107, "opacity": 1.0 }
                ]
            },
            // 三幅画框极细 1px 博物馆哑光金白边线
            {
                "track_id": "s6_panel_frames",
                "kind": "static_shapes", "z_index": 16,
                "shapes": [
                    { "type": "rect", "x": 92.0,  "y": 68.0, "w": 346.0, "h": 490.0, "stroke": [244, 241, 234, 34], "stroke_width": 1.0 },
                    { "type": "rect", "x": 467.0, "y": 68.0, "w": 346.0, "h": 490.0, "stroke": [244, 241, 234, 34], "stroke_width": 1.0 },
                    { "type": "rect", "x": 842.0, "y": 68.0, "w": 346.0, "h": 490.0, "stroke": [244, 241, 234, 34], "stroke_width": 1.0 }
                ],
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 10, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            // 底部克制居中美术馆签牌（InterDisplay-Medium 英文小标 + NotoSerifCJK-Regular 文学明朝）
            {
                "track_id": "s6_eyebrow",
                "kind": "text", "z_index": 26,
                "text": "OIL & WATERCOLOR  ·  LIVE TIMELAPSE",
                "x": "50%", "y": 586, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [143, 138, 128, 235], "align": "center", "letter_spacing": 3.4,
                "keyframes": [
                    { "frame": 4, "opacity": 0.0 },
                    { "frame": 16, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s6_head",
                "kind": "text", "z_index": 28,
                "text": "三幅作品，皆由偃师物理画笔逐笔绘就。",
                "x": "50%", "y": 616, "font_size": 38, "font_family": "serif-regular",
                "color": [244, 241, 234, 255],
                "align": "center", "letter_spacing": 2.2,
                "keyframes": [
                    { "frame": 8, "ty": 8.0, "opacity": 0.0 },
                    { "frame": 22, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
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
                "color": [224, 192, 132, 62], "intensity": 0.56,
                "flicker_hz": 0.0, "flicker_amp": 0.0
            },
            {
                "track_id": "s7_eyebrow",
                "kind": "text", "z_index": 24,
                "text": "ONE MORE THING",
                "x": "50%", "y": 106, "font_size": 17, "font_path": FONT_INTER_SEMI,
                "color": [228, 198, 144, 240], "align": "center", "letter_spacing": 5.5,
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
                "fill_gradient": [{ "pos": 0.0, "color": [255, 253, 248, 255] }, { "pos": 0.55, "color": [238, 212, 164, 255] }, { "pos": 1.0, "color": [212, 174, 114, 255] }], "gradient_angle_deg": 0.0,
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
                    { "type": "rounded_rect", "x": 292.0, "y": 462.0, "w": 210.0, "h": 28.0, "rx": 6.0, "fill": [34, 38, 48, 235], "stroke": [196, 204, 220, 72], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 510.0, "y": 462.0, "w": 248.0, "h": 28.0, "rx": 6.0, "fill": [42, 46, 56, 235], "stroke": [196, 204, 220, 68], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 766.0, "y": 462.0, "w": 326.0, "h": 28.0, "rx": 6.0, "fill": [36, 40, 50, 235], "stroke": [196, 204, 220, 68], "stroke_width": 1.0 },
                    // 轨道 2: FLUID INK / OIL（克制琥珀金与钛青）
                    { "type": "rounded_rect", "x": 324.0, "y": 504.0, "w": 340.0, "h": 28.0, "rx": 6.0, "fill": [82, 66, 42, 220], "stroke": [228, 196, 140, 115], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 672.0, "y": 504.0, "w": 388.0, "h": 28.0, "rx": 6.0, "fill": [24, 58, 50, 225], "stroke": [132, 188, 168, 95], "stroke_width": 1.0 },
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
                    { "type": "rounded_rect", "x": 304.0, "y": 436.0, "w": 14.0, "h": 10.0, "rx": 3.0, "fill": [232, 198, 138, 255] }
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
                "x": "50%", "y": 378, "font_size": 62, "font_family": "serif-bold",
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
                "x": "50%", "y": 548, "font_size": 17, "font_path": FONT_INTER_MED,
                "color": [156, 160, 172, 230], "align": "center", "letter_spacing": 2.4,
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
