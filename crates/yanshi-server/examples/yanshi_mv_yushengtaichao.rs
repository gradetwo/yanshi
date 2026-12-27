#![recursion_limit = "512"]
//! 通过 `yanshi-server` 真实 MCP 工具链（`ToolRegistry::full()`）制作《雨声太吵 (THE RAIN IS TOO LOUD)》
//! 完整 4 分 24 秒（264.21s / 6341 帧 @ 24fps）音乐录影带（MV）。
//!
//! 视觉与音画架构：
//! - 24 组王家卫式雨夜霓虹黑色电影 × 16mm 银盐暗房美学视觉场景，编排为 64+ 镜高密度情绪剪辑，
//!   覆盖全曲 14 幕真实听感与频谱动态（贝斯暗涌 -> 对唱窗雨 -> 0:52 嘶吼狂潮七镜急切 -> 血红过载副歌 ->
//!   回授坠落 -> 窒息喘息真空 -> 枯叶人海独白 -> 金属切分与风吹云散桥段 -> 机关枪式后朋克急切间奏 ->
//!   贝斯隧道与断电悬崖 -> 脆弱耳语幽灵副歌 -> 复古模拟电台念白与狂躁蓄力 -> 终极过载爆发 -> 春晓云散天台尾声）。
//! - 底层接入 24fps 全动态物理电影帧序列（`bitmap_sequence`），每帧均具物理雨丝、玻璃水滴折射、
//!   卷曲烟雾火星、手持呼吸运镜、王家卫式抽帧拖影、水墨流体冲击与 16mm 暗房漏光，彻底消除静态 PPT 感；
//! - 上层由 `yanshi-server` MCP 原生合成动态点光源（`point_light`）、电影景深压暗遮罩（`gradient`）、
//!   2.35:1 宽银幕电影遮幅（`post_process.letterbox_ratio`）与情绪分层动态歌词排版（`text`）。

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
const FONT_CJK_BOLD: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Bold.ttc";
const FONT_CJK_REG: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";

struct ActSpec {
    num: usize,
    start_f: usize,
    end_f: usize,
    id: &'static str,
}

const ACTS: &[ActSpec] = &[
    ActSpec { num: 1,  start_f: 0,    end_f: 357,  id: "act_01_intro" },
    ActSpec { num: 2,  start_f: 357,  end_f: 1080, id: "act_02_verse1" },
    ActSpec { num: 3,  start_f: 1080, end_f: 1524, id: "act_03_storm_surge" },
    ActSpec { num: 4,  start_f: 1524, end_f: 1884, id: "act_04_chorus1" },
    ActSpec { num: 5,  start_f: 1884, end_f: 2148, id: "act_05_meltdown" },
    ActSpec { num: 6,  start_f: 2148, end_f: 2239, id: "act_06_breath_void" },
    ActSpec { num: 7,  start_f: 2239, end_f: 2856, id: "act_07_verse2" },
    ActSpec { num: 8,  start_f: 2856, end_f: 3288, id: "act_08_bridge1" },
    ActSpec { num: 9,  start_f: 3288, end_f: 3564, id: "act_09_punk_barrage" },
    ActSpec { num: 10, start_f: 3564, end_f: 4284, id: "act_10_bass_tunnel" },
    ActSpec { num: 11, start_f: 4284, end_f: 4728, id: "act_11_ghost_chorus" },
    ActSpec { num: 12, start_f: 4728, end_f: 5004, id: "act_12_spoken_radio" },
    ActSpec { num: 13, start_f: 5004, end_f: 5784, id: "act_13_final_climax" },
    ActSpec { num: 14, start_f: 5784, end_f: 6341, id: "act_14_dawn_outro" },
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

/// 对唱分屏排版（主歌 1：主声部偏暖白，遥远回声冷银浮现）
fn push_call_response(
    tracks: &mut Vec<Value>,
    prefix: &str,
    act_start_f: usize,
    act_dur: usize,
    start_sec: f64,
    end_sec: f64,
    call_text: &str,
    resp_text: &str,
    flip_side: bool,
) {
    let f0 = sec_to_local(start_sec, act_start_f, act_dur);
    let f1 = sec_to_local(end_sec, act_start_f, act_dur).max(f0 + 18);
    let f_resp = (f0 + 28).min(f1.saturating_sub(12));
    let f_in = (f0 + 12).min(f1);
    let f_out = f1.saturating_sub(10).max(f_in);

    let (call_x, call_align, resp_x, resp_align) = if !flip_side {
        (json!(92), "left", json!(1188), "right")
    } else {
        (json!(1188), "right", json!(92), "left")
    };

    tracks.push(json!({
        "track_id": format!("{prefix}_call"),
        "kind": "text", "z_index": 32,
        "in_frame": f0, "out_frame": f1,
        "text": call_text,
        "x": call_x, "y": 546,
        "font_size": 34, "font_path": FONT_CJK_REG,
        "color": [244, 240, 234, 245], "align": call_align, "letter_spacing": 4.2,
        "keyframes": [
            { "frame": f0, "ty": 10.0, "opacity": 0.0 },
            { "frame": f_in, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
            { "frame": f_out, "ty": 0.0, "opacity": 1.0, "easing": "linear" },
            { "frame": f1, "ty": -6.0, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));

    let fr_in = (f_resp + 12).min(f1);
    let fr_out = f1.saturating_sub(8).max(fr_in);
    tracks.push(json!({
        "track_id": format!("{prefix}_resp"),
        "kind": "text", "z_index": 31,
        "in_frame": f_resp, "out_frame": f1,
        "text": resp_text,
        "x": resp_x, "y": 150,
        "font_size": 28, "font_path": FONT_CJK_REG,
        "color": [204, 214, 228, 200], "align": resp_align, "letter_spacing": 5.5,
        "keyframes": [
            { "frame": f_resp, "ty": -8.0, "opacity": 0.0 },
            { "frame": fr_in, "ty": 0.0, "opacity": 0.88, "easing": "apple_ease" },
            { "frame": fr_out, "ty": 0.0, "opacity": 0.88, "easing": "linear" },
            { "frame": f1, "ty": 4.0, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));
}

/// 副歌狂躁冲击排版（大字号粗衬线、血红/纯白情绪跳色、重拍缩放砸入）
fn push_manic_lyric(
    tracks: &mut Vec<Value>,
    id: &str,
    act_start_f: usize,
    act_dur: usize,
    start_sec: f64,
    end_sec: f64,
    line_top: &str,
    line_accent: &str,
    align_mode: usize,
) {
    let f0 = sec_to_local(start_sec, act_start_f, act_dur);
    let f1 = sec_to_local(end_sec, act_start_f, act_dur).max(f0 + 18);
    let f_punch = (f0 + 5).min(f1);
    let f_mid = (f0 + 16).min(f1.saturating_sub(8));
    let f_out = f1.saturating_sub(6).max(f_punch);

    let (x_pos, align, y_top, y_bot) = match align_mode % 3 {
        0 => (json!(88), "left", 470, 526),
        1 => (json!(1192), "right", 142, 198),
        _ => (json!("50%"), "center", 482, 538),
    };

    tracks.push(json!({
        "track_id": format!("{id}_top"),
        "kind": "text", "z_index": 34,
        "in_frame": f0, "out_frame": f1,
        "text": line_top,
        "x": x_pos, "y": y_top,
        "font_size": 36, "font_path": FONT_CJK_BOLD,
        "color": [252, 248, 244, 252], "align": align, "letter_spacing": 4.8,
        "keyframes": [
            { "frame": f0, "sx": 1.14, "sy": 1.14, "opacity": 0.0 },
            { "frame": f_punch, "sx": 1.0, "sy": 1.0, "opacity": 1.0, "easing": "apple_ease" },
            { "frame": f_out, "sx": 1.0, "sy": 1.0, "opacity": 1.0, "easing": "linear" },
            { "frame": f1, "sx": 0.96, "sy": 0.96, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));

    let fm_in = (f_mid + 5).min(f1);
    let fm_out = f1.saturating_sub(5).max(fm_in);
    tracks.push(json!({
        "track_id": format!("{id}_acc"),
        "kind": "text", "z_index": 35,
        "in_frame": f_mid, "out_frame": f1,
        "text": line_accent,
        "x": x_pos, "y": y_bot,
        "font_size": 48, "font_path": FONT_CJK_BOLD,
        "color": [255, 88, 78, 255], "align": align, "letter_spacing": 6.5,
        "keyframes": [
            { "frame": f_mid, "sx": 1.18, "sy": 1.18, "opacity": 0.0 },
            { "frame": fm_in, "sx": 1.0, "sy": 1.0, "opacity": 1.0, "easing": "apple_ease" },
            { "frame": fm_out, "sx": 1.0, "sy": 1.0, "opacity": 1.0, "easing": "linear" },
            { "frame": f1, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));
}

/// 脆弱耳语幽灵副歌排版（第 11 幕：2:58.6-3:17.0 极弱清唱坍塌段，雾银微光漂浮）
fn push_ghost_lyric(
    tracks: &mut Vec<Value>,
    id: &str,
    act_start_f: usize,
    act_dur: usize,
    start_sec: f64,
    end_sec: f64,
    text: &str,
    y: i32,
) {
    let f0 = sec_to_local(start_sec, act_start_f, act_dur);
    let f1 = sec_to_local(end_sec, act_start_f, act_dur).max(f0 + 22);
    let f_in = (f0 + 20).min(f1);
    let f_out = f1.saturating_sub(18).max(f_in);

    tracks.push(json!({
        "track_id": id,
        "kind": "text", "z_index": 33,
        "in_frame": f0, "out_frame": f1,
        "text": text,
        "x": "50%", "y": y,
        "font_size": 30, "font_path": FONT_CJK_REG,
        "color": [216, 228, 240, 215], "align": "center", "letter_spacing": 8.5,
        "keyframes": [
            { "frame": f0, "ty": 6.0, "opacity": 0.0 },
            { "frame": f_in, "ty": 0.0, "opacity": 0.86, "easing": "apple_ease" },
            { "frame": f_out, "ty": -2.0, "opacity": 0.82, "easing": "linear" },
            { "frame": f1, "ty": -8.0, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));
}

/// 诗意电影字幕排版（主歌 2 / 桥段 / 破晓尾声：干净留白、柔和呼吸）
fn push_poetic_lyric(
    tracks: &mut Vec<Value>,
    id: &str,
    act_start_f: usize,
    act_dur: usize,
    start_sec: f64,
    end_sec: f64,
    text: &str,
    x: Value,
    y: i32,
    align: &str,
    font_size: u32,
    color: [u8; 4],
) {
    let f0 = sec_to_local(start_sec, act_start_f, act_dur);
    let f1 = sec_to_local(end_sec, act_start_f, act_dur).max(f0 + 18);
    let f_in = (f0 + 14).min(f1);
    let f_out = f1.saturating_sub(12).max(f_in);

    tracks.push(json!({
        "track_id": id,
        "kind": "text", "z_index": 33,
        "in_frame": f0, "out_frame": f1,
        "text": text,
        "x": x, "y": y,
        "font_size": font_size, "font_path": FONT_CJK_REG,
        "color": color, "align": align, "letter_spacing": 5.0,
        "keyframes": [
            { "frame": f0, "ty": 8.0, "opacity": 0.0 },
            { "frame": f_in, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
            { "frame": f_out, "ty": 0.0, "opacity": 1.0, "easing": "linear" },
            { "frame": f1, "ty": -5.0, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));
}

/// 复古电台干涩念白硬切卡片（第 12 幕）
fn push_spoken_card(
    tracks: &mut Vec<Value>,
    id: &str,
    act_start_f: usize,
    act_dur: usize,
    start_sec: f64,
    end_sec: f64,
    text: &str,
) {
    let f0 = sec_to_local(start_sec, act_start_f, act_dur);
    let f1 = sec_to_local(end_sec, act_start_f, act_dur).max(f0 + 10);
    tracks.push(json!({
        "track_id": id,
        "kind": "text", "z_index": 36,
        "in_frame": f0, "out_frame": f1,
        "text": text,
        "x": "50%", "y": 546,
        "font_size": 44, "font_path": FONT_CJK_BOLD,
        "color": [253, 220, 172, 248], "align": "center", "letter_spacing": 10.0,
        "keyframes": [
            { "frame": f0, "opacity": 0.0 },
            { "frame": (f0 + 3).min(f1), "opacity": 1.0, "easing": "linear" },
            { "frame": f1.saturating_sub(3).max(f0), "opacity": 1.0, "easing": "linear" },
            { "frame": f1, "opacity": 0.0, "easing": "linear" }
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

    // 1. 底层 24fps 全动态物理电影帧序列
    tracks.push(json!({
        "track_id": format!("{}_cinema_seq", spec.id),
        "kind": "bitmap_sequence", "z_index": 10,
        "in_frame": 0, "out_frame": dur,
        "frames_dir": frames_dir,
        "hold": 1, "loop_mode": "hold_last"
    }));

    // 2. 上下电影景深渐变压暗（确保衬线歌词清晰通透，且保留画面主体呼吸）
    tracks.push(json!({
        "track_id": format!("{}_scrim", spec.id),
        "kind": "gradient", "z_index": 18,
        "in_frame": 0, "out_frame": dur,
        "gradient_kind": "linear", "angle_deg": 90.0,
        "stops": [
            { "pos": 0.00, "color": [8, 4, 6, 108] },
            { "pos": 0.22, "color": [8, 4, 6, 0] },
            { "pos": 0.74, "color": [8, 4, 6, 0] },
            { "pos": 1.00, "color": [8, 4, 6, 152] }
        ]
    }));

    // 3. 情绪动态光源（148 BPM 拍频驱动：暖钨丝 / 血红暗房过载 / 幽灵冷银 / 破晓微光）
    let (light_x, light_y, light_rad, light_col, light_int, flicker_hz) = match act_num {
        1 | 2 => (310, 230, 390, [253, 186, 116, 66], 0.44, 2.46),
        3 | 4 | 9 | 13 => (640, 340, 580, [239, 54, 54, 96], 0.62, 4.93),
        5 | 10 => (640, 420, 460, [185, 44, 68, 58], 0.36, 2.46),
        6 => (820, 440, 240, [239, 72, 46, 50], 0.30, 0.85),
        7 => (940, 260, 430, [245, 178, 102, 70], 0.46, 1.23),
        8 => (880, 210, 500, [224, 234, 252, 76], 0.48, 2.46),
        11 => (640, 310, 440, [186, 212, 242, 46], 0.28, 0.75),
        12 => (480, 320, 380, [252, 182, 92, 68], 0.44, 4.93),
        _ => (900, 220, 560, [252, 218, 176, 82], 0.52, 0.55),
    };
    tracks.push(json!({
        "track_id": format!("{}_light", spec.id),
        "kind": "point_light", "z_index": 20, "blend_mode": "screen",
        "x": light_x, "y": light_y, "radius": light_rad,
        "color": light_col, "intensity": light_int,
        "flicker_hz": flicker_hz, "flicker_amp": 0.24
    }));

    // 4. 精准对齐 38 句 LRC 歌词与片头/片尾电影动态排版
    let s0 = spec.start_f;
    match act_num {
        1 => {
            tracks.push(json!({
                "track_id": "a01_kicker",
                "kind": "text", "z_index": 34, "in_frame": 92, "out_frame": 288,
                "text": "ALBUM I  //  MANIC OVERLOAD",
                "x": "50%", "y": 266, "font_size": 13, "font_path": FONT_INTER_MED,
                "color": [253, 186, 116, 215], "align": "center", "letter_spacing": 5.2,
                "keyframes": [
                    { "frame": 92, "opacity": 0.0 },
                    { "frame": 116, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 256, "opacity": 1.0, "easing": "linear" },
                    { "frame": 288, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            }));
            tracks.push(json!({
                "track_id": "a01_title_cn",
                "kind": "text", "z_index": 36, "in_frame": 102, "out_frame": 300,
                "text": "雨 声 太 吵",
                "x": "50%", "y": 304, "font_size": 84, "font_path": FONT_CJK_BOLD,
                "color": [248, 244, 238, 255], "align": "center", "letter_spacing": 18.0,
                "keyframes": [
                    { "frame": 102, "ty": 14.0, "opacity": 0.0 },
                    { "frame": 132, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 268, "ty": 0.0, "opacity": 1.0, "easing": "linear" },
                    { "frame": 300, "ty": -10.0, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            }));
            tracks.push(json!({
                "track_id": "a01_title_en",
                "kind": "text", "z_index": 35, "in_frame": 120, "out_frame": 292,
                "text": "THE RAIN IS TOO LOUD",
                "x": "50%", "y": 412, "font_size": 15, "font_path": FONT_INTER_MED,
                "color": [239, 68, 68, 238], "align": "center", "letter_spacing": 7.5,
                "keyframes": [
                    { "frame": 120, "opacity": 0.0 },
                    { "frame": 144, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 262, "opacity": 1.0, "easing": "linear" },
                    { "frame": 292, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            }));
        }
        2 => {
            push_call_response(&mut tracks, "v1_1", s0, dur, 14.88, 18.55, "冬天的风不再咆哮", "冰雪消融了", false);
            push_call_response(&mut tracks, "v1_2", s0, dur, 18.60, 22.26, "窗外枯枝静静吐芽", "春天它来了", true);
            push_call_response(&mut tracks, "v1_3", s0, dur, 22.32, 25.98, "雨点敲着玻璃窗", "像首催眠曲", false);
            push_call_response(&mut tracks, "v1_4", s0, dur, 26.04, 29.70, "香烟的烟雾弥漫", "思绪也模糊", true);
            push_call_response(&mut tracks, "v1_5", s0, dur, 29.76, 33.42, "冬天的风不再咆哮", "冰雪消融了", false);
            push_call_response(&mut tracks, "v1_6", s0, dur, 33.48, 37.14, "窗外枯枝静静吐芽", "春天它来了", true);
            push_call_response(&mut tracks, "v1_7", s0, dur, 37.20, 40.86, "雨点敲着玻璃窗", "像首催眠曲", false);
            push_call_response(&mut tracks, "v1_8", s0, dur, 40.93, 44.95, "香烟的烟雾弥漫", "思绪也模糊", true);
        }
        4 => {
            push_manic_lyric(&mut tracks, "c1_1", s0, dur, 64.00, 67.20, "趴在窗台", "看着雨水汇成河", 0);
            push_manic_lyric(&mut tracks, "c1_2", s0, dur, 67.25, 71.30, "城市被冲刷", "像洗去一切的错", 1);
            push_manic_lyric(&mut tracks, "c1_3", s0, dur, 71.37, 75.02, "指尖的烟灰", "随风飘落", 2);
            push_manic_lyric(&mut tracks, "c1_4", s0, dur, 75.09, 78.45, "思绪也飘远", "没有了归宿", 0);
        }
        7 => {
            let col = [242, 236, 224, 240];
            push_poetic_lyric(&mut tracks, "v2_1", s0, dur, 93.30, 96.95, "曾经的梦想，像落叶般枯黄", json!(92), 548, "left", 34, col);
            push_poetic_lyric(&mut tracks, "v2_2", s0, dur, 97.02, 100.68, "曾经的爱人，消失在人海茫茫", json!(1188), 548, "right", 34, col);
            push_poetic_lyric(&mut tracks, "v2_3", s0, dur, 100.74, 104.40, "只剩下寂寞，陪我到天亮", json!(92), 548, "left", 34, col);
            push_poetic_lyric(&mut tracks, "v2_4", s0, dur, 104.46, 108.12, "还有这香烟，燃烧着迷惘", json!(1188), 548, "right", 34, [253, 186, 116, 242]);
            push_poetic_lyric(&mut tracks, "v2_5", s0, dur, 108.18, 111.84, "曾经的梦想，像落叶般枯黄", json!(92), 548, "left", 34, col);
            push_poetic_lyric(&mut tracks, "v2_6", s0, dur, 111.90, 115.56, "曾经的爱人，消失在人海茫茫", json!(1188), 548, "right", 34, col);
            push_poetic_lyric(&mut tracks, "v2_7", s0, dur, 115.62, 118.95, "只剩下寂寞，陪我到天亮", json!("50%"), 548, "center", 36, col);
        }
        8 => {
            let silver = [244, 246, 252, 248];
            let amber = [253, 210, 152, 245];
            push_poetic_lyric(&mut tracks, "b1_1", s0, dur, 123.00, 126.25, "冬天过去了，春天它来了", json!(96), 156, "left", 38, silver);
            push_poetic_lyric(&mut tracks, "b1_2", s0, dur, 126.30, 130.22, "窗台还没干，风把云吹散", json!(1184), 548, "right", 38, amber);
            push_poetic_lyric(&mut tracks, "b1_3", s0, dur, 130.30, 133.35, "冬天过去了，春天它来了", json!(96), 156, "left", 38, silver);
            push_poetic_lyric(&mut tracks, "b1_4", s0, dur, 133.40, 136.95, "窗台还没干，风把云吹散", json!("50%"), 548, "center", 40, amber);
        }
        11 => {
            // 幽灵副歌：极弱耳语清唱，雾银脆弱排版（与第 13 幕狂躁爆发形成极致情绪反差）
            push_ghost_lyric(&mut tracks, "g_0", s0, dur, 178.60, 183.25, "思绪也飘远，没有了归宿", 352);
            push_ghost_lyric(&mut tracks, "g_1", s0, dur, 183.37, 187.02, "趴在窗台，看着雨水汇成河", 536);
            push_ghost_lyric(&mut tracks, "g_2", s0, dur, 187.09, 190.82, "城市被冲刷，像洗去一切的错", 168);
            push_ghost_lyric(&mut tracks, "g_3", s0, dur, 190.90, 193.92, "指尖的烟灰，随风飘落", 536);
            push_ghost_lyric(&mut tracks, "g_4", s0, dur, 194.00, 196.95, "思绪也飘远，没有了归宿", 352);
        }
        12 => {
            push_spoken_card(&mut tracks, "sp_1", s0, dur, 197.40, 199.00, "冬天过去了");
            push_spoken_card(&mut tracks, "sp_2", s0, dur, 199.05, 200.65, "春天它来了");
            push_spoken_card(&mut tracks, "sp_3", s0, dur, 200.70, 202.30, "窗台还没干");
            push_spoken_card(&mut tracks, "sp_4", s0, dur, 202.35, 204.10, "风把云吹散");
        }
        13 => {
            push_manic_lyric(&mut tracks, "c3_1", s0, dur, 211.37, 216.00, "趴在窗台", "看着雨水汇成河", 0);
            push_manic_lyric(&mut tracks, "c3_2", s0, dur, 216.09, 219.72, "城市被冲刷", "像洗去一切的错", 1);
            push_manic_lyric(&mut tracks, "c3_3", s0, dur, 219.81, 223.45, "指尖的烟灰", "随风飘落", 2);
            push_manic_lyric(&mut tracks, "c3_4", s0, dur, 223.53, 228.80, "思绪也飘远", "没有了归宿", 0);
        }
        14 => {
            let dawn_w = [248, 246, 242, 245];
            let dawn_g = [253, 224, 182, 240];
            push_poetic_lyric(&mut tracks, "o_1", s0, dur, 241.13, 244.38, "冬天过去了，春天它来了", json!(96), 156, "left", 36, dawn_w);
            push_poetic_lyric(&mut tracks, "o_2", s0, dur, 244.43, 248.35, "窗台还没干，风把云吹散", json!(1184), 548, "right", 36, dawn_g);
            push_poetic_lyric(&mut tracks, "o_3", s0, dur, 248.43, 251.42, "冬天过去了，春天它来了", json!(96), 156, "left", 36, dawn_w);
            push_poetic_lyric(&mut tracks, "o_4", s0, dur, 251.50, 254.22, "窗台还没干，风把云吹散", json!(1184), 548, "right", 36, dawn_g);
            push_poetic_lyric(&mut tracks, "o_5", s0, dur, 254.30, 257.95, "冬天过去了，春天它来了", json!("50%"), 160, "center", 38, dawn_w);
            push_poetic_lyric(&mut tracks, "o_6", s0, dur, 258.02, 261.60, "窗台还没干，风把云吹散", json!("50%"), 546, "center", 38, dawn_g);

            let fe0 = sec_to_local(261.3, s0, dur);
            let fe1 = sec_to_local(263.8, s0, dur);
            tracks.push(json!({
                "track_id": "o_end_title",
                "kind": "text", "z_index": 36, "in_frame": fe0, "out_frame": fe1,
                "text": "雨 声 太 吵  ·  THE RAIN IS TOO LOUD",
                "x": "50%", "y": 352, "font_size": 16, "font_path": FONT_CJK_REG,
                "color": [238, 232, 224, 220], "align": "center", "letter_spacing": 7.5,
                "keyframes": [
                    { "frame": fe0, "opacity": 0.0 },
                    { "frame": (fe0 + 16).min(fe1), "opacity": 0.92, "easing": "apple_ease" },
                    { "frame": fe1, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            }));
        }
        _ => {}
    }

    // 5. 每幕定制电影后处理（2.35:1 宽银幕遮幅 + 情绪暗角）
    let (contrast, warmth, vignette) = match act_num {
        3 | 4 | 9 | 13 => (1.07, 0.04, 0.36),
        6 => (1.08, -0.04, 0.56),
        11 => (1.02, -0.05, 0.34),
        12 => (1.08, 0.02, 0.44),
        14 => (1.03, 0.04, 0.16),
        _ => (1.04, 0.0, 0.26),
    };

    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": doc_id,
        "width": W, "height": H, "fps": FPS, "total_frames": dur,
        "background_rgba": [8, 4, 6, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": contrast,
            "warmth": warmth,
            "vignette_strength": vignette,
            "vignette_softness": 0.78,
            "letterbox_ratio": 0.08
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
            "-crf", "22",
            "-maxrate", "1900k",
            "-bufsize", "3800k",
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
            .unwrap_or_else(|| PathBuf::from("/tmp/mv_v3/acts"));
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
    let fdir = frames_dir.unwrap_or_else(|| format!("/tmp/mv_v3/frames/act_{num:02}"));
    let omp4 = out_mp4.unwrap_or_else(|| format!("/tmp/mv_v3/acts/act_{num:02}.mp4"));
    render_single_act(num, &fdir, &omp4);
}
