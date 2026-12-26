#![recursion_limit = "512"]
//! 通过 `yanshi-server` 真实 MCP 工具链（`ToolRegistry::full()`）制作偃师（Yanshi）32 秒 120 BPM 节拍锁定品牌电影宣传片，
//! 配以由 `yeban` DAW 原创合成与母带响度对齐（-14 LUFS / -1 dBTP）的 16 小节器乐原声。
//!
//! 7 幕节拍锁定电影节奏（1280×720 @ 24fps，768 帧 / 32.0 秒，1 小节 = 2.0s = 48 帧）：
//! - Act 1 (Bars 1-2,  96f / 4.0s): 全出血实拍笔触冷开场三连切（48f 生宣渗墨 -> 24f 古典油画 -> 24f 夏日光影无光标特写）
//! - Act 2 (Bars 3-4,  96f / 4.0s): 「偃师造人」紫檀黄铜机关手 2.25:1 宽银幕典故揭示（编钟重拍落点）
//! - Act 3 (Bars 5-6,  96f / 4.0s): 物理水墨三联立轴实拍延时联映（《山居秋暝》《渔歌子》《江雪》）
//! - Act 4 (Bars 7-8,  96f / 4.0s): 专业工坊双拍快切（打破连续三联：48f 徕卡自动暗房 -> 48f 22×22 像素与 SVG 矢量）
//! - Act 5 (Bars 9-11, 144f / 6.0s): 油画与水彩三联延时（96f）-> 第 11 小节重拍硬切全出血德加《四舞者》推镜（48f）
//! - Act 6 (Bars 12-13, 96f / 4.0s): 「ONE MORE THING」钢琴极简收束 + 单色钛金多轨时间轴
//! - Act 7 (Bars 14-16, 144f / 6.0s): 品牌静默终幕长留白——官方深色图标 + 「偃师  Yanshi」+ 官网落款

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use yanshi_server::document::{DocumentSettings, NewDocument};
use yanshi_server::service::Workspace;
use yanshi_server::tools::{ToolContext, ToolRegistry};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const FONT_INTER_MED: &str = "/usr/share/fonts/opentype/inter/InterDisplay-Medium.otf";

fn mcp(registry: &ToolRegistry, ctx: &mut ToolContext<'_>, tool: &str, args: Value) -> Value {
    let res = registry.call(ctx, tool, &args);
    if res.get("ok").and_then(Value::as_bool) == Some(false) {
        panic!("MCP 工具 `{tool}` 调用失败:\n{}\n参数:\n{}", res, args);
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

fn count_jpgs(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|it| {
            it.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("jpg"))
                .count()
        })
        .unwrap_or(0)
}

struct PromoAssets {
    cold_open_seq: String,
    automaton_hd: String,
    ink_triptych_seq: String,
    oil_triptych_seq: String,
    degas_oil_hd: String,
    portrait_hd: String,
    mark_pixel: String,
    mark_vector: String,
    icon_dark: String,
}

fn prepare_hd_assets(repo_root: &Path, dst_dir: &Path) -> PromoAssets {
    std::fs::create_dir_all(dst_dir).expect("mkdir assets_hd");

    let yugezi_mp4 = repo_root.join("assets/promo/ink-zhangzhihe-yugezi.mp4");
    let shanju_mp4 = repo_root.join("assets/promo/ink-wangwei-shanju.mp4");
    let triptych_img = repo_root.join("assets/promo/ink-triptych-scrolls.jpg");
    let summer_mp4 = repo_root.join("web/showcase/painting-summer-girl.mp4");
    let white_dress_mp4 = repo_root.join("web/showcase/painting-white-dress.mp4");
    let teal_mp4 = repo_root.join("web/showcase/painting-teal-portrait.mp4");

    // 1. 冷开场 96 帧全出血实拍三连切序列（120 BPM 精确对拍：48f 生宣晕染 + 24f 古典油画 + 24f 夏日光影无光标特写）
    let cold_open_dir = PathBuf::from("/tmp/yanshi_cold_open_seq_v4");
    if count_jpgs(&cold_open_dir) < 96 {
        let _ = std::fs::remove_dir_all(&cold_open_dir);
        let _ = std::fs::create_dir_all(&cold_open_dir);
        let a_pat = cold_open_dir.join("a_%04d.jpg");
        let b_pat = cold_open_dir.join("b_%04d.jpg");
        let c_pat = cold_open_dir.join("c_%04d.jpg");
        run_ffmpeg(&[
            "-ss", "4.0", "-t", "12.0", "-i", yugezi_mp4.to_str().unwrap(),
            "-vf", "setpts=PTS*(2.0/12.0),fps=24,scale=1280:-2:flags=lanczos,crop=1280:720:0:360",
            "-frames:v", "48", "-q:v", "3", a_pat.to_str().unwrap(),
        ]);
        run_ffmpeg(&[
            "-ss", "6.0", "-t", "18.0", "-i", white_dress_mp4.to_str().unwrap(),
            "-vf", "setpts=PTS*(1.0/18.0),fps=24,scale=1280:-2:flags=lanczos,crop=1280:720:0:260",
            "-frames:v", "24", "-q:v", "3", b_pat.to_str().unwrap(),
        ]);
        // 使用无界面光标的夏日水彩肖像近景，避免画笔 UI 光标穿帮
        run_ffmpeg(&[
            "-ss", "18.0", "-t", "10.0", "-i", summer_mp4.to_str().unwrap(),
            "-vf", "setpts=PTS*(1.0/10.0),fps=24,scale=1280:-2:flags=lanczos,crop=1280:720:0:180",
            "-frames:v", "24", "-q:v", "3", c_pat.to_str().unwrap(),
        ]);
        let mut idx = 1usize;
        for prefix in ["a_", "b_", "c_"] {
            let mut batch: Vec<PathBuf> = std::fs::read_dir(&cold_open_dir)
                .unwrap()
                .filter_map(|e| e.ok().map(|x| x.path()))
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|s| s.starts_with(prefix))
                        .unwrap_or(false)
                })
                .collect();
            batch.sort();
            for f in batch {
                let target = cold_open_dir.join(format!("frame_{idx:04}.jpg"));
                std::fs::rename(&f, &target).expect("rename cold open frame");
                idx += 1;
            }
        }
    }

    // 2. 物理水墨三联立轴动态序列（96 帧 / 4.00s，精确对齐 Bars 5-6）
    let ink_triptych_dir = PathBuf::from("/tmp/yanshi_ink_triptych_96");
    if count_jpgs(&ink_triptych_dir) < 96 {
        let _ = std::fs::remove_dir_all(&ink_triptych_dir);
        let _ = std::fs::create_dir_all(&ink_triptych_dir);
        let jiangxue_panel = dst_dir.join("ink_jiangxue_panel.png");
        run_ffmpeg(&[
            "-i", triptych_img.to_str().unwrap(),
            "-vf", "crop=312:555:687:21,scale=288:504:flags=lanczos",
            jiangxue_panel.to_str().unwrap(),
        ]);
        let ink_pat = ink_triptych_dir.join("frame_%04d.jpg");
        let fc = concat!(
            "color=c=#E4DED2:s=1280x720:d=4.0:r=24[bg];",
            "color=c=#EFE9DC:s=288x504:d=4.0:r=24[rpaper];",
            "[0:v]setpts=PTS*(3.35/33.2),fps=24,scale=288:504:flags=lanczos,tpad=stop_mode=clone:stop_duration=1.0,trim=duration=4.0,setpts=PTS-STARTPTS[v0];",
            "[1:v]setpts=PTS*(3.35/33.2),fps=24,scale=288:504:flags=lanczos,tpad=stop_mode=clone:stop_duration=1.0,trim=duration=4.0,setpts=PTS-STARTPTS[v1];",
            "[2:v]fps=24,format=rgba,fade=t=in:st=0.2:d=2.4:alpha=1[v2a];",
            "[rpaper][v2a]overlay=0:0:shortest=1[v2];",
            "[bg][v0]overlay=164:56:shortest=1[t1];",
            "[t1][v1]overlay=496:56:shortest=1[t2];",
            "[t2][v2]overlay=828:56:shortest=1[out]"
        );
        run_ffmpeg(&[
            "-i", shanju_mp4.to_str().unwrap(),
            "-i", yugezi_mp4.to_str().unwrap(),
            "-loop", "1", "-t", "4.0", "-i", jiangxue_panel.to_str().unwrap(),
            "-filter_complex", fc,
            "-map", "[out]", "-frames:v", "96", "-q:v", "3",
            ink_pat.to_str().unwrap(),
        ]);
    }

    // 3. 油画与水彩三联实时延时序列（96 帧 / 4.00s，精确对齐 Bars 9-10，第 11 小节重拍硬切全出血德加《四舞者》）
    let oil_triptych_dir = PathBuf::from("/tmp/yanshi_oil_triptych_96");
    if count_jpgs(&oil_triptych_dir) < 96 {
        let _ = std::fs::remove_dir_all(&oil_triptych_dir);
        let _ = std::fs::create_dir_all(&oil_triptych_dir);
        let out_pat = oil_triptych_dir.join("frame_%04d.jpg");
        let fc = concat!(
            "color=c=#08080A:s=1280x720:d=4.0:r=24[bg];",
            "[0:v]setpts=PTS*(3.65/29.5),fps=24,scale=346:490:force_original_aspect_ratio=increase,crop=346:490,tpad=stop_mode=clone:stop_duration=0.6,trim=duration=4.0,setpts=PTS-STARTPTS[v0];",
            "[1:v]setpts=PTS*(3.65/27.833333),fps=24,scale=346:490:force_original_aspect_ratio=increase,crop=346:490,tpad=stop_mode=clone:stop_duration=0.6,trim=duration=4.0,setpts=PTS-STARTPTS[v1];",
            "[2:v]setpts=PTS*(3.65/30.2),fps=24,scale=346:490:force_original_aspect_ratio=increase,crop=346:490,tpad=stop_mode=clone:stop_duration=0.6,trim=duration=4.0,setpts=PTS-STARTPTS[v2];",
            "[bg][v0]overlay=92:68:shortest=1[t1];",
            "[t1][v1]overlay=467:68:shortest=1[t2];",
            "[t2][v2]overlay=842:68:shortest=1[out]"
        );
        run_ffmpeg(&[
            "-i", summer_mp4.to_str().unwrap(),
            "-i", white_dress_mp4.to_str().unwrap(),
            "-i", teal_mp4.to_str().unwrap(),
            "-filter_complex", fc,
            "-map", "[out]", "-frames:v", "96", "-q:v", "3",
            out_pat.to_str().unwrap(),
        ]);
    }

    // 4. 德加《四舞者》全出血 16:9 博物馆厚涂油画
    let degas_src = repo_root.join("web/showcase/degas-four-dancers-oil.png");
    let degas_oil_hd = dst_dir.join("degas_four_dancers_16x9.jpg");
    if !degas_oil_hd.exists() {
        run_ffmpeg(&[
            "-i", degas_src.to_str().unwrap(),
            "-vf", "scale=1280:-2:flags=lanczos,crop=1280:720:0:120",
            degas_oil_hd.to_str().unwrap(),
        ]);
    }

    // 5. 徕卡胶片质感人像 + 紫檀机关手 + 官方深色图标（矢量/22x22 像素对照）
    let portrait_hd = dst_dir.join("portrait_leica_16x9.jpg");
    std::fs::copy(repo_root.join("assets/promo/yanshi-darkroom-portrait.jpg"), &portrait_hd)
        .expect("copy leica portrait");

    let automaton_hd = dst_dir.join("automaton_hand_16x9.jpg");
    std::fs::copy(repo_root.join("assets/promo/yanshi-automaton-hand.jpg"), &automaton_hd)
        .expect("copy automaton hand");

    let icon_dark_src = repo_root.join("assets/brand/png/yanshi-icon-dark-256.png");
    let icon_dark = dst_dir.join("yanshi_icon_dark_512.png");
    let mark_vector = dst_dir.join("yanshi_mark_vector_dark.png");
    let mark_pixel = dst_dir.join("yanshi_mark_pixelated_dark.png");
    run_ffmpeg(&[
        "-i", icon_dark_src.to_str().unwrap(),
        "-vf", "scale=512:512:flags=lanczos",
        icon_dark.to_str().unwrap(),
    ]);
    std::fs::copy(&icon_dark, &mark_vector).expect("copy vector mark");
    run_ffmpeg(&[
        "-i", icon_dark_src.to_str().unwrap(),
        "-vf", "scale=22:22:flags=area,scale=512:512:flags=neighbor",
        mark_pixel.to_str().unwrap(),
    ]);

    PromoAssets {
        cold_open_seq: cold_open_dir.to_string_lossy().into_owned(),
        automaton_hd: automaton_hd.to_string_lossy().into_owned(),
        ink_triptych_seq: ink_triptych_dir.to_string_lossy().into_owned(),
        oil_triptych_seq: oil_triptych_dir.to_string_lossy().into_owned(),
        degas_oil_hd: degas_oil_hd.to_string_lossy().into_owned(),
        portrait_hd: portrait_hd.to_string_lossy().into_owned(),
        mark_pixel: mark_pixel.to_string_lossy().into_owned(),
        mark_vector: mark_vector.to_string_lossy().into_owned(),
        icon_dark: icon_dark.to_string_lossy().into_owned(),
    }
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
    let assets_dir = PathBuf::from("/tmp/yanshi_promo_assets_hd");
    std::fs::create_dir_all(&out_dir).expect("mkdir out_dir");

    let assets = prepare_hd_assets(&repo_root, &assets_dir);

    let mut ws = Workspace::in_memory(DocumentSettings::default());
    let doc_id = "yanshi_apple_promo_dc";
    ws.create_document(NewDocument::new(doc_id, W, H), "director:1", "cinema_cut")
        .expect("create doc");
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "director:1", "cinema_cut");

    // =========================================================================
    // SHOT 1 (96f / 4.0s): 全出血实拍笔触冷开场三连切 — 第一秒即以真实笔触抓住注意力
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_1_hook",
        "title": "Shot 1 - Live Brushwork Cold Open",
        "width": W, "height": H, "fps": FPS, "total_frames": 96,
        "background_rgba": [6, 6, 8, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.04,
            "vignette_strength": 0.14,
            "vignette_softness": 0.82
        },
        "tracks": [
            {
                "track_id": "s1_live_cuts",
                "kind": "bitmap_sequence", "z_index": 10,
                "frames_dir": assets.cold_open_seq,
                "hold": 1, "loop_mode": "hold_last"
            },
            // Beat 1 (0..48f, Bar 1): 生宣山水实拍晕染 + 左上宣纸留白静默发问
            {
                "track_id": "s1_b1_txt",
                "kind": "text", "z_index": 24, "in_frame": 4, "out_frame": 48,
                "text": "如果，算法也有手温？",
                "x": 84, "y": 116, "font_size": 48, "font_family": "serif-regular",
                "color": [26, 25, 22, 255], "align": "left", "letter_spacing": 3.0,
                "keyframes": [
                    { "frame": 4, "ty": 8.0, "opacity": 0.0 },
                    { "frame": 14, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 47, "opacity": 1.0 }
                ]
            },
            // Beat 2 (48..72f, Bar 2 Beats 1-2): 硬切古典油画实拍厚涂 + 左下暗部留白
            {
                "track_id": "s1_b2_txt",
                "kind": "text", "z_index": 24, "in_frame": 48, "out_frame": 72,
                "text": "落笔，有重量。",
                "x": 84, "y": 552, "font_size": 48, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "left", "letter_spacing": 3.2,
                "keyframes": [
                    { "frame": 48, "ty": 6.0, "opacity": 0.0 },
                    { "frame": 54, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 71, "opacity": 1.0 }
                ]
            },
            // Beat 3 (72..96f, Bar 2 Beats 3-4): 硬切无光标夏日水彩光影 + 底部柔暗压边
            {
                "track_id": "s1_b3_scrim",
                "kind": "gradient", "z_index": 20, "in_frame": 72, "out_frame": 96,
                "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [0, 0, 0, 0] },
                    { "pos": 0.68, "color": [0, 0, 0, 0] },
                    { "pos": 1.0, "color": [10, 10, 12, 178] }
                ]
            },
            {
                "track_id": "s1_b3_txt",
                "kind": "text", "z_index": 24, "in_frame": 72, "out_frame": 96,
                "text": "光影，有呼吸。",
                "x": 84, "y": 552, "font_size": 48, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "left", "letter_spacing": 3.2,
                "keyframes": [
                    { "frame": 72, "ty": 6.0, "opacity": 0.0 },
                    { "frame": 78, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 95, "opacity": 1.0 }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 2 (108f / 4.5s): 「偃师造人」— 紫檀黄铜机关手 2.25:1 宽银幕典故揭示
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_2_legend",
        "title": "Shot 2 - Legend of Yanshi",
        "width": W, "height": H, "fps": FPS, "total_frames": 96,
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
            {
                "track_id": "s2_automaton",
                "z_index": 10,
                "image_path": assets.automaton_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],
                "keyframes": [
                    { "frame": 0, "tx": 40.0, "sx": 1.03, "sy": 1.03, "pivot_x": 960, "pivot_y": 360, "opacity": 0.22 },
                    { "frame": 14, "tx": 34.0, "sx": 1.04, "sy": 1.04, "pivot_x": 960, "pivot_y": 360, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 95, "tx": 10.0, "sx": 1.12, "sy": 1.12, "pivot_x": 960, "pivot_y": 360, "opacity": 1.0, "easing": "ease_in_out_cubic" }
                ]
            },
            {
                "track_id": "s2_eyebrow",
                "kind": "text", "z_index": 24,
                "text": "LIEZI   ·   10TH CENTURY BC",
                "x": 86, "y": 240, "font_size": 15, "font_path": FONT_INTER_MED,
                "color": [188, 176, 156, 240], "align": "left", "letter_spacing": 3.2,
                "keyframes": [
                    { "frame": 4, "opacity": 0.0 },
                    { "frame": 16, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s2_hero",
                "kind": "text", "z_index": 26,
                "text": "偃师造人",
                "x": 82, "y": 280, "font_size": 84, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "left", "letter_spacing": 6.0,
                "keyframes": [
                    { "frame": 2, "ty": 10.0, "opacity": 0.0 },
                    { "frame": 14, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s2_line_a",
                "kind": "text", "z_index": 26, "in_frame": 6, "out_frame": 48,
                "text": "三千年前，他以木革胶漆造出「人」。",
                "x": 86, "y": 404, "font_size": 28, "font_family": "serif-regular",
                "color": [214, 208, 198, 250], "align": "left", "letter_spacing": 1.6,
                "keyframes": [
                    { "frame": 6, "ty": 6.0, "opacity": 0.0 },
                    { "frame": 16, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 42, "opacity": 1.0 },
                    { "frame": 47, "opacity": 0.0 }
                ]
            },
            {
                "track_id": "s2_line_b",
                "kind": "text", "z_index": 26, "in_frame": 48, "out_frame": 96,
                "text": "今天，偃师以代码醒来。",
                "x": 86, "y": 404, "font_size": 28, "font_family": "serif-regular",
                "color": [236, 214, 172, 255], "align": "left", "letter_spacing": 2.0,
                "keyframes": [
                    { "frame": 48, "ty": 6.0, "opacity": 0.0 },
                    { "frame": 58, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 3 (114f / 4.75s): 物理水墨三联立轴实拍延时（明朗生宣白昼高潮）
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_3_ink",
        "title": "Shot 3 - Live Fluid Ink & Calligraphy Triptych",
        "width": W, "height": H, "fps": FPS, "total_frames": 96,
        "background_rgba": [228, 222, 210, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": { "contrast": 1.03, "vignette_strength": 0.0 },
        "tracks": [
            {
                "track_id": "s3_ink_triptych",
                "kind": "bitmap_sequence", "z_index": 10,
                "frames_dir": assets.ink_triptych_seq,
                "hold": 1, "loop_mode": "hold_last",
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 6, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 95, "opacity": 1.0 }
                ]
            },
            {
                "track_id": "s3_scroll_borders",
                "kind": "static_shapes", "z_index": 16,
                "shapes": [
                    { "type": "rect", "x": 164.0, "y": 56.0, "w": 288.0, "h": 504.0, "stroke": [174, 166, 152, 210], "stroke_width": 1.0 },
                    { "type": "rect", "x": 496.0, "y": 56.0, "w": 288.0, "h": 504.0, "stroke": [174, 166, 152, 210], "stroke_width": 1.0 },
                    { "type": "rect", "x": 828.0, "y": 56.0, "w": 288.0, "h": 504.0, "stroke": [174, 166, 152, 210], "stroke_width": 1.0 }
                ],
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 8, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s3_eyebrow",
                "kind": "text", "z_index": 26,
                "text": "FLUID INK  ·  CALLIGRAPHY TIMELAPSE",
                "x": "50%", "y": 588, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [126, 118, 106, 235], "align": "center", "letter_spacing": 3.4,
                "keyframes": [
                    { "frame": 4, "opacity": 0.0 },
                    { "frame": 14, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s3_head",
                "kind": "text", "z_index": 28,
                "text": "一纸生宣，墨韵与题诗一气呵成。",
                "x": "50%", "y": 616, "font_size": 36, "font_family": "serif-regular",
                "color": [28, 27, 24, 255], "align": "center", "letter_spacing": 2.4,
                "keyframes": [
                    { "frame": 6, "ty": 8.0, "opacity": 0.0 },
                    { "frame": 18, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 4 (108f / 4.5s): 油画与水彩三联实时延时 (0..66f) -> 硬切全出血德加《四舞者》推镜 (66..108f)
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_4_oil",
        "title": "Shot 4 - Live Oil Triptych to Full-Bleed Degas",
        "width": W, "height": H, "fps": FPS, "total_frames": 144,
        "background_rgba": [8, 8, 10, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.04,
            "warmth": 0.03,
            "vignette_strength": 0.18,
            "vignette_softness": 0.80
        },
        "tracks": [
            // Beat A (0..66f): 三幅实拍延时画作同框极速成画
            {
                "track_id": "s4_triptych_seq",
                "kind": "bitmap_sequence", "z_index": 10, "in_frame": 0, "out_frame": 96,
                "frames_dir": assets.oil_triptych_seq,
                "hold": 1, "loop_mode": "hold_last"
            },
            {
                "track_id": "s4_panel_frames",
                "kind": "static_shapes", "z_index": 16, "in_frame": 0, "out_frame": 96,
                "shapes": [
                    { "type": "rect", "x": 92.0,  "y": 68.0, "w": 346.0, "h": 490.0, "stroke": [244, 241, 234, 34], "stroke_width": 1.0 },
                    { "type": "rect", "x": 467.0, "y": 68.0, "w": 346.0, "h": 490.0, "stroke": [244, 241, 234, 34], "stroke_width": 1.0 },
                    { "type": "rect", "x": 842.0, "y": 68.0, "w": 346.0, "h": 490.0, "stroke": [244, 241, 234, 34], "stroke_width": 1.0 }
                ]
            },
            {
                "track_id": "s4_a_eyebrow",
                "kind": "text", "z_index": 26, "in_frame": 0, "out_frame": 96,
                "text": "OIL & WATERCOLOR  ·  LIVE TIMELAPSE",
                "x": "50%", "y": 586, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [143, 138, 128, 235], "align": "center", "letter_spacing": 3.4
            },
            {
                "track_id": "s4_a_head",
                "kind": "text", "z_index": 28, "in_frame": 0, "out_frame": 96,
                "text": "三幅作品，皆由物理画笔逐笔绘就。",
                "x": "50%", "y": 616, "font_size": 36, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "center", "letter_spacing": 2.2
            },
            // Beat B (66..108f): 视觉惊喜硬切——全出血博物馆德加《四舞者》厚涂微距推镜
            {
                "track_id": "s4_degas_full",
                "z_index": 12, "in_frame": 96, "out_frame": 144,
                "image_path": assets.degas_oil_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],
                "keyframes": [
                    { "frame": 96, "sx": 1.04, "sy": 1.04, "tx": 0.0, "ty": 0.0, "pivot_x": 540, "pivot_y": 340 },
                    { "frame": 143, "sx": 1.15, "sy": 1.15, "tx": -18.0, "ty": 8.0, "pivot_x": 540, "pivot_y": 340, "easing": "ease_out_cubic" }
                ]
            },
            {
                "track_id": "s4_b_scrim",
                "kind": "gradient", "z_index": 22, "in_frame": 96, "out_frame": 144,
                "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [0, 0, 0, 0] },
                    { "pos": 0.62, "color": [0, 0, 0, 0] },
                    { "pos": 0.88, "color": [6, 6, 8, 170] },
                    { "pos": 1.0, "color": [6, 6, 8, 228] }
                ]
            },
            {
                "track_id": "s4_b_eyebrow",
                "kind": "text", "z_index": 26, "in_frame": 98, "out_frame": 144,
                "text": "PHYSICAL IMPASTO  ·  GLAZING",
                "x": 72, "y": 562, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [212, 196, 168, 235], "align": "left", "letter_spacing": 3.2
            },
            {
                "track_id": "s4_b_head",
                "kind": "text", "z_index": 28, "in_frame": 98, "out_frame": 144,
                "text": "古典厚涂与罩染，笔触皆可触碰。",
                "x": 72, "y": 594, "font_size": 42, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "left", "letter_spacing": 2.4,
                "keyframes": [
                    { "frame": 98, "ty": 6.0, "opacity": 0.0 },
                    { "frame": 108, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 5 (90f / 3.75s): 双拍专业工坊快切 — 自动暗房分屏 (0..52f) -> 高精 SVG 矢量 (52..90f)
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_5_studio",
        "title": "Shot 5 - Auto Darkroom & Precision Vector",
        "width": W, "height": H, "fps": FPS, "total_frames": 96,
        "background_rgba": [6, 6, 8, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": { "contrast": 1.03, "vignette_strength": 0.18 },
        "tracks": [
            // ── Beat A (0..52f): 徕卡自动暗房实时分屏 ──
            {
                "track_id": "s5_raw",
                "z_index": 10, "in_frame": 0, "out_frame": 48,
                "image_path": assets.portrait_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],
                "effects": { "color_adjust": { "brightness": -0.22, "contrast": 0.68, "saturation": 0.16, "hue_shift_deg": 0.0 } }
            },
            {
                "track_id": "s5_graded",
                "z_index": 14, "in_frame": 0, "out_frame": 48,
                "image_path": assets.portrait_hd,
                "dst_rect": [0.0, 0.0, 1280.0, 720.0],
                "effects": { "color_adjust": { "brightness": 0.02, "contrast": 1.06, "saturation": 1.10, "hue_shift_deg": 0.0 } },
                "reveal_mask": {
                    "kind": "wipe_right", "feather_px": 2.0,
                    "keyframes": [
                        { "frame": 0, "value": 0.16, "easing": "apple_ease" },
                        { "frame": 40, "value": 0.80, "easing": "apple_ease" },
                        { "frame": 47, "value": 0.78 }
                    ]
                }
            },
            {
                "track_id": "s5_wipe_line",
                "kind": "static_shapes", "z_index": 18, "in_frame": 0, "out_frame": 48,
                "shapes": [{ "type": "rect", "x": 204.2, "y": 0.0, "w": 1.2, "h": 720.0, "fill": [244, 241, 234, 205] }],
                "keyframes": [
                    { "frame": 0, "tx": 0.0, "easing": "apple_ease" },
                    { "frame": 40, "tx": 819.2, "easing": "apple_ease" },
                    { "frame": 47, "tx": 793.6 }
                ]
            },
            {
                "track_id": "s5_a_scrim",
                "kind": "gradient", "z_index": 22, "in_frame": 0, "out_frame": 48,
                "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [0, 0, 0, 0] },
                    { "pos": 0.62, "color": [0, 0, 0, 0] },
                    { "pos": 0.86, "color": [6, 6, 8, 175] },
                    { "pos": 1.0, "color": [6, 6, 8, 232] }
                ]
            },
            {
                "track_id": "s5_tag_after",
                "kind": "text", "z_index": 26, "in_frame": 0, "out_frame": 48,
                "text": "AUTO GRADED",
                "x": 224, "y": 44, "font_size": 12, "font_path": FONT_INTER_MED,
                "color": [228, 206, 164, 235], "align": "left", "letter_spacing": 3.0
            },
            {
                "track_id": "s5_tag_raw",
                "kind": "text", "z_index": 26, "in_frame": 0, "out_frame": 48,
                "text": "LINEAR RAW",
                "x": 1208, "y": 44, "font_size": 12, "font_path": FONT_INTER_MED,
                "color": [178, 174, 166, 210], "align": "right", "letter_spacing": 3.0
            },
            {
                "track_id": "s5_a_eyebrow",
                "kind": "text", "z_index": 28, "in_frame": 0, "out_frame": 48,
                "text": "AUTOMATIC DARKROOM  ·  FILMIC TONE CURVE",
                "x": 72, "y": 558, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [168, 162, 152, 230], "align": "left", "letter_spacing": 3.2
            },
            {
                "track_id": "s5_a_head",
                "kind": "text", "z_index": 28, "in_frame": 0, "out_frame": 48,
                "text": "自动暗房，让光影回归胶片本色。",
                "x": 72, "y": 590, "font_size": 42, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "left", "letter_spacing": 2.4
            },

            // ── Beat B (52..90f): 硬切单色香槟金高精 SVG 矢量对比 ──
            {
                "track_id": "s5_b_bg",
                "kind": "static_shapes", "z_index": 10, "in_frame": 48, "out_frame": 96,
                "shapes": [{ "type": "rect", "x": 0.0, "y": 0.0, "w": 1280.0, "h": 720.0, "fill": [6, 6, 8, 255] }]
            },
            {
                "track_id": "s5_pixel_mark",
                "z_index": 12, "in_frame": 48, "out_frame": 96,
                "image_path": assets.mark_pixel,
                "dst_rect": [456.0, 108.0, 368.0, 368.0],
                "keyframes": [
                    { "frame": 48, "sx": 0.98, "sy": 0.98, "pivot_x": 640, "pivot_y": 292 },
                    { "frame": 95, "sx": 1.08, "sy": 1.08, "pivot_x": 640, "pivot_y": 292, "easing": "ease_out_cubic" }
                ]
            },
            {
                "track_id": "s5_vector_mark",
                "z_index": 15, "in_frame": 48, "out_frame": 96,
                "image_path": assets.mark_vector,
                "dst_rect": [456.0, 108.0, 368.0, 368.0],
                "keyframes": [
                    { "frame": 48, "sx": 0.98, "sy": 0.98, "pivot_x": 640, "pivot_y": 292 },
                    { "frame": 95, "sx": 1.08, "sy": 1.08, "pivot_x": 640, "pivot_y": 292, "easing": "ease_out_cubic" }
                ],
                "reveal_mask": {
                    "kind": "wipe_right", "feather_px": 1.5,
                    "keyframes": [
                        { "frame": 48, "value": 0.36, "easing": "apple_ease" },
                        { "frame": 88, "value": 0.62, "easing": "apple_ease" }
                    ]
                }
            },
            {
                "track_id": "s5_bezier",
                "kind": "static_shapes", "z_index": 20, "in_frame": 50, "out_frame": 96,
                "shapes": [
                    { "type": "polyline", "points": [[544, 206], [736, 206]], "width_start": 1.2, "width_end": 1.2, "color": [212, 188, 144, 215] },
                    { "type": "circle", "cx": 640.0, "cy": 206.0, "radius": 4.5, "fill": [244, 241, 234, 255], "stroke": [212, 188, 144, 255], "stroke_width": 1.6 },
                    { "type": "circle", "cx": 544.0, "cy": 206.0, "radius": 3.0, "fill": [212, 188, 144, 245] },
                    { "type": "circle", "cx": 736.0, "cy": 206.0, "radius": 3.0, "fill": [212, 188, 144, 245] },
                    { "type": "circle", "cx": 586.0, "cy": 220.0, "radius": 3.8, "fill": [10, 10, 12, 255], "stroke": [244, 241, 234, 210], "stroke_width": 1.4 },
                    { "type": "circle", "cx": 694.0, "cy": 220.0, "radius": 3.8, "fill": [10, 10, 12, 255], "stroke": [244, 241, 234, 210], "stroke_width": 1.4 }
                ]
            },
            {
                "track_id": "s5_scanline",
                "kind": "static_shapes", "z_index": 22, "in_frame": 48, "out_frame": 96,
                "shapes": [{ "type": "rect", "x": 460.2, "y": 100.0, "w": 1.2, "h": 384.0, "fill": [212, 188, 144, 225] }],
                "keyframes": [
                    { "frame": 48, "tx": 0.0, "easing": "apple_ease" },
                    { "frame": 88, "tx": 332.8, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s5_lbl_l",
                "kind": "text", "z_index": 24, "in_frame": 48, "out_frame": 96,
                "text": "SVG VECTOR  ·  ∞ SCALE",
                "x": 248, "y": 284, "font_size": 15, "font_path": FONT_INTER_MED,
                "color": [228, 204, 158, 248], "align": "center", "letter_spacing": 3.0
            },
            {
                "track_id": "s5_lbl_r",
                "kind": "text", "z_index": 24, "in_frame": 48, "out_frame": 96,
                "text": "RASTER  ·  22×22 PX",
                "x": 1032, "y": 284, "font_size": 15, "font_path": FONT_INTER_MED,
                "color": [178, 174, 166, 235], "align": "center", "letter_spacing": 3.0
            },
            {
                "track_id": "s5_b_eyebrow",
                "kind": "text", "z_index": 26, "in_frame": 48, "out_frame": 96,
                "text": "PRECISION VECTOR  ·  CUBIC BEZIER",
                "x": "50%", "y": 562, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [143, 138, 128, 235], "align": "center", "letter_spacing": 3.4
            },
            {
                "track_id": "s5_b_head",
                "kind": "text", "z_index": 28, "in_frame": 48, "out_frame": 96,
                "text": "高精矢量，放大万倍依然锐利。",
                "x": "50%", "y": 594, "font_size": 38, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "center", "letter_spacing": 2.4
            }
        ]
    }));

    // =========================================================================
    // SHOT 6 (96f / 4.0s): 「ONE MORE THING」— 元叙事反转 + 单色钛金多轨时间轴
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_6_meta",
        "title": "Shot 6 - One More Thing Meta Reveal",
        "width": W, "height": H, "fps": FPS, "total_frames": 96,
        "background_rgba": [5, 5, 7, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": { "contrast": 1.04, "vignette_strength": 0.22, "vignette_softness": 0.80 },
        "tracks": [
            {
                "track_id": "s6_glow",
                "kind": "point_light", "z_index": 4, "blend_mode": "screen",
                "x": "50%", "y": 240, "radius": 460,
                "color": [212, 188, 144, 38], "intensity": 0.40,
                "flicker_hz": 0.0, "flicker_amp": 0.0
            },
            {
                "track_id": "s6_eyebrow",
                "kind": "text", "z_index": 24,
                "text": "ONE MORE THING",
                "x": "50%", "y": 116, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [182, 162, 126, 235], "align": "center", "letter_spacing": 5.5,
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 10, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s6_line1",
                "kind": "text", "z_index": 26,
                "text": "甚至，你正在看的这部宣传片",
                "x": "50%", "y": 164, "font_size": 46, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "center", "letter_spacing": 3.0,
                "keyframes": [
                    { "frame": 3, "ty": 8.0, "opacity": 0.0 },
                    { "frame": 16, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s6_line2",
                "kind": "text", "z_index": 28,
                "text": "也是由偃师逐帧渲染的。",
                "x": "50%", "y": 236, "font_size": 52, "font_family": "serif-regular",
                "color": [224, 204, 166, 255], "align": "center", "letter_spacing": 3.4,
                "keyframes": [
                    { "frame": 18, "ty": 10.0, "opacity": 0.0 },
                    { "frame": 30, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s6_timeline_glass",
                "kind": "static_shapes", "z_index": 20, "in_frame": 30, "out_frame": 96,
                "shapes": [
                    { "type": "rounded_rect", "x": 152.0, "y": 398.0, "w": 976.0, "h": 228.0, "rx": 14.0, "fill": [13, 14, 18, 242], "stroke": [244, 241, 234, 28], "stroke_width": 1.0 },
                    { "type": "polyline", "points": [[152, 436], [1128, 436]], "width_start": 1.0, "width_end": 1.0, "color": [244, 241, 234, 18] },
                    { "type": "rounded_rect", "x": 292.0, "y": 454.0, "w": 210.0, "h": 26.0, "rx": 4.0, "fill": [26, 27, 32, 235], "stroke": [244, 241, 234, 42], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 510.0, "y": 454.0, "w": 248.0, "h": 26.0, "rx": 4.0, "fill": [30, 31, 36, 235], "stroke": [244, 241, 234, 42], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 766.0, "y": 454.0, "w": 326.0, "h": 26.0, "rx": 4.0, "fill": [26, 27, 32, 235], "stroke": [244, 241, 234, 42], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 324.0, "y": 496.0, "w": 340.0, "h": 26.0, "rx": 4.0, "fill": [48, 42, 32, 225], "stroke": [212, 188, 144, 96], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 672.0, "y": 496.0, "w": 388.0, "h": 26.0, "rx": 4.0, "fill": [36, 35, 34, 225], "stroke": [182, 174, 158, 72], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 292.0, "y": 538.0, "w": 798.0, "h": 22.0, "rx": 4.0, "fill": [22, 23, 28, 225], "stroke": [244, 241, 234, 30], "stroke_width": 1.0 },
                    { "type": "rounded_rect", "x": 292.0, "y": 576.0, "w": 712.0, "h": 22.0, "rx": 4.0, "fill": [19, 20, 24, 225], "stroke": [244, 241, 234, 24], "stroke_width": 1.0 }
                ],
                "keyframes": [
                    { "frame": 30, "ty": 22.0, "opacity": 0.0 },
                    { "frame": 42, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s6_tl_hdr",
                "kind": "text", "z_index": 24, "in_frame": 36, "out_frame": 96,
                "text": "YANSHI SEQUENCER  ·  24 FPS  ·  120 BPM  ·  YEBAN SCORE",
                "x": 176, "y": 411, "font_size": 12, "font_path": FONT_INTER_MED,
                "color": [138, 134, 126, 225], "align": "left", "letter_spacing": 2.4
            },
            {
                "track_id": "s6_tl_tc",
                "kind": "text", "z_index": 24, "in_frame": 36, "out_frame": 96,
                "text": "00:00:25:12",
                "x": 1102, "y": 411, "font_size": 12, "font_path": FONT_INTER_MED,
                "color": [212, 188, 144, 235], "align": "right", "letter_spacing": 2.0
            },
            {
                "track_id": "s6_tl_labels",
                "kind": "text", "z_index": 24, "in_frame": 36, "out_frame": 96,
                "text": "TYPE & FX\nMEDIUMS\nCAMERA\nCOLOR LUT",
                "x": 176, "y": 460, "font_size": 11, "font_path": FONT_INTER_MED,
                "color": [134, 130, 122, 220], "align": "left", "line_height": 3.78, "letter_spacing": 2.0
            },
            {
                "track_id": "s6_playhead",
                "kind": "static_shapes", "z_index": 28, "in_frame": 40, "out_frame": 96,
                "shapes": [
                    { "type": "rect", "x": 310.0, "y": 436.0, "w": 1.4, "h": 182.0, "fill": [244, 241, 234, 225] },
                    { "type": "rounded_rect", "x": 305.0, "y": 430.0, "w": 11.4, "h": 8.0, "rx": 2.0, "fill": [212, 188, 144, 255] }
                ],
                "keyframes": [
                    { "frame": 40, "tx": 0.0 },
                    { "frame": 95, "tx": 760.0, "easing": "ease_in_out_cubic" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 7 (84f / 3.5s): 品牌静默终幕 — 官方深色图标 + 明朝落款
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_7_finale",
        "title": "Shot 7 - Yanshi Brand Finale",
        "width": W, "height": H, "fps": FPS, "total_frames": 144,
        "background_rgba": [5, 5, 7, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": { "contrast": 1.03, "vignette_strength": 0.20, "vignette_softness": 0.82 },
        "tracks": [
            {
                "track_id": "s7_glow",
                "kind": "point_light", "z_index": 4, "blend_mode": "screen",
                "x": "50%", "y": 258, "radius": 420,
                "color": [224, 206, 174, 42], "intensity": 0.42,
                "flicker_hz": 0.0, "flicker_amp": 0.0
            },
            {
                "track_id": "s7_icon_rim",
                "kind": "static_shapes", "z_index": 16,
                "shapes": [
                    { "type": "rounded_rect", "x": 562.0, "y": 176.0, "w": 156.0, "h": 156.0, "rx": 36.0, "fill": [24, 25, 30, 255], "stroke": [244, 241, 234, 34], "stroke_width": 1.0 }
                ],
                "keyframes": [
                    { "frame": 0, "sx": 0.92, "sy": 0.92, "pivot_x": 640, "pivot_y": 254, "opacity": 0.2 },
                    { "frame": 14, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 254, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s7_icon",
                "z_index": 18,
                "image_path": assets.icon_dark,
                "dst_rect": [564.0, 178.0, 152.0, 152.0],
                "effects": {
                    "light_sweep": { "angle_deg": 28.0, "width_px": 38.0, "intensity": 0.36, "start_frame": 16, "end_frame": 50, "repeat": false }
                },
                "keyframes": [
                    { "frame": 0, "sx": 0.92, "sy": 0.92, "pivot_x": 640, "pivot_y": 254, "opacity": 0.2 },
                    { "frame": 14, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 254, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s7_brand",
                "kind": "text", "z_index": 24,
                "text": "偃师  Yanshi",
                "x": "50%", "y": 374, "font_size": 58, "font_family": "serif-regular",
                "color": [244, 241, 234, 255], "align": "center", "letter_spacing": 5.0,
                "keyframes": [
                    { "frame": 8, "ty": 10.0, "opacity": 0.0 },
                    { "frame": 22, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s7_tagline",
                "kind": "text", "z_index": 24,
                "text": "为人类与 AI 共创而生的原生创作引擎",
                "x": "50%", "y": 460, "font_size": 26, "font_family": "serif-regular",
                "color": [206, 200, 190, 248], "align": "center", "letter_spacing": 2.8,
                "keyframes": [
                    { "frame": 18, "ty": 8.0, "opacity": 0.0 },
                    { "frame": 30, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s7_url",
                "kind": "text", "z_index": 24,
                "text": "yanshi-online.wangda.today",
                "x": "50%", "y": 536, "font_size": 18, "font_path": FONT_INTER_MED,
                "color": [168, 162, 150, 240], "align": "center", "letter_spacing": 2.8,
                "keyframes": [
                    { "frame": 26, "opacity": 0.0 },
                    { "frame": 40, "opacity": 1.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // 通过 export_animation_video 的 shot_sequence 将 7 幕无缝串联并导出最终 MP4
    // =========================================================================
    let video_only_mp4 = PathBuf::from("/tmp/yanshi_promo_video_only.mp4");
    let final_mp4 = out_dir.join("yanshi_apple_promo.mp4");
    let cache_dir = PathBuf::from("/tmp/yanshi_promo_shot_cache_v4");
    let _ = std::fs::create_dir_all(&cache_dir);

    let export_res = mcp(&registry, &mut ctx, "export_animation_video", json!({
        "path": video_only_mp4.to_string_lossy(),
        "format": "mp4",
        "cache_dir": cache_dir.to_string_lossy(),
        "shot_sequence": {
            "title": "Yanshi - 32s Beat-Locked Cinema Cut",
            "shots": [
                { "shot_id": "s1", "doc_id": "shot_1_hook",   "transition_out": { "kind": "fade_black",    "duration_frames": 6 } },
                { "shot_id": "s2", "doc_id": "shot_2_legend", "transition_out": { "kind": "fade_paper",    "duration_frames": 8 } },
                { "shot_id": "s3", "doc_id": "shot_3_ink",    "transition_out": { "kind": "fade_black",    "duration_frames": 8 } },
                { "shot_id": "s4", "doc_id": "shot_5_studio", "transition_out": { "kind": "fade_black",    "duration_frames": 6 } },
                { "shot_id": "s5", "doc_id": "shot_4_oil",    "transition_out": { "kind": "fade_black",    "duration_frames": 8 } },
                { "shot_id": "s6", "doc_id": "shot_6_meta",   "transition_out": { "kind": "fade_black",    "duration_frames": 8 } },
                { "shot_id": "s7", "doc_id": "shot_7_finale" }
            ]
        }
    }));

    let score_m4a = repo_root.join("assets/promo/yanshi-yeban-score.m4a");
    if score_m4a.exists() {
        // 按 Cinetic v3 交付规范写入显式 Rec.709 色彩标签与高码率无色带编码，确保 Safari/macOS/iOS 色彩一致
        run_ffmpeg(&[
            "-i", video_only_mp4.to_str().unwrap(),
            "-i", score_m4a.to_str().unwrap(),
            "-map", "0:v:0",
            "-map", "1:a:0",
            "-c:v", "libx264",
            "-crf", "16",
            "-preset", "medium",
            "-pix_fmt", "yuv420p",
            "-color_range", "tv",
            "-colorspace", "bt709",
            "-color_primaries", "bt709",
            "-color_trc", "bt709",
            "-c:a", "copy",
            "-movflags", "+faststart",
            final_mp4.to_str().unwrap(),
        ]);
    } else {
        std::fs::copy(&video_only_mp4, &final_mp4).expect("copy silent fallback mp4");
    }

    println!("=== YANSHI BEAT-LOCKED CINEMA CUT EXPORT REPORT ===");
    println!("{}", serde_json::to_string_pretty(&export_res).unwrap());
}
