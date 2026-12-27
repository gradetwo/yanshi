#![recursion_limit = "512"]
//! 通过 `yanshi-server` 真实 MCP 工具链（`ToolRegistry::full()`）制作《雨声太吵 (THE RAIN IS TOO LOUD)》
//! 完整 4 分 24 秒（264.21s / 6341 帧 @ 24fps）先锋水墨版画黑色电影 MV。
//!
//! 视觉与音画架构：
//! - 彻底摒弃通用 AI 写实拼贴与廉价波形滤镜，统一采用高反差「墨 · 骨白 · 朱砂」日式水墨版画黑色电影语言
//!   （17 组统一画风原画，首尾黑猫天台与陆家嘴天际线精确呼应，终幕破晓方才释放青银晨光）。
//! - 底层接入 24fps 全动态图形电影帧序列（`bitmap_sequence`）：呼吸狭缝画幅、35mm 齿孔接触印相胶片条、
//!   日式杂志不对称竖排双联画、漫画三联画、物理水波折射位移、朱砂保留反相频闪、人海逆向视差、
//!   1:29.5 喘息黑场真空、2x2->3x3 工业监控网格、4:3 复古文艺画幅、3:17 戈达尔式黑白朱砂念白字卡与
//!   4:00.5 横向风扫破晓转场。
//! - 上层由 `yanshi-server` MCP 原生合成建筑感动态大字歌词排版（`text`）、克制景深遮罩（`gradient`）
//!   与 Rec.709 电影级色彩母版封装。

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use yanshi_server::document::{DocumentSettings, NewDocument};
use yanshi_server::service::Workspace;
use yanshi_server::tools::{ToolContext, ToolRegistry};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const FONT_CJK_BOLD: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Bold.ttc";
const FONT_CJK_REG: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_SANS_BOLD: &str = "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc";

struct ActSpec {
    num: usize,
    start_f: usize,
    end_f: usize,
    id: &'static str,
}

const ACTS: &[ActSpec] = &[
    ActSpec { num: 1,  start_f: 0,    end_f: 357,  id: "act_01_intro_slit" },
    ActSpec { num: 2,  start_f: 357,  end_f: 1080, id: "act_02_verse1_diptych" },
    ActSpec { num: 3,  start_f: 1080, end_f: 1524, id: "act_03_prechorus_shock" },
    ActSpec { num: 4,  start_f: 1524, end_f: 1884, id: "act_04_chorus1_rupture" },
    ActSpec { num: 5,  start_f: 1884, end_f: 2148, id: "act_05_filmstrip_fall" },
    ActSpec { num: 6,  start_f: 2148, end_f: 2239, id: "act_06_breath_vacuum" },
    ActSpec { num: 7,  start_f: 2239, end_f: 2856, id: "act_07_verse2_crowd" },
    ActSpec { num: 8,  start_f: 2856, end_f: 3288, id: "act_08_bridge1_paper" },
    ActSpec { num: 9,  start_f: 3288, end_f: 3564, id: "act_09_staccato_zine" },
    ActSpec { num: 10, start_f: 3564, end_f: 4284, id: "act_10_tunnel_grid" },
    ActSpec { num: 11, start_f: 4284, end_f: 4728, id: "act_11_ghost_43" },
    ActSpec { num: 12, start_f: 4728, end_f: 5004, id: "act_12_godard_spoken" },
    ActSpec { num: 13, start_f: 5004, end_f: 5784, id: "act_13_climax_overload" },
    ActSpec { num: 14, start_f: 5784, end_f: 6341, id: "act_14_dawn_catharsis" },
];

fn mcp(registry: &ToolRegistry, ctx: &mut ToolContext<'_>, tool: &str, args: Value) -> Value {
    let res = registry.call(ctx, tool, &args);
    if res.get("ok").and_then(Value::as_bool) == Some(false) {
        panic!("MCP 工具 `{tool}` 调用失败:\n{}\n参数:\n{}", res, args);
    }
    res
}

fn sec_to_local(sec: f64, act_start_f: usize, act_dur: usize) -> usize {
    let abs_f = (sec * FPS as f64).round() as isize;
    let rel = (abs_f - act_start_f as isize).clamp(0, act_dur as isize);
    rel as usize
}

/// 建筑感主歌词排版（带高反差衬底或阴影层，确保任何黑白/朱砂背景上绝对醒目可读）
fn push_monument_lyric(
    tracks: &mut Vec<Value>,
    id: &str,
    act_start_f: usize,
    act_dur: usize,
    start_sec: f64,
    end_sec: f64,
    text: &str,
    x: Value,
    y: i32,
    font_size: u32,
    color: [u8; 4],
    shadow_color: [u8; 4],
    align: &str,
    bold: bool,
    slam: bool,
) {
    let f0 = sec_to_local(start_sec, act_start_f, act_dur);
    let f1 = sec_to_local(end_sec, act_start_f, act_dur).max(f0 + 12);
    let f_in = (f0 + if slam { 4 } else { 10 }).min(f1);
    let f_out = f1.saturating_sub(if slam { 4 } else { 10 }).max(f_in);
    let font = if bold { FONT_CJK_BOLD } else { FONT_CJK_REG };
    let spacing = if font_size >= 46 { 8.0 } else { 6.0 };

    // 高反差立体落影层
    tracks.push(json!({
        "track_id": format!("{id}_shd"),
        "kind": "text", "z_index": 31,
        "in_frame": f0, "out_frame": f1,
        "text": text,
        "x": x, "y": y + 3,
        "font_size": font_size, "font_path": font,
        "color": shadow_color, "align": align, "letter_spacing": spacing,
        "keyframes": [
            { "frame": f0, "ty": if slam { 16.0 } else { 8.0 }, "opacity": 0.0 },
            { "frame": f_in, "ty": 0.0, "opacity": 0.92, "easing": "apple_ease" },
            { "frame": f_out, "ty": 0.0, "opacity": 0.92, "easing": "linear" },
            { "frame": f1, "ty": -4.0, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));

    // 主体字层
    tracks.push(json!({
        "track_id": id,
        "kind": "text", "z_index": 34,
        "in_frame": f0, "out_frame": f1,
        "text": text,
        "x": x, "y": y,
        "font_size": font_size, "font_path": font,
        "color": color, "align": align, "letter_spacing": spacing,
        "keyframes": [
            { "frame": f0, "ty": if slam { 16.0 } else { 8.0 }, "opacity": 0.0 },
            { "frame": f_in, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
            { "frame": f_out, "ty": 0.0, "opacity": 1.0, "easing": "linear" },
            { "frame": f1, "ty": -4.0, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));
}

fn render_single_act(act_num: usize, frames_dir: &str, out_mp4: &str) {
    let spec = ACTS.iter().find(|a| a.num == act_num).expect("invalid act 1..14");
    let dur = spec.end_f - spec.start_f;

    let mut ws = Workspace::in_memory(DocumentSettings::default());
    let doc_id = spec.id;
    ws.create_document(NewDocument::new(doc_id, W, H), "director:mv", "yushengtaichao")
        .expect("create act doc");
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "director:mv", "yushengtaichao");

    let mut tracks: Vec<Value> = Vec::new();

    // 1. 底层 24fps 水墨版画电影帧序列
    tracks.push(json!({
        "track_id": format!("{}_cinema_seq", spec.id),
        "kind": "bitmap_sequence", "z_index": 10,
        "in_frame": 0, "out_frame": dur,
        "frames_dir": frames_dir,
        "hold": 1, "loop_mode": "hold_last"
    }));

    // 2. 仅在全出血高潮/主歌片段加极克制的底部景深托底（绝不弄脏骨白纸面与戈达尔字卡）
    if matches!(act_num, 4 | 7 | 13 | 14) {
        tracks.push(json!({
            "track_id": format!("{}_bottom_scrim", spec.id),
            "kind": "gradient", "z_index": 18,
            "in_frame": 0, "out_frame": dur,
            "gradient_kind": "linear", "angle_deg": 90.0,
            "stops": [
                { "pos": 0.00, "color": [7, 7, 9, 0] },
                { "pos": 0.72, "color": [7, 7, 9, 0] },
                { "pos": 1.00, "color": [7, 7, 9, 178] }
            ]
        }));
    }

    let bone = [244, 240, 232, 255];
    let ink = [12, 10, 10, 255];
    let red = [232, 42, 42, 255];
    let shd_dark = [6, 6, 8, 240];
    let shd_light = [242, 238, 228, 220];

    match act_num {
        // Act 01: Intro metadata stamp during 35mm filmstrip
        1 => {
            tracks.push(json!({
                "track_id": "a01_meta",
                "kind": "text", "z_index": 34,
                "in_frame": sec_to_local(1.5, spec.start_f, dur),
                "out_frame": sec_to_local(9.5, spec.start_f, dur),
                "text": "NODE 01 // THE RAIN IS TOO LOUD // 148 BPM",
                "x": "50%", "y": 648,
                "font_size": 15, "font_path": FONT_SANS_BOLD,
                "color": [226, 42, 42, 220], "align": "center", "letter_spacing": 4.0,
                "keyframes": [
                    { "frame": sec_to_local(1.5, spec.start_f, dur), "opacity": 0.0 },
                    { "frame": sec_to_local(2.5, spec.start_f, dur), "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": sec_to_local(9.0, spec.start_f, dur), "opacity": 1.0, "easing": "linear" },
                    { "frame": sec_to_local(9.5, spec.start_f, dur), "opacity": 0.0, "easing": "linear" }
                ]
            }));
        }

        // Act 02: Verse 1 (0:14.88-0:29.8 already has Japanese vertical editorial diptych;
        // 0:29.8-0:45.0 triptych & smoke skyline get crisp bold subtitles)
        2 => {
            push_monument_lyric(&mut tracks, "v1_5", spec.start_f, dur, 29.76, 33.40,
                "冬天的风不再咆哮，冰雪消融了", json!("50%"), 646, 38, bone, shd_dark, "center", true, false);
            push_monument_lyric(&mut tracks, "v1_6", spec.start_f, dur, 33.48, 37.15,
                "窗外枯枝静静吐芽，春天它来了", json!("50%"), 646, 38, bone, shd_dark, "center", true, false);
            push_monument_lyric(&mut tracks, "v1_7", spec.start_f, dur, 37.20, 40.85,
                "雨点敲着玻璃窗，像首催眠曲", json!("50%"), 642, 38, ink, shd_light, "center", true, false);
            push_monument_lyric(&mut tracks, "v1_8", spec.start_f, dur, 40.93, 44.85,
                "香烟的烟雾弥漫，思绪也模糊", json!("50%"), 642, 42, red, shd_dark, "center", true, true);
        }

        // Act 03: Pre-Chorus Howl Shock (giant kinetic kanji stamps already fill screen)
        3 => {}

        // Act 04: Chorus 1 — Monumental Kinetic Slams
        4 => {
            push_monument_lyric(&mut tracks, "c1_1", spec.start_f, dur, 64.00, 67.20,
                "趴在窗台，看着雨水汇成河", json!("50%"), 626, 48, bone, shd_dark, "center", true, true);
            push_monument_lyric(&mut tracks, "c1_2", spec.start_f, dur, 67.25, 71.30,
                "城市被冲刷，像洗去一切的错", json!("50%"), 626, 48, red, shd_dark, "center", true, true);
            push_monument_lyric(&mut tracks, "c1_3", spec.start_f, dur, 71.37, 75.05,
                "指尖的烟灰，随风飘落", json!("50%"), 626, 48, bone, shd_dark, "center", true, true);
            push_monument_lyric(&mut tracks, "c1_4", spec.start_f, dur, 75.09, 78.40,
                "思绪也飘远，没有了归宿", json!("50%"), 626, 52, red, shd_dark, "center", true, true);
        }

        // Act 05 & 06: Post-Chorus Filmstrip Meltdown & Breath Vacuum (untouched pure cinema)
        5 | 6 => {}

        // Act 07: Verse 2 (1:33.3-1:48.2 leaves & crowd parallax get bold lyrics; 1:48.2-1:55.8 has vertical diptych)
        7 => {
            push_monument_lyric(&mut tracks, "v2_1", spec.start_f, dur, 93.30, 96.95,
                "曾经的梦想，像落叶般枯黄", json!("50%"), 636, 40, bone, shd_dark, "center", true, false);
            push_monument_lyric(&mut tracks, "v2_2", spec.start_f, dur, 97.02, 100.68,
                "曾经的爱人，消失在人海茫茫", json!("50%"), 636, 40, red, shd_dark, "center", true, false);
            push_monument_lyric(&mut tracks, "v2_3", spec.start_f, dur, 100.74, 104.40,
                "只剩下寂寞，陪我到天亮", json!("50%"), 636, 40, bone, shd_dark, "center", true, false);
            push_monument_lyric(&mut tracks, "v2_4", spec.start_f, dur, 104.46, 108.12,
                "还有这香烟，燃烧着迷惘", json!("50%"), 636, 40, red, shd_dark, "center", true, false);
        }

        // Act 08: Bridge 1 (1:59.0-2:17.0) — High-key bone-white paper -> rooftop storm
        8 => {
            push_monument_lyric(&mut tracks, "b1_1", spec.start_f, dur, 123.00, 126.25,
                "冬天过去了，春天它来了", json!("50%"), 626, 48, ink, shd_light, "center", true, true);
            push_monument_lyric(&mut tracks, "b1_2", spec.start_f, dur, 126.30, 130.20,
                "窗台还没干，风把云吹散", json!("50%"), 626, 48, red, shd_light, "center", true, true);
            push_monument_lyric(&mut tracks, "b1_3", spec.start_f, dur, 130.30, 133.35,
                "冬天过去了，春天它来了", json!("50%"), 626, 48, bone, shd_dark, "center", true, true);
            push_monument_lyric(&mut tracks, "b1_4", spec.start_f, dur, 133.40, 136.90,
                "窗台还没干，风把云吹散", json!("50%"), 626, 48, red, shd_dark, "center", true, true);
        }

        // Act 09 & 10: Staccato Zine & Bass Tunnel / Surveillance Grid (pure graphic shock)
        9 | 10 => {}

        // Act 11: Ghost Confession Chorus (2:58.5-3:17.0) — Intimate 4:3 matte with delicate bone type below
        11 => {
            push_monument_lyric(&mut tracks, "gc_0", spec.start_f, dur, 178.60, 183.20,
                "思绪也飘远，没有了归宿", json!("50%"), 684, 32, bone, shd_dark, "center", false, false);
            push_monument_lyric(&mut tracks, "gc_1", spec.start_f, dur, 183.37, 187.00,
                "趴在窗台，看着雨水汇成河", json!("50%"), 684, 32, bone, shd_dark, "center", false, false);
            push_monument_lyric(&mut tracks, "gc_2", spec.start_f, dur, 187.09, 190.80,
                "城市被冲刷，像洗去一切的错", json!("50%"), 684, 32, bone, shd_dark, "center", false, false);
            push_monument_lyric(&mut tracks, "gc_3", spec.start_f, dur, 190.90, 193.90,
                "指尖的烟灰，随风飘落", json!("50%"), 684, 32, red, shd_dark, "center", false, false);
            push_monument_lyric(&mut tracks, "gc_4", spec.start_f, dur, 194.00, 196.95,
                "思绪也飘远，没有了归宿", json!("50%"), 684, 34, bone, shd_dark, "center", true, false);
        }

        // Act 12: Godard / Monogatari Spoken-Word Cards (already full-screen graphic cards!)
        12 => {}

        // Act 13: Final Climax (3:28.5-4:00.5) — Peak Volume Monumental Slams
        13 => {
            push_monument_lyric(&mut tracks, "fc_1", spec.start_f, dur, 211.37, 216.00,
                "趴在窗台，看着雨水汇成河", json!("50%"), 622, 52, bone, shd_dark, "center", true, true);
            push_monument_lyric(&mut tracks, "fc_2", spec.start_f, dur, 216.09, 219.75,
                "城市被冲刷，像洗去一切的错", json!("50%"), 622, 52, red, shd_dark, "center", true, true);
            push_monument_lyric(&mut tracks, "fc_3", spec.start_f, dur, 219.81, 223.45,
                "指尖的烟灰，随风飘落", json!("50%"), 622, 52, bone, shd_dark, "center", true, true);
            push_monument_lyric(&mut tracks, "fc_4", spec.start_f, dur, 223.53, 227.60,
                "思绪也飘远，没有了归宿", json!("50%"), 622, 54, red, shd_dark, "center", true, true);
        }

        // Act 14: Dawn Catharsis (4:00.5-4:24.21) — Clean lyrical hold clearing before 4:21.5 silence
        14 => {
            push_monument_lyric(&mut tracks, "dw_1", spec.start_f, dur, 241.13, 244.35,
                "冬天过去了，春天它来了", json!("50%"), 636, 40, bone, shd_dark, "center", true, false);
            push_monument_lyric(&mut tracks, "dw_2", spec.start_f, dur, 244.43, 248.35,
                "窗台还没干，风把云吹散", json!("50%"), 636, 40, bone, shd_dark, "center", true, false);
            push_monument_lyric(&mut tracks, "dw_3", spec.start_f, dur, 248.43, 251.45,
                "冬天过去了，春天它来了", json!("50%"), 636, 40, ink, shd_light, "center", true, false);
            push_monument_lyric(&mut tracks, "dw_4", spec.start_f, dur, 251.50, 254.25,
                "窗台还没干，风把云吹散", json!("50%"), 636, 40, bone, shd_dark, "center", true, false);
            push_monument_lyric(&mut tracks, "dw_5", spec.start_f, dur, 254.30, 257.95,
                "冬天过去了，春天它来了", json!("50%"), 636, 40, bone, shd_dark, "center", true, false);
            push_monument_lyric(&mut tracks, "dw_6", spec.start_f, dur, 258.02, 261.35,
                "窗台还没干，风把云吹散", json!("50%"), 636, 42, red, shd_dark, "center", true, false);
        }
        _ => {}
    }

    // 保留高反差版画骨白质感：不加人工宽银幕黑边裁切，仅在重情绪幕加极轻暗角
    let vignette = match act_num {
        4 | 13 => 0.16,
        7 | 10 => 0.12,
        _ => 0.0,
    };

    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": doc_id,
        "width": W, "height": H, "fps": FPS, "total_frames": dur,
        "background_rgba": [7, 7, 9, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.02,
            "warmth": 0.0,
            "vignette_strength": vignette,
            "vignette_softness": 0.82,
            "letterbox_ratio": 0.0
        },
        "tracks": tracks
    }));

    let res = mcp(&registry, &mut ctx, "export_animation_video", json!({
        "doc_id": doc_id,
        "path": out_mp4,
        "format": "mp4"
    }));
    let frames = res.get("frames").and_then(Value::as_u64).unwrap_or(0);
    println!("[Yanshi MCP Act {:02}/14] Exported {} ({} frames) -> {}", act_num, spec.id, frames, out_mp4);
}

fn concat_and_master(acts_dir: &Path, audio_mp3: &Path, final_mp4: &Path) {
    let mut concat_list = String::new();
    for spec in ACTS {
        let p = acts_dir.join(format!("act_{:02}.mp4", spec.num));
        assert!(p.exists(), "Missing act clip: {}", p.display());
        concat_list.push_str(&format!("file '{}'\n", p.display()));
    }
    let concat_txt = acts_dir.join("concat.txt");
    std::fs::write(&concat_txt, &concat_list).expect("write concat.txt");

    if let Some(parent) = final_mp4.parent() {
        std::fs::create_dir_all(parent).expect("create final output dir");
    }

    let status = Command::new("ffmpeg")
        .arg("-y")
        .arg("-v").arg("error")
        .args([
            "-f", "concat",
            "-safe", "0",
            "-i", concat_txt.to_str().unwrap(),
            "-i", audio_mp3.to_str().unwrap(),
            "-map", "0:v:0",
            "-map", "1:a:0",
            "-c:v", "libx264",
            "-crf", "21",
            "-maxrate", "2200k",
            "-bufsize", "4400k",
            "-preset", "medium",
            "-pix_fmt", "yuv420p",
            "-color_range", "tv",
            "-colorspace", "bt709",
            "-color_primaries", "bt709",
            "-color_trc", "bt709",
            "-c:a", "aac",
            "-b:a", "256k",
            "-ar", "44100",
            "-ac", "2",
            "-shortest",
            "-movflags", "+faststart",
            final_mp4.to_str().unwrap(),
        ])
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success(), "ffmpeg concat/master failed");
    println!("=== YANSHI MV MASTER COMPLETE: {} ===", final_mp4.display());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--concat") {
        let acts_dir = args
            .windows(2)
            .find(|w| w[0] == "--acts-dir")
            .map(|w| PathBuf::from(&w[1]))
            .unwrap_or_else(|| PathBuf::from("/tmp/mv_v4/acts"));
        let audio_mp3 = PathBuf::from("/tmp/mv_v2/05-yushengtaichao.mp3");
        let final_mp4 = PathBuf::from(
            "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/yushengtaichao_mv.mp4",
        );
        concat_and_master(&acts_dir, &audio_mp3, &final_mp4);
        return;
    }

    let mut act_num: Option<usize> = None;
    let mut frames_dir: Option<String> = None;
    let mut out_mp4: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--act" => {
                act_num = args.get(i + 1).and_then(|s| s.parse().ok());
                i += 2;
            }
            "--frames-dir" => {
                frames_dir = args.get(i + 1).cloned();
                i += 2;
            }
            "--out-mp4" => {
                out_mp4 = args.get(i + 1).cloned();
                i += 2;
            }
            _ => i += 1,
        }
    }

    let num = act_num.expect("Usage: --act <1..14> --frames-dir <dir> --out-mp4 <path> OR --concat");
    let fdir = frames_dir.unwrap_or_else(|| format!("/tmp/mv_v4/frames/act_{num:02}"));
    let omp4 = out_mp4.unwrap_or_else(|| format!("/tmp/mv_v4/acts/act_{num:02}.mp4"));
    render_single_act(num, &fdir, &omp4);
}
