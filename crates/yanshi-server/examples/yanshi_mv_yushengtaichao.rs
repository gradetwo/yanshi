#![recursion_limit = "512"]
//! 通过 `yanshi-server` 真实 MCP 工具链（`ToolRegistry::full()`）制作《雨声太吵 (THE RAIN IS TOO LOUD)》
//! 完整 4 分 24 秒（264.25s / 6342 帧 @ 24fps）音乐录影带（MV）。
//!
//! 视觉与音画架构：
//! - 严格锚定官方专辑封面 `album-1.png` 的湿油画/墨韵新黑色电影美学（`#180407` / `#380811` / `#ef4444` / `#fdba74`）
//! - 融合三部顶尖参考 MV 的核心语法：
//!   1. 日系后朋克动态排版（取景器 HUD、非对称衬线歌词排版、重拍纯红/黑字冲击卡）
//!   2. 节拍锁定视觉剪辑（读取真实音频包络 `audio_envelope.json` 驱动镜头推拉重拍微震、光晕呼吸与高潮反相闪切）
//!   3. 几何张力叠层（躁动间奏与念白段落的同心脉冲环、电影遮幅裂隙与音频能量条）
//! - 11 幕精准对齐 148 BPM 与 37 句 LRC 毫秒级歌词，Rec.709 (bt709) H.264 母带输出并无漂移混流原曲。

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

#[derive(Clone, Copy)]
#[allow(dead_code)]
struct EnvPoint {
    f: usize,
    rms_n: f64,
    bass_n: f64,
    high_n: f64,
}

fn load_envelope(path: &Path) -> Vec<EnvPoint> {
    let raw = std::fs::read_to_string(path).expect("read audio_envelope.json");
    let v: Value = serde_json::from_str(&raw).expect("parse audio_envelope.json");
    v["frames"]
        .as_array()
        .expect("frames array")
        .iter()
        .map(|p| EnvPoint {
            f: p["f"].as_u64().unwrap_or(0) as usize,
            rms_n: p["rms_n"].as_f64().unwrap_or(0.0),
            bass_n: p["bass_n"].as_f64().unwrap_or(0.0),
            high_n: p["high_n"].as_f64().unwrap_or(0.0),
        })
        .collect()
}

fn sample_env(env: &[EnvPoint], abs_frame: usize) -> EnvPoint {
    let idx = (abs_frame / 4).min(env.len().saturating_sub(1));
    env[idx]
}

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
    assert!(status.success(), "ffmpeg 执行失败: {:?}", args);
}

fn sec_to_f(sec: f64) -> usize {
    (sec * FPS as f64).round() as usize
}

/// 生成音频能量驱动的主画面底图轨道（Ken Burns 缓慢推进 + 重拍微缩放脉冲 + 情绪微震）
fn push_reactive_plate(
    tracks: &mut Vec<Value>,
    track_id: &str,
    image_path: &str,
    z_index: i32,
    in_frame: usize,
    out_frame: usize,
    abs_offset: usize,
    env: &[EnvPoint],
    scale_start: f64,
    scale_end: f64,
    pan_x_start: f64,
    pan_x_end: f64,
    pan_y_start: f64,
    pan_y_end: f64,
    punch_amp: f64,
    shake_amp: f64,
    fade_in: usize,
    fade_out: usize,
) {
    let dur = out_frame.saturating_sub(in_frame).max(1);
    let mut kfs = Vec::new();
    let step = if punch_amp > 0.01 { 8 } else { 24 };
    let mut f = in_frame;
    while f <= out_frame {
        let t = (f - in_frame) as f64 / dur as f64;
        let e = sample_env(env, abs_offset + f);
        let base_s = scale_start + (scale_end - scale_start) * t;
        let punch = if e.rms_n > 0.45 {
            (e.rms_n - 0.45) * punch_amp
        } else {
            0.0
        };
        let s = base_s + punch;
        let shake_x = if shake_amp > 0.0 && e.rms_n > 0.58 {
            let phase = ((abs_offset + f) as f64 * 1.73).sin();
            phase * shake_amp * (e.rms_n - 0.55)
        } else {
            0.0
        };
        let shake_y = if shake_amp > 0.0 && e.rms_n > 0.58 {
            let phase = ((abs_offset + f) as f64 * 2.41).cos();
            phase * shake_amp * 0.65 * (e.rms_n - 0.55)
        } else {
            0.0
        };
        let tx = pan_x_start + (pan_x_end - pan_x_start) * t + shake_x;
        let ty = pan_y_start + (pan_y_end - pan_y_start) * t + shake_y;

        let mut op = 1.0;
        if fade_in > 0 && f < in_frame + fade_in {
            op = ((f - in_frame) as f64 / fade_in as f64).clamp(0.0, 1.0);
        }
        if fade_out > 0 && f > out_frame.saturating_sub(fade_out) {
            let rem = out_frame.saturating_sub(f) as f64 / fade_out as f64;
            op = op.min(rem.clamp(0.0, 1.0));
        }

        kfs.push(json!({
            "frame": f,
            "tx": (tx * 100.0).round() / 100.0,
            "ty": (ty * 100.0).round() / 100.0,
            "sx": (s * 1000.0).round() / 1000.0,
            "sy": (s * 1000.0).round() / 1000.0,
            "pivot_x": 640.0,
            "pivot_y": 360.0,
            "opacity": (op * 1000.0).round() / 1000.0,
            "easing": "linear"
        }));

        if f == out_frame {
            break;
        }
        f = (f + step).min(out_frame);
    }

    tracks.push(json!({
        "track_id": track_id,
        "z_index": z_index,
        "in_frame": in_frame,
        "out_frame": out_frame,
        "image_path": image_path,
        "dst_rect": [-32.0, -18.0, 1344.0, 756.0],
        "keyframes": kfs
    }));
}

/// 程序化多层斜雨丝（两层视差循环下落，零塑料感）
fn push_rain_layers(
    tracks: &mut Vec<Value>,
    prefix: &str,
    total_frames: usize,
    density: usize,
    alpha_scale: f64,
    speed_cycle_f: usize,
) {
    let mut shapes_fg = Vec::new();
    let mut shapes_bg = Vec::new();
    let count = density.min(34);
    for i in 0..count {
        let seed = (i as f64 * 137.508) % 100.0;
        let x0 = ((i as f64 + 0.5) / count as f64) * 1440.0 - 80.0 + (seed - 50.0) * 0.9;
        let y0 = ((i * 97 + 31) % 860) as f64 - 220.0;
        let len = 54.0 + (i % 5) as f64 * 22.0;
        let dx = -len * 0.24;
        let dy = len;
        let a = ((38.0 + (i % 4) as f64 * 16.0) * alpha_scale).clamp(12.0, 140.0) as u8;
        let shape = json!({
            "type": "polyline",
            "points": [[x0, y0], [x0 + dx, y0 + dy]],
            "width_start": if i % 3 == 0 { 1.35 } else { 0.85 },
            "width_end": 0.4,
            "color": [218, 228, 240, a]
        });
        if i % 2 == 0 {
            shapes_fg.push(shape);
        } else {
            shapes_bg.push(shape);
        }
    }

    let make_loop_kfs = |cycle: usize, dx: f64, dy: f64| -> Vec<Value> {
        let mut kfs = Vec::new();
        let mut t = 0usize;
        while t < total_frames {
            let end = (t + cycle - 1).min(total_frames);
            let frac = (end - t) as f64 / cycle as f64;
            kfs.push(json!({ "frame": t, "tx": 0.0, "ty": 0.0, "easing": "linear" }));
            kfs.push(json!({ "frame": end, "tx": dx * frac, "ty": dy * frac, "easing": "linear" }));
            t += cycle;
        }
        kfs
    };

    tracks.push(json!({
        "track_id": format!("{prefix}_rain_fg"),
        "kind": "static_shapes",
        "z_index": 22,
        "shapes": shapes_fg,
        "keyframes": make_loop_kfs(speed_cycle_f.max(8), -62.0, 250.0)
    }));
    tracks.push(json!({
        "track_id": format!("{prefix}_rain_bg"),
        "kind": "static_shapes",
        "z_index": 18,
        "shapes": shapes_bg,
        "keyframes": make_loop_kfs((speed_cycle_f * 3 / 2).max(12), -44.0, 185.0)
    }));
}

/// 电影级取景器微 HUD（致敬参考 MV #1：细角框、红点 REC、曲目节点遥测）
fn push_viewfinder_hud(
    tracks: &mut Vec<Value>,
    prefix: &str,
    total_frames: usize,
    act_tag: &str,
    show_rec: bool,
) {
    let c_line = [244, 241, 234, 72];
    let mut shapes = vec![
        // 四角 18px 电影取景 L 框
        json!({ "type": "polyline", "points": [[42, 62], [42, 42], [62, 42]], "width_start": 1.2, "width_end": 1.2, "color": c_line }),
        json!({ "type": "polyline", "points": [[1218, 42], [1238, 42], [1238, 62]], "width_start": 1.2, "width_end": 1.2, "color": c_line }),
        json!({ "type": "polyline", "points": [[42, 658], [42, 678], [62, 678]], "width_start": 1.2, "width_end": 1.2, "color": c_line }),
        json!({ "type": "polyline", "points": [[1218, 678], [1238, 678], [1238, 658]], "width_start": 1.2, "width_end": 1.2, "color": c_line }),
    ];
    if show_rec {
        shapes.push(json!({
            "type": "circle", "cx": 64.0, "cy": 60.0, "radius": 4.2, "fill": [239, 68, 68, 235]
        }));
    }
    tracks.push(json!({
        "track_id": format!("{prefix}_hud_frame"),
        "kind": "static_shapes",
        "z_index": 34,
        "shapes": shapes
    }));
    tracks.push(json!({
        "track_id": format!("{prefix}_hud_left"),
        "kind": "text",
        "z_index": 35,
        "text": if show_rec { "REC   NODE 01/05  ·  148 BPM" } else { "NODE 01/05  ·  THE RAIN IS TOO LOUD" },
        "x": if show_rec { 78 } else { 58 },
        "y": 53,
        "font_size": 12,
        "font_path": FONT_INTER_MED,
        "color": [238, 234, 226, 175],
        "align": "left",
        "letter_spacing": 2.2
    }));
    tracks.push(json!({
        "track_id": format!("{prefix}_hud_right"),
        "kind": "text",
        "z_index": 35,
        "text": act_tag,
        "x": 1222,
        "y": 53,
        "font_size": 12,
        "font_path": FONT_INTER_MED,
        "color": [253, 186, 116, 175],
        "align": "right",
        "letter_spacing": 2.0
    }));
    let _ = total_frames;
}

/// 顶部与底部极简电影遮幅 + 底部歌词可读暗角托底
fn push_cinema_matte(tracks: &mut Vec<Value>, prefix: &str, bar_h: f64, bottom_scrim_alpha: u8) {
    let mut shapes = vec![
        json!({ "type": "rect", "x": 0.0, "y": 0.0, "w": 1280.0, "h": bar_h, "fill": [8, 4, 6, 255] }),
        json!({ "type": "rect", "x": 0.0, "y": 720.0 - bar_h, "w": 1280.0, "h": bar_h, "fill": [8, 4, 6, 255] }),
    ];
    if bottom_scrim_alpha > 0 {
        shapes.push(json!({
            "type": "rect",
            "x": 0.0,
            "y": 556.0,
            "w": 1280.0,
            "h": 720.0 - bar_h - 556.0,
            "fill": [12, 4, 7, bottom_scrim_alpha]
        }));
    }
    tracks.push(json!({
        "track_id": format!("{prefix}_matte"),
        "kind": "static_shapes",
        "z_index": 30,
        "shapes": shapes
    }));
}

#[derive(Clone, Copy)]
enum LyricStyle {
    /// 主歌：克制、高雅的底部居中/偏左衬线电影字幕，带微弱上浮
    VerseEditorial,
    /// 副歌高潮：大胆双层拆分排版（前半句象牙白 + 后半句赤红/琥珀重音放大，致敬 MV #1）
    ChorusImpact,
    /// 轻声幽灵副歌：高透明度漂浮于画面中下部的纤细诗意排版
    GhostlyDrift,
    /// 念白与躁动段落：超大号高对比居中冲击字，带横向红色细线
    SpokenGraphic,
    /// 破晓尾声：温暖柔白居中宽字距
    DawnAnthem,
}

fn push_lyric(
    tracks: &mut Vec<Value>,
    id: &str,
    in_f: usize,
    out_f: usize,
    text: &str,
    style: LyricStyle,
) {
    if out_f <= in_f + 4 {
        return;
    }
    match style {
        LyricStyle::VerseEditorial => {
            let enter = (in_f + 10).min(out_f - 2);
            let exit_s = out_f.saturating_sub(8).max(enter);
            tracks.push(json!({
                "track_id": format!("lyr_{id}"),
                "kind": "text",
                "z_index": 42,
                "in_frame": in_f,
                "out_frame": out_f,
                "text": text,
                "x": "50%",
                "y": 604,
                "font_size": 36,
                "font_family": "serif-regular",
                "color": [246, 243, 236, 250],
                "align": "center",
                "letter_spacing": 3.4,
                "keyframes": [
                    { "frame": in_f, "ty": 10.0, "opacity": 0.0 },
                    { "frame": enter, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": exit_s, "ty": 0.0, "opacity": 1.0, "easing": "linear" },
                    { "frame": out_f, "ty": -6.0, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            }));
        }
        LyricStyle::ChorusImpact => {
            // 按中文逗号拆分为主副两行，强化视觉张力与节奏落点
            let parts: Vec<&str> = text.split('，').collect();
            let enter = (in_f + 7).min(out_f - 2);
            let exit_s = out_f.saturating_sub(6).max(enter);
            if parts.len() >= 2 {
                let p1 = parts[0];
                let p2 = parts[1..].join("，");
                tracks.push(json!({
                    "track_id": format!("lyr_{id}_a"),
                    "kind": "text",
                    "z_index": 44,
                    "in_frame": in_f,
                    "out_frame": out_f,
                    "text": p1,
                    "x": 96,
                    "y": 510,
                    "font_size": 44,
                    "font_family": "serif-regular",
                    "color": [248, 245, 238, 255],
                    "align": "left",
                    "letter_spacing": 4.0,
                    "keyframes": [
                        { "frame": in_f, "tx": -24.0, "opacity": 0.0 },
                        { "frame": enter, "tx": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                        { "frame": exit_s, "tx": 0.0, "opacity": 1.0, "easing": "linear" },
                        { "frame": out_f, "tx": 10.0, "opacity": 0.0, "easing": "ease_in_cubic" }
                    ]
                }));
                let enter2 = (in_f + 12).min(out_f - 2);
                tracks.push(json!({
                    "track_id": format!("lyr_{id}_b"),
                    "kind": "text",
                    "z_index": 45,
                    "in_frame": in_f + 4,
                    "out_frame": out_f,
                    "text": p2,
                    "x": 1184,
                    "y": 576,
                    "font_size": 54,
                    "font_family": "serif-regular",
                    "color": [239, 68, 68, 255],
                    "align": "right",
                    "letter_spacing": 5.0,
                    "keyframes": [
                        { "frame": in_f + 4, "tx": 28.0, "sx": 1.06, "sy": 1.06, "pivot_x": 1000.0, "pivot_y": 600.0, "opacity": 0.0 },
                        { "frame": enter2, "tx": 0.0, "sx": 1.0, "sy": 1.0, "pivot_x": 1000.0, "pivot_y": 600.0, "opacity": 1.0, "easing": "apple_ease" },
                        { "frame": exit_s, "tx": 0.0, "opacity": 1.0, "easing": "linear" },
                        { "frame": out_f, "tx": -12.0, "opacity": 0.0, "easing": "ease_in_cubic" }
                    ]
                }));
                tracks.push(json!({
                    "track_id": format!("lyr_{id}_bar"),
                    "kind": "static_shapes",
                    "z_index": 43,
                    "in_frame": in_f,
                    "out_frame": out_f,
                    "shapes": [
                        { "type": "rect", "x": 96.0, "y": 564.0, "w": 1088.0, "h": 1.5, "fill": [253, 186, 116, 145] }
                    ],
                    "keyframes": [
                        { "frame": in_f, "sx": 0.0, "sy": 1.0, "pivot_x": 96.0, "pivot_y": 564.0, "opacity": 0.0 },
                        { "frame": enter2, "sx": 1.0, "sy": 1.0, "pivot_x": 96.0, "pivot_y": 564.0, "opacity": 1.0, "easing": "apple_ease" },
                        { "frame": out_f, "opacity": 0.0, "easing": "linear" }
                    ]
                }));
            } else {
                tracks.push(json!({
                    "track_id": format!("lyr_{id}"),
                    "kind": "text",
                    "z_index": 44,
                    "in_frame": in_f,
                    "out_frame": out_f,
                    "text": text,
                    "x": "50%",
                    "y": 572,
                    "font_size": 52,
                    "font_family": "serif-regular",
                    "color": [253, 186, 116, 255],
                    "align": "center",
                    "letter_spacing": 4.8,
                    "keyframes": [
                        { "frame": in_f, "ty": 14.0, "opacity": 0.0 },
                        { "frame": enter, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                        { "frame": exit_s, "opacity": 1.0, "easing": "linear" },
                        { "frame": out_f, "opacity": 0.0, "easing": "linear" }
                    ]
                }));
            }
        }
        LyricStyle::GhostlyDrift => {
            let enter = (in_f + 14).min(out_f - 2);
            let exit_s = out_f.saturating_sub(12).max(enter);
            tracks.push(json!({
                "track_id": format!("lyr_{id}"),
                "kind": "text",
                "z_index": 42,
                "in_frame": in_f,
                "out_frame": out_f,
                "text": text,
                "x": "50%",
                "y": 584,
                "font_size": 34,
                "font_family": "serif-regular",
                "color": [228, 224, 218, 225],
                "align": "center",
                "letter_spacing": 5.2,
                "keyframes": [
                    { "frame": in_f, "tx": -8.0, "ty": 6.0, "opacity": 0.0 },
                    { "frame": enter, "tx": 0.0, "ty": 0.0, "opacity": 0.92, "easing": "apple_ease" },
                    { "frame": exit_s, "tx": 10.0, "ty": -4.0, "opacity": 0.85, "easing": "linear" },
                    { "frame": out_f, "tx": 20.0, "ty": -10.0, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            }));
        }
        LyricStyle::SpokenGraphic => {
            let enter = (in_f + 4).min(out_f - 1);
            let exit_s = out_f.saturating_sub(3).max(enter);
            tracks.push(json!({
                "track_id": format!("lyr_{id}"),
                "kind": "text",
                "z_index": 46,
                "in_frame": in_f,
                "out_frame": out_f,
                "text": text,
                "x": "50%",
                "y": 324,
                "font_size": 68,
                "font_family": "serif-regular",
                "color": [248, 245, 240, 255],
                "align": "center",
                "letter_spacing": 8.0,
                "keyframes": [
                    { "frame": in_f, "sx": 1.12, "sy": 1.12, "pivot_x": 640.0, "pivot_y": 360.0, "opacity": 0.0 },
                    { "frame": enter, "sx": 1.0, "sy": 1.0, "pivot_x": 640.0, "pivot_y": 360.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": exit_s, "opacity": 1.0, "easing": "linear" },
                    { "frame": out_f, "opacity": 0.0, "easing": "linear" }
                ]
            }));
            tracks.push(json!({
                "track_id": format!("lyr_{id}_line"),
                "kind": "static_shapes",
                "z_index": 45,
                "in_frame": in_f,
                "out_frame": out_f,
                "shapes": [
                    { "type": "rect", "x": 180.0, "y": 406.0, "w": 920.0, "h": 2.0, "fill": [239, 68, 68, 220] }
                ]
            }));
        }
        LyricStyle::DawnAnthem => {
            let enter = (in_f + 10).min(out_f - 2);
            let exit_s = out_f.saturating_sub(8).max(enter);
            tracks.push(json!({
                "track_id": format!("lyr_{id}"),
                "kind": "text",
                "z_index": 42,
                "in_frame": in_f,
                "out_frame": out_f,
                "text": text,
                "x": "50%",
                "y": 594,
                "font_size": 40,
                "font_family": "serif-regular",
                "color": [254, 246, 236, 252],
                "align": "center",
                "letter_spacing": 5.0,
                "keyframes": [
                    { "frame": in_f, "ty": 10.0, "opacity": 0.0 },
                    { "frame": enter, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": exit_s, "opacity": 1.0, "easing": "linear" },
                    { "frame": out_f, "ty": -6.0, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            }));
        }
    }
}

/// 在音频峰值处自动插入 3–5 帧高对比反相/过载视觉冲击闪切（致敬 MV #2）
fn push_peak_flashes(
    tracks: &mut Vec<Value>,
    prefix: &str,
    flash_image: &str,
    env: &[EnvPoint],
    abs_offset: usize,
    start_local: usize,
    end_local: usize,
    threshold: f64,
    min_gap_f: usize,
    flash_len_f: usize,
    max_flashes: usize,
) {
    let mut last_f = 0usize;
    let mut count = 0usize;
    let mut f = start_local;
    while f + flash_len_f < end_local && count < max_flashes {
        let e = sample_env(env, abs_offset + f);
        if e.rms_n >= threshold && (count == 0 || f >= last_f + min_gap_f) {
            tracks.push(json!({
                "track_id": format!("{prefix}_flash_{count}"),
                "z_index": 16,
                "in_frame": f,
                "out_frame": f + flash_len_f,
                "image_path": flash_image,
                "dst_rect": [-32.0, -18.0, 1344.0, 756.0],
                "keyframes": [
                    { "frame": f, "sx": 1.05, "sy": 1.05, "pivot_x": 640.0, "pivot_y": 360.0, "opacity": 0.88 },
                    { "frame": f + flash_len_f, "sx": 1.0, "sy": 1.0, "pivot_x": 640.0, "pivot_y": 360.0, "opacity": 0.0, "easing": "linear" }
                ]
            }));
            last_f = f;
            count += 1;
            f += min_gap_f;
        } else {
            f += 4;
        }
    }
}

/// 致敬参考 MV #1 & #3：重拍纯赤红/黑底大字冲击插帧卡（4–10 帧）
fn push_graphic_impact_card(
    tracks: &mut Vec<Value>,
    id: &str,
    in_f: usize,
    out_f: usize,
    word: &str,
    crimson_bg: bool,
) {
    let bg = if crimson_bg { [220, 38, 38, 255] } else { [12, 4, 7, 255] };
    let fg = if crimson_bg { [14, 4, 6, 255] } else { [239, 68, 68, 255] };
    tracks.push(json!({
        "track_id": format!("card_{id}_bg"),
        "kind": "static_shapes",
        "z_index": 48,
        "in_frame": in_f,
        "out_frame": out_f,
        "shapes": [
            { "type": "rect", "x": 0.0, "y": 0.0, "w": 1280.0, "h": 720.0, "fill": bg }
        ]
    }));
    tracks.push(json!({
        "track_id": format!("card_{id}_txt"),
        "kind": "text",
        "z_index": 49,
        "in_frame": in_f,
        "out_frame": out_f,
        "text": word,
        "x": "50%",
        "y": 292,
        "font_size": 116,
        "font_family": "serif-regular",
        "color": fg,
        "align": "center",
        "letter_spacing": 14.0
    }));
}

/// 致敬参考 MV #3：同心几何脉冲环（用于躁动间奏与念白张力段）
fn push_concentric_rings(
    tracks: &mut Vec<Value>,
    prefix: &str,
    in_f: usize,
    out_f: usize,
    abs_offset: usize,
    env: &[EnvPoint],
) {
    let shapes = vec![
        json!({ "type": "circle", "cx": 640.0, "cy": 360.0, "radius": 140.0, "fill": [0, 0, 0, 0], "stroke": [239, 68, 68, 175], "stroke_width": 2.4 }),
        json!({ "type": "circle", "cx": 640.0, "cy": 360.0, "radius": 235.0, "fill": [0, 0, 0, 0], "stroke": [253, 186, 116, 120], "stroke_width": 1.6 }),
        json!({ "type": "circle", "cx": 640.0, "cy": 360.0, "radius": 335.0, "fill": [0, 0, 0, 0], "stroke": [239, 68, 68, 85], "stroke_width": 1.2 }),
    ];
    let mut kfs = Vec::new();
    let mut f = in_f;
    while f <= out_f {
        let e = sample_env(env, abs_offset + f);
        let s = 0.86 + e.bass_n * 0.34;
        let op = (0.30 + e.rms_n * 0.62).clamp(0.2, 0.92);
        kfs.push(json!({
            "frame": f,
            "sx": (s * 1000.0).round() / 1000.0,
            "sy": (s * 1000.0).round() / 1000.0,
            "pivot_x": 640.0,
            "pivot_y": 360.0,
            "opacity": (op * 1000.0).round() / 1000.0,
            "easing": "linear"
        }));
        if f == out_f {
            break;
        }
        f = (f + 6).min(out_f);
    }
    tracks.push(json!({
        "track_id": format!("{prefix}_rings"),
        "kind": "static_shapes",
        "z_index": 26,
        "in_frame": in_f,
        "out_frame": out_f,
        "shapes": shapes,
        "keyframes": kfs
    }));
}

fn main() {
    let out_dir = PathBuf::from(
        std::env::var("YANSHI_MV_OUT_DIR")
            .unwrap_or_else(|_| "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output".to_string()),
    );
    std::fs::create_dir_all(&out_dir).expect("mkdir out_dir");

    let env = load_envelope(Path::new("/tmp/mv_yusheng/audio_envelope.json"));
    let p01 = "/tmp/mv_yusheng/plates/p01_rooftop.jpg";
    let p01_noir = "/tmp/mv_yusheng/plates/p01_rooftop_noir.jpg";
    let p02 = "/tmp/mv_yusheng/plates/p02_branch.jpg";
    let p03 = "/tmp/mv_yusheng/plates/p03_cigarette.jpg";
    let p04 = "/tmp/mv_yusheng/plates/p04_river.jpg";
    let p04_over = "/tmp/mv_yusheng/plates/p04_river_overload.jpg";
    let p05 = "/tmp/mv_yusheng/plates/p05_leaves.jpg";
    let p06 = "/tmp/mv_yusheng/plates/p06_manic_hand.jpg";
    let p06_inv = "/tmp/mv_yusheng/plates/p06_manic_invert.jpg";
    let p07 = "/tmp/mv_yusheng/plates/p07_ash.jpg";
    let p08 = "/tmp/mv_yusheng/plates/p08_dawn.jpg";

    let mut ws = Workspace::in_memory(DocumentSettings::default());
    let doc_id = "yushengtaichao_mv_master";
    ws.create_document(NewDocument::new(doc_id, W, H), "director:1", "mv_master")
        .expect("create doc");
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "director:1", "mv_master");

    // =========================================================================
    // ACT 1 (00:00.00 - 00:14.88, 357f): 后朋克催眠贝斯开场 · 雨夜天台黑猫与吉他
    // =========================================================================
    {
        let abs0 = 0usize;
        let dur = 357usize;
        let mut tracks = Vec::new();
        push_reactive_plate(&mut tracks, "a1_bg", p01, 4, 0, dur, abs0, &env, 1.00, 1.09, 0.0, -14.0, 0.0, -8.0, 0.025, 0.0, 18, 0);
        tracks.push(json!({
            "track_id": "a1_bulb_glow",
            "kind": "point_light", "z_index": 12, "blend_mode": "screen",
            "x": 325, "y": 218, "radius": 340,
            "color": [253, 186, 116, 72], "intensity": 0.58,
            "flicker_hz": 2.46, "flicker_amp": 0.22
        }));
        push_rain_layers(&mut tracks, "a1", dur, 26, 0.9, 14);
        push_cinema_matte(&mut tracks, "a1", 40.0, 90);
        push_viewfinder_hud(&mut tracks, "a1", dur, "ACT I  ·  00:00", true);
        // 开场片名序列
        tracks.push(json!({
            "track_id": "a1_kicker",
            "kind": "text", "z_index": 42, "in_frame": 36, "out_frame": 250,
            "text": "ALBUM I  //  MANIC OVERLOAD  ·  NODE 01",
            "x": "50%", "y": 244, "font_size": 14, "font_path": FONT_INTER_MED,
            "color": [253, 186, 116, 220], "align": "center", "letter_spacing": 4.2,
            "keyframes": [
                { "frame": 36, "opacity": 0.0 },
                { "frame": 58, "opacity": 1.0, "easing": "apple_ease" },
                { "frame": 220, "opacity": 1.0, "easing": "linear" },
                { "frame": 250, "opacity": 0.0, "easing": "ease_in_cubic" }
            ]
        }));
        tracks.push(json!({
            "track_id": "a1_title_cn",
            "kind": "text", "z_index": 44, "in_frame": 56, "out_frame": 264,
            "text": "雨 声 太 吵",
            "x": "50%", "y": 284, "font_size": 88, "font_family": "serif-regular",
            "color": [248, 244, 238, 255], "align": "center", "letter_spacing": 14.0,
            "keyframes": [
                { "frame": 56, "ty": 14.0, "opacity": 0.0 },
                { "frame": 82, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                { "frame": 236, "opacity": 1.0, "easing": "linear" },
                { "frame": 264, "ty": -10.0, "opacity": 0.0, "easing": "ease_in_cubic" }
            ]
        }));
        tracks.push(json!({
            "track_id": "a1_title_en",
            "kind": "text", "z_index": 43, "in_frame": 76, "out_frame": 258,
            "text": "THE RAIN IS TOO LOUD",
            "x": "50%", "y": 396, "font_size": 18, "font_path": FONT_INTER_MED,
            "color": [239, 68, 68, 240], "align": "center", "letter_spacing": 6.4,
            "keyframes": [
                { "frame": 76, "opacity": 0.0 },
                { "frame": 98, "opacity": 1.0, "easing": "apple_ease" },
                { "frame": 230, "opacity": 1.0, "easing": "linear" },
                { "frame": 258, "opacity": 0.0, "easing": "ease_in_cubic" }
            ]
        }));
        // 00:11 踩镲切入瞬间微红光脉动
        tracks.push(json!({
            "track_id": "a1_hihat_pulse",
            "kind": "point_light", "z_index": 14, "blend_mode": "screen",
            "in_frame": 264, "out_frame": dur,
            "x": "50%", "y": "50%", "radius": 580,
            "color": [239, 68, 68, 46], "intensity": 0.40,
            "flicker_hz": 4.93, "flicker_amp": 0.35
        }));

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_01_intro",
            "title": "Act 1 - Hypnotic Bass Intro",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [12, 4, 7, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.06, "vignette_strength": 0.34, "vignette_softness": 0.78 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 2 (00:14.88 - 00:44.00, 699f): 主歌一 · 雨窗枯枝吐芽 & 香烟烟雾弥漫
    // =========================================================================
    {
        let abs0 = 357usize;
        let dur = 699usize;
        let mut tracks = Vec::new();
        // 前半段：0..178 枯枝吐芽 -> 178..357 香烟烟雾 -> 357..536 枯枝近推 -> 536..699 香烟深推
        push_reactive_plate(&mut tracks, "a2_p1", p02, 4, 0, 186, abs0, &env, 1.00, 1.07, 0.0, 14.0, 0.0, -6.0, 0.018, 0.0, 10, 12);
        push_reactive_plate(&mut tracks, "a2_p2", p03, 5, 174, 365, abs0, &env, 1.02, 1.10, -10.0, 12.0, 4.0, -6.0, 0.020, 0.0, 12, 12);
        push_reactive_plate(&mut tracks, "a2_p3", p02, 6, 353, 542, abs0, &env, 1.06, 1.14, 16.0, -12.0, -6.0, 4.0, 0.024, 0.0, 12, 12);
        push_reactive_plate(&mut tracks, "a2_p4", p03, 7, 530, dur, abs0, &env, 1.08, 1.16, 10.0, -16.0, -4.0, 8.0, 0.028, 0.0, 12, 0);

        tracks.push(json!({
            "track_id": "a2_ember",
            "kind": "point_light", "z_index": 13, "blend_mode": "screen",
            "x": 570, "y": 530, "radius": 320,
            "color": [249, 115, 22, 64], "intensity": 0.52,
            "flicker_hz": 1.8, "flicker_amp": 0.28
        }));
        push_rain_layers(&mut tracks, "a2", dur, 22, 0.8, 16);
        push_cinema_matte(&mut tracks, "a2", 40.0, 138);
        push_viewfinder_hud(&mut tracks, "a2", dur, "ACT II  ·  VERSE I", true);

        let lines: &[(f64, f64, &str)] = &[
            (14.88, 18.50, "冬天的风不再咆哮，冰雪消融了"),
            (18.60, 22.22, "窗外枯枝静静吐芽，春天它来了"),
            (22.32, 25.94, "雨点敲着玻璃窗，像首催眠曲"),
            (26.04, 29.66, "香烟的烟雾弥漫，思绪也模糊"),
            (29.76, 33.38, "冬天的风不再咆哮，冰雪消融了"),
            (33.48, 37.10, "窗外枯枝静静吐芽，春天它来了"),
            (37.20, 40.82, "雨点敲着玻璃窗，像首催眠曲"),
            (40.93, 43.90, "香烟的烟雾弥漫，思绪也模糊"),
        ];
        for (i, (s, e, txt)) in lines.iter().enumerate() {
            let inf = sec_to_f(*s).saturating_sub(abs0);
            let outf = sec_to_f(*e).saturating_sub(abs0).min(dur);
            push_lyric(&mut tracks, &format!("a2_{i}"), inf, outf, txt, LyricStyle::VerseEditorial);
        }

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_02_verse1",
            "title": "Act 2 - Verse 1",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [12, 4, 7, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.05, "vignette_strength": 0.36, "vignette_softness": 0.76 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 3 (00:44.00 - 01:04.00, 480f): 副歌前失真吉他音墙蓄势与人声呐喊
    // =========================================================================
    {
        let abs0 = 1056usize;
        let dur = 480usize;
        let mut tracks = Vec::new();
        push_reactive_plate(&mut tracks, "a3_p1", p03, 4, 0, 200, abs0, &env, 1.06, 1.16, 0.0, 18.0, 0.0, -10.0, 0.045, 5.0, 8, 12);
        push_reactive_plate(&mut tracks, "a3_p2", p06, 5, 188, dur, abs0, &env, 1.02, 1.15, -14.0, 14.0, 6.0, -8.0, 0.065, 9.0, 12, 0);
        push_peak_flashes(&mut tracks, "a3", p06_inv, &env, abs0, 220, dur - 12, 0.72, 34, 4, 5);
        push_concentric_rings(&mut tracks, "a3", 210, dur, abs0, &env);
        tracks.push(json!({
            "track_id": "a3_crimson_swell",
            "kind": "point_light", "z_index": 14, "blend_mode": "screen",
            "x": "50%", "y": "48%", "radius": 680,
            "color": [239, 68, 68, 92], "intensity": 0.76,
            "flicker_hz": 4.93, "flicker_amp": 0.42
        }));
        push_rain_layers(&mut tracks, "a3", dur, 32, 1.25, 10);
        push_cinema_matte(&mut tracks, "a3", 40.0, 0);
        push_viewfinder_hud(&mut tracks, "a3", dur, "ACT III  ·  OVERLOAD SWELL", true);
        // 结尾 6 帧赤红冲击卡直接撞进 Chorus 1
        push_graphic_impact_card(&mut tracks, "a3_hit", dur - 6, dur, "雨声太吵", true);

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_03_prechorus",
            "title": "Act 3 - Guitar Wall Swell",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [24, 4, 7, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.12, "vignette_strength": 0.42, "vignette_softness": 0.72 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 4 (01:04.00 - 01:29.00, 600f): 副歌一爆发 · 雨水汇成河 & 城市被冲刷
    // =========================================================================
    {
        let abs0 = 1536usize;
        let dur = 600usize;
        let mut tracks = Vec::new();
        push_reactive_plate(&mut tracks, "a4_p1", p04, 4, 0, 380, abs0, &env, 1.00, 1.14, 0.0, -18.0, -8.0, 12.0, 0.075, 11.0, 0, 10);
        push_reactive_plate(&mut tracks, "a4_p2", p01, 5, 370, dur, abs0, &env, 1.04, 1.15, 14.0, -16.0, 4.0, -10.0, 0.070, 10.0, 10, 0);
        push_peak_flashes(&mut tracks, "a4_ov", p04_over, &env, abs0, 16, 360, 0.78, 28, 4, 8);
        push_peak_flashes(&mut tracks, "a4_inv", p06_inv, &env, abs0, 380, dur - 12, 0.76, 36, 4, 4);
        tracks.push(json!({
            "track_id": "a4_crimson",
            "kind": "point_light", "z_index": 14, "blend_mode": "screen",
            "x": 640, "y": 420, "radius": 720,
            "color": [239, 68, 68, 98], "intensity": 0.80,
            "flicker_hz": 4.93, "flicker_amp": 0.38
        }));
        push_rain_layers(&mut tracks, "a4", dur, 34, 1.45, 8);
        push_cinema_matte(&mut tracks, "a4", 36.0, 155);
        push_viewfinder_hud(&mut tracks, "a4", dur, "ACT IV  ·  CHORUS I", false);

        let lines: &[(f64, f64, &str)] = &[
            (64.00, 67.15, "趴在窗台，看着雨水汇成河"),
            (67.25, 71.25, "城市被冲刷，像洗去一切的错"),
            (71.37, 74.98, "指尖的烟灰，随风飘落"),
            (75.09, 79.50, "思绪也飘远，没有了归宿"),
        ];
        for (i, (s, e, txt)) in lines.iter().enumerate() {
            let inf = sec_to_f(*s).saturating_sub(abs0);
            let outf = sec_to_f(*e).saturating_sub(abs0).min(dur);
            push_lyric(&mut tracks, &format!("a4_{i}"), inf, outf, txt, LyricStyle::ChorusImpact);
        }

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_04_chorus1",
            "title": "Act 4 - Chorus 1 Eruption",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [24, 4, 7, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.14, "vignette_strength": 0.40, "vignette_softness": 0.72 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 5 (01:29.00 - 01:58.00, 696f): 喘息骤降 & 主歌二 · 落叶枯黄与人海茫茫
    // =========================================================================
    {
        let abs0 = 2136usize;
        let dur = 696usize;
        let mut tracks = Vec::new();
        // 0..96 真实人类喘息留白，画面从暗黑中缓慢浮现孤独雨夜斑马线
        push_reactive_plate(&mut tracks, "a5_p1", p05, 4, 0, 390, abs0, &env, 1.00, 1.09, 0.0, 16.0, 0.0, -8.0, 0.018, 0.0, 42, 14);
        push_reactive_plate(&mut tracks, "a5_p2", p03, 5, 376, 540, abs0, &env, 1.02, 1.10, -12.0, 10.0, 4.0, -6.0, 0.022, 0.0, 14, 14);
        push_reactive_plate(&mut tracks, "a5_p3", p05, 6, 526, dur, abs0, &env, 1.08, 1.15, 16.0, -14.0, -6.0, 6.0, 0.026, 0.0, 14, 0);

        tracks.push(json!({
            "track_id": "a5_amber_lonely",
            "kind": "point_light", "z_index": 12, "blend_mode": "screen",
            "x": 640, "y": 540, "radius": 440,
            "color": [253, 186, 116, 54], "intensity": 0.46,
            "flicker_hz": 1.2, "flicker_amp": 0.16
        }));
        push_rain_layers(&mut tracks, "a5", dur, 20, 0.72, 18);
        push_cinema_matte(&mut tracks, "a5", 44.0, 145);
        push_viewfinder_hud(&mut tracks, "a5", dur, "ACT V  ·  BREATH & SOLITUDE", true);

        let lines: &[(f64, f64, &str)] = &[
            (93.30, 96.90, "曾经的梦想，像落叶般枯黄"),
            (97.02, 100.62, "曾经的爱人，消失在人海茫茫"),
            (100.74, 104.34, "只剩下寂寞，陪我到天亮"),
            (104.46, 108.06, "还有这香烟，燃烧着迷惘"),
            (108.18, 111.78, "曾经的梦想，像落叶般枯黄"),
            (111.90, 115.50, "曾经的爱人，消失在人海茫茫"),
            (115.62, 117.90, "只剩下寂寞，陪我到天亮"),
        ];
        for (i, (s, e, txt)) in lines.iter().enumerate() {
            let inf = sec_to_f(*s).saturating_sub(abs0);
            let outf = sec_to_f(*e).saturating_sub(abs0).min(dur);
            push_lyric(&mut tracks, &format!("a5_{i}"), inf, outf, txt, LyricStyle::VerseEditorial);
        }

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_05_verse2",
            "title": "Act 5 - Breath Drop & Verse 2",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [8, 4, 6, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.05, "vignette_strength": 0.42, "vignette_softness": 0.74 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 6 (01:58.00 - 02:28.00, 720f): 失真刮擦过渡 + 记忆点副段 + 躁动崩溃间奏
    // =========================================================================
    {
        let abs0 = 2832usize;
        let dur = 720usize;
        let mut tracks = Vec::new();
        // 0..120 (01:58-02:03) 粗糙刮擦爆发 -> 120..460 (02:03-02:17) 冬天过去了 -> 460..720 (02:17-02:28) 躁动几何崩溃
        push_reactive_plate(&mut tracks, "a6_p1", p06, 4, 0, 124, abs0, &env, 1.04, 1.15, -10.0, 14.0, 0.0, 0.0, 0.08, 12.0, 0, 6);
        push_reactive_plate(&mut tracks, "a6_p2", p02, 5, 118, 464, abs0, &env, 1.02, 1.12, 14.0, -14.0, -6.0, 6.0, 0.055, 7.0, 8, 8);
        push_reactive_plate(&mut tracks, "a6_p3", p06, 6, 456, dur, abs0, &env, 1.00, 1.16, 0.0, 18.0, 8.0, -8.0, 0.09, 14.0, 6, 0);

        push_peak_flashes(&mut tracks, "a6_f1", p06_inv, &env, abs0, 4, 116, 0.65, 18, 4, 4);
        push_peak_flashes(&mut tracks, "a6_f2", p06_inv, &env, abs0, 460, dur - 8, 0.62, 18, 4, 10);
        push_concentric_rings(&mut tracks, "a6_rings", 460, dur, abs0, &env);
        push_graphic_impact_card(&mut tracks, "a6_hit1", 0, 5, "过载", true);
        push_graphic_impact_card(&mut tracks, "a6_hit2", 520, 526, "太吵", false);
        push_graphic_impact_card(&mut tracks, "a6_hit3", 616, 622, "雨声", true);

        tracks.push(json!({
            "track_id": "a6_glow",
            "kind": "point_light", "z_index": 14, "blend_mode": "screen",
            "x": "50%", "y": "50%", "radius": 650,
            "color": [239, 68, 68, 88], "intensity": 0.74,
            "flicker_hz": 4.93, "flicker_amp": 0.45
        }));
        push_rain_layers(&mut tracks, "a6", dur, 34, 1.35, 9);
        push_cinema_matte(&mut tracks, "a6", 36.0, 148);
        push_viewfinder_hud(&mut tracks, "a6", dur, "ACT VI  ·  MANIC BREAKDOWN", false);

        let lines: &[(f64, f64, &str)] = &[
            (123.00, 126.20, "冬天过去了，春天它来了"),
            (126.30, 130.20, "窗台还没干，风把云吹散"),
            (130.30, 133.30, "冬天过去了，春天它来了"),
            (133.40, 137.00, "窗台还没干，风把云吹散"),
        ];
        for (i, (s, e, txt)) in lines.iter().enumerate() {
            let inf = sec_to_f(*s).saturating_sub(abs0);
            let outf = sec_to_f(*e).saturating_sub(abs0).min(dur);
            push_lyric(&mut tracks, &format!("a6_{i}"), inf, outf, txt, LyricStyle::ChorusImpact);
        }

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_06_refrain_manic",
            "title": "Act 6 - Refrain 1 & Manic Breakdown",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [20, 4, 7, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.15, "vignette_strength": 0.42, "vignette_softness": 0.72 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 7 (02:28.00 - 02:58.60, 734f): 催眠贝斯极简间奏 & 鼓点缓缓爬升
    // =========================================================================
    {
        let abs0 = 3552usize;
        let dur = 734usize;
        let mut tracks = Vec::new();
        // 前半段冷峻低饱和黑白雨夜天台，02:44(f=384) 后随吉他回授逐渐渗入色彩与赤红光晕
        push_reactive_plate(&mut tracks, "a7_noir", p01_noir, 4, 0, 420, abs0, &env, 1.00, 1.08, -12.0, 12.0, 0.0, -6.0, 0.025, 0.0, 12, 60);
        push_reactive_plate(&mut tracks, "a7_col", p01, 5, 360, dur, abs0, &env, 1.06, 1.15, 12.0, -14.0, -6.0, 6.0, 0.048, 4.0, 60, 0);

        tracks.push(json!({
            "track_id": "a7_bass_pulse",
            "kind": "point_light", "z_index": 13, "blend_mode": "screen",
            "x": 640, "y": 400, "radius": 520,
            "color": [249, 115, 22, 62], "intensity": 0.48,
            "flicker_hz": 2.46, "flicker_amp": 0.34
        }));
        push_rain_layers(&mut tracks, "a7", dur, 26, 0.95, 13);
        push_cinema_matte(&mut tracks, "a7", 44.0, 80);
        push_viewfinder_hud(&mut tracks, "a7", dur, "ACT VII  ·  HYPNOTIC BASS INTERLUDE", true);

        tracks.push(json!({
            "track_id": "a7_center_note",
            "kind": "text", "z_index": 38, "in_frame": 110, "out_frame": 340,
            "text": "02:32  //  SOLO BASS  ·  148 BPM",
            "x": "50%", "y": 608, "font_size": 14, "font_path": FONT_INTER_MED,
            "color": [232, 226, 218, 165], "align": "center", "letter_spacing": 4.4,
            "keyframes": [
                { "frame": 110, "opacity": 0.0 },
                { "frame": 140, "opacity": 1.0, "easing": "apple_ease" },
                { "frame": 310, "opacity": 1.0, "easing": "linear" },
                { "frame": 340, "opacity": 0.0, "easing": "linear" }
            ]
        }));

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_07_interlude",
            "title": "Act 7 - Hypnotic Bass Interlude",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [10, 4, 6, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.08, "vignette_strength": 0.38, "vignette_softness": 0.76 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 8 (02:58.60 - 03:17.00, 442f): 脆弱轻声幽灵副歌 · 指尖烟灰随风飘落
    // =========================================================================
    {
        let abs0 = 4286usize;
        let dur = 442usize;
        let mut tracks = Vec::new();
        push_reactive_plate(&mut tracks, "a8_p1", p07, 4, 0, dur, abs0, &env, 1.00, 1.11, -10.0, 18.0, 6.0, -8.0, 0.015, 0.0, 20, 0);
        tracks.push(json!({
            "track_id": "a8_ash_ember",
            "kind": "point_light", "z_index": 12, "blend_mode": "screen",
            "x": 520, "y": 420, "radius": 310,
            "color": [253, 186, 116, 62], "intensity": 0.50,
            "flicker_hz": 1.5, "flicker_amp": 0.25
        }));
        push_rain_layers(&mut tracks, "a8", dur, 16, 0.58, 22);
        push_cinema_matte(&mut tracks, "a8", 48.0, 130);
        push_viewfinder_hud(&mut tracks, "a8", dur, "ACT VIII  ·  GHOSTLY HUSH", true);

        let lines: &[(f64, f64, &str)] = &[
            (178.60, 183.10, "思绪也飘远，没有了归宿"),
            (183.37, 186.95, "趴在窗台，看着雨水汇成河"),
            (187.09, 190.75, "城市被冲刷，像洗去一切的错"),
            (190.90, 193.85, "指尖的烟灰，随风飘落"),
            (194.00, 196.90, "思绪也飘远，没有了归宿"),
        ];
        for (i, (s, e, txt)) in lines.iter().enumerate() {
            let inf = sec_to_f(*s).saturating_sub(abs0);
            let outf = sec_to_f(*e).saturating_sub(abs0).min(dur);
            push_lyric(&mut tracks, &format!("a8_{i}"), inf, outf, txt, LyricStyle::GhostlyDrift);
        }

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_08_ghost_chorus",
            "title": "Act 8 - Quiet Ghostly Chorus 2",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [6, 3, 5, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.04, "vignette_strength": 0.48, "vignette_softness": 0.72 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 9 (03:17.00 - 03:31.30, 343f): 冷峻念白张力与急促喘息倒计时（致敬 MV #1 & #3）
    // =========================================================================
    {
        let abs0 = 4728usize;
        let dur = 343usize;
        let mut tracks = Vec::new();
        push_reactive_plate(&mut tracks, "a9_p1", p06, 4, 0, dur, abs0, &env, 1.00, 1.18, 0.0, 0.0, 0.0, 0.0, 0.075, 11.0, 8, 0);
        push_peak_flashes(&mut tracks, "a9_inv", p06_inv, &env, abs0, 168, dur - 8, 0.56, 16, 4, 8);
        push_concentric_rings(&mut tracks, "a9_rings", 0, dur, abs0, &env);
        tracks.push(json!({
            "track_id": "a9_red",
            "kind": "point_light", "z_index": 14, "blend_mode": "screen",
            "x": "50%", "y": "50%", "radius": 620,
            "color": [239, 68, 68, 96], "intensity": 0.78,
            "flicker_hz": 4.93, "flicker_amp": 0.45
        }));
        push_rain_layers(&mut tracks, "a9", dur, 32, 1.35, 9);
        push_cinema_matte(&mut tracks, "a9", 40.0, 0);
        push_viewfinder_hud(&mut tracks, "a9", dur, "ACT IX  ·  SPOKEN TENSION", true);

        // 03:17 - 03:24 念白四句超大号图形冲击排版
        push_lyric(&mut tracks, "a9_sp0", 12, 54, "冬天过去了", LyricStyle::SpokenGraphic);
        push_lyric(&mut tracks, "a9_sp1", 56, 98, "春天它来了", LyricStyle::SpokenGraphic);
        push_lyric(&mut tracks, "a9_sp2", 100, 144, "窗台还没干", LyricStyle::SpokenGraphic);
        push_lyric(&mut tracks, "a9_sp3", 146, 192, "风把云吹散", LyricStyle::SpokenGraphic);
        // 03:25 - 03:31 喘息急促逼近终极爆发
        push_graphic_impact_card(&mut tracks, "a9_hit1", 252, 257, "雨", true);
        push_graphic_impact_card(&mut tracks, "a9_hit2", 296, 301, "声", false);
        push_graphic_impact_card(&mut tracks, "a9_hit3", dur - 6, dur, "太吵", true);

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_09_spoken",
            "title": "Act 9 - Spoken Word Tension",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [18, 3, 6, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.18, "vignette_strength": 0.44, "vignette_softness": 0.70 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 10 (03:31.30 - 04:01.10, 715f): 终极副歌最高潮宣泄（-9.4 dB 峰值）
    // =========================================================================
    {
        let abs0 = 5071usize;
        let dur = 715usize;
        let mut tracks = Vec::new();
        push_reactive_plate(&mut tracks, "a10_p1", p04, 4, 0, 380, abs0, &env, 1.00, 1.16, 10.0, -20.0, -8.0, 12.0, 0.085, 13.0, 0, 10);
        push_reactive_plate(&mut tracks, "a10_p2", p01, 5, 370, dur, abs0, &env, 1.02, 1.16, -16.0, 16.0, 6.0, -10.0, 0.085, 12.0, 10, 0);
        push_peak_flashes(&mut tracks, "a10_ov", p04_over, &env, abs0, 10, 370, 0.76, 22, 4, 10);
        push_peak_flashes(&mut tracks, "a10_inv", p06_inv, &env, abs0, 380, dur - 24, 0.74, 24, 4, 8);
        push_concentric_rings(&mut tracks, "a10_rings", 380, dur - 18, abs0, &env);
        // 03:58 终极重击卡
        push_graphic_impact_card(&mut tracks, "a10_final_hit", 640, 648, "雨声太吵", true);

        tracks.push(json!({
            "track_id": "a10_overload",
            "kind": "point_light", "z_index": 14, "blend_mode": "screen",
            "x": "50%", "y": "45%", "radius": 780,
            "color": [239, 68, 68, 108], "intensity": 0.86,
            "flicker_hz": 4.93, "flicker_amp": 0.42
        }));
        push_rain_layers(&mut tracks, "a10", dur, 34, 1.55, 8);
        push_cinema_matte(&mut tracks, "a10", 36.0, 158);
        push_viewfinder_hud(&mut tracks, "a10", dur, "ACT X  ·  PEAK CATHARSIS", false);

        let lines: &[(f64, f64, &str)] = &[
            (211.37, 215.95, "趴在窗台，看着雨水汇成河"),
            (216.09, 219.68, "城市被冲刷，像洗去一切的错"),
            (219.81, 223.40, "指尖的烟灰，随风飘落"),
            (223.53, 227.60, "思绪也飘远，没有了归宿"),
        ];
        for (i, (s, e, txt)) in lines.iter().enumerate() {
            let inf = sec_to_f(*s).saturating_sub(abs0);
            let outf = sec_to_f(*e).saturating_sub(abs0).min(dur);
            push_lyric(&mut tracks, &format!("a10_{i}"), inf, outf, txt, LyricStyle::ChorusImpact);
        }

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_10_peak",
            "title": "Act 10 - Final Chorus Catharsis",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [24, 4, 7, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.16, "vignette_strength": 0.40, "vignette_softness": 0.72 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // ACT 11 (04:01.10 - 04:24.25, 556f): 破晓雨歇尾声 · 风把云吹散 & 静默落款
    // =========================================================================
    {
        let abs0 = 5786usize;
        let dur = 556usize;
        let mut tracks = Vec::new();
        push_reactive_plate(&mut tracks, "a11_dawn", p08, 4, 0, 502, abs0, &env, 1.00, 1.08, -10.0, 10.0, 4.0, -6.0, 0.025, 0.0, 16, 28);
        tracks.push(json!({
            "track_id": "a11_sunlight",
            "kind": "point_light", "z_index": 12, "blend_mode": "screen",
            "in_frame": 0, "out_frame": 500,
            "x": 760, "y": 290, "radius": 620,
            "color": [253, 186, 116, 78], "intensity": 0.62,
            "flicker_hz": 0.0, "flicker_amp": 0.0
        }));
        push_rain_layers(&mut tracks, "a11", 430, 14, 0.45, 22);
        push_cinema_matte(&mut tracks, "a11", 42.0, 125);
        push_viewfinder_hud(&mut tracks, "a11", 495, "ACT XI  ·  DAWN CLEARING", false);

        let lines: &[(f64, f64, &str)] = &[
            (241.13, 244.32, "冬天过去了，春天它来了"),
            (244.43, 248.30, "窗台还没干，风把云吹散"),
            (248.43, 251.40, "冬天过去了，春天它来了"),
            (251.50, 254.20, "窗台还没干，风把云吹散"),
            (254.30, 257.90, "冬天过去了，春天它来了"),
            (258.02, 261.80, "窗台还没干，风把云吹散"),
        ];
        for (i, (s, e, txt)) in lines.iter().enumerate() {
            let inf = sec_to_f(*s).saturating_sub(abs0);
            let outf = sec_to_f(*e).saturating_sub(abs0).min(496);
            push_lyric(&mut tracks, &format!("a11_{i}"), inf, outf, txt, LyricStyle::DawnAnthem);
        }

        // 04:22.00 - 04:24.25 (f=502..556) 干净截断后的极简片尾落款
        tracks.push(json!({
            "track_id": "a11_end_title",
            "kind": "text", "z_index": 46, "in_frame": 504, "out_frame": dur,
            "text": "雨 声 太 吵",
            "x": "50%", "y": 304, "font_size": 52, "font_family": "serif-regular",
            "color": [246, 242, 236, 250], "align": "center", "letter_spacing": 10.0,
            "keyframes": [
                { "frame": 504, "opacity": 0.0 },
                { "frame": 518, "opacity": 1.0, "easing": "apple_ease" }
            ]
        }));
        tracks.push(json!({
            "track_id": "a11_end_credit",
            "kind": "text", "z_index": 46, "in_frame": 510, "out_frame": dur,
            "text": "THE RAIN IS TOO LOUD  ·  RENDERED WITH YANSHI MCP",
            "x": "50%", "y": 388, "font_size": 14, "font_path": FONT_INTER_MED,
            "color": [253, 186, 116, 200], "align": "center", "letter_spacing": 3.6,
            "keyframes": [
                { "frame": 510, "opacity": 0.0 },
                { "frame": 524, "opacity": 1.0, "easing": "apple_ease" }
            ]
        }));

        mcp(&registry, &mut ctx, "create_animation", json!({
            "doc_id": "act_11_outro",
            "title": "Act 11 - Dawn Outro",
            "width": W, "height": H, "fps": FPS, "total_frames": dur,
            "background_rgba": [8, 4, 6, 255],
            "paper_lock": "none", "paper_grain_strength": 0.0,
            "post_process": { "contrast": 1.04, "vignette_strength": 0.30, "vignette_softness": 0.80 },
            "tracks": tracks
        }));
    }

    // =========================================================================
    // 逐幕通过 export_animation_video MCP 工具直接导出紧凑 H.264 片段（避免无压缩 PNG 缓存占满磁盘），
    // 再无缝拼接并混流原曲为 Rec.709 (bt709) 母带 MP4。
    // =========================================================================
    let clips_dir = PathBuf::from("/tmp/mv_yusheng/clips");
    std::fs::create_dir_all(&clips_dir).expect("mkdir clips");
    let final_mp4 = out_dir.join("yushengtaichao_mv.mp4");

    let acts: &[(&str, &str)] = &[
        ("a01", "act_01_intro"),
        ("a02", "act_02_verse1"),
        ("a03", "act_03_prechorus"),
        ("a04", "act_04_chorus1"),
        ("a05", "act_05_verse2"),
        ("a06", "act_06_refrain_manic"),
        ("a07", "act_07_interlude"),
        ("a08", "act_08_ghost_chorus"),
        ("a09", "act_09_spoken"),
        ("a10", "act_10_peak"),
        ("a11", "act_11_outro"),
    ];

    let mut concat_list = String::new();
    for (idx, (sid, act_doc)) in acts.iter().enumerate() {
        let clip_path = clips_dir.join(format!("{sid}_{act_doc}.mp4"));
        if clip_path.exists() && std::fs::metadata(&clip_path).map(|m| m.len() > 100_000).unwrap_or(false) {
            println!("[{:02}/11] Reusing cached {} -> {}", idx + 1, act_doc, clip_path.display());
        } else {
            let res = mcp(&registry, &mut ctx, "export_animation_video", json!({
                "doc_id": act_doc,
                "path": clip_path.to_string_lossy(),
                "format": "mp4"
            }));
            let frames = res.get("frames").and_then(Value::as_u64).unwrap_or(0);
            println!("[{:02}/11] Exported {} ({} frames) -> {}", idx + 1, act_doc, frames, clip_path.display());
        }
        concat_list.push_str(&format!("file '{}'\n", clip_path.display()));
    }

    let concat_txt = clips_dir.join("concat.txt");
    std::fs::write(&concat_txt, &concat_list).expect("write concat.txt");

    // 显式 Rec.709 (bt709) H.264 母带拼接并混流原曲 05-yushengtaichao.mp3（256k AAC 44.1kHz Stereo）
    let audio_mp3 = "/tmp/mv_yusheng/05-yushengtaichao.mp3";
    run_ffmpeg(&[
        "-f", "concat",
        "-safe", "0",
        "-i", concat_txt.to_str().unwrap(),
        "-i", audio_mp3,
        "-map", "0:v:0",
        "-map", "1:a:0",
        "-c:v", "libx264",
        "-crf", "21", "-maxrate", "2400k", "-bufsize", "4800k",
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
    ]);

    println!("=== YANSHI MV EXPORT COMPLETE ===");
    println!("Final MV: {}", final_mp4.display());
}
