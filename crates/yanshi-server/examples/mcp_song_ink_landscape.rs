//! 纯原生偃师国画水墨电影级动画：《寒江独钓・生宣水墨》 (1920×1080 Full HD, 24fps, 6.0s, 144 frames)
//!
//! 100% 由偃师原生双相流体毛笔物理引擎（`ink_physics` + `live_wet_bloom` 生宣实时湿墨晕染）、
//! 宣纸纤维肌理（`paper_grain_strength`）、云断山腰流云留白、原生水墨孤舟与金石朱砂闲章驱动，
//! 零外部/AI 位图导入：
//! - 1080p 全高清生宣画幅 + CRF 12 电影级高码率输出
//! - 南宋马远/夏圭「一角半边」构图，以横扫泼墨叠染取代竖向条纹，彻底呈现温润如玉的宋画云山意境
//! - 远山花青湿墨云峰 + 流云断腰雾带 + 轻雾拂日残阳
//! - 中景浅绛松烟赭石远岭 + 沙洲米点苔 + 极简《水图》笔意江波
//! - 近景斧劈皴悬崖石台、虬曲老松、多层次自然倾角松针盘与崖畔枯草
//! - 全毛笔湿墨绘就乌篷孤舟、蓑笠渔翁与水面虚影，配右下角金石残边小篆朱砂印

use serde_json::{json, Value};
use std::path::PathBuf;
use yanshi_server::document::{DocumentSettings, NewDocument};
use yanshi_server::service::Workspace;
use yanshi_server::tools::{ToolContext, ToolRegistry};

const W: f64 = 1920.0;
const H: f64 = 1080.0;
/// 基准 1280×720 坐标到 1920×1080 全高清的缩放因子
const S: f64 = 1.5;

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn f(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + self.f() * (hi - lo)
    }
}

fn must_call(registry: &ToolRegistry, ctx: &mut ToolContext<'_>, tool: &str, args: Value) -> Value {
    let res = registry.call(ctx, tool, &args);
    assert_eq!(
        res["ok"],
        json!(true),
        "MCP tool `{tool}` failed:\nargs={args}\nresp={res}"
    );
    res
}

fn flush_batch(reg: &ToolRegistry, ctx: &mut ToolContext<'_>, calls: &mut Vec<Value>) {
    if calls.is_empty() {
        return;
    }
    for chunk in calls.chunks(48) {
        must_call(reg, ctx, "batch", json!({ "calls": chunk }));
    }
    calls.clear();
}

/// 沿三次贝塞尔曲线高密度采样（自动映射到 1920×1080）
fn bezier_pts(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    steps: usize,
    pr0: f64,
    pr_mid: f64,
    pr1: f64,
) -> Vec<[f64; 3]> {
    let mut out = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let u = 1.0 - t;
        let x = (u * u * u * p0[0]
            + 3.0 * u * u * t * p1[0]
            + 3.0 * u * t * t * p2[0]
            + t * t * t * p3[0])
            * S;
        let y = (u * u * u * p0[1]
            + 3.0 * u * u * t * p1[1]
            + 3.0 * u * t * t * p2[1]
            + t * t * t * p3[1])
            * S;
        let pr = if t < 0.5 {
            pr0 + (pr_mid - pr0) * (t * 2.0)
        } else {
            pr_mid + (pr1 - pr_mid) * ((t - 0.5) * 2.0)
        };
        out.push([x.clamp(3.0, W - 3.0), y.clamp(3.0, H - 3.0), pr.clamp(0.08, 1.0)]);
    }
    out
}

/// 沿折线高密度采样（自动映射到 1920×1080）
fn polyline_pts(anchors: &[(f64, f64, f64)], subdivs: usize) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    for seg in anchors.windows(2) {
        let (x0, y0, p0) = seg[0];
        let (x1, y1, p1) = seg[1];
        for i in 0..subdivs {
            let t = i as f64 / subdivs as f64;
            out.push([
                ((x0 + (x1 - x0) * t) * S).clamp(3.0, W - 3.0),
                ((y0 + (y1 - y0) * t) * S).clamp(3.0, H - 3.0),
                (p0 + (p1 - p0) * t).clamp(0.08, 1.0),
            ]);
        }
    }
    if let Some(&(x, y, p)) = anchors.last() {
        out.push([(x * S).clamp(3.0, W - 3.0), (y * S).clamp(3.0, H - 3.0), p.clamp(0.08, 1.0)]);
    }
    out
}

fn ellipse_call(layer_id: &str, x: f64, y: f64, w: f64, h: f64, color: &str, opacity: f64) -> Value {
    json!({
        "tool": "draw_shape",
        "arguments": {
            "layer_id": layer_id,
            "data": {
                "geometry": { "kind": "ellipse", "bbox": [x * S, y * S, w * S, h * S] },
                "color": color,
                "opacity": opacity
            }
        }
    })
}

fn path_call(layer_id: &str, d: &str, color: Option<&str>, opacity: f64, stroke: Option<(&str, f64)>) -> Value {
    let mut data = json!({
        "geometry": { "kind": "path", "d": d },
        "opacity": opacity
    });
    if let Some(c) = color {
        data["color"] = json!(c);
    }
    if let Some((sc, sw)) = stroke {
        data["stroke_color"] = json!(sc);
        data["stroke_width"] = json!(sw * S);
    }
    json!({
        "tool": "draw_shape",
        "arguments": { "layer_id": layer_id, "data": data }
    })
}

/// 以传统「横扫层染 + 披麻斜皴」铺就温润浑厚的宋画云山（彻底杜绝竖条梳齿纹与山腹空洞！）
#[allow(clippy::too_many_arguments)]
fn push_velvet_mountain_range(
    out: &mut Vec<Value>,
    ridge: &[(f64, f64)],
    base_y: f64,
    start_frame: u32,
    draw_frames: u32,
    pigment: &str,
    tip_rgb: [u8; 3],
    belly_rgb: [u8; 3],
    tip_ink: f64,
    belly_ink: f64,
    water: f64,
    evolve_steps: u32,
    layers: usize,
    with_slope_cun: bool,
    rng: &mut Rng,
) {
    // 1) 沿山体等高线由峰脊向山脚逐层横向湿染（每层向 base_y 线性插值，墨色逐层转淡，如真泼墨晕染！）
    let n_layers = layers.max(3);
    for l in 0..n_layers {
        let frac = l as f64 / (n_layers - 1) as f64;
        // 峰顶略浓、山腰渐淡，最底层化入云雾
        let layer_ink_mul = 1.0 - frac * 0.56;
        let anchors: Vec<(f64, f64, f64)> = ridge
            .iter()
            .enumerate()
            .map(|(k, &(rx, ry))| {
                let t = k as f64 / (ridge.len() - 1).max(1) as f64;
                let y = ry + (base_y - ry) * (frac * 0.88);
                let edge_fade = (std::f64::consts::PI * t).sin().powf(0.45);
                let pr = (0.35 + 0.65 * edge_fade) * (0.95 - frac * 0.20);
                (rx + rng.range(-3.0, 3.0), y + rng.range(-2.5, 2.5), pr)
            })
            .collect();
        let brush_sz = (36.0 + frac * 34.0) * S;
        out.push(json!({
            "points": polyline_pts(&anchors, 10),
            "start_frame": start_frame + (l as u32 * 2),
            "draw_frames": draw_frames.max(6),
            "size_px": brush_sz,
            "brush_name": "maobi-yanghao-wash",
            "pigment_type": pigment,
            "tip_rgb": tip_rgb,
            "belly_rgb": belly_rgb,
            "tip_ink": (tip_ink * layer_ink_mul).clamp(0.08, 0.92),
            "belly_ink": (belly_ink * layer_ink_mul).clamp(0.05, 0.60),
            "water": (water + frac * 0.04).clamp(0.50, 0.96),
            "evolve_steps": evolve_steps
        }));
    }

    // 2) 峰脊虚实笔骨（随山势起伏顿挫，绝非生硬等宽线）
    let crest_anchors: Vec<(f64, f64, f64)> = ridge
        .iter()
        .enumerate()
        .map(|(k, &(x, y))| {
            let t = k as f64 / (ridge.len() - 1).max(1) as f64;
            let pr = 0.22 + 0.72 * (std::f64::consts::PI * t).sin();
            (x, y + 1.5, pr)
        })
        .collect();
    out.push(json!({
        "points": polyline_pts(&crest_anchors, 8),
        "start_frame": start_frame + (draw_frames / 3),
        "draw_frames": (draw_frames * 2 / 3).clamp(4, 18),
        "size_px": 14.5 * S,
        "brush_name": "maobi-yanghao-wash",
        "pigment_type": pigment,
        "tip_rgb": [
            tip_rgb[0].saturating_sub(12),
            tip_rgb[1].saturating_sub(12),
            tip_rgb[2].saturating_sub(12)
        ],
        "belly_rgb": belly_rgb,
        "tip_ink": (tip_ink * 1.18).clamp(0.16, 0.88),
        "belly_ink": (belly_ink * 0.95).clamp(0.08, 0.48),
        "water": (water - 0.14).clamp(0.38, 0.90),
        "evolve_steps": evolve_steps.min(3)
    }));

    // 3) 可选：沿山坡阴面加数笔长披麻皴（斜向 28° 顺山势流淌，赋予宋画地质肌理）
    if with_slope_cun && ridge.len() >= 3 {
        for seg in ridge.windows(2) {
            let (x0, y0) = seg[0];
            let (x1, y1) = seg[1];
            // 仅在向右下方倾斜的阴坡施披麻皴
            if y1 >= y0 - 12.0 {
                let mx = (x0 + x1) * 0.5;
                let my = (y0 + y1) * 0.5 + 8.0;
                let span_y = (base_y - my).clamp(18.0, 72.0);
                let ex = mx + span_y * 0.75 + rng.range(-8.0, 12.0);
                let ey = (my + span_y * 0.72).min(base_y - 6.0);
                out.push(json!({
                    "points": bezier_pts(
                        [mx, my],
                        [mx + (ex - mx) * 0.35, my + (ey - my) * 0.28],
                        [mx + (ex - mx) * 0.72, my + (ey - my) * 0.68],
                        [ex, ey],
                        14,
                        0.68,
                        0.48,
                        0.12,
                    ),
                    "start_frame": start_frame + (draw_frames / 2),
                    "draw_frames": 10,
                    "size_px": rng.range(10.0, 16.0) * S,
                    "brush_name": "maobi-yanghao-wash",
                    "pigment_type": pigment,
                    "tip_rgb": tip_rgb,
                    "belly_rgb": belly_rgb,
                    "tip_ink": (tip_ink * 1.10).clamp(0.18, 0.78),
                    "belly_ink": (belly_ink * 0.85).clamp(0.08, 0.42),
                    "water": (water - 0.22).clamp(0.36, 0.78),
                    "evolve_steps": 2
                }));
            }
        }
    }
}

/// 生成富有风韵倾角的马远「苍松针叶簇」（弧形舒展松针 + 苍翠湿墨松荫，告别僵直短刺！）
#[allow(clippy::too_many_arguments)]
fn push_natural_pine_canopy(
    out: &mut Vec<Value>,
    cx: f64,
    cy: f64,
    width: f64,
    height: f64,
    tilt_rad: f64,
    start_frame: u32,
    rng: &mut Rng,
) {
    let ct = tilt_rad.cos();
    let st = tilt_rad.sin();
    let rot = |dx: f64, dy: f64| -> [f64; 2] { [cx + dx * ct - dy * st, cy + dx * st + dy * ct] };

    // 1) 花青+松烟苍翠湿墨底韵（微弧托起整片松冠）
    out.push(json!({
        "points": bezier_pts(
            rot(-width * 0.46, 2.0),
            rot(-width * 0.16, -height * 0.34),
            rot(width * 0.16, -height * 0.34),
            rot(width * 0.46, 2.0),
            20,
            0.48,
            0.96,
            0.48,
        ),
        "start_frame": start_frame,
        "draw_frames": 10,
        "size_px": height * 0.94 * S,
        "brush_name": "maobi-yanghao-wash",
        "pigment_type": "hua_qing",
        "tip_rgb": [22, 42, 38],
        "belly_rgb": [62, 84, 74],
        "tip_ink": 0.46,
        "belly_ink": 0.22,
        "water": 0.82,
        "evolve_steps": 2
    }));

    // 2) 3–4 组错落叠压的弧形扇面松针（每枚针叶微带自然弧度，由密到疏）
    let sub_clusters: &[(f64, f64, f64)] = &[
        (-width * 0.30, 3.0, 0.84),
        (-width * 0.08, -2.5, 1.02),
        (width * 0.14, -1.5, 0.96),
        (width * 0.32, 3.5, 0.82),
    ];
    for (si, &(ox, oy, sc)) in sub_clusters.iter().enumerate() {
        let base = rot(ox, oy + 4.0);
        let rx = width * 0.24 * sc;
        let ry = height * 0.98 * sc;
        for k in 0..7 {
            let t = k as f64 / 6.0;
            let ang = -std::f64::consts::PI * (0.06 + t * 0.88) + tilt_rad;
            let len_j = rng.range(0.84, 1.12);
            let ex = base[0] + ang.cos() * rx * len_j;
            let ey = base[1] + ang.sin() * ry * len_j;
            // 针叶中段微弯，富于生机弹性
            let mx = base[0] + (ex - base[0]) * 0.55 + ang.sin() * 2.2;
            let my = base[1] + (ey - base[1]) * 0.48 - 1.8;
            out.push(json!({
                "points": bezier_pts(base, [mx, my], [mx + (ex - mx) * 0.5, my + (ey - my) * 0.5], [ex, ey], 6, 0.72, 0.48, 0.10),
                "start_frame": start_frame + 2 + (si as u32) + (k as u32 / 3),
                "draw_frames": 5,
                "size_px": 3.4 * S,
                "brush_name": "maobi-yanghao-wash",
                "pigment_type": "pine_soot",
                "tip_rgb": [12, 18, 16],
                "belly_rgb": [30, 40, 36],
                "tip_ink": 0.92,
                "belly_ink": 0.42,
                "water": 0.22,
                "evolve_steps": 1
            }));
        }
    }
}

fn main() {
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).ok();

    let mut ws = Workspace::in_memory(DocumentSettings::default())
        .with_assets_dir(Some(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets"
        ))));
    let doc_id = "song_ink_landscape";
    ws.create_document(NewDocument::new(doc_id, W as u32, H as u32), "agent:yanshi", "s_ink")
        .expect("create_document");

    let reg = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "agent:yanshi", "s_ink");
    let mut rng = Rng::new(11900512);
    let mut calls: Vec<Value> = Vec::new();

    // ========================================================================
    // 1. 电影级原生大气图层：轻雾拂日残阳（sun_disc）、流云断腰雾带（mist_far / mist_mid）、
    //    江面余晖微澜（sun_water_glow）、金石小篆朱砂闲章（cinnabar_seal）
    // ========================================================================
    // (a) 轻雾拂日残阳（多层温润朱砂晕染 + 轻云斜掠日轮下缘，摆脱生硬圆盘感）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "sun_disc", "name": "轻雾残阳" }));
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "sun_disc",
            "kind": "radial",
            "center": { "x": 986.0 * S, "y": 152.0 * S },
            "radius": 115.0 * S,
            "from": { "r": 212, "g": 94, "b": 64, "a": 102 },
            "to": { "r": 236, "g": 182, "b": 134, "a": 0 },
            "region": { "x": 830.0 * S, "y": 24.0 * S, "w": 310.0 * S, "h": 260.0 * S }
        }),
    );
    // 太阳本体用微错位双椭圆叠出手工矿彩晕边
    calls.push(ellipse_call("sun_disc", 955.0, 121.0, 62.0, 61.0, "#C44B34", 0.56));
    calls.push(ellipse_call("sun_disc", 960.0, 126.0, 52.0, 51.0, "#DC6E48", 0.44));
    // 一缕宣纸本色轻云柔雾轻拂日轮下缘（电影氛围点睛！）
    calls.push(ellipse_call("sun_disc", 912.0, 166.0, 148.0, 22.0, "#EEE7D6", 0.68));
    calls.push(ellipse_call("sun_disc", 948.0, 174.0, 122.0, 18.0, "#EEE7D6", 0.54));
    flush_batch(&reg, &mut ctx, &mut calls);
    must_call(&reg, &mut ctx, "add_filter", json!({ "layer_id": "sun_disc", "filter_name": "gaussian_blur", "params": { "sigma": 4.2 } }));

    // (b) 远山脚流云雾带（起伏不对称云团 + 柔渐变，自然托起群峰，杜绝平直裁切边）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "mist_far", "name": "远山流云" }));
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "mist_far",
            "kind": "linear",
            "angle": 90.0,
            "from": { "r": 238, "g": 231, "b": 214, "a": 0 },
            "to": { "r": 238, "g": 231, "b": 214, "a": 248 },
            "region": { "x": 0.0, "y": 334.0 * S, "w": W, "h": 92.0 * S }
        }),
    );
    // 起伏流云团（打破水平直线感）
    for &(cx, cy, rw, rh, op) in &[
        (560.0, 356.0, 240.0, 44.0, 0.72),
        (785.0, 344.0, 270.0, 48.0, 0.68),
        (1035.0, 354.0, 260.0, 42.0, 0.72),
        (1210.0, 360.0, 190.0, 38.0, 0.66),
    ] {
        calls.push(ellipse_call("mist_far", cx - rw * 0.5, cy - rh * 0.5, rw, rh, "#EEE7D6", op));
    }
    flush_batch(&reg, &mut ctx, &mut calls);
    must_call(&reg, &mut ctx, "add_filter", json!({ "layer_id": "mist_far", "filter_name": "gaussian_blur", "params": { "sigma": 12.0 } }));

    // (c) 中景江面流雾带 + 残阳水光极淡暖影
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "mist_mid", "name": "江面轻雾" }));
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "mist_mid",
            "kind": "linear",
            "angle": 90.0,
            "from": { "r": 238, "g": 231, "b": 214, "a": 0 },
            "to": { "r": 238, "g": 231, "b": 214, "a": 244 },
            "region": { "x": 0.0, "y": 408.0 * S, "w": W, "h": 68.0 * S }
        }),
    );
    for &(cx, cy, rw, rh, op) in &[
        (310.0, 426.0, 280.0, 36.0, 0.70),
        (510.0, 434.0, 240.0, 32.0, 0.68),
        (1060.0, 430.0, 310.0, 36.0, 0.72),
    ] {
        calls.push(ellipse_call("mist_mid", cx - rw * 0.5, cy - rh * 0.5, rw, rh, "#EEE7D6", op));
    }
    // 水面映照残阳的极淡暖赭色微光（增加画面冷暖层次）
    calls.push(ellipse_call("mist_mid", 865.0, 488.0, 240.0, 26.0, "#D89A74", 0.14));
    calls.push(ellipse_call("mist_mid", 910.0, 526.0, 160.0, 18.0, "#D89A74", 0.11));
    flush_batch(&reg, &mut ctx, &mut calls);
    must_call(&reg, &mut ctx, "add_filter", json!({ "layer_id": "mist_mid", "filter_name": "gaussian_blur", "params": { "sigma": 10.0 } }));

    // (d) 右下角金石残边朱砂小篆闲章（精致 34×34px 比例 + 圆润篆书弧笔 + 宣纸晕边）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "cinnabar_seal", "name": "朱砂闲章" }));
    let sx = 1178.0 * S;
    let sy = 606.0 * S;
    let sw = 34.0 * S;
    let sh = 34.0 * S;
    // 圆角金石朱文外框（微带自然残破）
    let border_d = format!(
        "M {:.1} {:.1} L {:.1} {:.1} Q {:.1} {:.1} {:.1} {:.1} L {:.1} {:.1} Q {:.1} {:.1} {:.1} {:.1} L {:.1} {:.1} Q {:.1} {:.1} {:.1} {:.1} L {:.1} {:.1} Q {:.1} {:.1} {:.1} {:.1} Z",
        sx + 4.0, sy,
        sx + sw - 4.0, sy,
        sx + sw, sy, sx + sw, sy + 4.0,
        sx + sw, sy + sh - 4.0,
        sx + sw, sy + sh, sx + sw - 4.0, sy + sh,
        sx + 4.0, sy + sh,
        sx, sy + sh, sx, sy + sh - 4.0,
        sx, sy + 4.0,
        sx, sy, sx + 4.0, sy,
    );
    calls.push(path_call("cinnabar_seal", &border_d, None, 0.86, Some(("#B42D24", 2.4))));
    // 印内圆转小篆朱文笔意（「寒江」简雅篆形）
    let seal_paths = [
        // 右侧「水/江」三点水圆弧
        format!("M {:.1} {:.1} Q {:.1} {:.1} {:.1} {:.1}", sx + sw * 0.68, sy + sh * 0.20, sx + sw * 0.78, sy + sh * 0.28, sx + sw * 0.68, sy + sh * 0.36),
        format!("M {:.1} {:.1} Q {:.1} {:.1} {:.1} {:.1}", sx + sw * 0.68, sy + sh * 0.44, sx + sw * 0.78, sy + sh * 0.52, sx + sw * 0.68, sy + sh * 0.60),
        format!("M {:.1} {:.1} Q {:.1} {:.1} {:.1} {:.1}", sx + sw * 0.68, sy + sh * 0.68, sx + sw * 0.76, sy + sh * 0.76, sx + sw * 0.64, sy + sh * 0.82),
        // 左侧「工」对称篆书
        format!("M {:.1} {:.1} L {:.1} {:.1}", sx + sw * 0.22, sy + sh * 0.24, sx + sw * 0.54, sy + sh * 0.24),
        format!("M {:.1} {:.1} L {:.1} {:.1}", sx + sw * 0.38, sy + sh * 0.24, sx + sw * 0.38, sy + sh * 0.78),
        format!("M {:.1} {:.1} L {:.1} {:.1}", sx + sw * 0.20, sy + sh * 0.78, sx + sw * 0.56, sy + sh * 0.78),
        // 中竖界格
        format!("M {:.1} {:.1} L {:.1} {:.1}", sx + sw * 0.59, sy + sh * 0.14, sx + sw * 0.59, sy + sh * 0.86),
    ];
    for d in &seal_paths {
        calls.push(path_call("cinnabar_seal", d, None, 0.86, Some(("#B42D24", 1.7))));
    }
    // 金石斑驳纸纤维透白点
    for _ in 0..18 {
        let px = rng.range(sx / S, (sx + sw) / S - 1.5);
        let py = rng.range(sy / S, (sy + sh) / S - 1.5);
        calls.push(ellipse_call("cinnabar_seal", px, py, rng.range(0.9, 2.0), rng.range(0.9, 1.8), "#EEE7D6", 0.76));
    }
    flush_batch(&reg, &mut ctx, &mut calls);
    must_call(&reg, &mut ctx, "add_filter", json!({ "layer_id": "cinnabar_seal", "filter_name": "gaussian_blur", "params": { "sigma": 0.65 } }));

    // ========================================================================
    // 2. 创建 1920×1080 Full HD 生宣水墨动画工程
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_animation",
        json!({
            "title": "寒江独钓・生宣水墨",
            "width": W as u32,
            "height": H as u32,
            "fps": 24,
            "total_frames": 144,
            "background_rgba": [238, 231, 214, 255],
            "paper_grain_strength": 0.32,
            "import_doc_layers": false,
            "camera_preset": {
                "kind": "slow_push_in",
                "start_zoom": 1.0,
                "end_zoom": 1.045
            },
            "post_process": {
                "bloom_strength": 0.05,
                "bloom_threshold": 0.86,
                "bloom_radius": 6,
                "filmic_tone_map": false,
                "warmth": 0.04,
                "saturation": 0.96,
                "contrast": 1.04,
                "vignette_strength": 0.17,
                "grain_strength": 0.015
            }
        }),
    );

    // 轻雾残阳（z=-40）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "sun_track",
            "name": "轻雾残阳",
            "kind": "bitmap",
            "z_index": -40,
            "parallax_factor": 0.06,
            "from_layer_id": "sun_disc",
            "auto_bleed_px": 2
        }),
    );

    // ========================================================================
    // 3. 远山花青湿墨云峰（ink_far_mountains）— 横扫层染，温润如玉，零竖条纹
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "ink_far_mountains",
            "name": "花青淡墨远山",
            "kind": "ink_physics",
            "z_index": -30,
            "parallax_factor": 0.14,
            "live_wet_bloom": true,
            "bloom_substeps_per_frame": 2
        }),
    );
    let mut far_strokes: Vec<Value> = Vec::new();
    push_velvet_mountain_range(
        &mut far_strokes,
        &[
            (545.0, 368.0),
            (635.0, 310.0),
            (698.0, 294.0),
            (758.0, 326.0),
            (836.0, 234.0),
            (896.0, 212.0),
            (968.0, 268.0),
            (1045.0, 286.0),
            (1136.0, 246.0),
            (1218.0, 282.0),
            (1278.0, 322.0),
        ],
        404.0,
        2,
        22,
        "hua_qing",
        [52, 66, 78],
        [134, 144, 148],
        0.24,
        0.11,
        0.93,
        4,
        5,
        true,
        &mut rng,
    );
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_far_mountains", "strokes": far_strokes }));

    // 远山流云遮罩（z=-25）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "mist_far_track",
            "name": "远山流云留白",
            "kind": "bitmap",
            "z_index": -25,
            "parallax_factor": 0.18,
            "from_layer_id": "mist_far",
            "auto_bleed_px": 0
        }),
    );

    // ========================================================================
    // 4. 中景浅绛层峦（ink_mid_peaks）— 横向淡赭石润染 + 披麻皴 + 右岸米点苔
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "ink_mid_peaks",
            "name": "中景浅绛层峦",
            "kind": "ink_physics",
            "z_index": -20,
            "parallax_factor": 0.30,
            "live_wet_bloom": true,
            "bloom_substeps_per_frame": 2
        }),
    );
    let mut mid_strokes: Vec<Value> = Vec::new();
    // 左中景山岭（横向层染 + 披麻斜皴）
    push_velvet_mountain_range(
        &mut mid_strokes,
        &[
            (182.0, 412.0),
            (272.0, 344.0),
            (352.0, 326.0),
            (428.0, 358.0),
            (500.0, 346.0),
            (592.0, 418.0),
        ],
        452.0,
        10,
        22,
        "pine_soot",
        [34, 42, 46],
        [98, 106, 110],
        0.34,
        0.15,
        0.86,
        3,
        4,
        true,
        &mut rng,
    );
    // 左中景山腰温润浅绛赭石横染（柔和云染，彻底告别竖条斑马纹！）
    push_velvet_mountain_range(
        &mut mid_strokes,
        &[
            (234.0, 386.0),
            (344.0, 366.0),
            (448.0, 380.0),
            (536.0, 412.0),
        ],
        444.0,
        18,
        16,
        "zhe_shi",
        [140, 102, 70],
        [182, 152, 118],
        0.22,
        0.11,
        0.90,
        3,
        3,
        false,
        &mut rng,
    );
    // 右侧低平远岸沙洲（温润卧坡 + 山脊米点苔）
    push_velvet_mountain_range(
        &mut mid_strokes,
        &[
            (896.0, 438.0),
            (986.0, 404.0),
            (1078.0, 390.0),
            (1168.0, 384.0),
            (1278.0, 402.0),
        ],
        454.0,
        16,
        20,
        "pine_soot",
        [28, 36, 40],
        [90, 98, 102],
        0.38,
        0.16,
        0.84,
        3,
        4,
        true,
        &mut rng,
    );
    for &(tx, ty, sf) in &[
        (986.0, 400.0, 34u32),
        (1020.0, 394.0, 35),
        (1056.0, 388.0, 36),
        (1092.0, 384.0, 37),
        (1134.0, 380.0, 38),
        (1176.0, 380.0, 39),
        (1216.0, 386.0, 40),
    ] {
        mid_strokes.push(json!({
            "points": polyline_pts(&[(tx - 7.0, ty + 1.5, 0.50), (tx, ty - 2.0, 0.85), (tx + 7.0, ty + 1.0, 0.35)], 4),
            "start_frame": sf, "draw_frames": 5, "size_px": 9.5 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [18, 22, 24], "belly_rgb": [50, 56, 58],
            "tip_ink": 0.68, "belly_ink": 0.30, "water": 0.46, "evolve_steps": 1
        }));
    }
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_mid_peaks", "strokes": mid_strokes }));

    // 江面流雾遮罩（z=-15）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "mist_mid_track",
            "name": "江面轻雾留白",
            "kind": "bitmap",
            "z_index": -15,
            "parallax_factor": 0.36,
            "from_layer_id": "mist_mid",
            "auto_bleed_px": 0
        }),
    );

    // ========================================================================
    // 5. 马远《水图》笔意江面微澜（ink_river_wash）— 轻灵细波，告别呆板虚线！
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "ink_river_wash",
            "name": "江面清波微澜",
            "kind": "ink_physics",
            "z_index": -10,
            "parallax_factor": 0.48,
            "live_wet_bloom": true,
            "bloom_substeps_per_frame": 1
        }),
    );
    let mut river_strokes: Vec<Value> = Vec::new();
    for &(x0, y0, len, amp, sz, sf, ink) in &[
        (455.0, 496.0, 145.0, 2.2, 2.8, 24u32, 0.30),
        (540.0, 504.0, 96.0, -1.8, 2.2, 27, 0.24),
        (890.0, 508.0, 138.0, 2.0, 2.6, 30, 0.28),
        (960.0, 518.0, 110.0, -1.6, 2.2, 33, 0.24),
        (560.0, 622.0, 165.0, 2.4, 3.0, 38, 0.30),
        (680.0, 634.0, 128.0, -2.0, 2.4, 41, 0.24),
        (830.0, 626.0, 118.0, 1.8, 2.4, 44, 0.22),
    ] {
        river_strokes.push(json!({
            "points": bezier_pts(
                [x0, y0],
                [x0 + len * 0.33, y0 + amp],
                [x0 + len * 0.66, y0 - amp],
                [x0 + len, y0],
                22,
                0.12,
                0.78,
                0.10,
            ),
            "start_frame": sf, "draw_frames": 8, "size_px": sz * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "hua_qing",
            "tip_rgb": [58, 70, 78], "belly_rgb": [132, 140, 144],
            "tip_ink": ink, "belly_ink": ink * 0.42, "water": 0.78, "evolve_steps": 2
        }));
    }
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_river_wash", "strokes": river_strokes }));

    // ========================================================================
    // 6. 近景马远「一角」棱角石台悬崖、虬曲老松、自然松针盘与崖畔枯草（ink_cliff_and_pine）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "ink_cliff_and_pine",
            "name": "近景岩崖苍松",
            "kind": "ink_physics",
            "z_index": 10,
            "parallax_factor": 0.88,
            "live_wet_bloom": true,
            "bloom_substeps_per_frame": 2
        }),
    );
    let mut cliff_pine: Vec<Value> = Vec::new();

    // 棱角分明的马远石台外廓（平顶石阶 + 峭壁折角，告别圆墩馒头形）
    let cliff_top_edge: &[(f64, f64)] = &[
        (2.0, 496.0),
        (64.0, 482.0),
        (132.0, 490.0),
        (198.0, 484.0),
        (238.0, 502.0),
        (256.0, 548.0),
        (294.0, 582.0),
        (318.0, 646.0),
        (356.0, 718.0),
    ];
    // 岩崖底层浑厚湿墨铺底（深浅有致，左下略退淡留透气感）
    for &(x0, y0, x1, y1, sz, sf, ink) in &[
        (12.0, 514.0, 224.0, 518.0, 56.0, 14u32, 0.44),
        (10.0, 566.0, 266.0, 588.0, 68.0, 16, 0.54),
        (8.0, 632.0, 308.0, 658.0, 78.0, 18, 0.58),
        (6.0, 692.0, 344.0, 708.0, 74.0, 20, 0.50),
    ] {
        cliff_pine.push(json!({
            "points": bezier_pts([x0, y0], [x0 + (x1 - x0) * 0.35, y0 + 3.0], [x0 + (x1 - x0) * 0.70, y1 - 3.0], [x1, y1], 24, 0.88, 0.96, 0.46),
            "start_frame": sf, "draw_frames": 12, "size_px": sz * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [24, 28, 32], "belly_rgb": [74, 80, 84],
            "tip_ink": ink, "belly_ink": ink * 0.48, "water": 0.74, "evolve_steps": 3
        }));
    }
    // 斧劈皴斜向切面（12 道斜 48° 侧锋干湿相间，亮暗石面交错）
    for i in 0..12 {
        let u = i as f64 / 11.0;
        let f_idx = u * (cliff_top_edge.len() - 1) as f64;
        let idx = (f_idx.floor() as usize).min(cliff_top_edge.len() - 2);
        let frac = f_idx - idx as f64;
        let sx = cliff_top_edge[idx].0 + (cliff_top_edge[idx + 1].0 - cliff_top_edge[idx].0) * frac;
        let sy = cliff_top_edge[idx].1 + (cliff_top_edge[idx + 1].1 - cliff_top_edge[idx].1) * frac;

        let dx = rng.range(-108.0, -56.0);
        let dy = rng.range(108.0, 182.0);
        let ex = (sx + dx).clamp(2.0, 350.0);
        let ey = (sy + dy).clamp(530.0, 718.0);
        let is_shadow = i % 2 == 0;
        let ink_v = if is_shadow { rng.range(0.66, 0.86) } else { rng.range(0.34, 0.52) };
        let water_v = if is_shadow { rng.range(0.26, 0.38) } else { rng.range(0.48, 0.62) };
        cliff_pine.push(json!({
            "points": polyline_pts(&[(sx, sy + 6.0, 0.86), ((sx + ex) * 0.5, (sy + ey) * 0.5, 0.68), (ex, ey, 0.22)], 8),
            "start_frame": 18 + (i as u32),
            "draw_frames": 10,
            "size_px": rng.range(22.0, 34.0) * S,
            "brush_name": "maobi-yanghao-wash",
            "pigment_type": "pine_soot",
            "tip_rgb": [14, 16, 18],
            "belly_rgb": [54, 58, 60],
            "tip_ink": ink_v,
            "belly_ink": ink_v * 0.44,
            "water": water_v,
            "evolve_steps": 1
        }));
    }
    // 石台受光顶面淡赭石暖染
    cliff_pine.push(json!({
        "points": polyline_pts(&[(12.0, 500.0, 0.74), (98.0, 492.0, 0.86), (186.0, 494.0, 0.72), (236.0, 512.0, 0.42)], 8),
        "start_frame": 24, "draw_frames": 12, "size_px": 24.0 * S,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "zhe_shi",
        "tip_rgb": [132, 96, 64], "belly_rgb": [172, 140, 108],
        "tip_ink": 0.36, "belly_ink": 0.18, "water": 0.72, "evolve_steps": 2
    }));
    // 岩崖焦墨枯笔石骨折线
    let edge_anchors: Vec<(f64, f64, f64)> = cliff_top_edge
        .iter()
        .enumerate()
        .map(|(k, &(x, y))| (x, y, if k % 2 == 0 { 0.84 } else { 0.54 }))
        .collect();
    cliff_pine.push(json!({
        "points": polyline_pts(&edge_anchors, 7),
        "start_frame": 28, "draw_frames": 14, "size_px": 10.5 * S,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [12, 14, 16], "belly_rgb": [38, 40, 42],
        "tip_ink": 0.94, "belly_ink": 0.40, "water": 0.24, "evolve_steps": 1
    }));
    // 崖畔数茎风中兰草/枯苇（灵动小笔打破大墨块沉闷感）
    for &(gx, gy, dx, dy, sf) in &[
        (188.0, 486.0, 26.0, -34.0, 34u32),
        (194.0, 486.0, 38.0, -24.0, 35),
        (182.0, 488.0, -14.0, -28.0, 36),
        (246.0, 526.0, 28.0, -22.0, 37),
        (252.0, 532.0, 34.0, -10.0, 38),
    ] {
        cliff_pine.push(json!({
            "points": bezier_pts([gx, gy], [gx + dx * 0.45, gy + dy * 0.72], [gx + dx * 0.82, gy + dy * 0.96], [gx + dx, gy + dy], 10, 0.72, 0.45, 0.08),
            "start_frame": sf, "draw_frames": 6, "size_px": 3.0 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [16, 20, 20], "belly_rgb": [46, 52, 50],
            "tip_ink": 0.88, "belly_ink": 0.36, "water": 0.26, "evolve_steps": 1
        }));
    }

    // (b) 苍松虬曲主干（深扎岩隙 + 盘根错节）
    cliff_pine.push(json!({
        "points": polyline_pts(
            &[
                (122.0, 544.0, 1.0),
                (114.0, 492.0, 0.98),
                (106.0, 442.0, 0.92),
                (118.0, 388.0, 0.86),
                (156.0, 338.0, 0.80),
                (212.0, 294.0, 0.72),
                (268.0, 268.0, 0.58),
            ],
            10,
        ),
        "start_frame": 34, "draw_frames": 20, "size_px": 27.0 * S,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [14, 16, 18], "belly_rgb": [46, 48, 50],
        "tip_ink": 0.95, "belly_ink": 0.50, "water": 0.30, "evolve_steps": 1
    }));
    // 探海横枝
    cliff_pine.push(json!({
        "points": polyline_pts(
            &[
                (208.0, 296.0, 0.82),
                (274.0, 272.0, 0.72),
                (334.0, 286.0, 0.62),
                (398.0, 264.0, 0.46),
                (466.0, 252.0, 0.24),
            ],
            9,
        ),
        "start_frame": 44, "draw_frames": 18, "size_px": 15.0 * S,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [14, 16, 18], "belly_rgb": [42, 44, 46],
        "tip_ink": 0.94, "belly_ink": 0.46, "water": 0.26, "evolve_steps": 1
    }));
    // 上挑高枝
    cliff_pine.push(json!({
        "points": polyline_pts(
            &[
                (158.0, 336.0, 0.76),
                (144.0, 282.0, 0.68),
                (176.0, 224.0, 0.54),
                (238.0, 188.0, 0.32),
            ],
            8,
        ),
        "start_frame": 48, "draw_frames": 16, "size_px": 13.0 * S,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [14, 16, 18], "belly_rgb": [42, 44, 46],
        "tip_ink": 0.93, "belly_ink": 0.44, "water": 0.26, "evolve_steps": 1
    }));
    // 左侧回探小枝
    cliff_pine.push(json!({
        "points": polyline_pts(
            &[
                (118.0, 386.0, 0.70),
                (82.0, 354.0, 0.54),
                (44.0, 344.0, 0.26),
            ],
            7,
        ),
        "start_frame": 50, "draw_frames": 12, "size_px": 10.5 * S,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [16, 18, 20], "belly_rgb": [44, 46, 48],
        "tip_ink": 0.92, "belly_ink": 0.42, "water": 0.26, "evolve_steps": 1
    }));
    // 下垂副枝
    cliff_pine.push(json!({
        "points": polyline_pts(
            &[
                (292.0, 278.0, 0.64),
                (332.0, 308.0, 0.46),
                (378.0, 314.0, 0.22),
            ],
            7,
        ),
        "start_frame": 52, "draw_frames": 12, "size_px": 9.5 * S,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [16, 18, 20], "belly_rgb": [44, 46, 48],
        "tip_ink": 0.92, "belly_ink": 0.40, "water": 0.26, "evolve_steps": 1
    }));

    // (c) 7 组富有自然倾角的马远苍松针叶簇（错落大小、随风微倾）
    let pine_pads: &[(f64, f64, f64, f64, f64, u32)] = &[
        (220.0, 186.0, 134.0, 36.0, -0.06, 56),
        (144.0, 234.0, 104.0, 28.0, -0.10, 58),
        (288.0, 256.0, 128.0, 34.0, 0.04, 60),
        (398.0, 254.0, 138.0, 36.0, -0.05, 62),
        (472.0, 246.0, 92.0, 25.0, -0.08, 64),
        (54.0, 338.0, 98.0, 27.0, 0.11, 60),
        (376.0, 308.0, 86.0, 23.0, 0.07, 66),
    ];
    for &(cx, cy, w, h, tilt, sf) in pine_pads {
        push_natural_pine_canopy(&mut cliff_pine, cx, cy, w, h, tilt, sf, &mut rng);
    }
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_cliff_and_pine", "strokes": cliff_pine }));

    // ========================================================================
    // 7. 纯毛笔湿墨孤舟与蓑笠翁（solitary_boat）+ 写意墨雁 + 寒江微雪 + 朱砂闲章
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "solitary_boat",
            "name": "孤舟蓑笠翁",
            "kind": "ink_physics",
            "z_index": 18,
            "parallax_factor": 0.68,
            "live_wet_bloom": true,
            "bloom_substeps_per_frame": 1,
            "keyframes": [
                { "frame": 0,   "tx": 105.0 * S, "ty": 0.0,       "easing": "ease_in_out_cubic" },
                { "frame": 72,  "tx": 12.0 * S,  "ty": 3.5 * S,   "easing": "ease_in_out_cubic" },
                { "frame": 143, "tx": -78.0 * S, "ty": -1.5 * S,  "easing": "ease_in_out_cubic" }
            ]
        }),
    );
    let boat_strokes = json!([
        {
            "points": bezier_pts([688.0, 565.0], [748.0, 571.0], [822.0, 569.0], [872.0, 563.0], 22, 0.25, 0.85, 0.20),
            "start_frame": 0, "draw_frames": 1, "size_px": 14.0 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "hua_qing",
            "tip_rgb": [62, 68, 72], "belly_rgb": [132, 138, 140],
            "tip_ink": 0.22, "belly_ink": 0.10, "water": 0.92, "evolve_steps": 3
        },
        {
            "points": bezier_pts([648.0, 570.0], [732.0, 574.0], [818.0, 573.0], [898.0, 568.0], 24, 0.14, 0.68, 0.12),
            "start_frame": 0, "draw_frames": 1, "size_px": 2.8 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [42, 46, 48], "belly_rgb": [108, 112, 114],
            "tip_ink": 0.40, "belly_ink": 0.16, "water": 0.68, "evolve_steps": 2
        },
        // 乌篷船身
        {
            "points": bezier_pts([682.0, 545.0], [728.0, 562.0], [826.0, 562.0], [884.0, 542.0], 26, 0.30, 1.0, 0.26),
            "start_frame": 0, "draw_frames": 1, "size_px": 12.0 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [16, 18, 20], "belly_rgb": [48, 50, 52],
            "tip_ink": 0.96, "belly_ink": 0.56, "water": 0.36, "evolve_steps": 1
        },
        // 舟尾淡赭竹篷
        {
            "points": bezier_pts([772.0, 548.0], [790.0, 528.0], [824.0, 528.0], [844.0, 547.0], 20, 0.65, 0.96, 0.65),
            "start_frame": 0, "draw_frames": 1, "size_px": 17.5 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "zhe_shi",
            "tip_rgb": [126, 92, 62], "belly_rgb": [168, 138, 106],
            "tip_ink": 0.54, "belly_ink": 0.28, "water": 0.66, "evolve_steps": 2
        },
        {
            "points": bezier_pts([769.0, 548.0], [786.0, 522.0], [826.0, 522.0], [846.0, 548.0], 20, 0.40, 0.82, 0.38),
            "start_frame": 0, "draw_frames": 1, "size_px": 3.8 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [18, 20, 22], "belly_rgb": [50, 52, 54],
            "tip_ink": 0.90, "belly_ink": 0.44, "water": 0.30, "evolve_steps": 1
        },
        // 蓑笠翁
        {
            "points": polyline_pts(&[(728.0, 548.0, 0.85), (738.0, 530.0, 0.96), (748.0, 548.0, 0.82)], 6),
            "start_frame": 0, "draw_frames": 1, "size_px": 17.5 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [20, 22, 24], "belly_rgb": [56, 58, 60],
            "tip_ink": 0.92, "belly_ink": 0.52, "water": 0.38, "evolve_steps": 1
        },
        // 宽檐斗笠
        {
            "points": bezier_pts([715.0, 522.0], [728.0, 513.0], [746.0, 513.0], [760.0, 522.0], 16, 0.35, 0.92, 0.35),
            "start_frame": 0, "draw_frames": 1, "size_px": 9.0 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "zhe_shi",
            "tip_rgb": [138, 98, 62], "belly_rgb": [176, 142, 104],
            "tip_ink": 0.72, "belly_ink": 0.38, "water": 0.52, "evolve_steps": 1
        },
        {
            "points": bezier_pts([714.0, 522.0], [728.0, 512.0], [746.0, 512.0], [761.0, 522.0], 16, 0.28, 0.76, 0.28),
            "start_frame": 0, "draw_frames": 1, "size_px": 3.0 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [18, 20, 22], "belly_rgb": [48, 50, 52],
            "tip_ink": 0.90, "belly_ink": 0.42, "water": 0.26, "evolve_steps": 1
        },
        // 细长钓竿与垂丝
        {
            "points": bezier_pts([728.0, 536.0], [696.0, 518.0], [662.0, 506.0], [628.0, 502.0], 20, 0.78, 0.48, 0.14),
            "start_frame": 0, "draw_frames": 1, "size_px": 2.8 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [18, 20, 22], "belly_rgb": [48, 50, 52],
            "tip_ink": 0.92, "belly_ink": 0.40, "water": 0.24, "evolve_steps": 1
        },
        {
            "points": polyline_pts(&[(628.0, 502.0, 0.35), (627.5, 536.0, 0.30), (627.0, 568.0, 0.25)], 6),
            "start_frame": 0, "draw_frames": 1, "size_px": 1.4 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [44, 46, 48], "belly_rgb": [92, 96, 98],
            "tip_ink": 0.50, "belly_ink": 0.20, "water": 0.36, "evolve_steps": 1
        },
        // 船尾暖红船灯
        {
            "points": [[855.0 * S, 538.0 * S, 0.85], [856.5 * S, 538.5 * S, 0.85]],
            "start_frame": 0, "draw_frames": 1, "size_px": 8.5 * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "yan_zhi",
            "tip_rgb": [204, 64, 44], "belly_rgb": [228, 118, 86],
            "tip_ink": 0.68, "belly_ink": 0.32, "water": 0.78, "evolve_steps": 2
        }
    ]);
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "solitary_boat", "strokes": boat_strokes }));

    // 长空墨雁
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "ink_cranes",
            "name": "长空墨雁",
            "kind": "ink_physics",
            "z_index": 24,
            "parallax_factor": 0.45,
            "live_wet_bloom": true,
            "bloom_substeps_per_frame": 1,
            "keyframes": [
                { "frame": 66,  "tx": 24.0 * S,  "ty": 6.0 * S,   "easing": "linear" },
                { "frame": 143, "tx": -48.0 * S, "ty": -14.0 * S, "easing": "linear" }
            ]
        }),
    );
    let mut crane_strokes: Vec<Value> = Vec::new();
    for &(bx, by, sc, sf) in &[
        (775.0_f64, 146.0_f64, 1.0_f64, 68u32),
        (838.0, 178.0, 0.82, 74),
        (896.0, 156.0, 0.68, 80),
    ] {
        crane_strokes.push(json!({
            "points": polyline_pts(&[(bx - 22.0 * sc, by - 8.0 * sc, 0.18), (bx - 10.0 * sc, by - 12.0 * sc, 0.78), (bx, by, 0.88)], 4),
            "start_frame": sf, "draw_frames": 8, "size_px": 6.2 * sc * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [20, 22, 24], "belly_rgb": [54, 58, 60],
            "tip_ink": 0.90, "belly_ink": 0.44, "water": 0.42, "evolve_steps": 1
        }));
        crane_strokes.push(json!({
            "points": polyline_pts(&[(bx, by, 0.88), (bx + 11.0 * sc, by - 10.0 * sc, 0.74), (bx + 24.0 * sc, by - 4.0 * sc, 0.16)], 4),
            "start_frame": sf + 2, "draw_frames": 8, "size_px": 6.0 * sc * S,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [20, 22, 24], "belly_rgb": [54, 58, 60],
            "tip_ink": 0.88, "belly_ink": 0.42, "water": 0.42, "evolve_steps": 1
        }));
    }
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_cranes", "strokes": crane_strokes }));

    // 寒江细雪微岚
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "river_mist_snow",
            "name": "寒江细雪微岚",
            "kind": "particles",
            "z_index": 28,
            "blend_mode": "src_over",
            "particle_kind": "snow",
            "count": 34,
            "color": "#FAF6EC",
            "secondary_color": "#E6DFCE",
            "min_size": 2.2,
            "max_size": 5.4,
            "speed_px_per_sec": 20.0,
            "drift_x": -18.0,
            "drift_y": 10.0
        }),
    );

    // 末段淡入朱砂闲章
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "seal_stamp",
            "name": "朱砂闲章",
            "kind": "bitmap",
            "z_index": 36,
            "parallax_factor": 1.0,
            "from_layer_id": "cinnabar_seal",
            "auto_bleed_px": 2,
            "keyframes": [
                { "frame": 0,   "opacity": 0.0, "easing": "linear" },
                { "frame": 94,  "opacity": 0.0, "easing": "ease_in_out_cubic" },
                { "frame": 116, "opacity": 0.95, "easing": "linear" }
            ]
        }),
    );

    let st = must_call(
        &reg,
        &mut ctx,
        "get_animation_state",
        json!({ "sync_doc_layers": true, "audit_collisions": true }),
    );
    println!(
        "[STATE] tracks={} synced={} grade={} warnings={} collisions={}",
        st["tracks"].as_array().map(|a| a.len()).unwrap_or(0),
        st["synced_doc_layers"],
        st["diagnostics"]["performance_grade"],
        st["diagnostics"]["layout_warnings"],
        st["diagnostics"]["visual_collisions"]
    );

    let mp4_path = out_dir.join("mcp_song_ink_landscape.mp4");
    let qa_path = out_dir.join("mcp_song_ink_landscape_qa_sheet.png");
    let t0 = std::time::Instant::now();
    let exp = must_call(
        &reg,
        &mut ctx,
        "export_animation_video",
        json!({
            "output_path": mp4_path.to_string_lossy(),
            "qa_sheet_path": qa_path.to_string_lossy(),
            "sync_doc_layers": true,
            "crf": 12,
            "auto_foley": true,
            "foley_ambience": "bamboo_wind",
            "foley_cues": [
                { "kind": "water_ripple", "time_sec": 0.65, "gain": 0.36, "pitch": 0.92, "pan": 0.20 },
                { "kind": "jade_chime", "time_sec": 2.15, "gain": 0.42, "pitch": 1.04, "pan": -0.15 },
                { "kind": "harbor_bell", "time_sec": 3.80, "gain": 0.38, "pitch": 0.88, "pan": 0.25 },
                { "kind": "water_ripple", "time_sec": 5.05, "gain": 0.34, "pitch": 0.95, "pan": -0.10 }
            ]
        }),
    );
    println!(
        "[EXPORT] done in {:.2}s -> mp4={} qa_sheet={} foley={} audio_tracks={}",
        t0.elapsed().as_secs_f32(),
        exp["output_path"],
        exp["qa_sheet_path"],
        exp["foley_cues_count"],
        exp["audio_tracks_count"]
    );
}
