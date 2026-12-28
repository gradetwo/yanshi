//! 纯原生偃师绘师级程序化厚涂动画：《夕映えの海辺駅・暮色海滨站》 (1280×720, 24fps, 6.0s, 144 frames)
//!
//! 严格遵循纯原生规则（0% 外部/AI 位图导入，100% 由 Rust 程序化物理光照/分形笔触引擎驱动 `yanshi-server`
//! 原生画布、笔刷、滤镜与 `yanshi-animation` 合成引擎）：
//! - 体积光线步进新海诚积雨云（`bg_clouds`）：4 阶 fBM 分形菜花云场 + 夕阳 Beer-Lambert 自阴影散射，
//!   以 1400+ 道由暗至亮的多尺度柔边笔触厚涂堆叠，彻底告别矢量剪纸与圆球泡泡
//! - 菲涅尔波浪暮色海面（`bg_ocean`）：透视远近衰减的多频水波法线场 + 夕阳高光反射漏斗 + 桥墩/电车倒影 + 海岸浪花
//! - 层叠远山树冠、细部锈红高架桥与两节内构暖光复古电车（`bg_hills` + `mid_bridge` + `mid_train`）
//! - 450+ 枚斜向叶刃厚涂灌木与 fBM 微肌理锈蚀青绿栏杆（`fg_railing` + `fg_rail_metal`）
//! - 京阿尼风 3/4 背影水手服少女：45+ 缕独立 S 形波浪发束（含逆光透金发梢与暖褐线稿）、
//!   赛璐珞立体衣褶水手服、实体扶栏右手与流苏朱红围巾 + `wind_warp` 锚定海风柔动！

use serde_json::{json, Value};
use std::path::PathBuf;
use yanshi_server::document::{DocumentSettings, NewDocument};
use yanshi_server::service::Workspace;
use yanshi_server::tools::{ToolContext, ToolRegistry};

// ============================================================================
// 确定性伪随机与 2D 分形噪声（fBM）
// ============================================================================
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

#[inline]
fn hash2(ix: i32, iy: i32) -> f64 {
    let mut h = (ix as u64).wrapping_mul(374761393) ^ (iy as u64).wrapping_mul(668265263);
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    ((h ^ (h >> 16)) & 0xFFFF) as f64 / 65535.0
}

#[inline]
fn smoothstep(t: f64) -> f64 {
    let c = t.clamp(0.0, 1.0);
    c * c * (3.0 - 2.0 * c)
}

fn value_noise(x: f64, y: f64) -> f64 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = smoothstep(x - x.floor());
    let fy = smoothstep(y - y.floor());
    let a = hash2(ix, iy);
    let b = hash2(ix + 1, iy);
    let c = hash2(ix, iy + 1);
    let d = hash2(ix + 1, iy + 1);
    let u = a + (b - a) * fx;
    let v = c + (d - c) * fx;
    u + (v - u) * fy
}

fn fbm(mut x: f64, mut y: f64, octaves: usize) -> f64 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut norm = 0.0;
    for _ in 0..octaves {
        sum += amp * value_noise(x, y);
        norm += amp;
        x = x * 2.03 + 17.13;
        y = y * 2.01 + 31.71;
        amp *= 0.5;
    }
    sum / norm
}

#[inline]
fn lerp_rgb(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    let c = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * c,
        a[1] + (b[1] - a[1]) * c,
        a[2] + (b[2] - a[2]) * c,
    ]
}

#[inline]
fn to_rgba(rgb: [f64; 3], a: u8) -> [u8; 4] {
    [
        rgb[0].round().clamp(0.0, 255.0) as u8,
        rgb[1].round().clamp(0.0, 255.0) as u8,
        rgb[2].round().clamp(0.0, 255.0) as u8,
        a,
    ]
}

/// 6 阶新海诚暮色积雨云色带插值（深暮紫阴影 -> 藕粉 -> 鲑鱼橘 -> 暖杏金 -> 奶白高光）
fn shinkai_cloud_color(light: f64) -> [u8; 4] {
    let stops: &[(f64, [f64; 3])] = &[
        (0.00, [64.0, 58.0, 96.0]),
        (0.24, [106.0, 82.0, 114.0]),
        (0.46, [174.0, 112.0, 114.0]),
        (0.66, [224.0, 152.0, 122.0]),
        (0.84, [249.0, 206.0, 146.0]),
        (1.00, [255.0, 247.0, 216.0]),
    ];
    let t = light.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let local = (t - w[0].0) / (w[1].0 - w[0].0).max(1e-6);
            return to_rgba(lerp_rgb(w[0].1, w[1].1, local), 255);
        }
    }
    to_rgba(stops.last().unwrap().1, 255)
}

// ============================================================================
// Yanshi MCP 工具封装
// ============================================================================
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
    for chunk in calls.chunks(64) {
        must_call(reg, ctx, "batch", json!({ "calls": chunk }));
    }
    calls.clear();
}

fn set_alpha_lock(reg: &ToolRegistry, ctx: &mut ToolContext<'_>, layer_id: &str, locked: bool) {
    must_call(
        reg,
        ctx,
        "set_property",
        json!({ "layer_id": layer_id, "key": "alpha_lock", "value": locked }),
    );
}

fn soft_stroke(
    layer_id: &str,
    pts: Vec<[f64; 3]>,
    rgba: [u8; 4],
    size: f64,
    hardness: f64,
    opacity: f64,
    smooth: bool,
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
                "smooth": smooth
            }
        }
    })
}

fn soft_dab(
    layer_id: &str,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    size: f64,
    rgba: [u8; 4],
    hardness: f64,
    opacity: f64,
) -> Value {
    let pts = vec![
        [(x - dx).clamp(1.0, 1279.0), (y - dy).clamp(1.0, 719.0), 0.72],
        [x.clamp(1.0, 1279.0), y.clamp(1.0, 719.0), 1.0],
        [(x + dx).clamp(1.0, 1279.0), (y + dy).clamp(1.0, 719.0), 0.72],
    ];
    soft_stroke(layer_id, pts, rgba, size, hardness, opacity, true)
}

fn locked_dab(
    layer_id: &str,
    brush: &str,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    size: f64,
    rgba: [u8; 4],
    hardness: f64,
    opacity: f64,
) -> Value {
    let pts = vec![
        [(x - dx).clamp(1.0, 1279.0), (y - dy).clamp(1.0, 719.0), 0.76],
        [x.clamp(1.0, 1279.0), y.clamp(1.0, 719.0), 1.0],
        [(x + dx).clamp(1.0, 1279.0), (y + dy).clamp(1.0, 719.0), 0.76],
    ];
    json!({
        "tool": "brush_stroke",
        "arguments": {
            "layer_id": layer_id,
            "brush": brush,
            "points": pts,
            "color": { "r": rgba[0], "g": rgba[1], "b": rgba[2], "a": rgba[3] },
            "size": size,
            "brush_params": { "opaque": opacity, "hardness": hardness },
            "min_dab_guarantee": true,
            "preview": false
        }
    })
}

fn bezier_stroke(
    layer_id: &str,
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    steps: usize,
    p_start: f64,
    p_mid: f64,
    p_end: f64,
    rgba: [u8; 4],
    size: f64,
    hardness: f64,
    opacity: f64,
) -> Value {
    let mut pts = Vec::with_capacity(steps + 1);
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
            p_start + (p_mid - p_start) * (t * 2.0)
        } else {
            p_mid + (p_end - p_mid) * ((t - 0.5) * 2.0)
        };
        pts.push([x.clamp(1.0, 1279.0), y.clamp(1.0, 719.0), pr.clamp(0.05, 1.0)]);
    }
    soft_stroke(layer_id, pts, rgba, size, hardness, opacity, true)
}

fn path_call(
    layer_id: &str,
    d: &str,
    color: Option<&str>,
    opacity: f64,
    stroke: Option<(&str, f64)>,
) -> Value {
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

fn rect_call(
    layer_id: &str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    color: &str,
    opacity: f64,
    stroke: Option<(&str, f64)>,
) -> Value {
    let mut data = json!({
        "geometry": { "kind": "rect", "bbox": [x, y, w, h] },
        "color": color,
        "opacity": opacity
    });
    if let Some((sc, sw)) = stroke {
        data["stroke_color"] = json!(sc);
        data["stroke_width"] = json!(sw);
    }
    json!({
        "tool": "draw_shape",
        "arguments": { "layer_id": layer_id, "data": data }
    })
}

#[inline]
fn rail_top_y(x: f64) -> f64 {
    488.0 + (x / 1280.0) * 194.0
}

/// 体积积雨云密度场（多个椭球积云塔叠加 + 4 阶 fBM 分形菜花起伏 + 底部平直云基裁切）
fn cumulus_density(x: f64, y: f64) -> f64 {
    if y > 402.0 || y < 22.0 {
        return 0.0;
    }
    // 右侧主积雨云塔 + 左侧次峰云 + 中上空散云
    const LOBES: &[(f64, f64, f64, f64, f64)] = &[
        // 右侧宏伟积雨云塔（参考图右下构图精髓）
        (1025.0, 95.0, 62.0, 56.0, 1.05),
        (1062.0, 138.0, 74.0, 62.0, 1.08),
        (985.0, 152.0, 72.0, 60.0, 1.05),
        (1038.0, 212.0, 96.0, 72.0, 1.12),
        (945.0, 232.0, 86.0, 64.0, 1.06),
        (1122.0, 236.0, 84.0, 62.0, 1.05),
        (882.0, 304.0, 92.0, 62.0, 1.04),
        (995.0, 302.0, 118.0, 72.0, 1.12),
        (1135.0, 312.0, 112.0, 66.0, 1.10),
        (1235.0, 336.0, 86.0, 54.0, 1.02),
        (788.0, 358.0, 78.0, 44.0, 0.96),
        (910.0, 366.0, 115.0, 48.0, 1.06),
        (1070.0, 368.0, 135.0, 50.0, 1.10),
        (1220.0, 374.0, 96.0, 42.0, 1.04),
        // 左侧次峰积雨云
        (208.0, 182.0, 58.0, 52.0, 1.00),
        (164.0, 236.0, 66.0, 52.0, 1.02),
        (246.0, 232.0, 74.0, 56.0, 1.05),
        (108.0, 292.0, 72.0, 44.0, 0.96),
        (206.0, 294.0, 98.0, 50.0, 1.04),
        (306.0, 298.0, 68.0, 42.0, 0.98),
        // 中上空飘散暖云
        (456.0, 122.0, 44.0, 26.0, 0.94),
        (506.0, 112.0, 48.0, 30.0, 0.98),
        (556.0, 128.0, 38.0, 22.0, 0.90),
        // 远景中右低云带
        (668.0, 316.0, 62.0, 26.0, 0.88),
        (736.0, 310.0, 68.0, 28.0, 0.92),
    ];
    let mut base = 0.0_f64;
    for &(cx, cy, rx, ry, w) in LOBES {
        let dx = (x - cx) / rx;
        let dy = (y - cy) / ry;
        let d2 = dx * dx + dy * dy;
        if d2 < 1.35 {
            let falloff = (1.0 - d2 / 1.35).max(0.0);
            base = base.max(w * falloff * falloff);
        }
    }
    if base <= 0.01 {
        return 0.0;
    }
    // 4 阶分形菜花边缘扰动
    let n_large = fbm(x * 0.013, y * 0.013, 4);
    let n_fine = fbm(x * 0.036 + 7.2, y * 0.036 + 3.9, 3);
    let turb = (n_large - 0.48) * 0.52 + (n_fine - 0.50) * 0.24;
    // 底部地平线平滑收敛
    let base_clip = smoothstep((400.0 - y) / 14.0);
    ((base + turb) * base_clip).max(0.0)
}

/// 生成一条带自然压感宽度的 S 形发丝多边形路径（真动漫发束丝带，绝无硬折角！）
fn hair_ribbon_path(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    w_root: f64,
    w_mid: f64,
    w_tip: f64,
) -> String {
    const N: usize = 14;
    let mut left_pts = Vec::with_capacity(N + 1);
    let mut right_pts = Vec::with_capacity(N + 1);
    for i in 0..=N {
        let t = i as f64 / N as f64;
        let u = 1.0 - t;
        let x = u * u * u * p0[0]
            + 3.0 * u * u * t * p1[0]
            + 3.0 * u * t * t * p2[0]
            + t * t * t * p3[0];
        let y = u * u * u * p0[1]
            + 3.0 * u * u * t * p1[1]
            + 3.0 * u * t * t * p2[1]
            + t * t * t * p3[1];
        let dx = 3.0 * u * u * (p1[0] - p0[0])
            + 6.0 * u * t * (p2[0] - p1[0])
            + 3.0 * t * t * (p3[0] - p2[0]);
        let dy = 3.0 * u * u * (p1[1] - p0[1])
            + 6.0 * u * t * (p2[1] - p1[1])
            + 3.0 * t * t * (p3[1] - p2[1]);
        let len = (dx * dx + dy * dy).sqrt().max(1e-4);
        let nx = -dy / len;
        let ny = dx / len;
        let w = if t < 0.45 {
            let s = t / 0.45;
            w_root + (w_mid - w_root) * smoothstep(s)
        } else {
            let s = (t - 0.45) / 0.55;
            w_mid + (w_tip - w_mid) * (s * s)
        };
        left_pts.push([x + nx * w * 0.5, y + ny * w * 0.5]);
        right_pts.push([x - nx * w * 0.5, y - ny * w * 0.5]);
    }
    let mut d = format!("M {:.1} {:.1}", left_pts[0][0], left_pts[0][1]);
    for pt in &left_pts[1..] {
        d.push_str(&format!(" L {:.1} {:.1}", pt[0], pt[1]));
    }
    for pt in right_pts.iter().rev() {
        d.push_str(&format!(" L {:.1} {:.1}", pt[0], pt[1]));
    }
    d.push_str(" Z");
    d
}

fn main() {
    let preview_only = std::env::var("YANSHI_PREVIEW_ONLY").ok().as_deref() == Some("1");
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).ok();

    let mut ws = Workspace::in_memory(DocumentSettings::default())
        .with_assets_dir(Some(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets"
        ))));
    let doc_id = "twilight_seaside_station";
    ws.create_document(NewDocument::new(doc_id, 1280, 720), "agent:yanshi", "s_cinematic")
        .expect("create_document");

    let reg = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "agent:yanshi", "s_cinematic");
    let mut rng = Rng::new(20261228);
    let mut calls: Vec<Value> = Vec::new();

    // ========================================================================
    // 1. 暮色晚霞天空与低空夕阳大光晕（bg_sky + bg_cirrus）
    // ========================================================================
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "bg_sky", "name": "暮色天空" }));
    let sky_bands: &[([u8; 4], [u8; 4], f64, f64)] = &[
        ([20, 35, 78, 255], [46, 68, 118, 255], 0.0, 145.0),
        ([46, 68, 118, 255], [112, 96, 138, 255], 140.0, 124.0),
        ([112, 96, 138, 255], [218, 136, 114, 255], 258.0, 94.0),
        ([218, 136, 114, 255], [255, 224, 148, 255], 346.0, 62.0),
    ];
    for &(from, to, y, h) in sky_bands {
        must_call(
            &reg,
            &mut ctx,
            "gradient_fill",
            json!({
                "layer_id": "bg_sky",
                "kind": "linear",
                "angle": 90.0,
                "from": { "r": from[0], "g": from[1], "b": from[2], "a": from[3] },
                "to": { "r": to[0], "g": to[1], "b": to[2], "a": to[3] },
                "region": { "x": 0.0, "y": y, "w": 1280.0, "h": h }
            }),
        );
    }
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "bg_sky",
            "kind": "radial",
            "center": { "x": 1145.0, "y": 374.0 },
            "radius": 460.0,
            "from": { "r": 255, "g": 245, "b": 202, "a": 235 },
            "to": { "r": 255, "g": 168, "b": 108, "a": 0 },
            "region": { "x": 0.0, "y": 0.0, "w": 1280.0, "h": 405.0 }
        }),
    );

    // 柔美高空卷云（bg_cirrus）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "bg_cirrus", "name": "高空柔云" }));
    for i in 0..55 {
        let cx = rng.range(30.0, 920.0);
        let cy = rng.range(24.0, 155.0);
        let n = fbm(cx * 0.008, cy * 0.025, 3);
        if n < 0.46 {
            continue;
        }
        let w = rng.range(45.0, 130.0);
        let h = rng.range(8.0, 18.0);
        let warm = ((cx / 1000.0) * 0.6 + (cy / 180.0) * 0.4).clamp(0.0, 1.0);
        let col = to_rgba(lerp_rgb([108.0, 92.0, 130.0], [238.0, 166.0, 134.0], warm), 255);
        calls.push(soft_dab("bg_cirrus", cx, cy, w * 0.45, rng.range(-3.0, 3.0), h, col, 0.08, 0.28 + (i % 3) as f64 * 0.05));
    }
    flush_batch(&reg, &mut ctx, &mut calls);
    must_call(&reg, &mut ctx, "add_filter", json!({ "layer_id": "bg_cirrus", "filter_name": "gaussian_blur", "params": { "sigma": 4.5 } }));

    // ========================================================================
    // 2. 体积光线步进新海诚积雨云（bg_clouds）— 1400+ 道分形自阴影厚涂笔触！
    // ========================================================================
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "bg_clouds", "name": "体积光影积雨云" }));
    struct CloudDab {
        light: f64,
        x: f64,
        y: f64,
        size: f64,
        hardness: f64,
        opacity: f64,
    }
    let mut cloud_dabs: Vec<CloudDab> = Vec::with_capacity(1800);
    // 太阳方向向量（从云体指向右下海平线夕阳）
    let sun_x = 1160.0_f64;
    let sun_y = 372.0_f64;

    // 多尺度分层采样：先粗笔触铺实体积核心，再细笔触刻画沸腾菜花边缘
    for &(step, min_d, sz_lo, sz_hi, hard, op) in &[
        (16.0_f64, 0.24_f64, 24.0_f64, 42.0_f64, 0.22_f64, 0.78_f64),
        (10.0_f64, 0.16_f64, 13.0_f64, 24.0_f64, 0.34_f64, 0.72_f64),
    ] {
        let mut gy = 36.0;
        while gy < 398.0 {
            let mut gx = 24.0;
            while gx < 1272.0 {
                let x = gx + rng.range(-step * 0.45, step * 0.45);
                let y = gy + rng.range(-step * 0.45, step * 0.45);
                let d = cumulus_density(x, y);
                if d > min_d {
                    // 沿着指向太阳的向量做 4 步光线步进，计算真实体积遮挡光学厚度！
                    let vx = sun_x - x;
                    let vy = sun_y - y;
                    let vlen = (vx * vx + vy * vy).sqrt().max(1.0);
                    let ux = vx / vlen;
                    let uy = vy / vlen;
                    let mut occ = 0.0;
                    for s in 1..=4 {
                        let dist = s as f64 * 19.0;
                        occ += cumulus_density(x + ux * dist, y + uy * dist) * (1.15 - s as f64 * 0.15);
                    }
                    // Beer-Lambert 透射 + 顶部受光增强 + 边缘银边前向散射
                    let transmit = (-occ * 0.82).exp();
                    let right_face = ((x - 940.0) / 260.0).clamp(0.0, 1.0);
                    let edge_rim = (1.0 - ((d - min_d) / 0.48).clamp(0.0, 1.0)) * (0.30 + 0.70 * ux.max(0.0));
                    let sun_prox = (1.0 - (vlen / 640.0).clamp(0.0, 1.0)) * 0.34;
                    let height_boost = ((380.0 - y) / 340.0).clamp(0.0, 1.0) * 0.18;
                    let detail_mod = (fbm(x * 0.045, y * 0.045, 2) - 0.5) * 0.20;
                    let light = (transmit * 0.80 + edge_rim * 0.34 + sun_prox + right_face * 0.16 + height_boost + detail_mod).clamp(0.0, 1.0);
                    let size = rng.range(sz_lo, sz_hi) * (0.72 + d.min(0.9) * 0.45);
                    cloud_dabs.push(CloudDab {
                        light,
                        x,
                        y,
                        size,
                        hardness: hard,
                        opacity: op,
                    });
                }
                gx += step;
            }
            gy += step;
        }
    }
    // 按亮度由暗到亮排序绘制（画家算法：深紫暗部打底 -> 藕粉中调 -> 杏橘受光 -> 奶白高光菜花脊！）
    cloud_dabs.sort_by(|a, b| a.light.partial_cmp(&b.light).unwrap());
    for dab in &cloud_dabs {
        let col = shinkai_cloud_color(dab.light);
        let dx = rng.range(-dab.size * 0.14, dab.size * 0.14);
        let dy = rng.range(-dab.size * 0.08, dab.size * 0.08);
        calls.push(soft_dab("bg_clouds", dab.x, dab.y, dx, dy, dab.size, col, dab.hardness, dab.opacity));
    }
    flush_batch(&reg, &mut ctx, &mut calls);
    // 极轻高斯柔化融合笔触颗粒，保留新海诚标志性锐利菜花边缘
    must_call(&reg, &mut ctx, "add_filter", json!({ "layer_id": "bg_clouds", "filter_name": "gaussian_blur", "params": { "sigma": 0.85 } }));

    // ========================================================================
    // 3. 层叠森林远山与大气雾霭（bg_hills）
    // ========================================================================
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "bg_hills", "name": "层叠海滨远山" }));
    // 右侧极远淡紫岬角
    calls.push(path_call(
        "bg_hills",
        "M 1010 400 C 1072 384 1142 374 1212 370 C 1246 368 1268 366 1280 364 L 1280 402 L 1010 402 Z",
        Some("#786B88"), 0.88, None,
    ));
    // 左侧远山（fBM 起伏轮廓）
    let mut far_d = String::from("M 0 402 L 0 282");
    for i in 0..=40 {
        let t = i as f64 / 40.0;
        let x = t * 520.0;
        let base_y = 282.0 + t * t * 118.0 - (t * 3.14).sin() * 24.0;
        let y = (base_y + (fbm(x * 0.02, 1.5, 3) - 0.5) * 18.0).min(400.0);
        far_d.push_str(&format!(" L {:.1} {:.1}", x, y));
    }
    far_d.push_str(" L 520 402 Z");
    calls.push(path_call("bg_hills", &far_d, Some("#434F6E"), 0.96, None));

    // 左侧近层青翠森林山脊
    let mut near_d = String::from("M 0 402 L 0 310");
    for i in 0..=48 {
        let t = i as f64 / 48.0;
        let x = t * 430.0;
        let base_y = 310.0 + t * t * 90.0 - (t * 2.8).sin() * 14.0;
        let y = (base_y + (fbm(x * 0.035, 8.2, 3) - 0.5) * 14.0).min(400.0);
        near_d.push_str(&format!(" L {:.1} {:.1}", x, y));
    }
    near_d.push_str(" L 430 402 Z");
    calls.push(path_call("bg_hills", &near_d, Some("#243943"), 1.0, None));

    // 森林山坡松林树冠点画与夕阳微光擦边
    for _ in 0..110 {
        let t = rng.f();
        let x = t * 415.0;
        let ridge_y = 310.0 + t * t * 88.0 - (t * 2.8).sin() * 14.0;
        let y = ridge_y + rng.range(-3.0, (400.0 - ridge_y).max(2.0) * 0.85);
        let sunlit = (y - ridge_y) < 12.0 && t > 0.25;
        let col = if sunlit {
            [118, 108, 92, 255]
        } else if rng.f() > 0.5 {
            [30, 48, 56, 255]
        } else {
            [42, 62, 66, 255]
        };
        calls.push(soft_dab("bg_hills", x, y, rng.range(2.0, 5.0), 1.0, rng.range(6.0, 14.0), col, 0.50, 0.82));
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 4. 菲涅尔多频波浪暮色海面（bg_ocean）— 透视波浪法线 + 夕阳高光漏斗 + 浪花
    // ========================================================================
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "bg_ocean", "name": "菲涅尔波光海面" }));
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "bg_ocean",
            "kind": "linear",
            "angle": 90.0,
            "from": { "r": 152, "g": 124, "b": 146, "a": 255 },
            "to": { "r": 58, "g": 68, "b": 106, "a": 255 },
            "region": { "x": 0.0, "y": 396.0, "w": 1280.0, "h": 135.0 }
        }),
    );
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "bg_ocean",
            "kind": "linear",
            "angle": 90.0,
            "from": { "r": 58, "g": 68, "b": 106, "a": 255 },
            "to": { "r": 24, "g": 36, "b": 66, "a": 255 },
            "region": { "x": 0.0, "y": 528.0, "w": 1280.0, "h": 192.0 }
        }),
    );
    // 夕阳暖橙-金粉大气反射底光
    calls.push(soft_dab("bg_ocean", 1130.0, 416.0, 150.0, 12.0, 185.0, [255, 206, 138, 255], 0.03, 0.64));
    calls.push(soft_dab("bg_ocean", 1075.0, 500.0, 165.0, 28.0, 240.0, [238, 162, 118, 255], 0.03, 0.42));
    calls.push(soft_dab("bg_ocean", 1015.0, 610.0, 185.0, 34.0, 270.0, [206, 138, 116, 255], 0.03, 0.26));

    // 900+ 道基于透视波浪法线的海面笔触（远密细、近宽厚，模拟真实菲涅尔镜面碎光！）
    for row in 0..52 {
        let t = (row as f64 / 51.0).powf(1.48);
        let y = 401.0 + t * 314.0;
        let wave_h = 1.4 + t * 4.4;
        let sun_cx = 1135.0 - t * 135.0;
        let sun_spread = 28.0 + t * 245.0;
        let count_in_row = 16 + (row % 5);
        for c in 0..count_in_row {
            let x = ((c as f64 + rng.range(0.1, 0.9)) / count_in_row as f64) * 1280.0;
            // 世界坐标波浪斜率
            let wu = x * (0.018 / (0.18 + t));
            let wv = 18.0 / (0.06 + t);
            let slope = fbm(wu, wv * 0.35, 3) - 0.5;
            let dist_sun = ((x - sun_cx).abs() / sun_spread).min(1.5);
            let half_w = rng.range(12.0, 38.0) * (0.28 + t * 1.25);

            // 菲涅尔反射配色：背光波谷深蓝，迎光波峰映出晚霞紫粉或炙热碎金
            let (col, op) = if dist_sun < 0.85 && slope > -0.05 {
                let glitter = ((1.0 - dist_sun / 0.85) * (0.55 + slope * 1.4)).clamp(0.0, 1.0);
                if glitter > 0.62 {
                    ([255, 251, 222, 255], 0.88)
                } else if glitter > 0.32 {
                    ([255, 212, 134, 255], 0.72)
                } else {
                    ([232, 156, 114, 255], 0.50)
                }
            } else if slope < -0.06 {
                ([24, 34, 62, 255], 0.44)
            } else {
                let sky_tint = lerp_rgb([92.0, 96.0, 136.0], [186.0, 140.0, 142.0], (1.0 - t) * 0.65);
                (to_rgba(sky_tint, 255), 0.32)
            };
            calls.push(soft_stroke(
                "bg_ocean",
                vec![
                    [(x - half_w).clamp(2.0, 1278.0), y, 0.28],
                    [x.clamp(2.0, 1278.0), y + slope * 1.8, 1.0],
                    [(x + half_w).clamp(2.0, 1278.0), y, 0.28],
                ],
                col,
                wave_h,
                0.28,
                op,
                true,
            ));
        }
    }
    // 额外加强夕阳主光路核心闪烁碎金点（致敬参考图高密波光）
    for i in 0..140 {
        let t = (i as f64 / 139.0).powf(1.45);
        let y = 402.0 + t * 308.0;
        let sun_cx = 1135.0 - t * 135.0;
        let spread = 18.0 + t * 140.0;
        let g = (rng.f() + rng.f() + rng.f()) / 3.0 - 0.5;
        let x = sun_cx + g * 2.0 * spread;
        let hw = rng.range(4.0, 18.0) * (0.35 + t * 1.05);
        calls.push(soft_stroke(
            "bg_ocean",
            vec![
                [(x - hw).clamp(2.0, 1278.0), y, 0.2],
                [x.clamp(2.0, 1278.0), y, 1.0],
                [(x + hw).clamp(2.0, 1278.0), y, 0.2],
            ],
            [255, 250, 220, 255],
            1.4 + t * 2.4,
            0.40,
            0.88,
            true,
        ));
    }
    // 柔美海岸斜向破碎浪花（多层波浪泡沫带）
    for &(y0, y1, op) in &[(568.0_f64, 650.0_f64, 0.36_f64), (618.0, 716.0, 0.44)] {
        for s in 0..22 {
            let f = s as f64 / 21.0;
            let x = 735.0 + f * 535.0;
            let y = y0 + f * (y1 - y0) + (f * 14.0).sin() * 3.0;
            let w = rng.range(18.0, 42.0);
            calls.push(soft_dab("bg_ocean", x, y, w * 0.45, 2.2, rng.range(4.5, 9.0), [224, 230, 244, 255], 0.16, op));
            calls.push(soft_dab("bg_ocean", x, y - 1.5, w * 0.3, 1.2, rng.range(2.2, 4.5), [255, 240, 206, 255], 0.30, op * 0.85));
        }
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 5. 细部锈红铁路高架桥、桥墩水影与接触网（mid_bridge）
    // ========================================================================
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "mid_bridge", "name": "跨海高架桥与接触网" }));
    let piers = [92.0, 232.0, 372.0, 512.0, 652.0, 792.0, 932.0, 1072.0, 1212.0];
    for &px in &piers {
        for r in 0..9 {
            let ry = 406.0 + r as f64 * 9.0;
            let wobble = ((px * 0.13 + r as f64 * 1.9).sin()) * 4.0;
            calls.push(soft_stroke(
                "mid_bridge",
                vec![
                    [px - 15.0 + wobble, ry, 0.4],
                    [px + wobble, ry, 1.0],
                    [px + 15.0 + wobble, ry, 0.4],
                ],
                [26, 32, 54, 255], 6.5, 0.14, 0.44 - r as f64 * 0.04, true,
            ));
        }
        // 梯形帽梁与多面受光混凝土桥墩
        calls.push(rect_call("mid_bridge", px - 19.0, 396.0, 38.0, 8.5, "#36384D", 1.0, None));
        calls.push(rect_call("mid_bridge", px - 12.5, 404.0, 25.0, 56.0, "#4B4D64", 1.0, None));
        calls.push(rect_call("mid_bridge", px - 12.5, 404.0, 10.5, 56.0, "#2A2E42", 0.94, None));
        calls.push(rect_call("mid_bridge", px + 9.0, 404.0, 3.5, 56.0, "#DFA680", 0.85, None));
        calls.push(rect_call("mid_bridge", px - 13.5, 453.0, 27.0, 8.0, "#20273B", 0.92, None));
    }
    // 锈红钢板梁（顶部夕阳金棱 + 腹板 + 竖向加劲肋 + 底部阴影）
    calls.push(rect_call("mid_bridge", 0.0, 381.0, 1280.0, 3.2, "#E4A882", 0.95, None));
    calls.push(rect_call("mid_bridge", 0.0, 384.0, 1280.0, 11.0, "#6E3E3B", 1.0, None));
    for x in (6..1280).step_by(18) {
        calls.push(rect_call("mid_bridge", x as f64, 384.0, 1.6, 11.0, "#4E2B2B", 0.72, None));
    }
    calls.push(rect_call("mid_bridge", 0.0, 394.5, 1280.0, 5.5, "#252032", 0.96, None));
    calls.push(rect_call("mid_bridge", 0.0, 374.5, 1280.0, 1.4, "#5A4448", 0.86, None));
    for x in (8..1280).step_by(20) {
        calls.push(rect_call("mid_bridge", x as f64, 375.0, 1.3, 6.8, "#463944", 0.82, None));
    }
    let poles = [140.0, 388.0, 636.0, 884.0, 1132.0];
    for &px in &poles {
        calls.push(rect_call("mid_bridge", px - 2.0, 312.0, 4.0, 70.0, "#343649", 0.96, None));
        calls.push(rect_call("mid_bridge", px + 1.0, 312.0, 1.2, 70.0, "#D49E7E", 0.68, None));
        calls.push(rect_call("mid_bridge", px - 16.0, 325.0, 32.0, 2.2, "#383A4E", 0.94, None));
        calls.push(rect_call("mid_bridge", px - 10.0, 336.0, 20.0, 1.6, "#383A4E", 0.88, None));
    }
    for w in 0..(poles.len() + 1) {
        let x0 = if w == 0 { 0.0 } else { poles[w - 1] };
        let x1 = if w == poles.len() { 1280.0 } else { poles[w] };
        let xm = (x0 + x1) * 0.5;
        calls.push(bezier_stroke(
            "mid_bridge",
            [x0, 325.0], [x0 + (xm - x0) * 0.5, 332.5], [x1 - (x1 - xm) * 0.5, 332.5], [x1, 325.0],
            12, 0.8, 0.8, 0.8, [52, 50, 68, 220], 1.2, 0.82, 0.80,
        ));
        calls.push(soft_stroke("mid_bridge", vec![[x0, 336.5, 0.8], [x1, 336.5, 0.8]], [60, 56, 74, 210], 1.0, 0.82, 0.72, false));
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 6. 两节日式复古海岸发光电车（带车内剪影与海面摇曳倒影）（mid_train）
    // ========================================================================
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "mid_train", "name": "海岸发光电车" }));
    let train_x = 692.0;
    let train_y = 344.0;
    let car_w = 148.0;

    for car in 0..2 {
        let cx = train_x + car as f64 * (car_w + 6.0);
        for w in 0..6 {
            let wx = cx + 14.0 + w as f64 * 22.0;
            for r in 0..6 {
                let ry = 412.0 + r as f64 * 11.0;
                let wob = ((wx * 0.11 + r as f64 * 2.2).sin()) * 4.5;
                calls.push(soft_stroke(
                    "mid_train",
                    vec![
                        [wx - 9.0 + wob, ry, 0.3],
                        [wx + wob, ry, 1.0],
                        [wx + 9.0 + wob, ry, 0.3],
                    ],
                    [255, 214, 134, 255], 3.2 + r as f64 * 0.55, 0.16, 0.48 - r as f64 * 0.068, true,
                ));
            }
        }
    }
    calls.push(rect_call("mid_train", train_x + car_w - 1.0, train_y + 5.0, 8.0, 29.0, "#1D202C", 1.0, None));
    for car in 0..2 {
        let cx = train_x + car as f64 * (car_w + 6.0);
        calls.push(rect_call("mid_train", cx + 3.0, train_y - 2.5, car_w - 6.0, 4.5, "#5A5E70", 1.0, None));
        calls.push(rect_call("mid_train", cx + 5.0, train_y - 3.0, car_w - 10.0, 1.5, "#F6CA94", 0.88, None));
        calls.push(rect_call("mid_train", cx + 34.0, train_y - 6.5, 26.0, 4.5, "#4A4E5E", 1.0, None));
        calls.push(rect_call("mid_train", cx + 88.0, train_y - 6.5, 26.0, 4.5, "#4A4E5E", 1.0, None));
        if car == 0 {
            calls.push(path_call(
                "mid_train",
                &format!(
                    "M {} {} L {} {} L {} {} L {} {}",
                    cx + 20.0, train_y - 3.0, cx + 12.0, train_y - 10.0,
                    cx + 22.0, train_y - 16.0, cx + 32.0, train_y - 10.0
                ),
                None, 0.95, Some(("#36394A", 1.6)),
            ));
            calls.push(rect_call("mid_train", cx + 10.0, train_y - 17.0, 24.0, 1.8, "#36394A", 0.95, None));
        }
        calls.push(rect_call("mid_train", cx, train_y + 1.0, car_w, 21.0, "#E4DBC4", 1.0, Some(("#383946", 1.0))));
        calls.push(rect_call("mid_train", cx, train_y + 21.0, car_w, 13.0, "#2A4940", 1.0, Some(("#20322E", 1.0))));
        calls.push(rect_call("mid_train", cx + 1.0, train_y + 20.0, car_w - 2.0, 2.0, "#DDA866", 0.95, None));
        calls.push(rect_call("mid_train", cx + 8.0, train_y + 34.0, car_w - 16.0, 4.5, "#1C1E2A", 1.0, None));
        for w in 0..6 {
            let wx = cx + 8.0 + w as f64 * 22.4;
            calls.push(soft_dab("mid_train", wx + 8.0, train_y + 11.5, 4.0, 1.5, 24.0, [255, 210, 128, 255], 0.08, 0.36));
            calls.push(rect_call("mid_train", wx, train_y + 5.5, 16.5, 12.0, "#423E48", 1.0, None));
            calls.push(rect_call("mid_train", wx + 1.2, train_y + 6.7, 14.1, 9.6, "#FFF3C2", 0.98, None));
            calls.push(rect_call("mid_train", wx + 1.2, train_y + 11.8, 14.1, 4.5, "#FFD07C", 0.52, None));
            // 车窗内若隐若现的扶手吊环剪影
            calls.push(rect_call("mid_train", wx + 7.5, train_y + 7.2, 1.2, 4.8, "#C89858", 0.45, None));
        }
    }
    let head_x = train_x + car_w * 2.0 + 6.0;
    calls.push(soft_dab("mid_train", head_x + 4.0, train_y + 24.0, 2.0, 1.0, 16.0, [255, 248, 206, 255], 0.12, 0.85));
    calls.push(path_call(
        "mid_train",
        &format!("M {} {} L {} {} L {} {} Z", head_x, train_y + 22.0, head_x + 92.0, train_y + 8.0, head_x + 92.0, train_y + 40.0),
        Some("#FFE8A6"), 0.16, None,
    ));
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 7. 京阿尼风 3/4 背影水手服少女 — 赛璐珞精致衣褶 + 45 缕 S 形丝绸发束 + 实体扶栏右手
    // ========================================================================
    // (a) 水手服与百褶裙（girl_body）— 干净赛璐珞分层明暗，零脏污棕块！
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "girl_body", "name": "水手服少女身体" }));
    // 百褶水手裙底色
    calls.push(path_call(
        "girl_body",
        "M 442 526 C 406 584 364 656 320 720 L 586 720 C 578 654 564 584 548 530 Z",
        Some("#1E273E"), 1.0, None,
    ));
    // 9 道精致赛璐珞百褶裙光影切面（深蓝折谷 + 冷灰天光受光棱 + 右侧夕阳暖金微光）
    let skirt_facets: &[(&str, &str, f64)] = &[
        ("M 444 528 L 352 720 L 320 720 L 424 558 Z", "#13192B", 0.92),
        ("M 458 530 L 386 720 L 364 720 L 444 532 Z", "#2B3756", 0.72),
        ("M 474 532 L 420 720 L 398 720 L 462 532 Z", "#13192B", 0.90),
        ("M 492 534 L 462 720 L 438 720 L 478 534 Z", "#2F3C5E", 0.74),
        ("M 510 534 L 500 720 L 478 720 L 496 534 Z", "#141A2E", 0.90),
        ("M 528 534 L 540 720 L 516 720 L 514 534 Z", "#344266", 0.72),
        ("M 544 532 L 574 720 L 552 720 L 534 534 Z", "#161E34", 0.88),
        // 右沿夕阳暖橘漫反射边
        ("M 544 532 C 560 588 574 654 586 720 L 574 720 C 562 656 548 590 538 534 Z", "#6D5460", 0.58),
    ];
    for &(d, col, op) in skirt_facets {
        calls.push(path_call("girl_body", d, Some(col), op, None));
    }
    // 上身水手服主廓形
    calls.push(path_call(
        "girl_body",
        "M 472 352 C 452 390 436 458 436 532 C 474 542 516 542 552 534 C 562 478 574 422 574 366 C 556 346 508 338 472 352 Z",
        Some("#212B44"), 1.0, None,
    ));
    // 上衣赛璐珞立体阴影褶皱（领下投影、背脊折痕、腰际挤压褶）
    calls.push(path_call("girl_body", "M 454 436 C 488 452 532 456 566 446 C 560 470 554 504 546 534 C 508 540 468 538 438 532 C 440 494 446 462 454 436 Z", Some("#161E33"), 0.85, None));
    calls.push(path_call("girl_body", "M 464 444 C 490 456 518 468 544 494 C 520 486 488 474 456 464 Z", Some("#2E3B5C"), 0.65, None));
    calls.push(path_call("girl_body", "M 454 494 C 484 506 516 510 548 504 C 536 520 508 526 462 516 Z", Some("#111728"), 0.78, None));
    // 右臂自然屈肘扶栏
    calls.push(path_call(
        "girl_body",
        "M 556 368 C 590 398 618 458 638 522 C 646 552 646 574 624 584 C 600 592 568 572 548 538 C 554 488 560 436 546 392 Z",
        Some("#232E4A"), 1.0, None,
    ));
    // 右臂内侧阴影 + 肘部折皱
    calls.push(path_call(
        "girl_body",
        "M 552 406 C 574 446 592 496 604 548 C 614 568 624 578 636 574 C 618 592 586 582 552 542 C 554 492 558 446 552 406 Z",
        Some("#141B30"), 0.88, None,
    ));
    // 右臂受光外侧柔和夕阳暖色面（干净赛璐珞切面，绝非大圆点！）
    calls.push(path_call(
        "girl_body",
        "M 560 370 C 592 402 618 460 636 524 C 642 546 642 562 634 572 L 622 564 C 626 546 618 506 602 464 C 588 424 572 392 554 374 Z",
        Some("#46425C"), 0.72, None,
    ));
    // 袖口白双线
    calls.push(bezier_stroke("girl_body", [588.0, 566.0], [608.0, 564.0], [624.0, 556.0], [636.0, 542.0], 10, 0.85, 0.95, 0.85, [242, 244, 250, 255], 2.4, 0.82, 0.96));
    calls.push(bezier_stroke("girl_body", [584.0, 558.0], [604.0, 556.0], [620.0, 548.0], [632.0, 534.0], 10, 0.85, 0.95, 0.85, [240, 242, 248, 255], 1.7, 0.82, 0.92));

    // 水手领（带自然肩背起伏与双白边）
    calls.push(path_call(
        "girl_body",
        "M 468 354 C 498 340 546 344 574 366 C 584 398 584 426 574 446 C 534 452 486 446 446 436 C 450 404 456 376 468 354 Z",
        Some("#24304C"), 1.0, None,
    ));
    calls.push(path_call("girl_body", "M 526 350 C 550 352 566 360 574 368 C 582 396 582 422 574 444 L 552 446 C 556 418 552 384 526 350 Z", Some("#354266"), 0.65, None));
    calls.push(path_call("girl_body", "M 454 428 C 492 438 536 442 568 437 C 576 418 576 394 568 370", None, 0.96, Some(("#F0F4FA", 3.0))));
    calls.push(path_call("girl_body", "M 460 420 C 494 429 534 433 561 428 C 568 412 568 392 561 373", None, 0.92, Some(("#E6ECF8", 1.6))));

    // 精致暖褐动漫外轮廓线稿 + 锐利渐细夕阳金边高光
    calls.push(bezier_stroke("girl_body", [564.0, 366.0], [596.0, 404.0], [622.0, 464.0], [640.0, 534.0], 18, 0.35, 1.0, 0.40, [255, 222, 154, 255], 3.8, 0.45, 0.94));
    calls.push(bezier_stroke("girl_body", [548.0, 536.0], [562.0, 594.0], [574.0, 656.0], [584.0, 718.0], 16, 0.25, 0.90, 0.35, [255, 214, 144, 255], 3.2, 0.45, 0.86));
    calls.push(path_call("girl_body", "M 468 354 C 452 390 436 458 436 532 C 406 588 364 656 320 720", None, 0.92, Some(("#141826", 1.7))));
    calls.push(path_call("girl_body", "M 556 368 C 590 398 618 458 638 522 C 646 552 646 574 624 584", None, 0.90, Some(("#2A1E24", 1.5))));
    flush_batch(&reg, &mut ctx, &mut calls);

    // (b) 48 缕京阿尼风柔顺垂坠 S 形海风长发（girl_hair_back）— 先于 girl_head 创建，
    //     使后脑发冠自然无缝覆盖发根，彻底消除发根拉链缝与直刺扫把感！
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "girl_hair_back", "name": "海风柔顺长发" }));
    // Pass 1: 丰盈深栗紫底层大波浪发幕（顺肩背自然垂坠，尾端优雅微卷）
    let deep_locks: &[([f64; 2], [f64; 2], [f64; 2], [f64; 2], f64, f64)] = &[
        ([512.0, 214.0], [456.0, 260.0], [388.0, 304.0], [298.0, 294.0], 28.0, 24.0),
        ([516.0, 236.0], [456.0, 292.0], [384.0, 344.0], [284.0, 346.0], 30.0, 26.0),
        ([518.0, 262.0], [456.0, 326.0], [384.0, 384.0], [282.0, 398.0], 30.0, 25.0),
        ([514.0, 290.0], [456.0, 362.0], [392.0, 422.0], [312.0, 456.0], 28.0, 22.0),
        ([506.0, 322.0], [462.0, 392.0], [414.0, 454.0], [362.0, 502.0], 26.0, 20.0),
        ([500.0, 352.0], [470.0, 418.0], [442.0, 474.0], [418.0, 524.0], 24.0, 18.0),
    ];
    for &(p0, p1, p2, p3, wr, wm) in deep_locks {
        let d = hair_ribbon_path(p0, p1, p2, p3, wr, wm, 1.8);
        calls.push(path_call("girl_hair_back", &d, Some("#241A20"), 0.99, None));
    }

    // Pass 2: 22 缕中层暖栗棕丝绸 S 波浪发束（无生硬黑描边，丝滑融合，尾端随海风轻盈上翘）
    for i in 0..22 {
        let f = i as f64 / 21.0;
        let root_x = 516.0 - f * 18.0;
        let root_y = 208.0 + f * 118.0;
        let reach = 155.0 + (f * 3.14).sin() * 88.0 + rng.range(-16.0, 16.0);
        let droop = 76.0 + f * 158.0 + rng.range(-10.0, 12.0);
        let sway = 22.0 + (f * 4.0).sin() * 16.0;
        let p0 = [root_x, root_y];
        let p1 = [root_x - reach * 0.30, root_y + droop * 0.52 + sway * 0.45];
        let p2 = [root_x - reach * 0.68, root_y + droop * 0.96 + sway * 0.15];
        let p3 = [root_x - reach, root_y + droop - sway * 0.65 + rng.range(-8.0, 6.0)];
        let wr = rng.range(13.0, 20.0);
        let wm = rng.range(9.0, 15.0);
        let col = if i % 3 == 0 { "#322329" } else if i % 3 == 1 { "#3E2B30" } else { "#2A1E24" };
        let d = hair_ribbon_path(p0, p1, p2, p3, wr, wm, 1.2);
        calls.push(path_call("girl_hair_back", &d, Some(col), 0.95, None));
    }

    // Pass 3: 18 缕表层受光暖棕与夕阳逆光琥珀金柔发（外缘轻盈分束 + 通透逆光发梢）
    for i in 0..18 {
        let f = i as f64 / 17.0;
        let root_x = 512.0 - f * 16.0;
        let root_y = 206.0 + f * 112.0;
        let reach = 175.0 + (f * 3.14).sin() * 92.0 + rng.range(-14.0, 16.0);
        let droop = 64.0 + f * 154.0 + rng.range(-10.0, 10.0);
        let sway = 20.0 + (f * 3.8).cos() * 14.0;
        let p0 = [root_x, root_y];
        let p1 = [root_x - reach * 0.32, root_y + droop * 0.48 + sway * 0.40];
        let p2 = [root_x - reach * 0.70, root_y + droop * 0.92 + sway * 0.10];
        let p3 = [root_x - reach, root_y + droop - sway * 0.70];
        let is_rim = i < 4 || i % 3 == 0;
        let col = if is_rim { "#8A564A" } else { "#4F3639" };
        let d = hair_ribbon_path(p0, p1, p2, p3, rng.range(6.5, 10.5), rng.range(4.2, 7.2), 0.7);
        calls.push(path_call("girl_hair_back", &d, Some(col), if is_rim { 0.72 } else { 0.84 }, None));
        if i % 2 == 0 {
            let mid = [
                0.125 * p0[0] + 0.375 * p1[0] + 0.375 * p2[0] + 0.125 * p3[0],
                0.125 * p0[1] + 0.375 * p1[1] + 0.375 * p2[1] + 0.125 * p3[1],
            ];
            calls.push(bezier_stroke(
                "girl_hair_back",
                mid,
                [mid[0] * 0.45 + p2[0] * 0.55, mid[1] * 0.45 + p2[1] * 0.55],
                p2,
                p3,
                12, 0.20, 0.75, 0.08, [242, 174, 114, 240], 1.9, 0.38, 0.72,
            ));
        }
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // (c) 少女 3/4 侧面精致头颈与圆润后脑发冠（girl_head）— 覆盖发根，零拉链接缝！
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "girl_head", "name": "少女侧颜头颈" }));
    // 纤细优雅颈部（宽度收窄至自然日系比例）
    calls.push(path_call("girl_head", "M 530 302 L 558 306 L 552 354 L 522 350 Z", Some("#ECC0AA"), 1.0, Some(("#6E443E", 1.15))));
    calls.push(path_call("girl_head", "M 528 304 C 540 315 550 318 557 316 L 555 334 C 543 336 532 330 526 320 Z", Some("#C48A7E"), 0.72, None));
    // 柔美日系动漫 3/4 侧颜（圆润脸颊、精致微翘小鼻与柔和下颌）
    calls.push(path_call(
        "girl_head",
        "M 526 208 C 556 202 580 218 585 244 C 587 251 589 256 590 260 C 591 263 588 266 586 268 C 586 274 584 281 581 287 C 577 296 569 306 558 311 C 546 316 532 314 522 304 C 510 292 504 268 506 244 C 508 224 516 212 526 208 Z",
        Some("#F8D7C2"), 1.0, Some(("#6E4540", 1.15)),
    ));
    calls.push(bezier_stroke("girl_head", [583.0, 242.0], [589.0, 256.0], [586.0, 276.0], [572.0, 302.0], 12, 0.3, 0.9, 0.3, [255, 242, 214, 255], 2.0, 0.35, 0.85));
    calls.push(soft_dab("girl_head", 572.0, 276.0, 4.5, 3.5, 15.0, [242, 166, 152, 255], 0.08, 0.28));
    calls.push(bezier_stroke("girl_head", [575.0, 252.0], [580.0, 250.0], [584.0, 251.0], [588.0, 249.0], 6, 0.8, 0.9, 0.2, [46, 32, 38, 255], 1.5, 0.80, 0.90));
    // 细腻小耳廓
    calls.push(path_call("girl_head", "M 547 256 C 553 256 556 263 554 271 C 552 277 546 278 543 273 C 541 267 542 259 547 256 Z", Some("#F0C4AE"), 1.0, Some(("#7E5048", 0.95))));
    // 圆润丰盈的后脑发冠（宽舒柔和，无缝衔接后方飘发！）
    calls.push(path_call(
        "girl_head",
        "M 586 228 C 578 190 546 172 508 180 C 474 188 458 220 460 262 C 462 300 478 332 508 348 C 530 336 544 308 546 272 C 548 252 554 240 564 236 C 574 234 581 242 585 256 C 590 244 590 236 586 228 Z",
        Some("#2B2025"), 1.0, Some(("#1A1318", 1.2)),
    ));
    // 后脑顺滑过渡发绺（把头顶发冠柔顺引向后方长发）
    calls.push(path_call("girl_head", &hair_ribbon_path([524.0, 198.0], [492.0, 232.0], [472.0, 278.0], [456.0, 326.0], 24.0, 18.0, 6.0), Some("#33242A"), 0.94, None));
    // 耳前柔美碎发缕
    calls.push(path_call("girl_head", &hair_ribbon_path([570.0, 224.0], [576.0, 252.0], [574.0, 280.0], [564.0, 314.0], 6.8, 5.0, 0.6), Some("#35272C"), 0.98, Some(("#1C1418", 0.75))));
    calls.push(path_call("girl_head", &hair_ribbon_path([580.0, 232.0], [584.0, 254.0], [582.0, 274.0], [576.0, 294.0], 4.2, 3.0, 0.5), Some("#463237"), 0.94, None));
    // 颅顶柔和天使环高光与夕阳金发冠
    calls.push(bezier_stroke("girl_head", [482.0, 226.0], [510.0, 204.0], [540.0, 202.0], [564.0, 220.0], 14, 0.15, 0.92, 0.15, [154, 106, 94, 255], 7.5, 0.16, 0.58));
    calls.push(bezier_stroke("girl_head", [490.0, 220.0], [516.0, 202.0], [542.0, 202.0], [562.0, 216.0], 14, 0.10, 0.78, 0.10, [226, 168, 128, 255], 3.2, 0.28, 0.56));
    calls.push(bezier_stroke("girl_head", [514.0, 180.0], [550.0, 178.0], [578.0, 198.0], [590.0, 236.0], 16, 0.25, 0.96, 0.30, [255, 218, 152, 255], 3.0, 0.38, 0.92));
    flush_batch(&reg, &mut ctx, &mut calls);

    // (d) 朱红流苏围巾右飘尾（girl_scarf_right）— 赛璐珞精致布褶 + 夕阳金边 + 编织流苏
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "girl_scarf_right", "name": "朱红围巾右飘尾" }));
    calls.push(path_call("girl_scarf_right", "M 498 338 C 522 326 562 328 584 342 C 588 358 576 376 552 380 C 522 384 494 370 492 352 Z", Some("#AE2A34"), 1.0, Some(("#5A121C", 1.3))));
    calls.push(path_call("girl_scarf_right", "M 502 354 C 526 368 556 368 578 356 C 574 374 556 382 528 380 C 508 378 498 368 502 354 Z", Some("#741724"), 0.85, None));
    calls.push(path_call("girl_scarf_right", "M 564 352 C 614 374 662 396 712 374 C 736 364 756 354 776 362 C 760 384 734 402 696 410 C 646 420 598 398 552 374 Z", Some("#BE303A"), 1.0, Some(("#5E141E", 1.2))));
    calls.push(path_call("girl_scarf_right", "M 566 368 C 618 396 672 410 732 388 C 748 382 762 374 772 366 C 756 388 730 404 694 410 C 644 418 596 396 556 374 Z", Some("#7B1826"), 0.82, None));
    calls.push(bezier_stroke("girl_scarf_right", [566.0, 353.0], [616.0, 374.0], [668.0, 392.0], [770.0, 361.0], 14, 0.35, 0.95, 0.40, [255, 192, 134, 255], 3.4, 0.35, 0.90));
    for i in 0..9 {
        let dy = i as f64 * 2.3;
        calls.push(bezier_stroke(
            "girl_scarf_right",
            [770.0 - dy * 0.45, 361.0 + dy], [784.0, 362.0 + dy + 1.4], [798.0, 366.0 + dy + 2.8], [812.0, 372.0 + dy + 4.2],
            6, 0.78, 0.55, 0.12, [196, 54, 58, 240], 1.5, 0.68, 0.88,
        ));
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // (e) 朱红流苏围巾左飘尾（girl_scarf_left）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "girl_scarf_left", "name": "朱红围巾左飘尾" }));
    calls.push(path_call("girl_scarf_left", "M 508 360 C 464 388 418 424 362 440 C 334 448 310 448 288 462 C 308 476 342 476 382 466 C 436 452 480 416 518 384 Z", Some("#AE2C36"), 1.0, Some(("#5E141E", 1.2))));
    calls.push(path_call("girl_scarf_left", "M 514 374 C 468 412 422 446 358 462 C 332 468 310 468 294 464 C 314 476 348 476 386 466 C 438 452 480 416 518 384 Z", Some("#741624"), 0.84, None));
    calls.push(bezier_stroke("girl_scarf_left", [506.0, 362.0], [458.0, 396.0], [404.0, 434.0], [298.0, 460.0], 14, 0.35, 0.90, 0.30, [248, 146, 112, 255], 3.2, 0.35, 0.86));
    for i in 0..8 {
        let dy = i as f64 * 2.2;
        calls.push(bezier_stroke(
            "girl_scarf_left",
            [294.0 + dy * 0.4, 460.0 + dy], [280.0, 464.0 + dy + 1.2], [268.0, 470.0 + dy + 2.4], [256.0, 476.0 + dy + 3.6],
            6, 0.78, 0.55, 0.12, [182, 46, 56, 240], 1.5, 0.68, 0.88,
        ));
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 8. 前景斜向叶刃厚涂灌木（fg_railing）与 fBM 微肌理锈蚀栏杆（fg_rail_metal）
    // ========================================================================
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "fg_railing", "name": "前景海风灌木" }));
    calls.push(path_call(
        "fg_railing",
        "M 0 464 C 36 452 76 472 104 504 C 140 502 178 528 196 566 C 232 576 264 608 276 648 C 296 668 308 694 316 720 L 0 720 Z",
        Some("#12211D"), 1.0, None,
    ));
    // 360 枚斜向尖叶刃笔触（4 阶明度，彻底告别圆点灌木！）
    let bush_centers: &[(f64, f64, f64, f64)] = &[
        (36.0, 518.0, 74.0, 96.0),
        (110.0, 560.0, 84.0, 100.0),
        (190.0, 614.0, 88.0, 92.0),
        (68.0, 662.0, 96.0, 74.0),
        (256.0, 672.0, 72.0, 58.0),
    ];
    for tier in 0..4 {
        let (per_cluster, col, sz_lo, sz_hi, len_lo, len_hi) = match tier {
            0 => (24, [20, 38, 32, 255], 6.5, 11.5, 12.0, 22.0),
            1 => (24, [38, 64, 46, 255], 5.5, 9.5, 10.0, 18.0),
            2 => (16, [82, 106, 56, 255], 4.5, 8.0, 8.0, 15.0),
            _ => (10, [236, 206, 112, 255], 3.2, 6.0, 6.0, 11.0),
        };
        for &(cx, cy, rx, ry) in bush_centers {
            for _ in 0..per_cluster {
                let ang = if tier >= 2 { rng.range(-1.85, 0.45) } else { rng.range(0.0, std::f64::consts::TAU) };
                let dist = if tier == 3 { rng.range(0.68, 1.04) } else if tier == 2 { rng.range(0.35, 0.96) } else { rng.f().sqrt() };
                let px = cx + ang.cos() * rx * dist + tier as f64 * 2.5;
                let py = cy + ang.sin() * ry * dist - tier as f64 * 3.5;
                let leaf_ang = rng.range(-2.4, -0.3);
                let l = rng.range(len_lo, len_hi);
                let sz = rng.range(sz_lo, sz_hi);
                calls.push(soft_stroke(
                    "fg_railing",
                    vec![
                        [px.clamp(1.0, 1279.0), py.clamp(1.0, 719.0), 0.35],
                        [(px + leaf_ang.cos() * l * 0.5).clamp(1.0, 1279.0), (py + leaf_ang.sin() * l * 0.5).clamp(1.0, 719.0), 1.0],
                        [(px + leaf_ang.cos() * l).clamp(1.0, 1279.0), (py + leaf_ang.sin() * l).clamp(1.0, 719.0), 0.12],
                    ],
                    col, sz, 0.72, 0.90, true,
                ));
            }
        }
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // 斑驳锈蚀青绿栏杆（fg_rail_metal）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "fg_rail_metal", "name": "斑驳锈绿铁栏杆" }));
    for i in 0..24 {
        let x = 20.0 + i as f64 * 54.0;
        let ty = rail_top_y(x) + 14.0;
        let w = if i % 6 == 0 { 16.0 } else { 8.5 };
        calls.push(rect_call("fg_rail_metal", x, ty, w, 720.0 - ty, "#2B4845", 1.0, Some(("#152424", 1.1))));
        calls.push(rect_call("fg_rail_metal", x + w - 2.6, ty, 2.6, 720.0 - ty, "#588074", 0.90, None));
        calls.push(rect_call("fg_rail_metal", x, ty, w, 14.0, "#142424", 0.74, None));
    }
    calls.push(path_call(
        "fg_rail_metal",
        &format!("M 0 {} L 1280 {} L 1280 {} L 0 {} Z", rail_top_y(0.0), rail_top_y(1280.0), rail_top_y(1280.0) + 12.0, rail_top_y(0.0) + 12.0),
        Some("#5E867B"), 1.0, Some(("#243A38", 1.2)),
    ));
    calls.push(path_call(
        "fg_rail_metal",
        &format!("M 0 {} L 1280 {} L 1280 {} L 0 {} Z", rail_top_y(0.0) + 12.0, rail_top_y(1280.0) + 12.0, rail_top_y(1280.0) + 27.0, rail_top_y(0.0) + 27.0),
        Some("#2B4946"), 1.0, Some(("#162726", 1.4)),
    ));
    calls.push(path_call(
        "fg_rail_metal",
        &format!("M 0 {} L 1280 {} L 1280 {} L 0 {} Z", rail_top_y(0.0) + 162.0, rail_top_y(1280.0) + 162.0, rail_top_y(1280.0) + 178.0, rail_top_y(0.0) + 178.0),
        Some("#243E3C"), 1.0, Some(("#142424", 1.2)),
    ));
    flush_batch(&reg, &mut ctx, &mut calls);

    // 真透明锁定 + fBM 微肌理锈蚀斑驳（200 笔细腻干刷剥落铁锈，彻底告别大棕圆斑！）
    set_alpha_lock(&reg, &mut ctx, "fg_rail_metal", true);
    for i in 0..200 {
        let rx = rng.range(6.0, 1274.0);
        // 用 1D fBM 决定锈蚀聚落区（模拟真实海风盐雾成片剥落）
        let cluster = fbm(rx * 0.012, 4.2, 3);
        if cluster < 0.44 && i % 3 != 0 {
            continue;
        }
        let ry = rail_top_y(rx) + rng.range(0.5, 25.0);
        let rust_col = match i % 4 {
            0 => [124, 64, 40, 255],
            1 => [84, 42, 28, 255],
            2 => [162, 92, 56, 255],
            _ => [66, 36, 26, 255],
        };
        let brush = if i % 2 == 0 { "Dirty_Noise" } else { "Classic_Paint" };
        calls.push(locked_dab(
            "fg_rail_metal", brush, rx, ry, rng.range(3.0, 14.0), rng.range(-1.0, 2.0),
            rng.range(4.5, 11.5), rust_col, 0.30, rng.range(0.28, 0.58),
        ));
    }
    // 扶手上棱夕阳暖金金属高光
    calls.push(locked_dab("fg_rail_metal", "basic_digital_brush", 960.0, rail_top_y(960.0) + 2.0, 300.0, 45.0, 5.0, [255, 228, 168, 255], 0.25, 0.65));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "fg_rail_metal", false);

    // (f) 少女自然搭扶栏杆顶面的暖光右手（girl_hand_front）
    must_call(&reg, &mut ctx, "create_layer", json!({ "layer_id": "girl_hand_front", "name": "少女搭扶栏杆右手" }));
    // 手掌投在栏杆上的柔影
    calls.push(path_call("girl_hand_front", "M 602 586 C 624 584 652 590 668 604 C 652 612 618 606 600 594 Z", Some("#1A2A28"), 0.52, None));
    // 手腕与精致四指轻扣栏杆前棱（细腻骨节与夕阳指背高光）
    calls.push(path_call("girl_hand_front", "M 596 566 C 618 562 638 568 650 578 C 654 584 648 594 634 596 C 618 598 604 590 594 578 Z", Some("#F4CCB6"), 1.0, Some(("#6E443E", 1.15))));
    // 4 根修长柔美手指自然扣住栏杆顶棱
    calls.push(path_call("girl_hand_front", "M 636 571 C 648 573 662 580 668 588 C 670 592 666 595 660 593 C 650 589 640 582 632 578 Z", Some("#F6D0BA"), 1.0, Some(("#764A42", 1.0))));
    calls.push(path_call("girl_hand_front", "M 630 576 C 644 580 658 588 664 596 C 665 600 660 603 654 600 C 644 595 634 588 626 584 Z", Some("#F3C9B2"), 1.0, Some(("#764A42", 1.0))));
    calls.push(path_call("girl_hand_front", "M 622 581 C 636 586 648 594 654 602 C 654 606 649 608 644 605 C 634 599 624 592 618 588 Z", Some("#EEBFAA"), 1.0, Some(("#764A42", 0.95))));
    calls.push(path_call("girl_hand_front", "M 612 586 C 624 592 634 598 638 605 C 638 608 634 609 629 606 C 620 601 612 595 606 591 Z", Some("#E8B7A2"), 1.0, Some(("#764A42", 0.90))));
    calls.push(soft_stroke("girl_hand_front", vec![[606.0, 566.0, 0.6], [640.0, 574.0, 0.95], [662.0, 586.0, 0.4]], [255, 240, 210, 245], 2.0, 0.35, 0.86, true));
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 9. 静态画质预览图导出
    // ========================================================================
    let preview_path = out_dir.join("mcp_twilight_seaside_station_preview.png");
    must_call(&reg, &mut ctx, "export_png", json!({ "path": preview_path.to_string_lossy() }));
    println!("[PREVIEW] exported -> {}", preview_path.display());
    if preview_only {
        return;
    }

    // ========================================================================
    // 10. 动画装配（全显式深度排序 + wind_warp 柔波风动 + Puppet25D + 丁达尔光 + Foley）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_animation",
        json!({
            "title": "夕映えの海辺駅・暮色海滨站",
            "width": 1280,
            "height": 720,
            "fps": 24,
            "total_frames": 144,
            "background_rgba": [20, 35, 78, 255],
            "paper_grain_strength": 0.0,
            "import_doc_layers": false,
            "camera_preset": {
                "kind": "slow_push_in",
                "start_zoom": 1.0,
                "end_zoom": 1.06
            },
            "post_process": {
                "bloom_strength": 0.30,
                "bloom_threshold": 0.72,
                "bloom_radius": 10,
                "filmic_tone_map": true,
                "warmth": 0.08,
                "saturation": 1.06,
                "contrast": 1.04,
                "vignette_strength": 0.22,
                "grain_strength": 0.016,
                "letterbox_ratio": 2.15
            }
        }),
    );

    for &(tid, name, lid, z, par) in &[
        ("bg_sky_track", "暮色天空", "bg_sky", -50, 0.04),
        ("bg_cirrus_track", "高空柔云", "bg_cirrus", -46, 0.08),
        ("bg_clouds_track", "体积光影积雨云", "bg_clouds", -42, 0.14),
        ("bg_hills_track", "层叠海滨远山", "bg_hills", -30, 0.28),
        ("bg_ocean_track", "菲涅尔波光海面", "bg_ocean", -20, 0.42),
        ("mid_bridge_track", "跨海高架桥与接触网", "mid_bridge", -10, 0.62),
        ("fg_bushes_track", "前景海风灌木", "fg_railing", 32, 1.0),
    ] {
        must_call(
            &reg,
            &mut ctx,
            "add_animation_track",
            json!({
                "track_id": tid,
                "name": name,
                "kind": "bitmap",
                "z_index": z,
                "parallax_factor": par,
                "from_layer_id": lid,
                "auto_bleed_px": 2
            }),
        );
    }

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "sunset_rays",
            "name": "暮色斜射丁达尔光束",
            "kind": "volumetric_rays",
            "z_index": -38,
            "blend_mode": "screen",
            "origin_x": 1140.0,
            "origin_y": -20.0,
            "angle_deg": 124.0,
            "spread_deg": 44.0,
            "ray_count": 7,
            "length": 920.0,
            "color": [255, 224, 162, 112],
            "intensity": 0.26,
            "shimmer_hz": 0.30,
            "dust_strength": 0.26,
            "seed": 2026
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "coastal_train",
            "name": "海滨发光电车",
            "kind": "bitmap",
            "z_index": -6,
            "parallax_factor": 0.62,
            "from_layer_id": "mid_train",
            "auto_bleed_px": 2,
            "keyframes": [
                { "frame": 0, "tx": -280.0, "ty": 0.0, "easing": "linear" },
                { "frame": 143, "tx": 240.0, "ty": 0.0, "easing": "linear" }
            ]
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "ocean_glints",
            "name": "海面碎金闪烁",
            "kind": "particles",
            "z_index": -14,
            "blend_mode": "add",
            "particle_kind": "sparkle",
            "count": 64,
            "color": "#FFF6CA",
            "secondary_color": "#FFB870",
            "min_size": 1.6,
            "max_size": 5.0,
            "speed_px_per_sec": 7.0,
            "region": [820.0, 405.0, 440.0, 290.0]
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_girl",
            "name": "海风少女",
            "kind": "puppet_25d",
            "z_index": 24,
            "parallax_factor": 1.0,
            "from_doc_layers": true,
            "layer_ids": ["girl_body", "girl_head"],
            "auto_bleed_px": 3,
            "breath_cycle_sec": 3.6
        }),
    );
    for &(f, yaw) in &[(0, -0.10), (56, 0.16), (108, 0.06), (143, -0.08)] {
        must_call(
            &reg,
            &mut ctx,
            "set_animation_keyframe",
            json!({
                "target": "hero_girl",
                "frame": f,
                "easing": "ease_in_out_cubic",
                "puppet_params": { "HeadYaw": yaw }
            }),
        );
    }

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_hair_painted",
            "name": "海风柔顺长发",
            "kind": "bitmap",
            "z_index": 20,
            "parallax_factor": 1.0,
            "from_layer_id": "girl_hair_back",
            "auto_bleed_px": 2,
            "wind_warp": {
                "amp_x": 3.0,
                "amp_y": 8.0,
                "spatial_freq": 0.020,
                "speed_hz": 0.92,
                "angle_deg": 172.0,
                "region_x_min": 0.0,
                "region_x_max": 1.0,
                "region_y_min": 0.0,
                "region_y_max": 1.0,
                "feather": 0.08,
                "anchor_mode": 1
            }
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_scarf_left_painted",
            "name": "朱红围巾左飘尾",
            "kind": "bitmap",
            "z_index": 26,
            "parallax_factor": 1.0,
            "from_layer_id": "girl_scarf_left",
            "auto_bleed_px": 2,
            "wind_warp": {
                "amp_x": 3.0,
                "amp_y": 8.0,
                "spatial_freq": 0.024,
                "speed_hz": 1.02,
                "angle_deg": 168.0,
                "region_x_min": 0.0,
                "region_x_max": 0.88,
                "region_y_min": 0.0,
                "region_y_max": 1.0,
                "feather": 0.10,
                "anchor_mode": 1
            }
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_scarf_right_painted",
            "name": "朱红围巾右飘尾",
            "kind": "bitmap",
            "z_index": 28,
            "parallax_factor": 1.0,
            "from_layer_id": "girl_scarf_right",
            "auto_bleed_px": 2,
            "wind_warp": {
                "amp_x": 3.6,
                "amp_y": 10.0,
                "spatial_freq": 0.025,
                "speed_hz": 1.12,
                "angle_deg": 12.0,
                "region_x_min": 0.25,
                "region_x_max": 1.0,
                "region_y_min": 0.0,
                "region_y_max": 1.0,
                "feather": 0.10,
                "anchor_mode": 2
            }
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "fg_rail_bar",
            "name": "斑驳锈绿铁栏杆",
            "kind": "bitmap",
            "z_index": 36,
            "parallax_factor": 1.0,
            "from_layer_id": "fg_rail_metal",
            "auto_bleed_px": 2
        }),
    );
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_hand_top",
            "name": "少女搭扶栏杆右手",
            "kind": "bitmap",
            "z_index": 38,
            "parallax_factor": 1.0,
            "from_layer_id": "girl_hand_front",
            "auto_bleed_px": 2
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "twilight_dust",
            "name": "暮色浮尘光斑",
            "kind": "particles",
            "z_index": 45,
            "blend_mode": "add",
            "particle_kind": "bokeh",
            "count": 18,
            "color": "#FFE8A8",
            "secondary_color": "#FFB78A",
            "min_size": 2.4,
            "max_size": 8.0,
            "speed_px_per_sec": 18.0,
            "drift_x": -15.0,
            "drift_y": -4.5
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

    let mp4_path = out_dir.join("mcp_twilight_seaside_station.mp4");
    let qa_path = out_dir.join("mcp_twilight_seaside_station_qa_sheet.png");
    let t0 = std::time::Instant::now();
    let exp = must_call(
        &reg,
        &mut ctx,
        "export_animation_video",
        json!({
            "output_path": mp4_path.to_string_lossy(),
            "qa_sheet_path": qa_path.to_string_lossy(),
            "sync_doc_layers": true,
            "auto_foley": true,
            "foley_ambience": "bamboo_wind",
            "foley_cues": [
                { "kind": "harbor_bell", "time_sec": 0.35, "gain": 0.40, "pitch": 1.05, "pan": 0.25 },
                { "kind": "whoosh_transition", "time_sec": 2.20, "duration_sec": 1.1, "gain": 0.45, "pitch": 0.85, "pan": -0.15 },
                { "kind": "jade_chime", "time_sec": 3.85, "gain": 0.46, "pitch": 1.08, "pan": 0.15 },
                { "kind": "water_ripple", "time_sec": 4.90, "gain": 0.40, "pitch": 0.96, "pan": 0.30 }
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
