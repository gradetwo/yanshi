//! 纯原生偃师国画水墨动画：《寒江独钓・生宣水墨》 (1280×720, 24fps, 6.0s, 144 frames)
//!
//! 100% 由偃师原生双相流体毛笔物理引擎（`ink_physics` + `live_wet_bloom` 生宣实时湿墨晕染）、
//! 宣纸纤维肌理（`paper_grain_strength`）、原生云雾留白层、原生孤舟与朱砂闲章及 `yanshi-animation` 合成器驱动，
//! 零外部/AI 位图导入：
//! - 南宋马远/夏圭「一角半边」构图，大面积生宣留白与薄雾残阳
//! - `ink_far_mountains`：羊毫大水花青淡墨远山层叠铺染，云雾留白层自然托底化入虚空
//! - `ink_mid_peaks`：松烟+赭石中景浅绛层峦，多笔斜扫披麻/斧劈皴山体 + 远岸沙洲米点苔
//! - `ink_cliff_and_pine`：左下角马远式斧劈皴棱角岩崖、虬曲老松干与层叠平展松针盘
//! - `ink_boat`：一叶乌篷孤舟与蓑笠渔翁，随寒江微风泛波缓行
//! - `ink_cranes`：右上留白处三只写意墨雁掠空
//! - `cinnabar_seal`：末段淡入的右下角斑驳朱砂闲章 + `Auto-Foley` 竹风/古刹钟声/涟漪音效

use serde_json::{json, Value};
use std::path::PathBuf;
use yanshi_server::document::{DocumentSettings, NewDocument};
use yanshi_server::service::Workspace;
use yanshi_server::tools::{ToolContext, ToolRegistry};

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

/// 沿三次贝塞尔曲线高密度采样毛笔压力点列（消除宽笔触阶梯纹）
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
        let x = u * u * u * p0[0]
            + 3.0 * u * u * t * p1[0]
            + 3.0 * u * t * t * p2[0]
            + t * t * t * p3[0];
        let y = u * u * u * p0[1]
            + 3.0 * u * u * t * p1[1]
            + 3.0 * u * t * t * p2[1]
            + t * t * t * p3[1];
        let pr = if t < 0.5 {
            pr0 + (pr_mid - pr0) * (t * 2.0)
        } else {
            pr_mid + (pr1 - pr_mid) * ((t - 0.5) * 2.0)
        };
        out.push([x.clamp(2.0, 1278.0), y.clamp(2.0, 718.0), pr.clamp(0.08, 1.0)]);
    }
    out
}

/// 沿折线高密度采样（用于苍劲棱角的山脊、岩崖、虬松折枝）
fn polyline_pts(anchors: &[(f64, f64, f64)], subdivs: usize) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    for seg in anchors.windows(2) {
        let (x0, y0, p0) = seg[0];
        let (x1, y1, p1) = seg[1];
        for i in 0..subdivs {
            let t = i as f64 / subdivs as f64;
            out.push([
                (x0 + (x1 - x0) * t).clamp(2.0, 1278.0),
                (y0 + (y1 - y0) * t).clamp(2.0, 718.0),
                (p0 + (p1 - p0) * t).clamp(0.08, 1.0),
            ]);
        }
    }
    if let Some(&(x, y, p)) = anchors.last() {
        out.push([x.clamp(2.0, 1278.0), y.clamp(2.0, 718.0), p.clamp(0.08, 1.0)]);
    }
    out
}

fn soft_stroke(
    layer_id: &str,
    pts: Vec<[f64; 3]>,
    rgba: [u8; 4],
    size: f64,
    hardness: f64,
    opacity: f64,
) -> Value {
    json!({
        "tool": "draw_stroke",
        "arguments": {
            "layer_id": layer_id,
            "data": {
                "points": pts,
                "size": size,
                "color": [rgba[0], rgba[1], rgba[2], rgba[3]],
                "hardness": hardness,
                "opacity": opacity,
                "smooth": true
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
        data["stroke_width"] = json!(sw);
    }
    json!({
        "tool": "draw_shape",
        "arguments": { "layer_id": layer_id, "data": data }
    })
}

fn rect_call(layer_id: &str, x: f64, y: f64, w: f64, h: f64, color: &str, opacity: f64) -> Value {
    json!({
        "tool": "draw_shape",
        "arguments": {
            "layer_id": layer_id,
            "data": {
                "geometry": { "kind": "rect", "bbox": [x, y, w, h] },
                "color": color,
                "opacity": opacity
            }
        }
    })
}

/// 生成一组由山脊斜向下铺展至云雾底线的传统水墨山体（杜绝悬浮香肠弧！）
#[allow(clippy::too_many_arguments)]
fn push_mountain_mass(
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
    wash_size: f64,
    with_crest_line: bool,
    rng: &mut Rng,
) {
    // 1) 从山脊线斜向下扫至平直云雾底线（多道紧密侧锋叠染，山体厚实且底部齐平）
    let n_sweeps = ridge.len().saturating_sub(1).max(1) * 4;
    for i in 0..=n_sweeps {
        let u = i as f64 / n_sweeps as f64;
        let f_idx = u * (ridge.len() - 1) as f64;
        let idx = (f_idx.floor() as usize).min(ridge.len() - 2);
        let frac = f_idx - idx as f64;
        let rx = ridge[idx].0 + (ridge[idx + 1].0 - ridge[idx].0) * frac;
        let ry = ridge[idx].1 + (ridge[idx + 1].1 - ridge[idx].1) * frac;

        // 沿山坡略微斜向右下方拖笔至雾底线，笔压渐轻自然淡出
        let slope_dx = rng.range(-6.0, 14.0);
        let end_y = base_y + rng.range(-6.0, 8.0);
        if end_y <= ry + 10.0 {
            continue;
        }
        let mid_x = rx + slope_dx * 0.45 + rng.range(-5.0, 5.0);
        let mid_y = ry + (end_y - ry) * 0.52;
        let pts = bezier_pts(
            [rx, ry + 4.0],
            [mid_x, mid_y - 8.0],
            [rx + slope_dx * 0.78, mid_y + 12.0],
            [rx + slope_dx, end_y],
            14,
            0.78,
            0.62,
            0.14,
        );
        let sf = start_frame + ((u * (draw_frames.saturating_sub(4)) as f64) as u32);
        let df = (draw_frames / 3).clamp(1, 14);
        // 越靠近山腰底部墨色越淡
        let ink_jitter = rng.range(0.84, 1.12);
        out.push(json!({
            "points": pts,
            "start_frame": sf,
            "draw_frames": df,
            "size_px": wash_size * rng.range(0.88, 1.15),
            "brush_name": "maobi-yanghao-wash",
            "pigment_type": pigment,
            "tip_rgb": tip_rgb,
            "belly_rgb": belly_rgb,
            "tip_ink": (tip_ink * ink_jitter).clamp(0.08, 0.95),
            "belly_ink": (belly_ink * ink_jitter).clamp(0.05, 0.70),
            "water": water,
            "evolve_steps": evolve_steps
        }));
    }

    // 2) 山脊棱线勾勒（刚柔并济，确立山峰骨法轮廓）
    if with_crest_line {
        let anchors: Vec<(f64, f64, f64)> = ridge
            .iter()
            .enumerate()
            .map(|(k, &(x, y))| {
                let t = k as f64 / (ridge.len() - 1).max(1) as f64;
                let pr = 0.25 + 0.65 * (std::f64::consts::PI * t).sin();
                (x, y, pr)
            })
            .collect();
        out.push(json!({
            "points": polyline_pts(&anchors, 7),
            "start_frame": start_frame + (draw_frames / 4),
            "draw_frames": (draw_frames / 2).clamp(1, 18),
            "size_px": (wash_size * 0.34).clamp(10.0, 22.0),
            "brush_name": "maobi-yanghao-wash",
            "pigment_type": pigment,
            "tip_rgb": [
                tip_rgb[0].saturating_sub(10),
                tip_rgb[1].saturating_sub(10),
                tip_rgb[2].saturating_sub(10)
            ],
            "belly_rgb": belly_rgb,
            "tip_ink": (tip_ink * 1.25).clamp(0.18, 0.92),
            "belly_ink": (belly_ink * 1.05).clamp(0.08, 0.55),
            "water": (water - 0.14).clamp(0.32, 0.88),
            "evolve_steps": evolve_steps.min(2)
        }));
    }
}

/// 生成马远式「平展层叠松针盘」（宽扁半月/伞盖形松针集群，绝非小毛球！）
fn push_pine_canopy_pad(
    out: &mut Vec<Value>,
    cx: f64,
    cy: f64,
    width: f64,
    height: f64,
    start_frame: u32,
    rng: &mut Rng,
) {
    // 1) 扁平湿墨花青松荫底韵（沿松盘底部平铺）
    let p_left = [cx - width * 0.44, cy + 2.0];
    let p_right = [cx + width * 0.44, cy + 2.0];
    out.push(json!({
        "points": bezier_pts(
            p_left,
            [cx - width * 0.18, cy - height * 0.38],
            [cx + width * 0.18, cy - height * 0.38],
            p_right,
            18,
            0.55,
            0.95,
            0.55,
        ),
        "start_frame": start_frame,
        "draw_frames": 10,
        "size_px": height * 0.92,
        "brush_name": "maobi-yanghao-wash",
        "pigment_type": "hua_qing",
        "tip_rgb": [26, 46, 42],
        "belly_rgb": [68, 88, 80],
        "tip_ink": 0.42,
        "belly_ink": 0.22,
        "water": 0.84,
        "evolve_steps": 2
    }));

    // 2) 横向并列 3 组紧密交叠的扁扇松针束，每束 7 枚细劲浓墨松针（横向舒展、底缘平齐）
    let sub_offsets: &[(f64, f64, f64)] = &[
        (-width * 0.28, 3.0, 0.86),
        (0.0, -3.5, 1.04),
        (width * 0.28, 2.5, 0.88),
    ];
    for (si, &(ox, oy, sc)) in sub_offsets.iter().enumerate() {
        let bx = cx + ox;
        let by = cy + oy + 4.0;
        let rx = width * 0.28 * sc;
        let ry = height * 0.96 * sc;
        for k in 0..7 {
            let t = k as f64 / 6.0;
            let ang = -std::f64::consts::PI * (0.08 + t * 0.84);
            let jitter = rng.range(0.86, 1.10);
            let ex = bx + ang.cos() * rx * jitter;
            let ey = by + ang.sin() * ry * jitter;
            out.push(json!({
                "points": [
                    [bx, by, 0.72],
                    [bx + (ex - bx) * 0.55, by + (ey - by) * 0.52, 0.52],
                    [ex, ey, 0.10]
                ],
                "start_frame": start_frame + 2 + (si as u32 * 2) + (k as u32 / 2),
                "draw_frames": 6,
                "size_px": 4.4,
                "brush_name": "maobi-yanghao-wash",
                "pigment_type": "pine_soot",
                "tip_rgb": [14, 20, 18],
                "belly_rgb": [32, 42, 38],
                "tip_ink": 0.92,
                "belly_ink": 0.44,
                "water": 0.24,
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
    ws.create_document(NewDocument::new(doc_id, 1280, 720), "agent:yanshi", "s_ink")
        .expect("create_document");

    let reg = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "agent:yanshi", "s_ink");
    let mut rng = Rng::new(11900512);
    let mut calls: Vec<Value> = Vec::new();

    // ========================================================================
    // 1. 原生图层资产：残阳（sun_disc）、云断山腰雾带（mist_far / mist_mid）、
    //    一叶孤舟（ink_boat）、朱砂闲章（cinnabar_seal）
    // ========================================================================
    // (a) 淡红残阳（隔着薄雾微亮，留白意境点睛）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "sun_disc", "name": "薄雾残阳" }));
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "sun_disc",
            "kind": "radial",
            "center": { "x": 988.0, "y": 154.0 },
            "radius": 96.0,
            "from": { "r": 204, "g": 82, "b": 58, "a": 115 },
            "to": { "r": 224, "g": 128, "b": 88, "a": 0 },
            "region": { "x": 860.0, "y": 40.0, "w": 260.0, "h": 230.0 }
        }),
    );
    calls.push(json!({
        "tool": "draw_shape",
        "arguments": {
            "layer_id": "sun_disc",
            "data": {
                "geometry": { "kind": "ellipse", "bbox": [957.0, 123.0, 62.0, 62.0] },
                "color": "#C94E38",
                "opacity": 0.60
            }
        }
    }));
    flush_batch(&reg, &mut ctx, &mut calls);
    must_call(&reg, &mut ctx, "add_filter", json!({ "layer_id": "sun_disc", "filter_name": "gaussian_blur", "params": { "sigma": 2.6 } }));

    // (b) 远山脚云雾留白带（云断山腰：将远山底部自然化入生宣江雾！）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "mist_far", "name": "远山云岚" }));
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
            "region": { "x": 0.0, "y": 328.0, "w": 1280.0, "h": 110.0 }
        }),
    );
    // 中景山脚柔雾带（让中景山腰浮于江雾之上，层次分明）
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
            "to": { "r": 238, "g": 231, "b": 214, "a": 242 },
            "region": { "x": 0.0, "y": 402.0, "w": 1280.0, "h": 90.0 }
        }),
    );

    // (c) 一叶乌篷孤舟与蓑笠渔翁（ink_boat）— 极简宋画写意笔法
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "ink_boat", "name": "孤舟蓑笠翁" }));
    calls.push(soft_stroke("ink_boat", bezier_pts([688.0, 566.0], [748.0, 572.0], [822.0, 570.0], [872.0, 564.0], 18, 0.25, 0.85, 0.20), [68, 72, 74, 255], 11.0, 0.14, 0.26));
    calls.push(soft_stroke("ink_boat", bezier_pts([644.0, 570.0], [728.0, 575.0], [816.0, 574.0], [902.0, 568.0], 20, 0.15, 0.75, 0.12), [44, 48, 52, 255], 2.0, 0.35, 0.42));
    calls.push(soft_stroke("ink_boat", bezier_pts([695.0, 578.0], [755.0, 581.0], [818.0, 580.0], [866.0, 576.0], 14, 0.15, 0.65, 0.12), [58, 62, 66, 255], 1.6, 0.35, 0.30));
    // 乌篷舟船身
    calls.push(path_call(
        "ink_boat",
        "M 684 548 C 712 562 754 566 806 565 C 842 564 868 556 882 545 C 864 552 836 556 798 556 C 752 556 714 553 684 548 Z",
        Some("#202224"), 0.96, None,
    ));
    calls.push(soft_stroke("ink_boat", bezier_pts([682.0, 547.0], [728.0, 562.0], [824.0, 562.0], [884.0, 544.0], 20, 0.30, 0.95, 0.28), [24, 26, 28, 255], 4.0, 0.62, 0.94));
    // 舟尾竹篷
    calls.push(path_call(
        "ink_boat",
        "M 768 552 C 774 526 806 520 832 532 C 842 538 846 546 848 552 Z",
        Some("#8F7356"), 0.78, Some(("#282422", 1.8)),
    ));
    calls.push(soft_stroke("ink_boat", bezier_pts([786.0, 552.0], [790.0, 534.0], [802.0, 526.0], [812.0, 526.0], 10, 0.6, 0.8, 0.4), [34, 30, 28, 255], 1.7, 0.65, 0.80));
    calls.push(soft_stroke("ink_boat", bezier_pts([812.0, 552.0], [816.0, 536.0], [824.0, 530.0], [832.0, 532.0], 10, 0.6, 0.8, 0.4), [34, 30, 28, 255], 1.7, 0.65, 0.80));
    // 蓑笠翁
    calls.push(path_call(
        "ink_boat",
        "M 720 550 C 722 532 730 522 742 522 C 752 522 758 534 760 551 Z",
        Some("#2B2C2E"), 0.94, None,
    ));
    calls.push(path_call(
        "ink_boat",
        "M 716 523 C 728 511 744 511 758 522 C 744 526 728 526 716 523 Z",
        Some("#A67B52"), 0.90, Some(("#262220", 1.5)),
    ));
    // 钓竿与垂丝
    calls.push(soft_stroke("ink_boat", bezier_pts([728.0, 536.0], [696.0, 518.0], [662.0, 506.0], [628.0, 502.0], 16, 0.85, 0.55, 0.16), [28, 28, 30, 255], 2.2, 0.72, 0.90));
    calls.push(soft_stroke("ink_boat", vec![[628.0, 502.0, 0.4], [627.0, 570.0, 0.4]], [48, 50, 52, 255], 1.0, 0.65, 0.48));
    // 船尾微弱暖红船灯
    calls.push(soft_stroke("ink_boat", vec![[856.0, 538.0, 1.0], [856.5, 538.5, 1.0]], [204, 68, 46, 255], 11.0, 0.12, 0.52));
    calls.push(soft_stroke("ink_boat", vec![[856.0, 538.0, 1.0], [856.5, 538.5, 1.0]], [244, 178, 102, 255], 4.2, 0.35, 0.88));
    flush_batch(&reg, &mut ctx, &mut calls);

    // (d) 右下角朱砂印章（cinnabar_seal）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "cinnabar_seal", "name": "朱砂闲章" }));
    let sx = 1172.0;
    let sy = 596.0;
    let sw = 40.0;
    let sh = 40.0;
    calls.push(rect_call("cinnabar_seal", sx, sy, sw, sh, "#B22B24", 0.88));
    calls.push(rect_call("cinnabar_seal", sx + 5.0, sy + 5.0, 30.0, 30.0, "#EEE7D6", 0.92));
    calls.push(rect_call("cinnabar_seal", sx + 18.5, sy + 5.0, 3.0, 30.0, "#B22B24", 0.90));
    calls.push(rect_call("cinnabar_seal", sx + 8.0, sy + 11.0, 9.0, 2.8, "#B22B24", 0.90));
    calls.push(rect_call("cinnabar_seal", sx + 8.0, sy + 19.0, 9.0, 2.8, "#B22B24", 0.90));
    calls.push(rect_call("cinnabar_seal", sx + 8.0, sy + 27.0, 9.0, 2.8, "#B22B24", 0.90));
    calls.push(rect_call("cinnabar_seal", sx + 23.0, sy + 10.0, 10.0, 2.8, "#B22B24", 0.90));
    calls.push(rect_call("cinnabar_seal", sx + 26.5, sy + 10.0, 3.0, 20.0, "#B22B24", 0.90));
    calls.push(rect_call("cinnabar_seal", sx + 23.0, sy + 27.0, 10.0, 2.8, "#B22B24", 0.90));
    for _ in 0..14 {
        let px = rng.range(sx + 1.0, sx + sw - 2.0);
        let py = rng.range(sy + 1.0, sy + sh - 2.0);
        calls.push(rect_call("cinnabar_seal", px, py, rng.range(1.2, 2.6), rng.range(1.2, 2.4), "#EEE7D6", 0.72));
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 2. 创建生宣水墨动画工程
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_animation",
        json!({
            "title": "寒江独钓・生宣水墨",
            "width": 1280,
            "height": 720,
            "fps": 24,
            "total_frames": 144,
            "background_rgba": [238, 231, 214, 255],
            "paper_grain_strength": 0.28,
            "import_doc_layers": false,
            "camera_preset": {
                "kind": "slow_push_in",
                "start_zoom": 1.0,
                "end_zoom": 1.045
            },
            "post_process": {
                "bloom_strength": 0.06,
                "bloom_threshold": 0.86,
                "bloom_radius": 6,
                "filmic_tone_map": false,
                "warmth": 0.04,
                "saturation": 0.95,
                "contrast": 1.04,
                "vignette_strength": 0.16,
                "grain_strength": 0.016
            }
        }),
    );

    // 薄雾残阳（最远层 z=-40）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "sun_track",
            "name": "薄雾残阳",
            "kind": "bitmap",
            "z_index": -40,
            "parallax_factor": 0.06,
            "from_layer_id": "sun_disc",
            "auto_bleed_px": 2
        }),
    );

    // ========================================================================
    // 3. 远山花青淡墨（ink_far_mountains）— 棱角群峰由山脊斜扫入雾，第 0 帧即显缥缈远影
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
    // 远山主峰群（从画面右半舒展至中央，首帧即带淡墨远山底影，随后层次晕开）
    push_mountain_mass(
        &mut far_strokes,
        &[
            (540.0, 372.0),
            (625.0, 312.0),
            (685.0, 296.0),
            (748.0, 332.0),
            (832.0, 232.0),
            (896.0, 214.0),
            (968.0, 276.0),
            (1042.0, 292.0),
            (1135.0, 248.0),
            (1218.0, 284.0),
            (1276.0, 326.0),
        ],
        408.0,
        2,
        22,
        "hua_qing",
        [56, 68, 80],
        [136, 144, 148],
        0.25,
        0.12,
        0.93,
        4,
        58.0,
        true,
        &mut rng,
    );
    // 远山主峰腹地大水花青润染（消除山腹中空，令群峰浑厚入雾）
    for &(x0, y0, x1, y1, sz, sf) in &[
        (768.0, 296.0, 995.0, 304.0, 74.0, 4u32),
        (724.0, 344.0, 1085.0, 348.0, 78.0, 6),
        (602.0, 356.0, 1248.0, 360.0, 68.0, 8),
    ] {
        far_strokes.push(json!({
            "points": bezier_pts([x0, y0], [x0 + (x1 - x0) * 0.33, y0 - 8.0], [x0 + (x1 - x0) * 0.66, y1 - 6.0], [x1, y1], 24, 0.50, 0.92, 0.45),
            "start_frame": sf, "draw_frames": 14, "size_px": sz,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "hua_qing",
            "tip_rgb": [62, 74, 86], "belly_rgb": [140, 148, 152],
            "tip_ink": 0.22, "belly_ink": 0.11, "water": 0.94, "evolve_steps": 4
        }));
    }
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_far_mountains", "strokes": far_strokes }));

    // 远山云岚遮罩（z=-25：云断山腰，把远山底缘完美化入江雾！）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "mist_far_track",
            "name": "远山云岚留白",
            "kind": "bitmap",
            "z_index": -25,
            "parallax_factor": 0.18,
            "from_layer_id": "mist_far",
            "auto_bleed_px": 0
        }),
    );

    // ========================================================================
    // 4. 中景松烟赭石层峦（ink_mid_peaks）— 浅绛山腰与右侧远岸沙洲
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
    // 左中景山岭（承接老松之后，山脊错落）
    push_mountain_mass(
        &mut mid_strokes,
        &[
            (180.0, 412.0),
            (274.0, 342.0),
            (352.0, 326.0),
            (426.0, 364.0),
            (496.0, 352.0),
            (586.0, 422.0),
        ],
        452.0,
        10,
        24,
        "pine_soot",
        [34, 40, 44],
        [96, 104, 108],
        0.44,
        0.19,
        0.84,
        3,
        42.0,
        true,
        &mut rng,
    );
    // 左中景山腰淡赭石浅绛暖染
    push_mountain_mass(
        &mut mid_strokes,
        &[
            (238.0, 392.0),
            (342.0, 372.0),
            (434.0, 388.0),
            (516.0, 416.0),
        ],
        448.0,
        18,
        18,
        "zhe_shi",
        [136, 98, 68],
        [176, 146, 114],
        0.26,
        0.14,
        0.88,
        3,
        36.0,
        false,
        &mut rng,
    );
    // 右侧低平远岸沙洲（平远山水典型卧坡，底部入水）
    push_mountain_mass(
        &mut mid_strokes,
        &[
            (896.0, 442.0),
            (986.0, 406.0),
            (1078.0, 392.0),
            (1168.0, 386.0),
            (1276.0, 404.0),
        ],
        458.0,
        16,
        22,
        "pine_soot",
        [30, 36, 40],
        [92, 100, 104],
        0.48,
        0.20,
        0.82,
        3,
        38.0,
        true,
        &mut rng,
    );
    // 右岸坡顶米点苔（错落点染山林意象）
    for &(tx, ty, sf) in &[
        (986.0, 402.0, 34u32),
        (1018.0, 396.0, 35),
        (1056.0, 390.0, 36),
        (1092.0, 386.0, 37),
        (1134.0, 382.0, 38),
        (1176.0, 382.0, 39),
        (1214.0, 388.0, 40),
    ] {
        mid_strokes.push(json!({
            "points": [[tx - 8.0, ty + 2.0, 0.55], [tx, ty - 2.0, 0.85], [tx + 8.0, ty + 1.0, 0.40]],
            "start_frame": sf, "draw_frames": 6, "size_px": 11.0,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [20, 24, 26], "belly_rgb": [54, 60, 62],
            "tip_ink": 0.72, "belly_ink": 0.34, "water": 0.48, "evolve_steps": 1
        }));
    }
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_mid_peaks", "strokes": mid_strokes }));

    // 江面轻雾遮罩（z=-15：中景山脚化入江水）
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
    // 5. 平远江面极简淡墨水纹（ink_river_wash）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "ink_river_wash",
            "name": "江面淡墨水波",
            "kind": "ink_physics",
            "z_index": -10,
            "parallax_factor": 0.48,
            "live_wet_bloom": true,
            "bloom_substeps_per_frame": 1
        }),
    );
    let river_strokes = json!([
        {
            "points": bezier_pts([430.0, 496.0], [540.0, 499.0], [655.0, 496.0], [765.0, 499.0], 24, 0.14, 0.62, 0.12),
            "start_frame": 24, "draw_frames": 18, "size_px": 11.0,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "hua_qing",
            "tip_rgb": [74, 86, 94], "belly_rgb": [146, 152, 154],
            "tip_ink": 0.22, "belly_ink": 0.09, "water": 0.88, "evolve_steps": 3
        },
        {
            "points": bezier_pts([860.0, 518.0], [975.0, 521.0], [1090.0, 518.0], [1200.0, 521.0], 24, 0.14, 0.60, 0.12),
            "start_frame": 32, "draw_frames": 18, "size_px": 12.0,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "hua_qing",
            "tip_rgb": [70, 82, 90], "belly_rgb": [142, 148, 150],
            "tip_ink": 0.20, "belly_ink": 0.09, "water": 0.88, "evolve_steps": 3
        },
        {
            "points": bezier_pts([510.0, 628.0], [665.0, 632.0], [825.0, 628.0], [965.0, 631.0], 26, 0.14, 0.66, 0.12),
            "start_frame": 40, "draw_frames": 20, "size_px": 14.0,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "hua_qing",
            "tip_rgb": [62, 74, 82], "belly_rgb": [136, 142, 146],
            "tip_ink": 0.22, "belly_ink": 0.10, "water": 0.88, "evolve_steps": 3
        }
    ]);
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_river_wash", "strokes": river_strokes }));

    // ========================================================================
    // 6. 近景马远「一角」斧劈皴棱角岩崖与悬崖老松（ink_cliff_and_pine）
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

    // (a) 斧劈皴棱角岩崖：先用中淡墨+赭石大斧劈铺石面（斜 48° 切面，留白飞白分出受光石顶与阴面！）
    let cliff_top_edge: &[(f64, f64)] = &[
        (4.0, 488.0),
        (56.0, 474.0),
        (118.0, 484.0),
        (178.0, 478.0),
        (232.0, 504.0),
        (274.0, 548.0),
        (312.0, 618.0),
        (348.0, 712.0),
    ];
    // 岩崖底层湿墨石体铺染（先确立浑厚山石体积，杜绝竖条爪痕感）
    for &(x0, y0, x1, y1, sz, sf, ink) in &[
        (14.0, 512.0, 218.0, 524.0, 62.0, 14u32, 0.42),
        (10.0, 566.0, 268.0, 594.0, 72.0, 16, 0.50),
        (8.0, 632.0, 312.0, 664.0, 80.0, 18, 0.56),
        (6.0, 692.0, 344.0, 708.0, 76.0, 20, 0.62),
    ] {
        cliff_pine.push(json!({
            "points": bezier_pts([x0, y0], [x0 + (x1 - x0) * 0.35, y0 + 4.0], [x0 + (x1 - x0) * 0.70, y1 - 4.0], [x1, y1], 24, 0.90, 0.96, 0.48),
            "start_frame": sf, "draw_frames": 12, "size_px": sz,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [26, 30, 34], "belly_rgb": [76, 82, 86],
            "tip_ink": ink, "belly_ink": ink * 0.48, "water": 0.74, "evolve_steps": 3
        }));
    }
    // 岩崖斜劈斧劈皴石面（12 道斜向 48° 侧锋干湿相间扫出刚劲石骨）
    for i in 0..12 {
        let u = i as f64 / 11.0;
        let f_idx = u * (cliff_top_edge.len() - 1) as f64;
        let idx = (f_idx.floor() as usize).min(cliff_top_edge.len() - 2);
        let frac = f_idx - idx as f64;
        let sx = cliff_top_edge[idx].0 + (cliff_top_edge[idx + 1].0 - cliff_top_edge[idx].0) * frac;
        let sy = cliff_top_edge[idx].1 + (cliff_top_edge[idx + 1].1 - cliff_top_edge[idx].1) * frac;

        let dx = rng.range(-105.0, -52.0);
        let dy = rng.range(105.0, 185.0);
        let ex = (sx + dx).clamp(2.0, 352.0);
        let ey = (sy + dy).clamp(528.0, 718.0);
        let is_shadow = i % 2 == 0;
        let ink_v = if is_shadow { rng.range(0.66, 0.88) } else { rng.range(0.38, 0.56) };
        let water_v = if is_shadow { rng.range(0.26, 0.38) } else { rng.range(0.46, 0.60) };
        cliff_pine.push(json!({
            "points": polyline_pts(&[(sx, sy + 6.0, 0.86), ((sx + ex) * 0.5, (sy + ey) * 0.5, 0.68), (ex, ey, 0.24)], 8),
            "start_frame": 18 + (i as u32),
            "draw_frames": 10,
            "size_px": rng.range(24.0, 38.0),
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
    // 岩崖受光台面淡赭石暖染（区分石顶与峭壁阴面）
    cliff_pine.push(json!({
        "points": polyline_pts(&[(12.0, 496.0, 0.75), (95.0, 486.0, 0.85), (176.0, 490.0, 0.72), (230.0, 514.0, 0.45)], 8),
        "start_frame": 24, "draw_frames": 12, "size_px": 26.0,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "zhe_shi",
        "tip_rgb": [128, 92, 62], "belly_rgb": [168, 136, 104],
        "tip_ink": 0.36, "belly_ink": 0.18, "water": 0.74, "evolve_steps": 2
    }));
    // 岩崖顶部刚劲折线轮廓（焦墨枯笔勾石骨）
    let edge_anchors: Vec<(f64, f64, f64)> = cliff_top_edge
        .iter()
        .enumerate()
        .map(|(k, &(x, y))| (x, y, if k % 2 == 0 { 0.88 } else { 0.58 }))
        .collect();
    cliff_pine.push(json!({
        "points": polyline_pts(&edge_anchors, 6),
        "start_frame": 28, "draw_frames": 14, "size_px": 13.0,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [12, 14, 16], "belly_rgb": [38, 40, 42],
        "tip_ink": 0.96, "belly_ink": 0.42, "water": 0.24, "evolve_steps": 1
    }));
    // 崖壁几道干笔斜裂石纹
    for &(x0, y0, x1, y1, sf) in &[
        (138.0, 508.0, 96.0, 612.0, 30u32),
        (216.0, 518.0, 174.0, 646.0, 32),
        (264.0, 562.0, 232.0, 682.0, 34),
    ] {
        cliff_pine.push(json!({
            "points": polyline_pts(&[(x0, y0, 0.82), ((x0 + x1) * 0.5 + 8.0, (y0 + y1) * 0.5, 0.58), (x1, y1, 0.16)], 6),
            "start_frame": sf, "draw_frames": 8, "size_px": 9.5,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [12, 14, 16], "belly_rgb": [36, 38, 40],
            "tip_ink": 0.94, "belly_ink": 0.36, "water": 0.20, "evolve_steps": 1
        }));
    }

    // (b) 马远式虬曲苍松主干与探海折枝（铁画银钩，顿挫转折）
    cliff_pine.push(json!({
        "points": polyline_pts(
            &[
                (122.0, 542.0, 1.0),
                (114.0, 492.0, 0.98),
                (106.0, 442.0, 0.92),
                (118.0, 388.0, 0.86),
                (156.0, 338.0, 0.80),
                (212.0, 294.0, 0.72),
                (268.0, 268.0, 0.58),
            ],
            9,
        ),
        "start_frame": 34, "draw_frames": 20, "size_px": 28.0,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [14, 16, 18], "belly_rgb": [46, 48, 50],
        "tip_ink": 0.95, "belly_ink": 0.50, "water": 0.30, "evolve_steps": 1
    }));
    // 探海横枝（凌空横出指向孤舟，马远「拖枝松」灵魂）
    cliff_pine.push(json!({
        "points": polyline_pts(
            &[
                (208.0, 296.0, 0.82),
                (274.0, 272.0, 0.72),
                (334.0, 286.0, 0.62),
                (398.0, 264.0, 0.46),
                (464.0, 252.0, 0.24),
            ],
            8,
        ),
        "start_frame": 44, "draw_frames": 18, "size_px": 15.5,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [14, 16, 18], "belly_rgb": [42, 44, 46],
        "tip_ink": 0.94, "belly_ink": 0.46, "water": 0.26, "evolve_steps": 1
    }));
    // 上挑高枝（直上云端）
    cliff_pine.push(json!({
        "points": polyline_pts(
            &[
                (158.0, 336.0, 0.76),
                (144.0, 282.0, 0.68),
                (176.0, 224.0, 0.54),
                (238.0, 188.0, 0.32),
            ],
            7,
        ),
        "start_frame": 48, "draw_frames": 16, "size_px": 13.5,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [14, 16, 18], "belly_rgb": [42, 44, 46],
        "tip_ink": 0.93, "belly_ink": 0.44, "water": 0.26, "evolve_steps": 1
    }));
    // 左侧回探小枝（平衡构图）
    cliff_pine.push(json!({
        "points": polyline_pts(
            &[
                (118.0, 386.0, 0.70),
                (82.0, 354.0, 0.54),
                (44.0, 344.0, 0.26),
            ],
            6,
        ),
        "start_frame": 50, "draw_frames": 12, "size_px": 11.0,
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
            6,
        ),
        "start_frame": 52, "draw_frames": 12, "size_px": 10.0,
        "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
        "tip_rgb": [16, 18, 20], "belly_rgb": [44, 46, 48],
        "tip_ink": 0.92, "belly_ink": 0.40, "water": 0.26, "evolve_steps": 1
    }));

    // (c) 6 组平展层叠的马远松针盘（宽扁伞盖形，紧密呼应树枝走向）
    let pine_pads: &[(f64, f64, f64, f64, u32)] = &[
        (222.0, 186.0, 128.0, 34.0, 56), // 顶冠大松盘
        (146.0, 234.0, 102.0, 28.0, 58), // 中上副松盘
        (286.0, 256.0, 124.0, 32.0, 60), // 探海枝根松盘
        (396.0, 254.0, 132.0, 34.0, 62), // 探海枝中大松盘
        (468.0, 246.0, 88.0, 24.0, 64),  // 探海枝梢小松盘
        (56.0, 338.0, 96.0, 26.0, 60),   // 左侧回探枝松盘
        (376.0, 308.0, 82.0, 22.0, 66),  // 下垂小枝松盘
    ];
    for &(cx, cy, w, h, sf) in pine_pads {
        push_pine_canopy_pad(&mut cliff_pine, cx, cy, w, h, sf, &mut rng);
    }

    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_cliff_and_pine", "strokes": cliff_pine }));

    // ========================================================================
    // 7. 孤舟缓行（ink_boat）+ 右上写意墨雁（ink_cranes）+ 寒江微雪 + 朱砂闲章
    // ========================================================================
    // 一叶写意水墨孤舟与蓑笠翁（纯毛笔湿墨物理绘制，与山水笔墨浑然一体！）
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
                { "frame": 0,   "tx": 105.0, "ty": 0.0,  "easing": "ease_in_out_cubic" },
                { "frame": 72,  "tx": 12.0,  "ty": 3.5,  "easing": "ease_in_out_cubic" },
                { "frame": 143, "tx": -78.0, "ty": -1.5, "easing": "ease_in_out_cubic" }
            ]
        }),
    );
    let boat_strokes = json!([
        // 船影淡墨倒映（大水虚晕）
        {
            "points": bezier_pts([688.0, 565.0], [748.0, 571.0], [822.0, 569.0], [872.0, 563.0], 20, 0.25, 0.85, 0.20),
            "start_frame": 0, "draw_frames": 1, "size_px": 14.0,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "hua_qing",
            "tip_rgb": [62, 68, 72], "belly_rgb": [132, 138, 140],
            "tip_ink": 0.24, "belly_ink": 0.10, "water": 0.90, "evolve_steps": 3
        },
        // 船底细波水纹
        {
            "points": bezier_pts([648.0, 570.0], [732.0, 574.0], [818.0, 573.0], [898.0, 568.0], 22, 0.15, 0.70, 0.12),
            "start_frame": 0, "draw_frames": 1, "size_px": 3.5,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [42, 46, 48], "belly_rgb": [108, 112, 114],
            "tip_ink": 0.44, "belly_ink": 0.18, "water": 0.68, "evolve_steps": 2
        },
        // 乌篷船身（一笔两头翘起的写意行书浓墨）
        {
            "points": bezier_pts([682.0, 545.0], [728.0, 562.0], [826.0, 562.0], [884.0, 542.0], 24, 0.30, 1.0, 0.26),
            "start_frame": 0, "draw_frames": 1, "size_px": 12.5,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [16, 18, 20], "belly_rgb": [48, 50, 52],
            "tip_ink": 0.96, "belly_ink": 0.56, "water": 0.36, "evolve_steps": 1
        },
        // 舟尾淡赭竹篷（温润浅绛敷色）
        {
            "points": bezier_pts([772.0, 548.0], [790.0, 528.0], [824.0, 528.0], [844.0, 547.0], 18, 0.65, 0.96, 0.65),
            "start_frame": 0, "draw_frames": 1, "size_px": 18.0,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "zhe_shi",
            "tip_rgb": [126, 92, 62], "belly_rgb": [168, 138, 106],
            "tip_ink": 0.54, "belly_ink": 0.28, "water": 0.64, "evolve_steps": 2
        },
        // 竹篷焦墨弧脊
        {
            "points": bezier_pts([769.0, 548.0], [786.0, 522.0], [826.0, 522.0], [846.0, 548.0], 18, 0.40, 0.82, 0.38),
            "start_frame": 0, "draw_frames": 1, "size_px": 4.2,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [18, 20, 22], "belly_rgb": [50, 52, 54],
            "tip_ink": 0.90, "belly_ink": 0.45, "water": 0.30, "evolve_steps": 1
        },
        // 船头独钓蓑笠翁身姿（写意三笔焦墨）
        {
            "points": [[728.0, 548.0, 0.85], [738.0, 530.0, 0.96], [748.0, 548.0, 0.82]],
            "start_frame": 0, "draw_frames": 1, "size_px": 18.0,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [20, 22, 24], "belly_rgb": [56, 58, 60],
            "tip_ink": 0.92, "belly_ink": 0.52, "water": 0.38, "evolve_steps": 1
        },
        // 宽檐斗笠（一笔淡赭湿墨 + 墨边）
        {
            "points": bezier_pts([715.0, 522.0], [728.0, 513.0], [746.0, 513.0], [760.0, 522.0], 14, 0.35, 0.92, 0.35),
            "start_frame": 0, "draw_frames": 1, "size_px": 9.5,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "zhe_shi",
            "tip_rgb": [138, 98, 62], "belly_rgb": [176, 142, 104],
            "tip_ink": 0.72, "belly_ink": 0.38, "water": 0.52, "evolve_steps": 1
        },
        {
            "points": bezier_pts([714.0, 522.0], [728.0, 512.0], [746.0, 512.0], [761.0, 522.0], 14, 0.28, 0.76, 0.28),
            "start_frame": 0, "draw_frames": 1, "size_px": 3.4,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [18, 20, 22], "belly_rgb": [48, 50, 52],
            "tip_ink": 0.90, "belly_ink": 0.42, "water": 0.26, "evolve_steps": 1
        },
        // 细长钓竿与垂丝
        {
            "points": bezier_pts([728.0, 536.0], [696.0, 518.0], [662.0, 506.0], [628.0, 502.0], 18, 0.78, 0.48, 0.14),
            "start_frame": 0, "draw_frames": 1, "size_px": 3.2,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [18, 20, 22], "belly_rgb": [48, 50, 52],
            "tip_ink": 0.92, "belly_ink": 0.40, "water": 0.24, "evolve_steps": 1
        },
        {
            "points": [[628.0, 502.0, 0.35], [627.5, 536.0, 0.30], [627.0, 568.0, 0.25]],
            "start_frame": 0, "draw_frames": 1, "size_px": 1.6,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [44, 46, 48], "belly_rgb": [92, 96, 98],
            "tip_ink": 0.52, "belly_ink": 0.20, "water": 0.36, "evolve_steps": 1
        },
        // 船尾微弱暖红船灯（胭脂朱砂点睛）
        {
            "points": [[855.0, 538.0, 0.85], [856.5, 538.5, 0.85]],
            "start_frame": 0, "draw_frames": 1, "size_px": 9.0,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "yan_zhi",
            "tip_rgb": [204, 64, 44], "belly_rgb": [228, 118, 86],
            "tip_ink": 0.68, "belly_ink": 0.32, "water": 0.78, "evolve_steps": 2
        }
    ]);
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "solitary_boat", "strokes": boat_strokes }));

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
                { "frame": 66,  "tx": 24.0,  "ty": 6.0,   "easing": "linear" },
                { "frame": 143, "tx": -48.0, "ty": -14.0, "easing": "linear" }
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
            "points": [[bx - 22.0 * sc, by - 8.0 * sc, 0.18], [bx - 10.0 * sc, by - 12.0 * sc, 0.78], [bx, by, 0.88]],
            "start_frame": sf, "draw_frames": 8, "size_px": 7.0 * sc,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [20, 22, 24], "belly_rgb": [54, 58, 60],
            "tip_ink": 0.90, "belly_ink": 0.45, "water": 0.42, "evolve_steps": 1
        }));
        crane_strokes.push(json!({
            "points": [[bx, by, 0.88], [bx + 11.0 * sc, by - 10.0 * sc, 0.74], [bx + 24.0 * sc, by - 4.0 * sc, 0.16]],
            "start_frame": sf + 2, "draw_frames": 8, "size_px": 6.8 * sc,
            "brush_name": "maobi-yanghao-wash", "pigment_type": "pine_soot",
            "tip_rgb": [20, 22, 24], "belly_rgb": [54, 58, 60],
            "tip_ink": 0.88, "belly_ink": 0.42, "water": 0.42, "evolve_steps": 1
        }));
    }
    must_call(&reg, &mut ctx, "add_animation_ink_stroke", json!({ "track_id": "ink_cranes", "strokes": crane_strokes }));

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
            "count": 28,
            "color": "#FAF6EC",
            "secondary_color": "#E6DFCE",
            "min_size": 1.6,
            "max_size": 4.0,
            "speed_px_per_sec": 15.0,
            "drift_x": -14.0,
            "drift_y": 8.0
        }),
    );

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
            "crf": 14,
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
