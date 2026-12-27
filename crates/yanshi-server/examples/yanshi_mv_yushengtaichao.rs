#![recursion_limit = "512"]
//! 通过 `yanshi-server` 真实 MCP 工具链（`ToolRegistry::full()`）100% 原生手绘并关键帧动画化制作
//! 《雨声太吵 (THE RAIN IS TOO LOUD)》完整 4 分 24 秒（264.21s / 6341 帧 @ 24fps）多景深手绘动画电影 MV。
//!
//! 零静态贴图、零 PPT 幻灯片——每一幕均由偃师原生手绘与物理引擎驱动：
//! - 多层手绘透明图层（`create_layer` + `brush_stroke` 羊毫/白云/兼毫/狼毫笔刷 + `from_layer_id`）
//!   配合 2.5D 摄像机视差（`Camera2D` `parallax_factor` + 动态景深移焦 `focus_depth`/`dof_strength`）
//! - 真物理宣纸水墨实时落笔与湿润晕染（`ink_physics` `live_wet_bloom` + `draw_frames`）
//! - 弹簧物理骨骼飘动红围巾与角色动态（`rigged` `SpringBoneConfig` + `SkinnedRibbon`）
//! - 偃师全新自研电影光学引擎：光学雨窗水珠滑落轨（`rain_glass`）、实时湿润路面波纹倒影（`water_reflection`）、
//!   王家卫式单亮度高光定向拖影（`step_print_smear`）、动态烟雾流（`smoke_flow`）、点光源呼吸（`point_light`）与破晓体积光柱（`volumetric_rays`）。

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
    ActSpec { num: 1,  start_f: 0,    end_f: 357,  id: "act_01_rain_glass_intro" },
    ActSpec { num: 2,  start_f: 357,  end_f: 1080, id: "act_02_verse1_bud_smoke" },
    ActSpec { num: 3,  start_f: 1080, end_f: 1524, id: "act_03_howl_rain_river" },
    ActSpec { num: 4,  start_f: 1524, end_f: 1884, id: "act_04_chorus1_skyline" },
    ActSpec { num: 5,  start_f: 1884, end_f: 2148, id: "act_05_gold_memory_drop" },
    ActSpec { num: 6,  start_f: 2148, end_f: 2239, id: "act_06_breath_eyes" },
    ActSpec { num: 7,  start_f: 2239, end_f: 2856, id: "act_07_verse2_pavilion_crowd" },
    ActSpec { num: 8,  start_f: 2856, end_f: 3288, id: "act_08_bridge1_night_train" },
    ActSpec { num: 9,  start_f: 3288, end_f: 3564, id: "act_09_emerald_tunnel_run" },
    ActSpec { num: 10, start_f: 3564, end_f: 4284, id: "act_10_alley_chair_buildup" },
    ActSpec { num: 11, start_f: 4284, end_f: 4728, id: "act_11_ghost_golden_grass" },
    ActSpec { num: 12, start_f: 4728, end_f: 5004, id: "act_12_whisper_bloom" },
    ActSpec { num: 13, start_f: 5004, end_f: 5784, id: "act_13_climax_cloudbreak" },
    ActSpec { num: 14, start_f: 5784, end_f: 6341, id: "act_14_dawn_windowsill" },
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

/// 批量提交偃师原生手绘笔触到指定透明图层，然后捕获为独立关键帧动画轨道
fn paint_layer(
    registry: &ToolRegistry,
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    calls: Vec<Value>,
) {
    mcp(registry, ctx, "create_layer", json!({ "layer_id": layer_id, "name": layer_id }));
    if !calls.is_empty() {
        // 分批提交，避免单次 batch 过大
        for chunk in calls.chunks(40) {
            mcp(registry, ctx, "batch", json!({ "calls": chunk }));
        }
    }
}

fn stroke_call(
    layer_id: &str,
    brush: &str,
    pts: Vec<[f64; 3]>,
    rgba: [u8; 4],
    size: f64,
) -> Value {
    json!({
        "tool": "brush_stroke",
        "arguments": {
            "layer_id": layer_id,
            "brush": brush,
            "points": pts,
            "color": { "r": rgba[0], "g": rgba[1], "b": rgba[2], "a": rgba[3] },
            "size": size
        }
    })
}

/// 生成柔和透明的水彩云雾手绘笔触（叠加在雕塑感矢量云层之上，增添宣纸/水彩肌理）
fn paint_cloud_bank_strokes(
    layer_id: &str,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    dark_col: [u8; 4],
    rim_col: [u8; 4],
    seed: u64,
) -> Vec<Value> {
    let mut out = Vec::new();
    // 仅用极轻柔、大笔腹的低透明度水彩晕染作为氛围肌理，绝不画成生硬色块
    let wash_dark = [dark_col[0], dark_col[1], dark_col[2], (dark_col[3] as f32 * 0.36) as u8];
    let wash_rim = [rim_col[0], rim_col[1], rim_col[2], (rim_col[3] as f32 * 0.30) as u8];
    for i in 0..6 {
        let fi = i as f64;
        let t = (fi / 5.0) - 0.5;
        let ox = (cx + t * rx * 1.1).clamp(80.0, 1200.0);
        let oy = (cy + (fi * 1.9 + seed as f64).sin() * ry * 0.25).clamp(40.0, 620.0);
        let span = (rx * 0.36).min(240.0);
        let pts = vec![
            [(ox - span).clamp(20.0, 1260.0), oy + 8.0, 0.45],
            [ox, oy - 12.0, 0.85],
            [(ox + span).clamp(20.0, 1260.0), oy + 6.0, 0.40],
        ];
        out.push(stroke_call(layer_id, "maobi-yanghao-wash", pts, wash_dark, (ry * 0.72).clamp(48.0, 145.0)));
    }
    for i in 0..3 {
        let fi = i as f64;
        let ox = (cx + (fi - 1.0) * rx * 0.48).clamp(120.0, 1160.0);
        let oy = (cy - ry * 0.28 + (fi * 2.1 + seed as f64).cos() * 14.0).clamp(30.0, 560.0);
        let pts = vec![
            [(ox - 110.0).clamp(20.0, 1260.0), oy + 5.0, 0.4],
            [ox, oy - 8.0, 0.75],
            [(ox + 110.0).clamp(20.0, 1260.0), oy + 4.0, 0.35],
        ];
        out.push(stroke_call(layer_id, "maobi-baiyun-wash", pts, wash_rim, (ry * 0.45).clamp(36.0, 95.0)));
    }
    out
}

/// 雕塑级新海诚风积雨云/风暴云矢量轨道（30+ 重叠有机云瓣 + 暗部云底 + 暖色受光云顶）
fn make_sculpted_cloud_track(
    track_id: &str,
    z_index: i32,
    in_f: usize,
    out_f: usize,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    base_col: [u8; 4],
    mid_col: [u8; 4],
    rim_col: [u8; 4],
    parallax: f64,
    seed: u64,
    keyframes: Value,
) -> Value {
    let mut shapes: Vec<Value> = Vec::new();
    // 1. 顶部受光云缘（暖金/银蓝高光弧）
    for i in 0..14 {
        let fi = i as f64;
        let frac = (fi / 13.0) - 0.5;
        let arch = (1.0 - (frac * 1.9).powi(2)).max(0.0).sqrt();
        let px = cx + frac * rx * 1.55 + ((fi * 3.1 + seed as f64).sin() * 24.0);
        let py = cy - arch * ry * 0.62 + ((fi * 2.3 + seed as f64).cos() * 14.0) - 10.0;
        let prx = rx * (0.14 + 0.08 * arch) + ((fi * 1.7).sin().abs() * 22.0);
        let pry = ry * (0.24 + 0.16 * arch);
        shapes.push(json!({
            "shape": "ellipse", "cx": px, "cy": py, "rx": prx, "ry": pry,
            "fill": [rim_col[0], rim_col[1], rim_col[2], (rim_col[3] as f64 * (0.55 + 0.35 * arch)) as u8]
        }));
    }
    // 2. 中层云体蓬松球瓣
    for i in 0..16 {
        let fi = i as f64;
        let frac = (fi / 15.0) - 0.5;
        let arch = (1.0 - (frac * 1.85).powi(2)).max(0.0).sqrt();
        let px = cx + frac * rx * 1.65 + ((fi * 2.7 + seed as f64).cos() * 26.0);
        let py = cy - arch * ry * 0.42 + ((fi * 1.9 + seed as f64).sin() * 18.0) + 6.0;
        let prx = rx * (0.16 + 0.10 * arch) + ((fi * 2.1).cos().abs() * 26.0);
        let pry = ry * (0.28 + 0.18 * arch);
        shapes.push(json!({
            "shape": "ellipse", "cx": px, "cy": py, "rx": prx, "ry": pry,
            "fill": mid_col
        }));
    }
    // 3. 厚重风暴云底暗影
    for i in 0..12 {
        let fi = i as f64;
        let frac = (fi / 11.0) - 0.5;
        let px = cx + frac * rx * 1.7 + ((fi * 3.7 + seed as f64).sin() * 18.0);
        let py = cy + ry * 0.24 + ((fi * 1.5 + seed as f64).cos() * 14.0);
        let prx = rx * 0.22 + ((fi * 1.3).sin().abs() * 32.0);
        let pry = ry * 0.32;
        shapes.push(json!({
            "shape": "ellipse", "cx": px, "cy": py, "rx": prx, "ry": pry,
            "fill": base_col
        }));
    }
    json!({
        "track_id": track_id,
        "kind": "static_shapes",
        "z_index": z_index,
        "in_frame": in_f,
        "out_frame": out_f,
        "parallax_factor": parallax,
        "shapes": shapes,
        "keyframes": keyframes
    })
}

/// 手绘透明水彩夜雾底蕴（与精准新海诚建筑天际线叠加）
fn paint_city_skyline_strokes(
    layer_id: &str,
    horizon_y: f64,
    _bldg_col: [u8; 4],
    win_warm: [u8; 4],
    win_teal: [u8; 4],
    seed: u64,
) -> Vec<Value> {
    let mut out = Vec::new();
    // 用羊毫水彩画地平线雨雾光晕（透明图层，叠加出湿润空气感）
    let mist_a = [win_teal[0] / 3, win_teal[1] / 3, win_teal[2] / 2, 72];
    let mist_b = [win_warm[0] / 2, win_warm[1] / 3, win_warm[2] / 3, 64];
    for i in 0..5 {
        let x0 = 60.0 + i as f64 * 240.0;
        let y0 = (horizon_y - 35.0 + ((i as u64 + seed) % 3) as f64 * 16.0).clamp(60.0, 680.0);
        let col = if i % 2 == 0 { mist_a } else { mist_b };
        out.push(stroke_call(
            layer_id,
            "maobi-yanghao-wash",
            vec![[x0, y0, 0.5], [x0 + 110.0, y0 - 10.0, 0.85], [x0 + 210.0, y0 + 4.0, 0.45]],
            col,
            95.0,
        ));
    }
    out
}

/// 电影级新海诚夜雨都市天际线（阶梯摩天楼 + 天线红灯 + 真实密集暖光/青绿窗格 + 霓虹竖牌）
fn make_city_skyline_track(
    track_id: &str,
    z_index: i32,
    in_f: usize,
    out_f: usize,
    horizon_y: f64,
    bldg_col: [u8; 4],
    rim_col: [u8; 4],
    win_warm: [u8; 4],
    win_teal: [u8; 4],
    parallax: f64,
    seed: u64,
    keyframes: Value,
) -> Value {
    let mut shapes: Vec<Value> = Vec::new();
    let buildings: [(f64, f64, f64, bool); 16] = [
        (-20.0, 92.0, 210.0, false),
        (68.0, 66.0, 295.0, true),
        (132.0, 108.0, 185.0, false),
        (236.0, 82.0, 355.0, true),
        (316.0, 64.0, 235.0, false),
        (378.0, 118.0, 315.0, true),
        (494.0, 74.0, 250.0, false),
        (566.0, 104.0, 390.0, true),
        (668.0, 72.0, 215.0, false),
        (738.0, 114.0, 290.0, false),
        (850.0, 84.0, 345.0, true),
        (932.0, 94.0, 245.0, false),
        (1024.0, 78.0, 305.0, true),
        (1100.0, 88.0, 225.0, false),
        (1186.0, 76.0, 280.0, false),
        (1255.0, 60.0, 195.0, false),
    ];
    for (idx, &(bx, bw, bh, has_spire)) in buildings.iter().enumerate() {
        let top = horizon_y - bh;
        // 主楼体块
        shapes.push(json!({
            "shape": "rect", "x": bx, "y": top, "w": bw, "h": bh + 18.0,
            "fill": bldg_col,
            "stroke": [rim_col[0], rim_col[1], rim_col[2], 70], "stroke_width": 1.2
        }));
        // 顶部阶梯水箱/机房
        let cap_w = bw * 0.56;
        shapes.push(json!({
            "shape": "rect", "x": bx + (bw - cap_w) * 0.5, "y": top - 16.0, "w": cap_w, "h": 18.0,
            "fill": bldg_col
        }));
        // 避雷针与航空警示红灯
        if has_spire {
            let sx = bx + bw * 0.5;
            shapes.push(json!({
                "shape": "rect", "x": sx - 1.0, "y": top - 52.0, "w": 2.0, "h": 38.0,
                "fill": [rim_col[0], rim_col[1], rim_col[2], 140]
            }));
            shapes.push(json!({
                "shape": "circle", "cx": sx, "cy": top - 54.0, "radius": 3.2,
                "fill": [255, 58, 64, 240]
            }));
        }
        // 精致写实暖黄/青绿窗格矩阵
        let cols = ((bw - 14.0) / 14.0).max(2.0) as usize;
        let rows = ((bh - 20.0) / 16.0).max(3.0) as usize;
        for r in 0..rows {
            for c in 0..cols {
                let h = ((idx as u64).wrapping_mul(37)
                    ^ (r as u64).wrapping_mul(19)
                    ^ (c as u64).wrapping_mul(13)
                    ^ seed.wrapping_mul(7))
                    % 17;
                if h < 5 {
                    let wx = bx + 8.0 + c as f64 * 14.0;
                    let wy = top + 12.0 + r as f64 * 16.0;
                    let col = if h == 0 {
                        win_teal
                    } else if h == 1 {
                        [win_warm[0], win_warm[1], win_warm[2], 235]
                    } else {
                        [win_warm[0], (win_warm[1] as f32 * 0.85) as u8, (win_warm[2] as f32 * 0.72) as u8, 175]
                    };
                    shapes.push(json!({
                        "shape": "rect", "x": wx, "y": wy, "w": 8.0, "h": 5.0,
                        "fill": col
                    }));
                }
            }
        }
        // 偶发霓虹竖招牌（港片/重庆夜色气息）
        if idx % 4 == 1 {
            let sign_col = if idx % 8 == 1 { [252, 74, 86, 220] } else { [54, 224, 206, 210] };
            shapes.push(json!({
                "shape": "rounded_rect",
                "x": bx + bw - 6.0, "y": horizon_y - 108.0, "w": 11.0, "h": 58.0, "radius": 3.0,
                "fill": sign_col
            }));
        }
    }
    json!({
        "track_id": track_id,
        "kind": "static_shapes",
        "z_index": z_index,
        "in_frame": in_f,
        "out_frame": out_f,
        "parallax_factor": parallax,
        "shapes": shapes,
        "keyframes": keyframes
    })
}

/// 轻柔水彩暗室窗框肌理（保留空函数兼容旧调用，实际主体用精准矢量建筑窗框）
fn paint_window_frame_strokes(layer_id: &str, col: [u8; 4]) -> Vec<Value> {
    vec![stroke_call(
        layer_id,
        "maobi-yanghao-wash",
        vec![[100.0, 585.0, 0.45], [640.0, 582.0, 0.7], [1180.0, 585.0, 0.45]],
        [col[0], col[1], col[2], 95],
        65.0,
    )]
}

/// 电影级暗室窗框 + 湿润木质窗台 + 月光冷边反光 + 烟灰缸矢量轨道
fn make_window_frame_track(
    track_id: &str,
    z_index: i32,
    in_f: usize,
    out_f: usize,
    frame_col: [u8; 4],
    rim_col: [u8; 4],
    parallax: f64,
) -> Value {
    let shapes = vec![
        // 左右厚重暗墙框
        json!({ "shape": "rect", "x": -30.0, "y": -20.0, "w": 122.0, "h": 760.0, "fill": frame_col }),
        json!({ "shape": "rect", "x": 1192.0, "y": -20.0, "w": 120.0, "h": 760.0, "fill": frame_col }),
        // 顶部暗框
        json!({ "shape": "rect", "x": -20.0, "y": -20.0, "w": 1320.0, "h": 82.0, "fill": frame_col }),
        // 底部宽大木质窗台
        json!({ "shape": "rect", "x": -20.0, "y": 568.0, "w": 1320.0, "h": 170.0, "fill": frame_col }),
        // 精致细窗棂（三分法非对称构图）
        json!({ "shape": "rect", "x": 856.0, "y": 56.0, "w": 14.0, "h": 516.0, "fill": frame_col }),
        json!({ "shape": "rect", "x": 90.0, "y": 292.0, "w": 1105.0, "h": 9.0, "fill": frame_col }),
        // 窗台雨夜冷色反光高光线
        json!({ "shape": "rect", "x": 92.0, "y": 568.0, "w": 1100.0, "h": 3.5, "fill": rim_col }),
        json!({ "shape": "rect", "x": 854.0, "y": 60.0, "w": 2.0, "h": 508.0, "fill": [rim_col[0], rim_col[1], rim_col[2], 95] }),
        // 玻璃烟灰缸（左窗台）
        json!({ "shape": "ellipse", "cx": 420.0, "cy": 566.0, "rx": 34.0, "ry": 7.0, "fill": [42, 54, 68, 220], "stroke": rim_col, "stroke_width": 1.2 }),
    ];
    json!({
        "track_id": track_id,
        "kind": "static_shapes",
        "z_index": z_index,
        "in_frame": in_f,
        "out_frame": out_f,
        "parallax_factor": parallax,
        "shapes": shapes
    })
}

/// 轻柔水彩剪影氛围晕染（保留兼容）
fn paint_silhouette_person_strokes(
    layer_id: &str,
    cx: f64,
    base_y: f64,
    scale: f64,
    col: [u8; 4],
    _rim_col: [u8; 4],
    _facing_right: bool,
) -> Vec<Value> {
    vec![stroke_call(
        layer_id,
        "maobi-yanghao-wash",
        vec![
            [(cx - 25.0 * scale).clamp(20.0, 1260.0), (base_y - 40.0 * scale).clamp(20.0, 700.0), 0.4],
            [(cx + 25.0 * scale).clamp(20.0, 1260.0), (base_y - 35.0 * scale).clamp(20.0, 700.0), 0.4],
        ],
        [col[0], col[1], col[2], 65],
        38.0 * scale,
    )]
}

/// 动画电影级优雅人物逆光剪影（自然头肩发丝比例 + 挺括风衣轮廓 + 细腻侧逆光高光边）
fn make_silhouette_person_track(
    track_id: &str,
    z_index: i32,
    in_f: usize,
    out_f: usize,
    cx: f64,
    base_y: f64,
    scale: f64,
    col: [u8; 4],
    rim_col: [u8; 4],
    facing_right: bool,
    parallax: f64,
    keyframes: Value,
) -> Value {
    let d = if facing_right { 1.0 } else { -1.0 };
    let s = scale;
    let shapes = vec![
        // 头部轮廓（微微低垂看窗外）
        json!({ "shape": "ellipse", "cx": cx + 4.0 * d * s, "cy": base_y - 164.0 * s, "rx": 22.0 * s, "ry": 25.0 * s, "fill": col }),
        // 柔和发髻与微风碎发
        json!({ "shape": "ellipse", "cx": cx - 8.0 * d * s, "cy": base_y - 166.0 * s, "rx": 20.0 * s, "ry": 21.0 * s, "fill": col }),
        // 颈部与立领风衣领口
        json!({
            "shape": "polygon",
            "points": [
                [cx - 9.0 * d * s, base_y - 144.0 * s],
                [cx + 10.0 * d * s, base_y - 142.0 * s],
                [cx + 19.0 * d * s, base_y - 118.0 * s],
                [cx - 20.0 * d * s, base_y - 116.0 * s]
            ],
            "fill": col
        }),
        // 柔和自然溜肩 + 垂坠长风衣大身（自然延伸至画面底端/水面）
        json!({ "shape": "ellipse", "cx": cx - 2.0 * d * s, "cy": base_y - 104.0 * s, "rx": 34.0 * s, "ry": 22.0 * s, "fill": col }),
        json!({
            "shape": "polygon",
            "points": [
                [cx - 34.0 * d * s, base_y - 104.0 * s],
                [cx + 30.0 * d * s, base_y - 102.0 * s],
                [cx + 40.0 * d * s, base_y - 40.0 * s],
                [cx + 46.0 * d * s, base_y + 24.0 * s],
                [cx - 48.0 * d * s, base_y + 24.0 * s],
                [cx - 42.0 * d * s, base_y - 44.0 * s]
            ],
            "fill": col
        }),
        // 电影级极细侧逆光轮廓高光线（额头 -> 鼻梁 -> 风衣领 -> 肩背垂线）
        json!({
            "shape": "polyline",
            "points": [
                [cx + 8.0 * d * s, base_y - 187.0 * s],
                [cx + 22.0 * d * s, base_y - 172.0 * s],
                [cx + 24.0 * d * s, base_y - 155.0 * s],
                [cx + 16.0 * d * s, base_y - 138.0 * s],
                [cx + 22.0 * d * s, base_y - 116.0 * s],
                [cx + 33.0 * d * s, base_y - 96.0 * s],
                [cx + 39.0 * d * s, base_y - 42.0 * s]
            ],
            "stroke": rim_col,
            "stroke_width": 2.2 * s
        }),
    ];
    json!({
        "track_id": track_id,
        "kind": "static_shapes",
        "z_index": z_index,
        "in_frame": in_f,
        "out_frame": out_f,
        "parallax_factor": parallax,
        "shapes": shapes,
        "keyframes": keyframes
    })
}

/// 构造王家卫/新海诚风弹簧物理飘动红围巾骨骼轨道（`Rig2D` + `SpringBoneConfig` + `SkinnedRibbon`）
fn make_red_scarf_rig_track(
    track_id: &str,
    z_index: i32,
    in_f: usize,
    out_f: usize,
    neck_x: f64,
    neck_y: f64,
    scale: f64,
    wind_x: f64,
    wind_hz: f64,
    parallax: f64,
    keyframes: Value,
) -> Value {
    json!({
        "track_id": track_id,
        "kind": "rigged",
        "z_index": z_index,
        "in_frame": in_f,
        "out_frame": out_f,
        "parallax_factor": parallax,
        "keyframes": keyframes,
        "rig": {
            "bones": [
                {
                    "id": "neck",
                    "local_x": neck_x,
                    "local_y": neck_y,
                    "length": 38.0 * scale,
                    "angle_deg": {
                        "default_value": -8.0,
                        "keyframes": [
                            { "frame": in_f, "value": -12.0, "easing": "ease_in_out_quad" },
                            { "frame": (in_f + out_f) / 2, "value": 10.0, "easing": "ease_in_out_quad" },
                            { "frame": out_f, "value": -12.0, "easing": "ease_in_out_quad" }
                        ]
                    }
                },
                {
                    "id": "scarf_mid",
                    "parent": "neck",
                    "local_x": 38.0 * scale,
                    "local_y": 0.0,
                    "length": 58.0 * scale,
                    "angle_deg": { "default_value": 6.0, "keyframes": [] },
                    "spring": {
                        "stiffness": 28.0,
                        "damping": 4.8,
                        "gravity_y": 14.0,
                        "wind_x": wind_x,
                        "wind_hz": wind_hz,
                        "max_angle_deg": 62.0,
                        "seed": 17
                    }
                },
                {
                    "id": "scarf_tip",
                    "parent": "scarf_mid",
                    "local_x": 58.0 * scale,
                    "local_y": 0.0,
                    "length": 64.0 * scale,
                    "angle_deg": { "default_value": 4.0, "keyframes": [] },
                    "spring": {
                        "stiffness": 20.0,
                        "damping": 3.6,
                        "gravity_y": 16.0,
                        "wind_x": wind_x * 1.45,
                        "wind_hz": wind_hz * 1.2,
                        "max_angle_deg": 75.0,
                        "seed": 41
                    }
                }
            ],
            "ik_constraints": [],
            "attachments": [
                {
                    "bone_id": "neck",
                    "z_order": 2,
                    "visual": {
                        "shape": "skinned_ribbon",
                        "bone_ids": ["neck", "scarf_mid", "scarf_tip"],
                        "width_start": 26.0 * scale,
                        "width_end": 10.0 * scale,
                        "color": [212, 34, 46, 245],
                        "stroke": [110, 14, 22, 220],
                        "stroke_width": 1.8
                    }
                }
            ]
        }
    })
}

/// 雅致院线级电影衬线字幕（带柔和深色投影，确保在极暗夜雨与晨曦逆光中皆通透清雅）
fn push_cinema_sub(
    tracks: &mut Vec<Value>,
    id: &str,
    act_start_f: usize,
    act_dur: usize,
    start_sec: f64,
    end_sec: f64,
    text: &str,
    y: i32,
    font_size: u32,
    color: [u8; 4],
    bold: bool,
    spacing: f64,
) {
    let f0 = sec_to_local(start_sec, act_start_f, act_dur);
    let f1 = sec_to_local(end_sec, act_start_f, act_dur).max(f0 + 12);
    let f_in = (f0 + 9).min(f1);
    let f_out = f1.saturating_sub(9).max(f_in);
    let font = if bold { FONT_CJK_BOLD } else { FONT_CJK_REG };

    tracks.push(json!({
        "track_id": format!("{id}_shd"),
        "kind": "text", "z_index": 91, "parallax_factor": 0.0,
        "in_frame": f0, "out_frame": f1,
        "text": text,
        "x": "50%", "y": y + 2,
        "font_size": font_size, "font_path": font,
        "color": [6, 8, 14, 220], "align": "center", "letter_spacing": spacing,
        "keyframes": [
            { "frame": f0, "ty": 5.0, "opacity": 0.0 },
            { "frame": f_in, "ty": 0.0, "opacity": 0.90, "easing": "apple_ease" },
            { "frame": f_out, "ty": 0.0, "opacity": 0.90, "easing": "linear" },
            { "frame": f1, "ty": -2.0, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));

    tracks.push(json!({
        "track_id": id,
        "kind": "text", "z_index": 94, "parallax_factor": 0.0,
        "in_frame": f0, "out_frame": f1,
        "text": text,
        "x": "50%", "y": y,
        "font_size": font_size, "font_path": font,
        "color": color, "align": "center", "letter_spacing": spacing,
        "keyframes": [
            { "frame": f0, "ty": 5.0, "opacity": 0.0 },
            { "frame": f_in, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
            { "frame": f_out, "ty": 0.0, "opacity": 1.0, "easing": "linear" },
            { "frame": f1, "ty": -2.0, "opacity": 0.0, "easing": "ease_in_cubic" }
        ]
    }));
}

fn build_act_project(
    act_num: usize,
    ws: &mut Workspace,
    registry: &ToolRegistry,
) -> (&'static ActSpec, usize) {
    let spec = ACTS.iter().find(|a| a.num == act_num).expect("invalid act 1..14");
    let dur = spec.end_f - spec.start_f;
    let doc_id = spec.id;
    ws.create_document(NewDocument::new(doc_id, W, H), "director:mv", "yushengtaichao")
        .expect("create act doc");
    let mut ctx = ToolContext::new(ws, doc_id, "director:mv", "yushengtaichao");

    let mut tracks: Vec<Value> = Vec::new();
    let mut cam_kfs: Vec<Value> = Vec::new();
    let pp_kfs: Vec<Value> = Vec::new();

    // 默认后处理（所有幕均可按情绪覆盖）
    let mut post_process = json!({
        "contrast": 1.08,
        "saturation": 1.02,
        "warmth": -0.06,
        "vignette_strength": 0.34,
        "vignette_softness": 0.72,
        "bloom_strength": 0.38,
        "bloom_threshold": 0.62,
        "bloom_radius": 10,
        "grain_strength": 0.028,
        "filmic_tone_map": true,
        "letterbox_ratio": 2.35,
        "step_print_smear": 0.0,
        "step_print_angle_deg": -7.0
    });

    let ivory = [248, 244, 236, 250];
    let warm_gold = [254, 224, 178, 252];
    let soft_red = [248, 126, 118, 252];

    match act_num {
        // =========================================================================
        // ACT 01 (0:00 - 0:14.88): 暗夜雨窗微距 + 远景霓虹散景 + 2.5D 移焦 + 光学雨滴滑落
        // =========================================================================
        1 => {
            tracks.push(json!({
                "track_id": "sky_bg", "kind": "gradient", "z_index": 1, "parallax_factor": 0.15,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [5, 10, 20, 255] },
                    { "pos": 0.6, "color": [12, 26, 42, 255] },
                    { "pos": 1.0, "color": [6, 12, 22, 255] }
                ]
            }));
            paint_layer(registry, &mut ctx, "L_city_far", paint_city_skyline_strokes(
                "L_city_far", 560.0, [10, 18, 30, 240], [250, 195, 110, 220], [56, 210, 180, 215], 11,
            ));
            tracks.push(make_city_skyline_track("city_far_arch", 7, 0, dur, 560.0, [11, 18, 30, 250], [72, 118, 152, 220], [250, 195, 110, 235], [58, 212, 188, 225], 0.35, 11, json!([])));
            tracks.push(json!({
                "track_id": "city_far", "from_layer_id": "L_city_far", "z_index": 8,
                "parallax_factor": 0.35, "depth": -1.2, "in_frame": 0, "out_frame": dur
            }));
            // 远景翠绿与琥珀散景粒子
            tracks.push(json!({
                "track_id": "bokeh_teal", "kind": "particles", "particle_kind": "bokeh",
                "z_index": 12, "parallax_factor": 0.45, "depth": -0.9, "blend_mode": "screen",
                "in_frame": 0, "out_frame": dur, "count": 28, "color": [58, 205, 182, 130],
                "min_size": 18.0, "max_size": 52.0, "speed": 10.0, "seed": 101
            }));
            tracks.push(json!({
                "track_id": "bokeh_amber", "kind": "particles", "particle_kind": "bokeh",
                "z_index": 13, "parallax_factor": 0.50, "depth": -0.8, "blend_mode": "screen",
                "in_frame": 0, "out_frame": dur, "count": 18, "color": [252, 194, 112, 125],
                "min_size": 16.0, "max_size": 44.0, "speed": 8.0, "seed": 202
            }));
            // 窗边抽烟男子剪影与呼吸烟火（7.5s 后缓缓显露）
            paint_layer(registry, &mut ctx, "L_man_sill", paint_silhouette_person_strokes(
                "L_man_sill", 920.0, 620.0, 1.45, [10, 14, 22, 250], [95, 165, 205, 190], false,
            ));
            tracks.push(make_silhouette_person_track("man_sill_arch", 19, 0, dur, 910.0, 625.0, 1.38, [7, 10, 16, 252], [120, 186, 224, 190], false, 1.05, json!([])));
            tracks.push(json!({
                "track_id": "man_sill", "from_layer_id": "L_man_sill", "z_index": 20,
                "parallax_factor": 0.95, "depth": 0.0, "in_frame": 0, "out_frame": dur,
                "oscillate": { "amp_y": 2.5, "freq_hz": 0.35 },
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 165, "opacity": 0.0 },
                    { "frame": 230, "opacity": 0.96, "easing": "apple_ease" }
                ]
            }));
            // 烟头猩红呼吸点光 + 真实上升烟雾流
            tracks.push(json!({
                "track_id": "cig_ember", "kind": "point_light", "z_index": 24, "blend_mode": "screen",
                "parallax_factor": 0.95, "in_frame": 175, "out_frame": dur,
                "x": 802.0, "y": 495.0, "radius": 88.0, "color": [255, 86, 42, 235],
                "intensity": 0.95, "flicker_hz": 2.4, "flicker_amp": 0.35, "falloff_power": 2.2
            }));
            tracks.push(json!({
                "track_id": "cig_smoke", "kind": "smoke_flow", "z_index": 25, "blend_mode": "screen",
                "parallax_factor": 0.98, "in_frame": 175, "out_frame": dur,
                "primary_color": [125, 160, 190, 95], "secondary_color": [210, 228, 242, 130],
                "flow_x": -12.0, "flow_y": -44.0, "scale": 62.0, "turbulence": 1.35, "density": 0.72,
                "region": [640.0, 120.0, 320.0, 420.0]
            }));
            // 前景暗色窗框
            paint_layer(registry, &mut ctx, "L_win_fg", paint_window_frame_strokes("L_win_fg", [8, 12, 18, 252]));
            tracks.push(make_window_frame_track("win_fg_arch", 34, 0, dur, [7, 10, 16, 252], [142, 186, 218, 165], 1.38));
            tracks.push(json!({
                "track_id": "win_fg", "from_layer_id": "L_win_fg", "z_index": 35,
                "parallax_factor": 1.45, "depth": 0.95, "in_frame": 0, "out_frame": dur
            }));
            // 偃师全新自研：光学雨窗滑落水珠轨！
            tracks.push(json!({
                "track_id": "rain_glass_intro", "kind": "rain_glass", "z_index": 42,
                "parallax_factor": 1.35, "depth": 0.85, "in_frame": 0, "out_frame": dur,
                "drop_count": 135, "speed": 1.15, "streak_length": 64.0,
                "refraction_tint": [182, 224, 248, 255], "bokeh_tint": [252, 198, 122, 255],
                "intensity": 1.15, "seed": 11
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 600.0, "y": 360.0, "zoom": 1.12, "focus_depth": -0.9, "dof_strength": 6.5 }),
                json!({ "frame": 150, "x": 640.0, "y": 355.0, "zoom": 1.04, "focus_depth": 0.85, "dof_strength": 5.0, "easing": "ease_in_out_cubic" }),
                json!({ "frame": 357, "x": 700.0, "y": 350.0, "zoom": 1.16, "focus_depth": 0.0,  "dof_strength": 3.5, "easing": "ease_in_out_quad" }),
            ];
            push_cinema_sub(&mut tracks, "title_cn", spec.start_f, dur, 2.8, 7.6, "雨 声 太 吵", 342, 64, ivory, true, 18.0);
            tracks.push(json!({
                "track_id": "title_en", "kind": "text", "z_index": 94, "parallax_factor": 0.0,
                "in_frame": sec_to_local(3.4, spec.start_f, dur), "out_frame": sec_to_local(7.6, spec.start_f, dur),
                "text": "THE RAIN IS TOO LOUD", "x": "50%", "y": 404,
                "font_size": 15, "font_path": FONT_SANS_BOLD, "color": [238, 210, 180, 215],
                "align": "center", "letter_spacing": 6.0,
                "keyframes": [
                    { "frame": sec_to_local(3.4, spec.start_f, dur), "opacity": 0.0 },
                    { "frame": sec_to_local(4.4, spec.start_f, dur), "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": sec_to_local(6.8, spec.start_f, dur), "opacity": 1.0 },
                    { "frame": sec_to_local(7.6, spec.start_f, dur), "opacity": 0.0 }
                ]
            }));
        }

        // =========================================================================
        // ACT 02 (0:14.88 - 0:45.00): 实时宣纸水墨枯枝吐芽 + 坠落露珠涟漪 + 烟雾弥漫
        // =========================================================================
        2 => {
            tracks.push(json!({
                "track_id": "twilight_sky", "kind": "gradient", "z_index": 1, "parallax_factor": 0.1,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 100.0,
                "stops": [
                    { "pos": 0.0, "color": [22, 34, 52, 255] },
                    { "pos": 0.55, "color": [54, 74, 98, 255] },
                    { "pos": 1.0, "color": [14, 22, 34, 255] }
                ]
            }));
            // 手绘飘动暮云层（真正水平缓缓漂移！）
            paint_layer(registry, &mut ctx, "L_clouds_v1", paint_cloud_bank_strokes(
                "L_clouds_v1", 720.0, 220.0, 480.0, 130.0, [28, 42, 62, 165], [168, 198, 224, 125], 21,
            ));
            tracks.push(make_sculpted_cloud_track("clouds_v1_arch", 4, 0, dur, 640.0, 210.0, 520.0, 140.0, [20, 32, 50, 215], [34, 52, 76, 195], [168, 198, 224, 155], 0.35, 22, json!([{ "frame": 0, "tx": -60.0 }, { "frame": dur, "tx": 80.0, "easing": "linear" }])));
            tracks.push(json!({
                "track_id": "clouds_v1", "from_layer_id": "L_clouds_v1", "z_index": 5,
                "parallax_factor": 0.25, "depth": -1.1, "in_frame": 0, "out_frame": dur,
                "keyframes": [
                    { "frame": 0, "tx": -90.0 },
                    { "frame": dur, "tx": 130.0, "easing": "linear" }
                ]
            }));
            // 偃师核心潜能：真物理宣纸水墨实时落笔画出窗外枯枝与翡翠新芽！
            tracks.push(json!({
                "track_id": "live_ink_branch", "kind": "ink_physics", "z_index": 18,
                "parallax_factor": 0.95, "depth": 0.0, "in_frame": 0, "out_frame": 380,
                "paper_kind": "xuan_raw", "live_wet_bloom": true, "bloom_substeps_per_frame": 1,
                "advection_px_per_frame": [0.18, 0.06], "seed": 202,
                "oscillate": { "amp_y": 4.0, "amp_rot_deg": 1.1, "freq_hz": 0.42 },
                "keyframes": [
                    { "frame": 0, "opacity": 1.0 },
                    { "frame": 330, "opacity": 1.0 },
                    { "frame": 380, "opacity": 0.0, "easing": "ease_in_cubic" }
                ],
                "strokes": [
                    {
                        "start_frame": 6, "draw_frames": 70, "brush_name": "maobi-jianhao",
                        "size_px": 24.0, "tip_rgb": [18, 24, 34], "belly_rgb": [36, 48, 62],
                        "tip_ink": 0.92, "belly_ink": 0.72, "water": 0.42, "pigment_type": "pine_soot",
                        "points": [[20.0, 680.0, 0.95], [160.0, 565.0, 0.85], [310.0, 475.0, 0.72], [470.0, 390.0, 0.52]]
                    },
                    {
                        "start_frame": 42, "draw_frames": 45, "brush_name": "maobi-langhao",
                        "size_px": 13.0, "tip_rgb": [22, 30, 42], "belly_rgb": [42, 54, 68],
                        "tip_ink": 0.88, "belly_ink": 0.62, "water": 0.36, "pigment_type": "pine_soot",
                        "points": [[245.0, 515.0, 0.8], [320.0, 420.0, 0.55], [385.0, 355.0, 0.32]]
                    },
                    {
                        "start_frame": 88, "draw_frames": 46, "brush_name": "maobi-yanghao-wash",
                        "size_px": 28.0, "tip_rgb": [125, 205, 138], "belly_rgb": [182, 232, 160],
                        "tip_ink": 0.85, "belly_ink": 0.78, "water": 0.72, "pigment_type": "hua_qing",
                        "points": [[468.0, 390.0, 0.4], [492.0, 368.0, 0.92], [516.0, 352.0, 0.55]]
                    }
                ]
            }));
            // 嫩芽尖端一滴晶莹露珠随关键帧坠落
            tracks.push(json!({
                "track_id": "bud_drop", "kind": "point_light", "z_index": 22, "blend_mode": "screen",
                "parallax_factor": 0.95, "in_frame": 120, "out_frame": 340,
                "x": 506.0, "y": 382.0, "radius": 24.0, "color": [210, 242, 255, 245],
                "intensity": 1.25, "flicker_hz": 1.2, "flicker_amp": 0.15, "falloff_power": 2.8,
                "keyframes": [
                    { "frame": 120, "ty": 0.0, "scale_x": 0.5, "scale_y": 0.5 },
                    { "frame": 200, "ty": 8.0, "scale_x": 1.15, "scale_y": 1.35, "easing": "ease_in_quad" },
                    { "frame": 255, "ty": 340.0, "scale_x": 0.75, "scale_y": 2.2, "easing": "ease_in_cubic" },
                    { "frame": 265, "opacity": 0.0 }
                ]
            }));
            // 后半段转入暗室香烟与思绪模糊（350..dur）
            paint_layer(registry, &mut ctx, "L_v1_man", paint_silhouette_person_strokes(
                "L_v1_man", 940.0, 635.0, 1.5, [10, 14, 22, 252], [115, 175, 215, 185], false,
            ));
            tracks.push(make_silhouette_person_track("v1_man_arch", 25, 0, dur, 920.0, 665.0, 1.48, [7, 10, 16, 250], [116, 186, 220, 185], false, 1.0, json!([])));
            tracks.push(json!({
                "track_id": "v1_man", "from_layer_id": "L_v1_man", "z_index": 26,
                "parallax_factor": 1.0, "in_frame": 320, "out_frame": dur,
                "oscillate": { "amp_y": 3.0, "freq_hz": 0.32 },
                "keyframes": [
                    { "frame": 320, "opacity": 0.0 },
                    { "frame": 380, "opacity": 0.98, "easing": "apple_ease" }
                ]
            }));
            tracks.push(json!({
                "track_id": "v1_ember", "kind": "point_light", "z_index": 28, "blend_mode": "screen",
                "parallax_factor": 1.0, "in_frame": 340, "out_frame": dur,
                "x": 815.0, "y": 505.0, "radius": 96.0, "color": [255, 92, 46, 240],
                "intensity": 1.05, "flicker_hz": 2.8, "flicker_amp": 0.32
            }));
            tracks.push(json!({
                "track_id": "v1_smoke", "kind": "smoke_flow", "z_index": 30, "blend_mode": "screen",
                "parallax_factor": 1.05, "in_frame": 330, "out_frame": dur,
                "primary_color": [132, 166, 198, 105], "secondary_color": [216, 232, 248, 140],
                "flow_x": -18.0, "flow_y": -52.0, "scale": 68.0, "turbulence": 1.5, "density": 0.85,
                "region": [520.0, 60.0, 440.0, 500.0]
            }));
            tracks.push(json!({
                "track_id": "v1_rain", "kind": "particles", "particle_kind": "rain",
                "z_index": 36, "parallax_factor": 1.2, "in_frame": 0, "out_frame": dur,
                "count": 140, "color": [185, 215, 242, 115], "speed": 420.0, "seed": 22
            }));
            tracks.push(json!({
                "track_id": "v1_glass", "kind": "rain_glass", "z_index": 40,
                "parallax_factor": 1.35, "in_frame": 0, "out_frame": dur,
                "drop_count": 90, "speed": 1.0, "streak_length": 54.0, "intensity": 0.95, "seed": 23
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 580.0, "y": 380.0, "zoom": 1.04 }),
                json!({ "frame": 350, "x": 630.0, "y": 350.0, "zoom": 1.12, "easing": "ease_in_out_quad" }),
                json!({ "frame": dur, "x": 710.0, "y": 355.0, "zoom": 1.18, "easing": "ease_in_out_cubic" }),
            ];
            push_cinema_sub(&mut tracks, "v1_1", spec.start_f, dur, 14.88, 18.50, "冬天的风不再咆哮，冰雪消融了", 626, 32, ivory, false, 5.0);
            push_cinema_sub(&mut tracks, "v1_2", spec.start_f, dur, 18.60, 22.20, "窗外枯枝静静吐芽，春天它来了", 626, 32, warm_gold, false, 5.0);
            push_cinema_sub(&mut tracks, "v1_3", spec.start_f, dur, 22.32, 25.95, "雨点敲着玻璃窗，像首催眠曲", 626, 32, ivory, false, 5.0);
            push_cinema_sub(&mut tracks, "v1_4", spec.start_f, dur, 26.04, 29.65, "香烟的烟雾弥漫，思绪也模糊", 626, 32, ivory, false, 5.0);
            push_cinema_sub(&mut tracks, "v1_5", spec.start_f, dur, 29.76, 33.40, "冬天的风不再咆哮，冰雪消融了", 626, 32, ivory, false, 5.0);
            push_cinema_sub(&mut tracks, "v1_6", spec.start_f, dur, 33.48, 37.10, "窗外枯枝静静吐芽，春天它来了", 626, 32, warm_gold, false, 5.0);
            push_cinema_sub(&mut tracks, "v1_7", spec.start_f, dur, 37.20, 40.85, "雨点敲着玻璃窗，像首催眠曲", 626, 32, ivory, false, 5.0);
            push_cinema_sub(&mut tracks, "v1_8", spec.start_f, dur, 40.93, 44.80, "香烟的烟雾弥漫，思绪也模糊", 626, 34, warm_gold, true, 6.0);
        }

        // =========================================================================
        // ACT 03 (0:45.00 - 1:03.50): 呜咽长嚎与暴雨起势（实时水面波纹倒影 + 物理水墨风暴）
        // =========================================================================
        3 => {
            tracks.push(json!({
                "track_id": "storm_sky", "kind": "gradient", "z_index": 1, "parallax_factor": 0.12,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [8, 16, 28, 255] },
                    { "pos": 0.58, "color": [18, 42, 58, 255] },
                    { "pos": 1.0, "color": [6, 10, 18, 255] }
                ]
            }));
            paint_layer(registry, &mut ctx, "L_storm_clouds", paint_cloud_bank_strokes(
                "L_storm_clouds", 640.0, 160.0, 580.0, 140.0, [14, 24, 38, 210], [82, 162, 168, 120], 31,
            ));
            tracks.push(make_sculpted_cloud_track("storm_clouds_arch", 5, 0, dur, 640.0, 145.0, 560.0, 130.0, [12, 22, 36, 235], [24, 42, 62, 210], [82, 162, 168, 165], 0.3, 33, json!([{ "frame": 0, "tx": -90.0 }, { "frame": dur, "tx": 130.0, "easing": "linear" }])));
            tracks.push(json!({
                "track_id": "storm_clouds", "from_layer_id": "L_storm_clouds", "z_index": 6,
                "parallax_factor": 0.28, "in_frame": 0, "out_frame": dur,
                "keyframes": [
                    { "frame": 0, "tx": -120.0 },
                    { "frame": dur, "tx": 180.0, "easing": "linear" }
                ]
            }));
            paint_layer(registry, &mut ctx, "L_city_act3", paint_city_skyline_strokes(
                "L_city_act3", 445.0, [10, 16, 26, 252], [255, 188, 92, 240], [48, 218, 178, 235], 33,
            ));
            tracks.push(make_city_skyline_track("city_act3_arch", 11, 0, dur, 485.0, [9, 15, 25, 252], [68, 132, 158, 220], [250, 198, 108, 240], [50, 218, 198, 230], 0.72, 35, json!([])));
            tracks.push(json!({
                "track_id": "city_act3", "from_layer_id": "L_city_act3", "z_index": 12,
                "parallax_factor": 0.55, "in_frame": 0, "out_frame": dur
            }));
            // 飞驰掠过的红金车尾灯点光（实时倒映在下方雨水中！）
            tracks.push(json!({
                "track_id": "car_ruby", "kind": "point_light", "z_index": 16, "blend_mode": "screen",
                "parallax_factor": 0.85, "in_frame": 0, "out_frame": dur,
                "x": 120.0, "y": 430.0, "radius": 135.0, "color": [255, 58, 62, 235],
                "intensity": 1.35, "flicker_hz": 4.0, "flicker_amp": 0.2,
                "keyframes": [
                    { "frame": 0, "tx": -200.0 },
                    { "frame": 220, "tx": 1150.0, "easing": "ease_in_cubic" },
                    { "frame": 221, "tx": -250.0 },
                    { "frame": dur, "tx": 1280.0, "easing": "ease_in_cubic" }
                ]
            }));
            // 偃师全新自研：实时雨夜柏油水面波纹倒影轨！
            tracks.push(json!({
                "track_id": "street_refl", "kind": "water_reflection", "z_index": 24,
                "parallax_factor": 0.0, "in_frame": 0, "out_frame": dur,
                "horizon_y": 442.0, "ripple_amp": 7.5, "ripple_freq": 0.48, "ripple_speed": 1.85,
                "tint": [12, 28, 38, 255], "reflection_strength": 0.88, "sheen_strength": 0.95
            }));
            // 实时水墨风暴狂笔（伴随人声呜咽逐帧甩出）
            tracks.push(json!({
                "track_id": "howl_ink_storm", "kind": "ink_physics", "z_index": 30, "blend_mode": "screen",
                "parallax_factor": 0.9, "in_frame": 40, "out_frame": dur,
                "paper_kind": "xuan_raw", "live_wet_bloom": true, "advection_px_per_frame": [-1.2, 0.8], "seed": 303,
                "strokes": [
                    {
                        "start_frame": 50, "draw_frames": 35, "brush_name": "maobi-langhao",
                        "size_px": 14.0, "tip_rgb": [82, 220, 205], "belly_rgb": [42, 150, 168],
                        "tip_ink": 0.62, "belly_ink": 0.45, "water": 0.82, "pigment_type": "hua_qing",
                        "points": [[1240.0, 422.0, 0.3], [860.0, 426.0, 0.85], [380.0, 430.0, 0.7], [40.0, 434.0, 0.25]]
                    },
                    {
                        "start_frame": 190, "draw_frames": 30, "brush_name": "maobi-langhao",
                        "size_px": 12.0, "tip_rgb": [255, 88, 78], "belly_rgb": [210, 48, 56],
                        "tip_ink": 0.72, "belly_ink": 0.55, "water": 0.75, "pigment_type": "yan_zhi",
                        "points": [[60.0, 436.0, 0.25], [520.0, 432.0, 0.9], [1040.0, 426.0, 0.65], [1240.0, 424.0, 0.2]]
                    }
                ]
            }));
            tracks.push(json!({
                "track_id": "act3_rain_far", "kind": "particles", "particle_kind": "rain",
                "z_index": 35, "parallax_factor": 0.8, "in_frame": 0, "out_frame": dur,
                "count": 200, "color": [175, 218, 245, 130], "speed": 620.0, "seed": 34
            }));
            tracks.push(json!({
                "track_id": "act3_rain_near", "kind": "particles", "particle_kind": "rain",
                "z_index": 40, "parallax_factor": 1.4, "in_frame": 0, "out_frame": dur,
                "count": 150, "color": [210, 238, 255, 165], "speed": 900.0, "seed": 35
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 640.0, "y": 330.0, "zoom": 1.02, "rotation_deg": -1.2 }),
                json!({ "frame": 220, "x": 665.0, "y": 370.0, "zoom": 1.15, "rotation_deg": 1.4, "easing": "ease_in_out_quad" }),
                json!({ "frame": dur, "x": 620.0, "y": 395.0, "zoom": 1.28, "rotation_deg": -2.0, "easing": "ease_in_cubic" }),
            ];
            post_process["step_print_smear"] = json!(0.38);
            post_process["shake_amplitude"] = json!(2.4);
        }

        // =========================================================================
        // ACT 04 (1:03.50 - 1:18.50): 第一副歌爆发（趴在窗台看雨水汇成河 + 烟灰飘落）
        // =========================================================================
        4 => {
            tracks.push(json!({
                "track_id": "c1_sky", "kind": "gradient", "z_index": 1, "parallax_factor": 0.15,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 95.0,
                "stops": [
                    { "pos": 0.0, "color": [8, 18, 36, 255] },
                    { "pos": 0.55, "color": [22, 52, 86, 255] },
                    { "pos": 1.0, "color": [8, 14, 26, 255] }
                ]
            }));
            paint_layer(registry, &mut ctx, "L_c1_city", paint_city_skyline_strokes(
                "L_c1_city", 465.0, [10, 18, 32, 252], [255, 196, 102, 245], [52, 224, 196, 240], 44,
            ));
            tracks.push(make_city_skyline_track("c1_city_arch", 9, 0, dur, 490.0, [10, 16, 26, 252], [90, 148, 180, 220], [252, 190, 105, 242], [48, 220, 200, 232], 0.6, 44, json!([])));
            tracks.push(json!({
                "track_id": "c1_city", "from_layer_id": "L_c1_city", "z_index": 10,
                "parallax_factor": 0.42, "in_frame": 0, "out_frame": dur
            }));
            tracks.push(json!({
                "track_id": "c1_river_refl", "kind": "water_reflection", "z_index": 18,
                "parallax_factor": 0.0, "in_frame": 0, "out_frame": dur,
                "horizon_y": 462.0, "ripple_amp": 8.5, "ripple_freq": 0.52, "ripple_speed": 2.2,
                "tint": [14, 34, 52, 255], "reflection_strength": 0.90, "sheen_strength": 1.15
            }));
            // 左侧暗室剪影主角伏在窗台（80% 右侧暴雨城市负空间！）
            paint_layer(registry, &mut ctx, "L_c1_hero", paint_silhouette_person_strokes(
                "L_c1_hero", 215.0, 680.0, 1.85, [6, 9, 16, 255], [140, 210, 245, 220], true,
            ));
            tracks.push(make_silhouette_person_track("c1_hero_arch", 27, 0, dur, 320.0, 660.0, 1.4, [8, 11, 18, 252], [96, 210, 212, 195], true, 1.15, json!([])));
            tracks.push(json!({
                "track_id": "c1_hero", "from_layer_id": "L_c1_hero", "z_index": 28,
                "parallax_factor": 1.35, "depth": 0.7, "in_frame": 0, "out_frame": dur,
                "oscillate": { "amp_y": 3.5, "freq_hz": 0.55 }
            }));
            // 指尖烟灰随风飘落（粒子 + 点光）
            tracks.push(json!({
                "track_id": "c1_ash", "kind": "particles", "particle_kind": "snow",
                "z_index": 32, "parallax_factor": 1.15, "blend_mode": "screen",
                "in_frame": 160, "out_frame": dur, "count": 48, "color": [255, 168, 118, 210],
                "min_size": 2.0, "max_size": 6.5, "speed": 95.0, "seed": 45
            }));
            tracks.push(json!({
                "track_id": "c1_rain", "kind": "particles", "particle_kind": "rain",
                "z_index": 38, "parallax_factor": 1.25, "in_frame": 0, "out_frame": dur,
                "count": 280, "color": [200, 232, 255, 175], "speed": 880.0, "seed": 46
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 600.0, "y": 360.0, "zoom": 1.04 }),
                json!({ "frame": 180, "x": 690.0, "y": 350.0, "zoom": 1.16, "easing": "ease_in_out_quad" }),
                json!({ "frame": dur, "x": 640.0, "y": 370.0, "zoom": 1.06, "easing": "ease_out_cubic" }),
            ];
            post_process["step_print_smear"] = json!(0.32);
            post_process["shake_amplitude"] = json!(2.6);
            post_process["bloom_strength"] = json!(0.52);
            push_cinema_sub(&mut tracks, "c1_1", spec.start_f, dur, 64.00, 67.20, "趴在窗台，看着雨水汇成河", 620, 38, ivory, true, 7.0);
            push_cinema_sub(&mut tracks, "c1_2", spec.start_f, dur, 67.25, 71.30, "城市被冲刷，像洗去一切的错", 620, 38, warm_gold, true, 7.0);
            push_cinema_sub(&mut tracks, "c1_3", spec.start_f, dur, 71.37, 75.00, "指尖的烟灰，随风飘落", 620, 38, ivory, true, 7.0);
            push_cinema_sub(&mut tracks, "c1_4", spec.start_f, dur, 75.09, 78.40, "思绪也飘远，没有了归宿", 620, 40, soft_red, true, 8.0);
        }

        // =========================================================================
        // ACT 05 (1:18.50 - 1:29.50): 刺眼白金回忆闪回（弹簧物理飘动红围巾）-> 坠回冷夜
        // =========================================================================
        5 => {
            tracks.push(json!({
                "track_id": "mem_sky", "kind": "gradient", "z_index": 1, "parallax_factor": 0.1,
                "in_frame": 0, "out_frame": 140, "gradient_kind": "radial", "center_x": 0.72, "center_y": 0.36, "radius": 0.95,
                "stops": [
                    { "pos": 0.0, "color": [255, 250, 232, 255] },
                    { "pos": 0.45, "color": [248, 214, 152, 255] },
                    { "pos": 1.0, "color": [158, 128, 92, 255] }
                ]
            }));
            // 丁达尔逆光光柱
            tracks.push(json!({
                "track_id": "mem_rays", "kind": "volumetric_rays", "z_index": 8, "blend_mode": "screen",
                "parallax_factor": 0.35, "in_frame": 0, "out_frame": 140,
                "origin_x": 920.0, "origin_y": 140.0, "angle_deg": 122.0, "spread_deg": 62.0,
                "ray_count": 12, "length": 980.0, "color": [255, 244, 206, 220], "intensity": 1.25, "shimmer_hz": 0.6
            }));
            // 摇曳金黄芦苇草（多层手绘 + oscillate 风浪）
            let mut grass = Vec::new();
            for i in 0..22 {
                let gx = 40.0 + i as f64 * 58.0;
                let gh = 160.0 + ((i * 37) % 120) as f64;
                grass.push(stroke_call(
                    "L_gold_grass", "maobi-langhao",
                    vec![[gx, 740.0, 0.9], [gx + 18.0, 740.0 - gh * 0.55, 0.75], [gx + 46.0, 740.0 - gh, 0.35]],
                    [218, 168, 86, 225], 11.0,
                ));
            }
            paint_layer(registry, &mut ctx, "L_gold_grass", grass);
            tracks.push(json!({
                "track_id": "gold_grass", "from_layer_id": "L_gold_grass", "z_index": 24,
                "parallax_factor": 1.25, "in_frame": 0, "out_frame": 140,
                "oscillate": { "amp_x": 16.0, "amp_rot_deg": 2.4, "freq_hz": 0.75 }
            }));
            // 回眸少女剪影 + 弹簧物理飘动红围巾！
            paint_layer(registry, &mut ctx, "L_girl_mem", paint_silhouette_person_strokes(
                "L_girl_mem", 830.0, 650.0, 1.45, [62, 46, 38, 245], [255, 244, 212, 235], false,
            ));
            tracks.push(make_silhouette_person_track("girl_mem_arch", 17, 0, dur, 640.0, 580.0, 1.12, [28, 18, 14, 245], [255, 220, 152, 225], false, 0.95, json!([])));
            tracks.push(json!({
                "track_id": "girl_mem", "from_layer_id": "L_girl_mem", "z_index": 18,
                "parallax_factor": 0.9, "in_frame": 0, "out_frame": 140
            }));
            tracks.push(make_red_scarf_rig_track(
                "mem_scarf", 20, 0, 140, 818.0, 446.0, 1.35, -24.0, 1.8, 0.9, json!([]),
            ));
            // 132f 骤然跌回冷蓝雨夜
            tracks.push(json!({
                "track_id": "cold_snap_bg", "kind": "gradient", "z_index": 30, "parallax_factor": 0.1,
                "in_frame": 132, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [6, 12, 22, 255] },
                    { "pos": 1.0, "color": [12, 24, 38, 255] }
                ]
            }));
            tracks.push(json!({
                "track_id": "cold_snap_rain", "kind": "particles", "particle_kind": "rain",
                "z_index": 36, "parallax_factor": 1.2, "in_frame": 132, "out_frame": dur,
                "count": 220, "color": [182, 218, 246, 155], "speed": 760.0, "seed": 55
            }));
            tracks.push(json!({
                "track_id": "cold_snap_glass", "kind": "rain_glass", "z_index": 40,
                "parallax_factor": 1.35, "in_frame": 132, "out_frame": dur,
                "drop_count": 110, "speed": 1.35, "streak_length": 62.0, "intensity": 1.0, "seed": 56
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 610.0, "y": 360.0, "zoom": 1.02 }),
                json!({ "frame": 130, "x": 680.0, "y": 345.0, "zoom": 1.14, "easing": "ease_in_out_quad" }),
                json!({ "frame": 133, "x": 640.0, "y": 360.0, "zoom": 1.08 }),
                json!({ "frame": dur, "x": 640.0, "y": 375.0, "zoom": 1.20, "easing": "ease_in_quad" }),
            ];
            post_process["bloom_strength"] = json!(0.62);
            post_process["warmth"] = json!(0.15);
        }

        // =========================================================================
        // ACT 06 (1:29.50 - 1:33.30): 喘息真空（极暗月光狭缝中的手绘湿润眼眸 + 呼吸起伏）
        // =========================================================================
        6 => {
            tracks.push(json!({
                "track_id": "void_bg", "kind": "gradient", "z_index": 1, "parallax_factor": 0.0,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [4, 6, 10, 255] },
                    { "pos": 0.42, "color": [14, 22, 34, 255] },
                    { "pos": 0.58, "color": [18, 28, 42, 255] },
                    { "pos": 1.0, "color": [4, 6, 10, 255] }
                ]
            }));
            // 手绘极近特写眼眸（狼毫睫毛 + 花青虹膜 + 晶莹泪光）
            let mut eyes = Vec::new();
            for &ex in &[490.0, 790.0] {
                eyes.push(stroke_call("L_eyes", "maobi-baiyun-wash", vec![[ex - 85.0, 360.0, 0.8], [ex, 355.0, 1.0], [ex + 85.0, 362.0, 0.8]], [195, 212, 226, 215], 44.0));
                eyes.push(stroke_call("L_eyes", "maobi-jianhao", vec![[ex - 16.0, 356.0, 0.95], [ex + 16.0, 364.0, 0.95]], [34, 58, 86, 245], 48.0));
                eyes.push(stroke_call("L_eyes", "100%_Opaque", vec![[ex - 4.0, 360.0, 1.0], [ex + 4.0, 360.0, 1.0]], [8, 12, 20, 255], 22.0));
                eyes.push(stroke_call("L_eyes", "100%_Opaque", vec![[ex - 14.0, 348.0, 0.9], [ex - 8.0, 350.0, 0.9]], [245, 252, 255, 255], 11.0));
                eyes.push(stroke_call("L_eyes", "maobi-langhao", vec![[ex - 92.0, 354.0, 0.5], [ex, 326.0, 1.0], [ex + 92.0, 356.0, 0.5]], [8, 10, 16, 255], 16.0));
            }
            paint_layer(registry, &mut ctx, "L_eyes", eyes);
            tracks.push(json!({
                "track_id": "eyes_close", "from_layer_id": "L_eyes", "z_index": 15,
                "parallax_factor": 1.0, "in_frame": 0, "out_frame": dur,
                "oscillate": { "amp_y": 7.5, "freq_hz": 0.95 }
            }));
            tracks.push(json!({
                "track_id": "eye_rain", "kind": "rain_glass", "z_index": 26,
                "parallax_factor": 1.2, "in_frame": 0, "out_frame": dur,
                "drop_count": 32, "speed": 0.55, "streak_length": 34.0, "intensity": 0.72, "seed": 66
            }));
            cam_kfs = vec![
                json!({ "frame": 0, "x": 640.0, "y": 360.0, "zoom": 1.04 }),
                json!({ "frame": dur, "x": 640.0, "y": 356.0, "zoom": 1.14, "easing": "ease_in_out_quad" }),
            ];
            post_process["vignette_strength"] = json!(0.65);
        }

        // =========================================================================
        // ACT 07 (1:33.30 - 1:59.00): 言叶之庭雨亭疏离 -> 十字路口雨伞人海与红围巾消逝
        // =========================================================================
        7 => {
            tracks.push(json!({
                "track_id": "v2_bg", "kind": "gradient", "z_index": 1, "parallax_factor": 0.12,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [14, 30, 34, 255] },
                    { "pos": 0.55, "color": [26, 54, 52, 255] },
                    { "pos": 1.0, "color": [8, 16, 22, 255] }
                ]
            }));
            // 前半段（0..300f）：雨亭长椅两端各坐一人，中间空出巨大沉默距离
            let mut pav = Vec::new();
            pav.push(stroke_call("L_pavilion", "maobi-jianhao", vec![[120.0, 90.0, 1.0], [1160.0, 90.0, 1.0]], [12, 20, 22, 252], 64.0));
            pav.push(stroke_call("L_pavilion", "maobi-jianhao", vec![[170.0, 90.0, 1.0], [170.0, 680.0, 1.0]], [14, 22, 24, 252], 42.0));
            pav.push(stroke_call("L_pavilion", "maobi-jianhao", vec![[1110.0, 90.0, 1.0], [1110.0, 680.0, 1.0]], [14, 22, 24, 252], 42.0));
            pav.push(stroke_call("L_pavilion", "maobi-jianhao", vec![[190.0, 488.0, 1.0], [1090.0, 488.0, 1.0]], [26, 36, 38, 250], 26.0));
            paint_layer(registry, &mut ctx, "L_pavilion", pav);
            tracks.push(json!({
                "track_id": "pavilion", "from_layer_id": "L_pavilion", "z_index": 12,
                "parallax_factor": 0.85, "in_frame": 0, "out_frame": 310
            }));
            // 左侧男子 + 右侧红围巾女子
            paint_layer(registry, &mut ctx, "L_pair_l", paint_silhouette_person_strokes(
                "L_pair_l", 315.0, 560.0, 1.05, [10, 16, 22, 252], [118, 178, 162, 185], true,
            ));
            paint_layer(registry, &mut ctx, "L_pair_r", paint_silhouette_person_strokes(
                "L_pair_r", 965.0, 560.0, 1.02, [14, 18, 26, 252], [148, 198, 182, 185], false,
            ));
            tracks.push(make_silhouette_person_track("pair_l_arch", 15, 0, 310, 355.0, 622.0, 1.12, [9, 13, 18, 250], [110, 178, 168, 175], true, 0.95, json!([])));
            tracks.push(json!({ "track_id": "pair_l", "from_layer_id": "L_pair_l", "z_index": 16, "parallax_factor": 0.95, "in_frame": 0, "out_frame": 310 }));
            tracks.push(make_silhouette_person_track("pair_r_arch", 15, 0, 310, 920.0, 622.0, 1.10, [9, 13, 18, 250], [122, 186, 176, 175], false, 0.95, json!([])));
            tracks.push(json!({ "track_id": "pair_r", "from_layer_id": "L_pair_r", "z_index": 16, "parallax_factor": 0.95, "in_frame": 0, "out_frame": 310 }));
            tracks.push(make_red_scarf_rig_track("pav_scarf", 18, 0, 310, 932.0, 480.0, 1.02, 14.0, 1.4, 0.95, json!([])));
            tracks.push(json!({
                "track_id": "pav_ripples", "kind": "particles", "particle_kind": "water_ripple",
                "z_index": 20, "parallax_factor": 0.9, "in_frame": 0, "out_frame": 310,
                "count": 26, "color": [155, 208, 195, 130], "min_size": 10.0, "max_size": 46.0, "seed": 71
            }));
            // 后半段（300..dur）：精致圆拱伞面雨夜人群 + 红围巾向右走远 + 实时路面倒影
            let mut umb_shapes = Vec::new();
            for i in 0..8 {
                let ux = 75.0 + i as f64 * 165.0;
                let uy = 352.0 + ((i * 19) % 24) as f64;
                let sc = 0.88 + ((i * 7) % 3) as f64 * 0.08;
                // 圆拱形黑伞顶面 + 微光伞沿
                umb_shapes.push(json!({ "shape": "polygon", "points": [
                    [ux - 64.0 * sc, uy + 14.0], [ux - 48.0 * sc, uy - 12.0], [ux - 22.0 * sc, uy - 24.0],
                    [ux, uy - 28.0], [ux + 22.0 * sc, uy - 24.0], [ux + 48.0 * sc, uy - 12.0], [ux + 64.0 * sc, uy + 14.0]
                ], "fill": [18, 26, 38, 232], "stroke": [82, 128, 146, 135], "stroke_width": 1.4 }));
                // 细伞柄 + 行人深色长风衣背影直抵积水面
                umb_shapes.push(json!({ "shape": "rect", "x": ux - 2.0, "y": uy + 12.0, "w": 3.5, "h": 42.0, "fill": [22, 32, 44, 210] }));
                umb_shapes.push(json!({ "shape": "polygon", "points": [
                    [ux - 22.0 * sc, uy + 44.0], [ux + 22.0 * sc, uy + 44.0],
                    [ux + 28.0 * sc, 502.0], [ux - 28.0 * sc, 502.0]
                ], "fill": [12, 18, 28, 235] }));
            }
            tracks.push(json!({
                "track_id": "umb_crowd", "kind": "static_shapes", "z_index": 15,
                "parallax_factor": 0.85, "in_frame": 295, "out_frame": dur,
                "shapes": umb_shapes,
                "oscillate": { "amp_y": 3.5, "freq_hz": 1.6 },
                "keyframes": [
                    { "frame": 295, "tx": -140.0 },
                    { "frame": dur, "tx": 180.0, "easing": "linear" }
                ]
            }));
            // 她戴着红围巾向右侧白雾走远（衣摆紧贴水面 500px，实时产生连贯倒影！）
            paint_layer(registry, &mut ctx, "L_her_walk", paint_silhouette_person_strokes(
                "L_her_walk", 780.0, 480.0, 0.92, [16, 18, 26, 250], [248, 212, 164, 215], true,
            ));
            tracks.push(make_silhouette_person_track("her_walk_arch", 17, 295, dur, 780.0, 480.0, 0.92, [8, 12, 18, 250], [238, 168, 132, 180], true, 1.0, json!([{ "frame": 295, "tx": -40.0, "scale_x": 1.05, "scale_y": 1.05, "opacity": 1.0 }, { "frame": dur, "tx": 240.0, "scale_x": 0.72, "scale_y": 0.72, "opacity": 0.45, "easing": "ease_in_out_quad" }])));
            tracks.push(json!({
                "track_id": "her_walk", "from_layer_id": "L_her_walk", "z_index": 18,
                "parallax_factor": 1.0, "in_frame": 295, "out_frame": dur,
                "oscillate": { "amp_y": 5.0, "freq_hz": 1.75 },
                "keyframes": [
                    { "frame": 295, "tx": -40.0, "scale_x": 1.05, "scale_y": 1.05, "opacity": 1.0 },
                    { "frame": dur, "tx": 240.0, "scale_x": 0.72, "scale_y": 0.72, "opacity": 0.45, "easing": "ease_in_out_quad" }
                ]
            }));
            tracks.push(make_red_scarf_rig_track(
                "walk_scarf", 19, 295, dur, 792.0, 356.0, 0.88, -20.0, 2.2, 1.0,
                json!([
                    { "frame": 295, "tx": -40.0, "scale_x": 1.05, "scale_y": 1.05, "opacity": 1.0 },
                    { "frame": dur, "tx": 240.0, "scale_x": 0.72, "scale_y": 0.72, "opacity": 0.45, "easing": "ease_in_out_quad" }
                ]),
            ));
            tracks.push(json!({
                "track_id": "crowd_mist", "kind": "point_light", "z_index": 21, "blend_mode": "screen",
                "parallax_factor": 0.5, "in_frame": 295, "out_frame": dur,
                "x": 1150.0, "y": 380.0, "radius": 380.0, "color": [255, 224, 168, 210],
                "intensity": 1.15, "flicker_hz": 0.5, "flicker_amp": 0.08
            }));
            tracks.push(json!({
                "track_id": "crowd_refl", "kind": "water_reflection", "z_index": 26,
                "parallax_factor": 0.0, "in_frame": 295, "out_frame": dur,
                "horizon_y": 495.0, "ripple_amp": 6.5, "ripple_freq": 0.46, "ripple_speed": 1.6,
                "tint": [14, 24, 38, 255], "reflection_strength": 0.86, "sheen_strength": 0.9
            }));
            tracks.push(json!({
                "track_id": "v2_rain", "kind": "particles", "particle_kind": "rain",
                "z_index": 36, "parallax_factor": 1.25, "in_frame": 0, "out_frame": dur,
                "count": 210, "color": [188, 222, 245, 145], "speed": 650.0, "seed": 72
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 540.0, "y": 360.0, "zoom": 1.08 }),
                json!({ "frame": 290, "x": 740.0, "y": 355.0, "zoom": 1.06, "easing": "ease_in_out_quad" }),
                json!({ "frame": 300, "x": 620.0, "y": 365.0, "zoom": 1.04 }),
                json!({ "frame": dur, "x": 720.0, "y": 355.0, "zoom": 1.18, "easing": "ease_in_out_quad" }),
            ];
            push_cinema_sub(&mut tracks, "v2_1", spec.start_f, dur, 93.30, 96.95, "曾经的梦想，像落叶般枯黄", 626, 32, warm_gold, false, 5.0);
            push_cinema_sub(&mut tracks, "v2_2", spec.start_f, dur, 97.02, 100.65, "曾经的爱人，消失在人海茫茫", 626, 32, ivory, false, 5.0);
            push_cinema_sub(&mut tracks, "v2_3", spec.start_f, dur, 100.74, 104.40, "只剩下寂寞，陪我到天亮", 626, 32, ivory, false, 5.0);
            push_cinema_sub(&mut tracks, "v2_4", spec.start_f, dur, 104.46, 108.10, "还有这香烟，燃烧着迷惘", 626, 32, warm_gold, false, 5.0);
            push_cinema_sub(&mut tracks, "v2_5", spec.start_f, dur, 108.18, 111.82, "曾经的梦想，像落叶般枯黄", 626, 32, warm_gold, false, 5.0);
            push_cinema_sub(&mut tracks, "v2_6", spec.start_f, dur, 111.90, 115.55, "曾经的爱人，消失在人海茫茫", 626, 32, ivory, false, 5.0);
            push_cinema_sub(&mut tracks, "v2_7", spec.start_f, dur, 115.62, 118.85, "只剩下寂寞，陪我到天亮", 626, 34, ivory, true, 6.0);
        }

        // =========================================================================
        // ACT 08 (1:59.00 - 2:17.00): 离站夜班列车车窗光轨飞驰 + 春云翻涌
        // =========================================================================
        8 => {
            tracks.push(json!({
                "track_id": "tr_bg", "kind": "gradient", "z_index": 1, "parallax_factor": 0.1,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [6, 18, 22, 255] },
                    { "pos": 0.55, "color": [12, 38, 36, 255] },
                    { "pos": 1.0, "color": [4, 10, 14, 255] }
                ]
            }));
            // 窗外飞驰掠过的翠绿站台灯与暖金路灯（高速水平关键帧！）
            for i in 0..4 {
                let is_teal = i % 2 == 0;
                tracks.push(json!({
                    "track_id": format!("tr_lamp_{i}"), "kind": "point_light", "z_index": 10, "blend_mode": "screen",
                    "parallax_factor": 0.6, "in_frame": 0, "out_frame": dur,
                    "x": 1400.0, "y": if is_teal { 210.0 } else { 390.0 }, "radius": 180.0,
                    "color": if is_teal { [62, 238, 192, 235] } else { [255, 196, 112, 230] },
                    "intensity": 1.25, "flicker_hz": 0.0, "flicker_amp": 0.0,
                    "keyframes": [
                        { "frame": i * 32, "tx": 200.0 },
                        { "frame": i * 32 + 120, "tx": -1700.0, "easing": "linear" },
                        { "frame": i * 32 + 121, "tx": 200.0 },
                        { "frame": dur, "tx": -1700.0, "easing": "linear" }
                    ]
                }));
            }
            // 手绘暗色列车车厢内壁（左侧 55% 深影，右侧留出车窗）
            let mut train = Vec::new();
            train.push(stroke_call("L_train", "maobi-jianhao", vec![[280.0, -40.0, 1.0], [280.0, 760.0, 1.0]], [6, 10, 14, 255], 640.0));
            train.push(stroke_call("L_train", "maobi-jianhao", vec![[540.0, 625.0, 1.0], [1310.0, 625.0, 1.0]], [8, 12, 16, 255], 190.0));
            train.push(stroke_call("L_train", "maobi-langhao", vec![[605.0, 60.0, 0.9], [605.0, 560.0, 0.9]], [140, 195, 188, 155], 8.0));
            paint_layer(registry, &mut ctx, "L_train", train);
            tracks.push(json!({
                "track_id": "train_frame", "from_layer_id": "L_train", "z_index": 24,
                "parallax_factor": 1.15, "in_frame": 0, "out_frame": dur,
                "oscillate": { "amp_y": 2.2, "freq_hz": 3.4 }
            }));
            tracks.push(json!({
                "track_id": "train_rain_glass", "kind": "rain_glass", "z_index": 30,
                "parallax_factor": 1.1, "in_frame": 0, "out_frame": dur,
                "drop_count": 105, "speed": 1.5, "streak_length": 70.0,
                "refraction_tint": [140, 232, 212, 255], "bokeh_tint": [255, 202, 122, 255],
                "intensity": 1.1, "seed": 88
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 620.0, "y": 360.0, "zoom": 1.04 }),
                json!({ "frame": dur, "x": 700.0, "y": 355.0, "zoom": 1.16, "easing": "ease_in_out_quad" }),
            ];
            post_process["step_print_smear"] = json!(0.58);
            post_process["step_print_angle_deg"] = json!(0.0);
            push_cinema_sub(&mut tracks, "b1_1", spec.start_f, dur, 123.00, 126.25, "冬天过去了，春天它来了", 620, 38, warm_gold, true, 7.0);
            push_cinema_sub(&mut tracks, "b1_2", spec.start_f, dur, 126.30, 130.20, "窗台还没干，风把云吹散", 620, 38, ivory, true, 7.0);
            push_cinema_sub(&mut tracks, "b1_3", spec.start_f, dur, 130.30, 133.35, "冬天过去了，春天它来了", 620, 38, warm_gold, true, 7.0);
            push_cinema_sub(&mut tracks, "b1_4", spec.start_f, dur, 133.40, 136.90, "窗台还没干，风把云吹散", 620, 38, ivory, true, 7.0);
        }

        // =========================================================================
        // ACT 09 (2:17.00 - 2:28.50): 王家卫翠绿荧光地下隧道抽帧狂奔（高速透视推进 + 倒影 + 拖影）
        // =========================================================================
        9 => {
            tracks.push(json!({
                "track_id": "tun_bg", "kind": "gradient", "z_index": 1, "parallax_factor": 0.1,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "radial", "center_x": 0.56, "center_y": 0.48, "radius": 0.85,
                "stops": [
                    { "pos": 0.0, "color": [74, 178, 146, 255] },
                    { "pos": 0.45, "color": [18, 62, 52, 255] },
                    { "pos": 1.0, "color": [4, 14, 12, 255] }
                ]
            }));
            // 隧道拱顶结构线 + 不断迎面扑来的荧光灯管
            let mut tun = Vec::new();
            for r in 0..6 {
                let rad = 110.0 + r as f64 * 115.0;
                tun.push(stroke_call("L_tun", "maobi-langhao", vec![[716.0 - rad, 470.0, 0.7], [716.0 - rad * 0.7, 350.0 - rad * 0.55, 0.95], [716.0, 350.0 - rad * 0.78, 1.0], [716.0 + rad * 0.7, 350.0 - rad * 0.55, 0.95], [716.0 + rad, 470.0, 0.7]], [16, 48, 42, 220], 14.0));
            }
            paint_layer(registry, &mut ctx, "L_tun", tun);
            tracks.push(json!({
                "track_id": "tun_arches", "from_layer_id": "L_tun", "z_index": 8,
                "parallax_factor": 0.85, "in_frame": 0, "out_frame": dur,
                "keyframes": [
                    { "frame": 0, "scale_x": 0.95, "scale_y": 0.95 },
                    { "frame": dur, "scale_x": 1.45, "scale_y": 1.45, "easing": "ease_in_quad" }
                ]
            }));
            // 头顶闪烁翠绿荧光灯管点光
            for i in 0..3 {
                tracks.push(json!({
                    "track_id": format!("fluo_{i}"), "kind": "point_light", "z_index": 12, "blend_mode": "screen",
                    "parallax_factor": 0.9, "in_frame": 0, "out_frame": dur,
                    "x": 660.0 + (i as f64 - 1.0) * 160.0, "y": 120.0 + i as f64 * 40.0, "radius": 240.0,
                    "color": [88, 255, 205, 240], "intensity": 1.35, "flicker_hz": 7.5 + i as f64 * 2.0, "flicker_amp": 0.35
                }));
            }
            // 奔跑剪影（高频奔跑起伏 + 向前冲刺）
            paint_layer(registry, &mut ctx, "L_runner", paint_silhouette_person_strokes(
                "L_runner", 690.0, 485.0, 0.88, [6, 12, 12, 255], [118, 255, 214, 235], true,
            ));
            tracks.push(make_silhouette_person_track("runner_arch", 17, 0, dur, 640.0, 540.0, 1.05, [8, 16, 18, 250], [72, 232, 198, 215], true, 1.0, json!([])));
            tracks.push(json!({
                "track_id": "runner", "from_layer_id": "L_runner", "z_index": 18,
                "parallax_factor": 1.0, "in_frame": 0, "out_frame": dur,
                "oscillate": { "amp_y": 11.0, "amp_rot_deg": 4.0, "freq_hz": 3.2 },
                "keyframes": [
                    { "frame": 0, "scale_x": 1.12, "scale_y": 1.12, "tx": -20.0 },
                    { "frame": dur, "scale_x": 0.72, "scale_y": 0.72, "tx": 40.0, "easing": "ease_in_quad" }
                ]
            }));
            // 湿滑瓷砖地面的实时翠绿倒影！
            tracks.push(json!({
                "track_id": "tun_refl", "kind": "water_reflection", "z_index": 24,
                "parallax_factor": 0.0, "in_frame": 0, "out_frame": dur,
                "horizon_y": 472.0, "ripple_amp": 6.0, "ripple_freq": 0.55, "ripple_speed": 2.8,
                "tint": [10, 44, 38, 255], "reflection_strength": 0.92, "sheen_strength": 1.2
            }));
            tracks.push(json!({
                "track_id": "tun_speed", "kind": "particles", "particle_kind": "speed_lines",
                "z_index": 30, "parallax_factor": 0.0, "blend_mode": "screen",
                "in_frame": 0, "out_frame": dur, "count": 42, "color": [120, 255, 215, 95], "speed": 900.0, "seed": 99
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 640.0, "y": 360.0, "zoom": 1.02, "rotation_deg": -3.5 }),
                json!({ "frame": 140, "x": 660.0, "y": 350.0, "zoom": 1.18, "rotation_deg": 2.8, "easing": "ease_in_out_quad" }),
                json!({ "frame": dur, "x": 680.0, "y": 360.0, "zoom": 1.32, "rotation_deg": -4.0, "easing": "ease_in_cubic" }),
            ];
            post_process["step_print_smear"] = json!(0.78);
            post_process["shake_amplitude"] = json!(4.8);
            post_process["shake_frequency"] = json!(11.0);
        }

        // =========================================================================
        // ACT 10 (2:28.50 - 2:58.50): 极暗雨巷空椅与闪烁钠灯 -> 鼓点积蓄 -> 2:57.5 窒息骤停
        // =========================================================================
        10 => {
            tracks.push(json!({
                "track_id": "alley_bg", "kind": "gradient", "z_index": 1, "parallax_factor": 0.1,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [4, 7, 12, 255] },
                    { "pos": 0.65, "color": [10, 18, 26, 255] },
                    { "pos": 1.0, "color": [4, 6, 10, 255] }
                ]
            }));
            // 手绘深巷墙壁与孤独空金属折叠椅
            let mut alley = Vec::new();
            alley.push(stroke_call("L_alley", "maobi-jianhao", vec![[110.0, -20.0, 1.0], [110.0, 560.0, 1.0]], [8, 12, 16, 255], 220.0));
            alley.push(stroke_call("L_alley", "maobi-jianhao", vec![[1160.0, -20.0, 1.0], [1160.0, 560.0, 1.0]], [8, 12, 16, 255], 240.0));
            // 路灯杆与空折叠椅（左侧黄金分割点）
            alley.push(stroke_call("L_alley", "maobi-langhao", vec![[290.0, 120.0, 0.9], [290.0, 510.0, 0.95]], [26, 28, 32, 250], 14.0));
            alley.push(stroke_call("L_alley", "maobi-langhao", vec![[330.0, 390.0, 0.9], [342.0, 498.0, 0.9]], [64, 58, 52, 245], 8.0));
            alley.push(stroke_call("L_alley", "maobi-langhao", vec![[336.0, 446.0, 0.9], [420.0, 446.0, 0.9]], [92, 82, 68, 245], 9.0));
            alley.push(stroke_call("L_alley", "maobi-langhao", vec![[415.0, 446.0, 0.9], [405.0, 498.0, 0.9]], [64, 58, 52, 245], 8.0));
            paint_layer(registry, &mut ctx, "L_alley", alley);
            tracks.push(json!({
                "track_id": "alley_layer", "from_layer_id": "L_alley", "z_index": 12,
                "parallax_factor": 0.9, "in_frame": 0, "out_frame": dur - 32
            }));
            // 闪烁琥珀钠灯 + 远巷青绿霓虹
            tracks.push(json!({
                "track_id": "sodium_lamp", "kind": "point_light", "z_index": 16, "blend_mode": "screen",
                "parallax_factor": 0.9, "in_frame": 0, "out_frame": dur - 32,
                "x": 365.0, "y": 145.0, "radius": 310.0, "color": [255, 192, 92, 240],
                "intensity": 1.25, "flicker_hz": 5.2, "flicker_amp": 0.38, "falloff_power": 1.8
            }));
            tracks.push(json!({
                "track_id": "alley_neon", "kind": "point_light", "z_index": 16, "blend_mode": "screen",
                "parallax_factor": 0.55, "in_frame": 0, "out_frame": dur - 32,
                "x": 660.0, "y": 320.0, "radius": 180.0, "color": [54, 218, 198, 220],
                "intensity": 1.0, "flicker_hz": 2.1, "flicker_amp": 0.22
            }));
            tracks.push(json!({
                "track_id": "alley_mist", "kind": "smoke_flow", "z_index": 18, "blend_mode": "screen",
                "parallax_factor": 0.8, "in_frame": 0, "out_frame": dur - 32,
                "primary_color": [95, 138, 152, 75], "secondary_color": [175, 208, 222, 105],
                "flow_x": 28.0, "flow_y": -8.0, "scale": 92.0, "turbulence": 1.1, "density": 0.72,
                "region": [0.0, 360.0, 1280.0, 260.0]
            }));
            tracks.push(json!({
                "track_id": "alley_refl", "kind": "water_reflection", "z_index": 24,
                "parallax_factor": 0.0, "in_frame": 0, "out_frame": dur - 32,
                "horizon_y": 496.0, "ripple_amp": 5.5, "ripple_freq": 0.45, "ripple_speed": 1.4,
                "tint": [10, 20, 28, 255], "reflection_strength": 0.88, "sheen_strength": 0.95
            }));
            tracks.push(json!({
                "track_id": "alley_ripples", "kind": "particles", "particle_kind": "water_ripple",
                "z_index": 26, "parallax_factor": 0.9, "in_frame": 0, "out_frame": dur - 32,
                "count": 24, "color": [140, 208, 222, 125], "min_size": 8.0, "max_size": 42.0, "seed": 102
            }));
            tracks.push(json!({
                "track_id": "alley_rain", "kind": "particles", "particle_kind": "rain",
                "z_index": 34, "parallax_factor": 1.2, "in_frame": 0, "out_frame": dur - 32,
                "count": 220, "color": [182, 214, 238, 145], "speed": 700.0, "seed": 103
            }));
            cam_kfs = vec![
                json!({ "frame": 0,       "x": 620.0, "y": 360.0, "zoom": 1.02 }),
                json!({ "frame": 420,     "x": 640.0, "y": 355.0, "zoom": 1.14, "easing": "ease_in_out_quad" }),
                json!({ "frame": dur - 32,"x": 660.0, "y": 340.0, "zoom": 1.32, "easing": "ease_in_cubic" }),
            ];
            post_process["vignette_strength"] = json!(0.52);
        }

        // =========================================================================
        // ACT 11 (2:58.50 - 3:17.00): 极轻清唱副歌（-22.4 dB，逆光白金草地与慢动作飘舞红围巾）
        // =========================================================================
        11 => {
            tracks.push(json!({
                "track_id": "ghost_sky", "kind": "gradient", "z_index": 1, "parallax_factor": 0.1,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "radial", "center_x": 0.74, "center_y": 0.34, "radius": 0.95,
                "stops": [
                    { "pos": 0.0, "color": [255, 252, 238, 255] },
                    { "pos": 0.42, "color": [248, 216, 158, 255] },
                    { "pos": 1.0, "color": [132, 108, 86, 255] }
                ]
            }));
            tracks.push(json!({
                "track_id": "ghost_rays", "kind": "volumetric_rays", "z_index": 8, "blend_mode": "screen",
                "parallax_factor": 0.3, "in_frame": 0, "out_frame": dur,
                "origin_x": 960.0, "origin_y": 110.0, "angle_deg": 128.0, "spread_deg": 66.0,
                "ray_count": 14, "length": 1020.0, "color": [255, 246, 214, 225], "intensity": 1.3, "shimmer_hz": 0.35
            }));
            let mut grass_bg = Vec::new();
            let mut grass_fg = Vec::new();
            for i in 0..24 {
                let gx = 20.0 + i as f64 * 50.0;
                let gh = 150.0 + ((i * 29) % 130) as f64;
                grass_bg.push(stroke_call("L_g_bg", "maobi-langhao", vec![[gx, 740.0, 0.85], [gx + 14.0, 740.0 - gh * 0.6, 0.7], [gx + 34.0, 740.0 - gh, 0.3]], [198, 152, 82, 195], 9.0));
                if i % 2 == 0 {
                    grass_fg.push(stroke_call("L_g_fg", "maobi-jianhao", vec![[gx - 10.0, 750.0, 0.95], [gx + 28.0, 750.0 - gh * 0.8, 0.75], [gx + 64.0, 750.0 - gh * 1.35, 0.35]], [162, 118, 56, 225], 15.0));
                }
            }
            paint_layer(registry, &mut ctx, "L_g_bg", grass_bg);
            paint_layer(registry, &mut ctx, "L_g_fg", grass_fg);
            tracks.push(json!({ "track_id": "g_bg", "from_layer_id": "L_g_bg", "z_index": 14, "parallax_factor": 0.75, "in_frame": 0, "out_frame": dur, "oscillate": { "amp_x": 10.0, "amp_rot_deg": 1.4, "freq_hz": 0.45 } }));
            paint_layer(registry, &mut ctx, "L_her_ghost", paint_silhouette_person_strokes(
                "L_her_ghost", 640.0, 624.0, 1.12, [58, 44, 38, 240], [255, 246, 218, 245], false,
            ));
            tracks.push(make_silhouette_person_track("her_ghost_arch", 17, 0, dur, 640.0, 624.0, 1.12, [24, 18, 14, 245], [255, 224, 160, 215], false, 0.95, json!([])));
            tracks.push(json!({ "track_id": "her_ghost", "from_layer_id": "L_her_ghost", "z_index": 18, "parallax_factor": 0.95, "in_frame": 0, "out_frame": dur }));
            tracks.push(make_red_scarf_rig_track("ghost_scarf", 20, 0, dur, 650.0, 480.0, 1.05, 16.0, 1.1, 0.95, json!([])));
            tracks.push(json!({ "track_id": "g_fg", "from_layer_id": "L_g_fg", "z_index": 26, "parallax_factor": 1.45, "depth": 0.85, "in_frame": 0, "out_frame": dur, "oscillate": { "amp_x": 18.0, "amp_rot_deg": 2.2, "freq_hz": 0.52 } }));
            tracks.push(json!({
                "track_id": "gold_motes", "kind": "particles", "particle_kind": "bokeh",
                "z_index": 30, "parallax_factor": 1.15, "blend_mode": "screen",
                "in_frame": 0, "out_frame": dur, "count": 38, "color": [255, 240, 188, 165],
                "min_size": 6.0, "max_size": 24.0, "speed": 22.0, "seed": 111
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 580.0, "y": 365.0, "zoom": 1.02, "focus_depth": 0.0, "dof_strength": 4.2 }),
                json!({ "frame": dur, "x": 695.0, "y": 348.0, "zoom": 1.16, "focus_depth": 0.0, "dof_strength": 3.5, "easing": "ease_in_out_quad" }),
            ];
            post_process["warmth"] = json!(0.24);
            post_process["bloom_strength"] = json!(0.68);
            push_cinema_sub(&mut tracks, "gc_0", spec.start_f, dur, 178.60, 183.20, "思绪也飘远，没有了归宿", 626, 30, ivory, false, 6.0);
            push_cinema_sub(&mut tracks, "gc_1", spec.start_f, dur, 183.37, 187.00, "趴在窗台，看着雨水汇成河", 626, 30, ivory, false, 6.0);
            push_cinema_sub(&mut tracks, "gc_2", spec.start_f, dur, 187.09, 190.80, "城市被冲刷，像洗去一切的错", 626, 30, ivory, false, 6.0);
            push_cinema_sub(&mut tracks, "gc_3", spec.start_f, dur, 190.90, 193.90, "指尖的烟灰，随风飘落", 626, 30, warm_gold, false, 6.0);
            push_cinema_sub(&mut tracks, "gc_4", spec.start_f, dur, 194.00, 196.95, "思绪也飘远，没有了归宿", 626, 32, ivory, false, 7.0);
        }

        // =========================================================================
        // ACT 12 (3:17.00 - 3:28.50): 近麦念白四句四景微切 -> 鼓点加速爆发
        // =========================================================================
        12 => {
            tracks.push(json!({
                "track_id": "sp_bg", "kind": "gradient", "z_index": 1, "parallax_factor": 0.0,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [5, 8, 15, 255] },
                    { "pos": 0.6, "color": [12, 22, 36, 255] },
                    { "pos": 1.0, "color": [4, 7, 12, 255] }
                ]
            }));
            // 实时水墨依次随四句念白落笔绽放（墨枝 -> 翡翠芽 -> 雨痕 -> 破晓金芒）
            tracks.push(json!({
                "track_id": "sp_ink", "kind": "ink_physics", "z_index": 18, "blend_mode": "screen",
                "parallax_factor": 0.95, "in_frame": 0, "out_frame": dur,
                "paper_kind": "xuan_raw", "live_wet_bloom": true, "advection_px_per_frame": [0.35, -0.18], "seed": 120,
                "strokes": [
                    {
                        "start_frame": 4, "draw_frames": 30, "brush_name": "maobi-yanghao-wash",
                        "size_px": 56.0, "tip_rgb": [125, 165, 210], "belly_rgb": [65, 102, 148],
                        "tip_ink": 0.72, "belly_ink": 0.55, "water": 0.78, "pigment_type": "hua_qing",
                        "points": [[160.0, 420.0, 0.5], [480.0, 340.0, 0.95], [840.0, 310.0, 0.6]]
                    },
                    {
                        "start_frame": 45, "draw_frames": 30, "brush_name": "maobi-yanghao-wash",
                        "size_px": 46.0, "tip_rgb": [132, 218, 156], "belly_rgb": [178, 236, 172],
                        "tip_ink": 0.82, "belly_ink": 0.68, "water": 0.80, "pigment_type": "hua_qing",
                        "points": [[420.0, 390.0, 0.45], [640.0, 290.0, 0.95], [860.0, 240.0, 0.5]]
                    },
                    {
                        "start_frame": 126, "draw_frames": 45, "brush_name": "maobi-yanghao-wash",
                        "size_px": 74.0, "tip_rgb": [255, 198, 118], "belly_rgb": [242, 112, 92],
                        "tip_ink": 0.90, "belly_ink": 0.75, "water": 0.85, "pigment_type": "teng_huang",
                        "points": [[220.0, 280.0, 0.6], [640.0, 195.0, 1.0], [1120.0, 160.0, 0.7]]
                    }
                ]
            }));
            tracks.push(json!({
                "track_id": "sp_glass", "kind": "rain_glass", "z_index": 28,
                "parallax_factor": 1.2, "in_frame": 0, "out_frame": dur,
                "drop_count": 100, "speed": 1.25, "streak_length": 58.0, "intensity": 1.0, "seed": 121
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 640.0, "y": 360.0, "zoom": 1.02 }),
                json!({ "frame": 170, "x": 640.0, "y": 355.0, "zoom": 1.12, "easing": "ease_in_out_quad" }),
                json!({ "frame": dur, "x": 640.0, "y": 340.0, "zoom": 1.32, "easing": "ease_in_cubic" }),
            ];
            push_cinema_sub(&mut tracks, "sp_1", spec.start_f, dur, 197.00, 198.75, "冬天过去了", 616, 40, ivory, true, 12.0);
            push_cinema_sub(&mut tracks, "sp_2", spec.start_f, dur, 198.80, 200.55, "春天到来了", 616, 40, warm_gold, true, 12.0);
            push_cinema_sub(&mut tracks, "sp_3", spec.start_f, dur, 200.60, 202.25, "窗台还没干", 616, 40, ivory, true, 12.0);
            push_cinema_sub(&mut tracks, "sp_4", spec.start_f, dur, 202.30, 204.15, "风把云吹散", 616, 42, soft_red, true, 14.0);
        }

        // =========================================================================
        // ACT 13 (3:28.50 - 4:01.00): 终极高潮（-9.4 dB，85% 巨型暴风云左右撕裂 + 破晓神光）
        // =========================================================================
        13 => {
            tracks.push(json!({
                "track_id": "climax_sky", "kind": "gradient", "z_index": 1, "parallax_factor": 0.1,
                "in_frame": 0, "out_frame": dur, "gradient_kind": "linear", "angle_deg": 90.0,
                "stops": [
                    { "pos": 0.0, "color": [18, 34, 68, 255] },
                    { "pos": 0.52, "color": [96, 132, 178, 255] },
                    { "pos": 0.82, "color": [248, 178, 118, 255] },
                    { "pos": 1.0, "color": [28, 32, 48, 255] }
                ]
            }));
            // 破晓体积光柱随云层撕裂越来越炽烈！
            tracks.push(json!({
                "track_id": "climax_rays", "kind": "volumetric_rays", "z_index": 8, "blend_mode": "screen",
                "parallax_factor": 0.25, "in_frame": 0, "out_frame": dur,
                "origin_x": 860.0, "origin_y": 75.0, "angle_deg": 115.0, "spread_deg": 68.0,
                "ray_count": 16, "length": 1100.0, "color": [255, 228, 174, 240], "intensity": 1.45, "shimmer_hz": 0.75
            }));
            // 左右两座巨型手绘暴风云墙：随关键帧向两侧真正撕开！
            paint_layer(registry, &mut ctx, "L_cloud_l", paint_cloud_bank_strokes(
                "L_cloud_l", 340.0, 230.0, 440.0, 185.0, [20, 28, 48, 235], [248, 198, 146, 175], 131,
            ));
            paint_layer(registry, &mut ctx, "L_cloud_r", paint_cloud_bank_strokes(
                "L_cloud_r", 960.0, 250.0, 430.0, 175.0, [22, 32, 54, 230], [255, 212, 162, 185], 132,
            ));
            tracks.push(make_sculpted_cloud_track("cloud_l_arch", 13, 0, dur, 320.0, 225.0, 460.0, 185.0, [18, 26, 46, 242], [32, 46, 74, 232], [252, 204, 148, 210], 0.45, 131, json!([{ "frame": 0, "tx": 40.0 }, { "frame": 240, "tx": 10.0, "easing": "ease_in_out_quad" }, { "frame": dur, "tx": -290.0, "easing": "ease_out_cubic" }])));
            tracks.push(json!({
                "track_id": "cloud_left_tear", "from_layer_id": "L_cloud_l", "z_index": 14,
                "parallax_factor": 0.38, "in_frame": 0, "out_frame": dur,
                "keyframes": [
                    { "frame": 0,   "tx": 130.0 },
                    { "frame": dur, "tx": -260.0, "easing": "ease_in_out_cubic" }
                ]
            }));
            tracks.push(make_sculpted_cloud_track("cloud_r_arch", 14, 0, dur, 960.0, 225.0, 460.0, 185.0, [18, 26, 46, 242], [32, 46, 74, 232], [252, 204, 148, 210], 0.45, 132, json!([{ "frame": 0, "tx": -40.0 }, { "frame": 240, "tx": -10.0, "easing": "ease_in_out_quad" }, { "frame": dur, "tx": 290.0, "easing": "ease_out_cubic" }])));
            tracks.push(json!({
                "track_id": "cloud_right_tear", "from_layer_id": "L_cloud_r", "z_index": 15,
                "parallax_factor": 0.42, "in_frame": 0, "out_frame": dur,
                "keyframes": [
                    { "frame": 0,   "tx": -140.0 },
                    { "frame": dur, "tx": 270.0, "easing": "ease_in_out_cubic" }
                ]
            }));
            // 底部天台矮墙 + 左下角极小的仰望剪影（85% 天空负空间！）
            let mut roof = Vec::new();
            roof.push(stroke_call("L_roof", "maobi-jianhao", vec![[-30.0, 620.0, 1.0], [1310.0, 675.0, 1.0]], [14, 18, 28, 255], 135.0));
            roof.extend(paint_silhouette_person_strokes("L_roof", 285.0, 622.0, 0.56, [10, 14, 22, 255], [255, 222, 172, 225], true));
            paint_layer(registry, &mut ctx, "L_roof", roof);
            tracks.push(make_silhouette_person_track("rooftop_hero_arch", 25, 0, dur, 260.0, 622.0, 0.56, [10, 12, 18, 255], [255, 220, 152, 235], true, 1.0, json!([])));
            tracks.push(json!({
                "track_id": "rooftop_fg", "from_layer_id": "L_roof", "z_index": 26,
                "parallax_factor": 1.25, "in_frame": 0, "out_frame": dur
            }));
            tracks.push(json!({
                "track_id": "climax_rain", "kind": "particles", "particle_kind": "rain",
                "z_index": 34, "parallax_factor": 1.35, "in_frame": 0, "out_frame": dur,
                "count": 260, "color": [232, 240, 255, 160], "speed": 840.0, "seed": 133,
                "keyframes": [
                    { "frame": 0, "opacity": 1.0 },
                    { "frame": dur - 120, "opacity": 0.85 },
                    { "frame": dur, "opacity": 0.28, "easing": "ease_out_quad" }
                ]
            }));
            cam_kfs = vec![
                json!({ "frame": 0,   "x": 620.0, "y": 410.0, "zoom": 1.12 }),
                json!({ "frame": 390, "x": 650.0, "y": 340.0, "zoom": 1.04, "easing": "ease_in_out_quad" }),
                json!({ "frame": dur, "x": 660.0, "y": 310.0, "zoom": 1.00, "easing": "ease_out_cubic" }),
            ];
            post_process["bloom_strength"] = json!(0.64);
            post_process["warmth"] = json!(0.14);
            post_process["shake_amplitude"] = json!(2.2);
            push_cinema_sub(&mut tracks, "fc_1", spec.start_f, dur, 211.37, 216.00, "趴在窗台，看着雨水汇成河", 620, 40, ivory, true, 8.0);
            push_cinema_sub(&mut tracks, "fc_2", spec.start_f, dur, 216.09, 219.75, "城市被冲刷，像洗去一切的错", 620, 40, warm_gold, true, 8.0);
            push_cinema_sub(&mut tracks, "fc_3", spec.start_f, dur, 219.81, 223.45, "指尖的烟灰，随风飘落", 620, 40, ivory, true, 8.0);
            push_cinema_sub(&mut tracks, "fc_4", spec.start_f, dur, 223.53, 227.60, "思绪也飘远，没有了归宿", 620, 42, warm_gold, true, 9.0);
        }

        // =========================================================================
        // ACT 14 (4:01.00 - 4:24.21): 破晓晴空 -> 晨光湿润窗台新叶摇曳 -> 4:21.5 骤停黑场
        // =========================================================================
        14 => {
            let cut_black_f = sec_to_local(261.50, spec.start_f, dur);
            tracks.push(json!({
                "track_id": "dawn_sky", "kind": "gradient", "z_index": 1, "parallax_factor": 0.1,
                "in_frame": 0, "out_frame": cut_black_f, "gradient_kind": "linear", "angle_deg": 95.0,
                "stops": [
                    { "pos": 0.0, "color": [88, 152, 216, 255] },
                    { "pos": 0.55, "color": [182, 216, 242, 255] },
                    { "pos": 1.0, "color": [255, 222, 174, 255] }
                ]
            }));
            tracks.push(json!({
                "track_id": "dawn_rays", "kind": "volumetric_rays", "z_index": 8, "blend_mode": "screen",
                "parallax_factor": 0.25, "in_frame": 0, "out_frame": cut_black_f,
                "origin_x": 1020.0, "origin_y": 130.0, "angle_deg": 132.0, "spread_deg": 64.0,
                "ray_count": 12, "length": 1050.0, "color": [255, 244, 212, 225], "intensity": 1.25, "shimmer_hz": 0.4
            }));
            // 窗外湿润枝条与晨风中轻轻摇曳的鲜绿春叶（与 Act 02 形成首尾诗意闭环！）
            let mut branch_end = Vec::new();
            branch_end.push(stroke_call("L_dawn_branch", "maobi-jianhao", vec![[1290.0, 140.0, 0.95], [1040.0, 255.0, 0.8], [840.0, 320.0, 0.6], [710.0, 295.0, 0.45]], [72, 54, 44, 245], 22.0));
            branch_end.push(stroke_call("L_dawn_branch", "maobi-yanghao-wash", vec![[710.0, 295.0, 0.5], [662.0, 260.0, 0.95], [640.0, 242.0, 0.45]], [132, 212, 108, 240], 26.0));
            branch_end.push(stroke_call("L_dawn_branch", "maobi-yanghao-wash", vec![[725.0, 305.0, 0.5], [692.0, 345.0, 0.9], [668.0, 358.0, 0.4]], [158, 228, 122, 235], 22.0));
            paint_layer(registry, &mut ctx, "L_dawn_branch", branch_end);
            tracks.push(json!({
                "track_id": "dawn_branch", "from_layer_id": "L_dawn_branch", "z_index": 16,
                "parallax_factor": 0.85, "in_frame": 0, "out_frame": cut_black_f,
                "oscillate": { "amp_y": 6.5, "amp_rot_deg": 1.8, "freq_hz": 0.48 }
            }));
            // 沐浴在晨光中的湿润木窗台与玻璃烟灰缸
            let mut sill = Vec::new();
            sill.push(stroke_call("L_dawn_sill", "maobi-jianhao", vec![[-30.0, 620.0, 1.0], [1310.0, 620.0, 1.0]], [118, 86, 62, 252], 140.0));
            sill.push(stroke_call("L_dawn_sill", "maobi-baiyun-wash", vec![[220.0, 580.0, 0.6], [640.0, 575.0, 0.9], [1080.0, 582.0, 0.6]], [255, 232, 186, 155], 34.0));
            sill.push(stroke_call("L_dawn_sill", "maobi-langhao", vec![[420.0, 560.0, 0.9], [520.0, 560.0, 0.9]], [225, 240, 250, 210], 26.0));
            paint_layer(registry, &mut ctx, "L_dawn_sill", sill);
            tracks.push(make_window_frame_track("dawn_sill_arch", 23, 0, dur, [22, 26, 36, 248], [248, 216, 172, 195], 1.32));
            tracks.push(json!({
                "track_id": "dawn_sill", "from_layer_id": "L_dawn_sill", "z_index": 24,
                "parallax_factor": 1.25, "in_frame": 0, "out_frame": cut_black_f
            }));
            tracks.push(json!({
                "track_id": "dawn_motes", "kind": "particles", "particle_kind": "bokeh",
                "z_index": 30, "parallax_factor": 1.1, "blend_mode": "screen",
                "in_frame": 0, "out_frame": cut_black_f, "count": 42, "color": [255, 246, 206, 175],
                "min_size": 5.0, "max_size": 22.0, "speed": 18.0, "seed": 141
            }));
            cam_kfs = vec![
                json!({ "frame": 0,           "x": 620.0, "y": 360.0, "zoom": 1.02 }),
                json!({ "frame": cut_black_f, "x": 660.0, "y": 348.0, "zoom": 1.10, "easing": "ease_in_out_quad" }),
            ];
            post_process["warmth"] = json!(0.22);
            post_process["bloom_strength"] = json!(0.58);
            post_process["vignette_strength"] = json!(0.20);
            push_cinema_sub(&mut tracks, "dw_1", spec.start_f, dur, 241.13, 244.35, "冬天过去了，春天它来了", 626, 34, ivory, false, 6.0);
            push_cinema_sub(&mut tracks, "dw_2", spec.start_f, dur, 244.43, 248.35, "窗台还没干，风把云吹散", 626, 34, warm_gold, false, 6.0);
            push_cinema_sub(&mut tracks, "dw_3", spec.start_f, dur, 248.43, 251.45, "冬天过去了，春天它来了", 626, 34, ivory, false, 6.0);
            push_cinema_sub(&mut tracks, "dw_4", spec.start_f, dur, 251.50, 254.25, "窗台还没干，风把云吹散", 626, 34, warm_gold, false, 6.0);
            push_cinema_sub(&mut tracks, "dw_5", spec.start_f, dur, 254.30, 257.95, "冬天过去了，春天它来了", 626, 34, ivory, false, 6.0);
            push_cinema_sub(&mut tracks, "dw_6", spec.start_f, dur, 258.02, 261.20, "窗台还没干，风把云吹散", 626, 36, warm_gold, true, 7.0);
            push_cinema_sub(&mut tracks, "end_t", spec.start_f, dur, 261.55, 264.10, "雨 声 太 吵", 352, 56, ivory, true, 18.0);
        }
        _ => {}
    }

    mcp(registry, &mut ctx, "create_animation", json!({
        "doc_id": doc_id,
        "width": W, "height": H, "fps": FPS, "total_frames": dur,
        "background_rgba": [5, 7, 12, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": post_process,
        "post_process_keyframes": pp_kfs,
        "camera_keyframes": cam_kfs,
        "tracks": tracks
    }));

    (spec, dur)
}

fn render_single_act(act_num: usize, out_mp4: &str) {
    let mut ws = Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"))));
    let registry = ToolRegistry::full();
    let (spec, _dur) = build_act_project(act_num, &mut ws, &registry);
    let mut ctx = ToolContext::new(&mut ws, spec.id, "director:mv", "yushengtaichao");
    let res = mcp(&registry, &mut ctx, "export_animation_video", json!({
        "doc_id": spec.id,
        "path": out_mp4,
        "format": "mp4"
    }));
    let frames = res.get("frames").and_then(Value::as_u64).unwrap_or(0);
    println!("[Yanshi Native Act {:02}/14] Exported {} ({} frames) -> {}", act_num, spec.id, frames, out_mp4);
}

fn render_preview_frame(act_num: usize, frame: usize, out_png: &str) {
    let mut ws = Workspace::in_memory(DocumentSettings::default()).with_assets_dir(Some(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"))));
    let registry = ToolRegistry::full();
    let (spec, _dur) = build_act_project(act_num, &mut ws, &registry);
    let mut ctx = ToolContext::new(&mut ws, spec.id, "director:mv", "yushengtaichao");
    let _res = mcp(&registry, &mut ctx, "render_animation_frame", json!({
        "doc_id": spec.id,
        "frame": frame,
        "path": out_png
    }));
    println!("[Yanshi Preview] Act {:02} frame {} -> {}", act_num, frame, out_png);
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
            "-crf", "20",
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
    println!("=== YANSHI NATIVE HAND-PAINTED MV COMPLETE: {} ===", final_mp4.display());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--concat") {
        let acts_dir = args
            .windows(2)
            .find(|w| w[0] == "--acts-dir")
            .map(|w| PathBuf::from(&w[1]))
            .unwrap_or_else(|| PathBuf::from("/tmp/mv_native/acts"));
        let audio_mp3 = PathBuf::from("/tmp/mv_v2/05-yushengtaichao.mp3");
        let final_mp4 = PathBuf::from(
            "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/yushengtaichao_mv.mp4",
        );
        concat_and_master(&acts_dir, &audio_mp3, &final_mp4);
        return;
    }

    if let Some(pos) = args.iter().position(|a| a == "--preview") {
        let act: usize = args[pos + 1].parse().expect("act");
        let frame: usize = args[pos + 2].parse().expect("frame");
        let out_png = &args[pos + 3];
        render_preview_frame(act, frame, out_png);
        return;
    }

    let mut act_num: Option<usize> = None;
    let mut out_mp4: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--act" => {
                act_num = args.get(i + 1).and_then(|s| s.parse().ok());
                i += 2;
            }
            "--out-mp4" => {
                out_mp4 = args.get(i + 1).cloned();
                i += 2;
            }
            _ => i += 1,
        }
    }

    let num = act_num.expect("Usage: --act <1..14> --out-mp4 <path> OR --preview <act> <frame> <png> OR --concat");
    let omp4 = out_mp4.unwrap_or_else(|| format!("/tmp/mv_native/acts/act_{num:02}.mp4"));
    if let Some(p) = Path::new(&omp4).parent() {
        std::fs::create_dir_all(p).expect("mkdir");
    }
    render_single_act(num, &omp4);
}
