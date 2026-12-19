//! 高层写意国画笔迹规划器（`plan_xieyi_strokes`）：
//! 按传统写意构型法（树分四岐、竹竿双边浓+竹节+个/介字叶、三面体块斧劈/折带石、非对称松针云盖、
//! 兰叶起承转合、齐白石浓淡三色虾）生成可直接送入 `brush_stroke` / `batch_ops` 的真实物理手绘笔迹序列。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanXieyiStrokesRequest {
    /// 题材：`tree_branches` | `bamboo` | `rock_fupi` | `rock_zhedai` | `pine_cluster` | `orchid` | `shrimp`
    pub subject: String,
    /// 可选目标图层 ID（填入输出的每条 `brush_stroke_args.layer_id`）
    #[serde(default)]
    pub layer_id: Option<String>,
    /// 目标绘制区域 `[x, y, w, h]`（默认 `[160, 140, 680, 720]`）
    #[serde(default)]
    pub bbox: Option<[f32; 4]>,
    /// 可选风格子项（如树枝 `lujiao` 鹿角 / `xiezhao` 蟹爪 / `kushu` 枯树；竹 `wind` / `upright`）
    #[serde(default)]
    pub style: Option<String>,
    /// 笔迹密度 0.3..=2.0（默认 1.0）
    #[serde(default)]
    pub density: Option<f32>,
    /// 基础笔宽缩放 0.4..=2.5（默认 1.0）
    #[serde(default)]
    pub scale: Option<f32>,
    /// 主墨色（默认 `#1A1816`）
    #[serde(default)]
    pub ink_color: Option<String>,
    /// 确定性随机种子（默认 1300）
    #[serde(default)]
    pub seed: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlannedXieyiStroke {
    pub index: usize,
    /// 传统四步：`gou` | `cun` | `ran` | `dian`
    pub stage: String,
    /// 语义部件：`trunk` | `branch` | `twig` | `culm` | `node` | `leaf` | `contour` | `cun_face` | `moss_dot` | `needle_fan` | `shrimp_head` | `shrimp_segment` | `antenna`
    pub role: String,
    /// 可直接传给 `brush_stroke` 或 `batch_ops` 的参数对象
    pub brush_stroke_args: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct XieyiStrokePlan {
    pub subject: String,
    pub style: String,
    pub bbox: [f32; 4],
    pub total_strokes: usize,
    pub stage_counts: Value,
    pub strokes: Vec<PlannedXieyiStroke>,
}

#[derive(Clone, Copy)]
struct Rng64(u64);

impl Rng64 {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        let mut z = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.0 = z;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }
}

fn r1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

fn pt(x: f32, y: f32, p: f32) -> Value {
    json!({
        "x": r1(x),
        "y": r1(y),
        "pressure": (p.clamp(0.05, 1.0) * 100.0).round() / 100.0
    })
}

fn push_stroke(
    out: &mut Vec<PlannedXieyiStroke>,
    stage: &str,
    role: &str,
    layer_id: &str,
    mut args: Value,
) {
    if let Some(obj) = args.as_object_mut() {
        obj.insert("layer_id".into(), json!(layer_id));
        obj.entry("bristle_physics").or_insert(json!(true));
        obj.entry("paper_type").or_insert(json!("xuan_raw"));
    }
    let idx = out.len();
    out.push(PlannedXieyiStroke {
        index: idx,
        stage: stage.to_string(),
        role: role.to_string(),
        brush_stroke_args: args,
    });
}

#[allow(clippy::too_many_arguments)]
fn plan_tree_branches(
    bbox: [f32; 4],
    style: &str,
    density: f32,
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    rng: &mut Rng64,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let is_xiezhao = style == "xiezhao";
    let base_x = bx + bw * rng.range(0.42, 0.56);
    let base_y = by + bh * 0.94;
    let trunk_h = bh * 0.44;
    let trunk_w = (bw.min(bh) * 0.055 * scale).clamp(8.0, 42.0);

    // 1) 主干（苍劲微弯，树分四岐之根基，双边浓干笔）
    let mid_x = base_x + bw * rng.range(-0.07, 0.07);
    let mid_y = base_y - trunk_h * 0.52;
    let top_x = mid_x + bw * rng.range(-0.06, 0.06);
    let top_y = base_y - trunk_h;
    push_stroke(
        out,
        "gou",
        "trunk",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1(trunk_w),
            "color": ink_color,
            "edge_mode": "zhongfeng",
            "side_ink_gradient": 0.52,
            "side_ink_min_ratio": 0.28,
            "tip_side": "both_edges",
            "dry_edge_crispness": 0.65,
            "ink_floor_luma": 0.10,
            "corner_style": "fangzhe",
            "wet_ink": { "water": 0.34, "evolve_steps": 1 },
            "points": [
                pt(base_x, base_y, 0.94),
                pt(base_x + (mid_x - base_x) * 0.36 + rng.range(-6.0, 6.0), base_y - trunk_h * 0.22, 0.86),
                pt(mid_x + rng.range(-4.0, 4.0), mid_y, 0.76),
                pt(mid_x + (top_x - mid_x) * 0.62 + rng.range(-5.0, 5.0), base_y - trunk_h * 0.78, 0.72),
                pt(top_x, top_y, 0.64)
            ]
        }),
    );

    // 2) 递归分枝：主干出 3~4 大枝（左右前后错落，忌平行对称），大枝再生小枝
    let main_branch_count = (3.0 + density.clamp(0.4, 2.0)).round() as usize;
    struct BranchSeed {
        x: f32,
        y: f32,
        angle: f32,
        len: f32,
        width: f32,
        depth: u8,
    }
    let mut stack: Vec<BranchSeed> = Vec::new();
    for i in 0..main_branch_count {
        let side = if i % 2 == 0 { -1.0 } else { 1.0 };
        let t = 0.55 + (i as f32 / main_branch_count.max(1) as f32) * 0.45;
        let sx = base_x + (top_x - base_x) * t;
        let sy = base_y + (top_y - base_y) * t;
        let base_ang = if is_xiezhao {
            -std::f32::consts::FRAC_PI_2 + side * rng.range(0.55, 1.05)
        } else {
            -std::f32::consts::FRAC_PI_2 + side * rng.range(0.32, 0.82)
        };
        stack.push(BranchSeed {
            x: sx,
            y: sy,
            angle: base_ang,
            len: bh * rng.range(0.20, 0.30),
            width: trunk_w * rng.range(0.46, 0.62),
            depth: 1,
        });
    }

    let max_depth: u8 = if density >= 1.2 { 3 } else { 2 };
    while let Some(br) = stack.pop() {
        let mid_ang = br.angle + rng.range(-0.22, 0.22);
        let end_ang = if is_xiezhao && br.depth >= 2 {
            // 蟹爪枝末梢下弯勾回
            mid_ang + if br.angle.cos() >= 0.0 { 0.45 } else { -0.45 }
        } else {
            mid_ang + rng.range(-0.28, 0.28)
        };
        let mx = br.x + mid_ang.cos() * br.len * 0.52;
        let my = br.y + mid_ang.sin() * br.len * 0.52;
        let ex = mx + end_ang.cos() * br.len * 0.50;
        let ey = my + end_ang.sin() * br.len * 0.50;
        let role = if br.depth == 1 { "branch" } else { "twig" };
        push_stroke(
            out,
            "gou",
            role,
            layer_id,
            json!({
                "brush": "langhao",
                "size": r1(br.width.max(2.6)),
                "color": ink_color,
                "edge_mode": "zhongfeng",
                "dry_edge_crispness": if br.depth >= 2 { 0.78 } else { 0.65 },
                "ink_floor_luma": 0.10,
                "exit_style": if br.depth >= 2 { "chufeng" } else { "huifeng" },
                "wet_ink": { "water": (0.36 - f32::from(br.depth) * 0.06).max(0.16), "evolve_steps": 0 },
                "points": [
                    pt(br.x, br.y, 0.82),
                    pt(mx, my, 0.62),
                    pt(ex, ey, 0.34)
                ]
            }),
        );
        if br.depth < max_depth {
            let children = 2usize;
            for c in 0..children {
                let sgn = if c % 2 == 0 { -1.0 } else { 1.0 };
                let anchor_t = if c == 0 { 0.55 } else { 0.88 };
                let cx = br.x + (ex - br.x) * anchor_t;
                let cy = br.y + (ey - br.y) * anchor_t;
                stack.push(BranchSeed {
                    x: cx,
                    y: cy,
                    angle: end_ang + sgn * rng.range(0.35, 0.72),
                    len: br.len * rng.range(0.56, 0.74),
                    width: (br.width * 0.58).max(2.2),
                    depth: br.depth + 1,
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_bamboo(
    bbox: [f32; 4],
    style: &str,
    density: f32,
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    rng: &mut Rng64,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let windy = style == "wind";
    let culm_count = if density >= 1.2 { 3 } else { 2 };
    let mut node_anchors: Vec<(f32, f32, f32)> = Vec::new();

    for ci in 0..culm_count {
        let is_main = ci == 0;
        let x0 = bx + bw * (0.36 + ci as f32 * 0.22 + rng.range(-0.04, 0.04));
        let y0 = by + bh * 0.94;
        let lean = if windy { 0.14 } else { 0.04 } * bw * if ci % 2 == 0 { 1.0 } else { -0.6 };
        let segs = if is_main { 5 } else { 4 };
        let seg_h = (bh * if is_main { 0.84 } else { 0.68 }) / segs as f32;
        let base_w = (bw.min(bh) * if is_main { 0.036 } else { 0.024 } * scale).clamp(6.0, 28.0);

        let mut cx = x0;
        let mut cy = y0;
        for si in 0..segs {
            let t = si as f32 / segs as f32;
            let nx = cx + lean / segs as f32 + rng.range(-3.0, 3.0);
            let ny = cy - seg_h * (0.90 + 0.18 * (1.0 - t));
            let w_seg = (base_w * (1.0 - t * 0.28)).max(4.5);
            // 双边浓竹竿（tip_side = "both_edges"）：一笔出立体圆柱墨色
            push_stroke(
                out,
                "gou",
                "culm",
                layer_id,
                json!({
                    "brush": "jianhao",
                    "size": r1(w_seg),
                    "color": if is_main { ink_color } else { "#4A4640" },
                    "opacity": if is_main { 0.95 } else { 0.72 },
                    "edge_mode": "zhongfeng",
                    "side_ink_gradient": 0.72,
                    "tip_side": "both_edges",
                    "dry_edge_crispness": 0.45,
                    "ink_floor_luma": 0.10,
                    "entry_style": "dun",
                    "exit_style": "dun",
                    "wet_ink": { "water": 0.48, "evolve_steps": 1 },
                    "points": [
                        pt(cx, cy - 3.0, 0.86),
                        pt((cx + nx) * 0.5, (cy + ny) * 0.5, 0.76),
                        pt(nx, ny + 3.0, 0.88)
                    ]
                }),
            );
            // 竹节（短促弧线一笔顿收）
            if si + 1 < segs {
                let half = w_seg * 0.62;
                push_stroke(
                    out,
                    "dian",
                    "node",
                    layer_id,
                    json!({
                        "brush": "langhao",
                        "size": r1((w_seg * 0.24).clamp(2.5, 6.5)),
                        "color": ink_color,
                        "dry_edge_crispness": 0.72,
                        "wet_ink": { "water": 0.22, "evolve_steps": 0 },
                        "points": [
                            pt(nx - half, ny - 1.5, 0.82),
                            pt(nx, ny + 2.0, 0.65),
                            pt(nx + half, ny - 1.5, 0.80)
                        ]
                    }),
                );
                if si >= 1 {
                    node_anchors.push((nx, ny, if is_main { 1.0 } else { 0.75 }));
                }
            }
            cx = nx;
            cy = ny;
        }
    }

    // 个/介字竹叶组（起笔顿、中段丰、收笔出锋）
    let leaf_len = (bw.min(bh) * 0.16 * scale).clamp(36.0, 125.0);
    let leaf_w = (leaf_len * 0.13).clamp(5.0, 16.0);
    for (idx, &(nx, ny, tone)) in node_anchors.iter().enumerate() {
        let dir_x = if idx % 2 == 0 { 1.0 } else { -1.0 };
        let twig_ex = nx + dir_x * leaf_len * 0.45;
        let twig_ey = ny - leaf_len * 0.24;
        push_stroke(
            out,
            "gou",
            "twig",
            layer_id,
            json!({
                "brush": "langhao",
                "size": r1((leaf_w * 0.28).max(2.2)),
                "color": ink_color,
                "opacity": tone,
                "wet_ink": { "water": 0.30, "evolve_steps": 0 },
                "points": [pt(nx, ny, 0.70), pt(twig_ex, twig_ey, 0.38)]
            }),
        );
        // 3~4 叶组成“个”或“介”字形
        let leaves = if idx % 2 == 0 { 3 } else { 4 };
        for li in 0..leaves {
            let spread = (li as f32 - (leaves as f32 - 1.0) * 0.5) * 0.36;
            let base_ang = if windy { 0.55 } else { 1.05 } + spread;
            let ang = if dir_x > 0.0 {
                base_ang
            } else {
                std::f32::consts::PI - base_ang
            };
            let len = leaf_len * rng.range(0.75, 1.15);
            let lx1 = twig_ex + ang.cos() * len * 0.46;
            let ly1 = twig_ey + ang.sin() * len * 0.46;
            let lx2 = twig_ex + ang.cos() * len;
            let ly2 = twig_ey + ang.sin() * len + len * 0.10;
            push_stroke(
                out,
                "dian",
                "leaf",
                layer_id,
                json!({
                    "brush": "langhao",
                    "size": r1(leaf_w),
                    "color": ink_color,
                    "opacity": (tone * rng.range(0.82, 1.0)).clamp(0.45, 1.0),
                    "entry_style": "lufeng",
                    "exit_style": "chufeng",
                    "longitudinal_ink_gradient": 0.45,
                    "dry_edge_crispness": 0.55,
                    "ink_floor_luma": 0.10,
                    "wet_ink": { "water": 0.42, "evolve_steps": 0 },
                    "points": [
                        pt(twig_ex, twig_ey, 0.88),
                        pt(lx1, ly1, 0.72),
                        pt(lx2, ly2, 0.12)
                    ]
                }),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_rock_cun(
    bbox: [f32; 4],
    is_zhedai: bool,
    density: f32,
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    rng: &mut Rng64,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    // 石分三面（顶亮、左暗皴、右灰面）
    let p_left = (bx + bw * 0.10, by + bh * 0.76);
    let p_peak1 = (bx + bw * 0.34, by + bh * 0.22);
    let p_peak2 = (bx + bw * 0.66, by + bh * 0.18);
    let p_right = (bx + bw * 0.90, by + bh * 0.70);
    let p_ridge = (bx + bw * 0.52, by + bh * 0.48);

    let line_w = (bw.min(bh) * 0.022 * scale).clamp(4.0, 14.0);
    // 1) 勾：外轮廓与主石脊
    push_stroke(
        out,
        "gou",
        "contour",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1(line_w),
            "color": ink_color,
            "edge_mode": "zhongfeng",
            "corner_style": "fangzhe",
            "dry_edge_crispness": 0.78,
            "ink_floor_luma": 0.11,
            "wet_ink": { "water": 0.24, "evolve_steps": 0 },
            "points": [
                pt(p_left.0, p_left.1, 0.82),
                pt(bx + bw * 0.19, by + bh * 0.48, 0.68),
                pt(p_peak1.0, p_peak1.1, 0.80),
                pt(bx + bw * 0.49, by + bh * 0.27, 0.58),
                pt(p_peak2.0, p_peak2.1, 0.78),
                pt(bx + bw * 0.80, by + bh * 0.42, 0.66),
                pt(p_right.0, p_right.1, 0.85)
            ]
        }),
    );
    push_stroke(
        out,
        "gou",
        "contour",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1(line_w * 0.88),
            "color": ink_color,
            "edge_mode": "zhongfeng",
            "corner_style": "fangzhe",
            "dry_edge_crispness": 0.76,
            "wet_ink": { "water": 0.22, "evolve_steps": 0 },
            "points": [
                pt(p_peak1.0, p_peak1.1, 0.72),
                pt(p_peak1.0 + (p_ridge.0 - p_peak1.0) * 0.48 + rng.range(-4.0, 4.0), p_peak1.1 + (p_ridge.1 - p_peak1.1) * 0.52, 0.84),
                pt(p_ridge.0, p_ridge.1, 0.78),
                pt(p_ridge.0 + rng.range(-6.0, 4.0), by + bh * 0.66, 0.68),
                pt(bx + bw * 0.46, by + bh * 0.82, 0.52)
            ]
        }),
    );

    // 2) 皴：侧锋大斧劈或折带皴（带横向一笔分阴阳 + 纵向浓淡渐变）
    let cun_count = (6.0 * density.clamp(0.5, 2.0)).round() as usize;
    let cun_w = (bw.min(bh) * 0.075 * scale).clamp(14.0, 56.0);
    for i in 0..cun_count {
        let t = (i as f32 + 0.5) / cun_count.max(1) as f32;
        let sx = bx + bw * (0.18 + t * 0.56);
        let sy = by + bh * (0.28 + (t - 0.5).abs() * 0.25 + rng.range(-0.04, 0.04));
        let pts = if is_zhedai {
            // 折带皴：先横拖再折锋下刮
            vec![
                pt(sx, sy, 0.85),
                pt(sx + bw * 0.14, sy + rng.range(-4.0, 4.0), 0.78),
                pt(sx + bw * 0.12, sy + bh * 0.22, 0.40),
            ]
        } else {
            // 斧劈皴：顿笔切锋斜劈而下，起浓收枯
            vec![
                pt(sx, sy, 0.92),
                pt(sx - bw * 0.06, sy + bh * 0.14, 0.70),
                pt(sx - bw * 0.13, sy + bh * 0.28, 0.28),
            ]
        };
        push_stroke(
            out,
            "cun",
            "cun_face",
            layer_id,
            json!({
                "brush": "doubi",
                "size": r1(cun_w * rng.range(0.78, 1.15)),
                "color": "#2A2724",
                "opacity": rng.range(0.62, 0.86),
                "edge_mode": "cefeng",
                "side_ink_gradient": 0.78,
                "side_ink_min_ratio": 0.28,
                "tip_side": "left",
                "longitudinal_ink_gradient": 0.58,
                "cun_ca": if is_zhedai { "zhedai" } else { "fupi" },
                "dry_edge_crispness": 0.62,
                "ink_floor_luma": 0.12,
                "wet_ink": { "water": 0.38, "evolve_steps": 1 },
                "points": pts
            }),
        );
    }

    // 3) 点：石脊聚散苔点（浓焦墨提神）
    let dot_count = (7.0 * density.clamp(0.5, 2.0)).round() as usize;
    for i in 0..dot_count {
        let u = rng.range(0.16, 0.82);
        let dx = bx + bw * u;
        let dy = by + bh * (0.20 + (u - 0.5).abs() * 0.45 + rng.range(-0.04, 0.06));
        let dw = (line_w * rng.range(0.9, 1.55)).clamp(4.0, 16.0);
        push_stroke(
            out,
            "dian",
            "moss_dot",
            layer_id,
            json!({
                "brush": "langhao",
                "size": r1(dw),
                "color": ink_color,
                "dry_edge_crispness": 0.80,
                "ink_floor_luma": 0.09,
                "wet_ink": { "water": 0.22, "evolve_steps": 0 },
                "points": [
                    pt(dx, dy, 0.90),
                    pt(dx + if i % 2 == 0 { 4.0 } else { -4.0 }, dy + 3.0, 0.72)
                ]
            }),
        );
    }
}

fn plan_pine_cluster(
    bbox: [f32; 4],
    density: f32,
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    rng: &mut Rng64,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let fans = (4.0 * density.clamp(0.5, 2.0)).round() as usize;
    let needle_len = (bw.min(bh) * 0.22 * scale).clamp(24.0, 96.0);
    let needle_w = (needle_len * 0.065).clamp(2.2, 5.5);

    for fi in 0..fans {
        let t = (fi as f32 + 0.5) / fans.max(1) as f32;
        let cx = bx + bw * (0.18 + t * 0.64 + rng.range(-0.05, 0.05));
        let cy = by + bh * (0.42 + rng.range(-0.18, 0.20));
        let needles = (7.0 * density.clamp(0.6, 1.6)).round() as usize;
        for ni in 0..needles {
            let u = ni as f32 / (needles.saturating_sub(1).max(1)) as f32;
            // 半圆扇形放射（松针云盖）
            let ang = -std::f32::consts::PI * (0.12 + 0.76 * u) + rng.range(-0.06, 0.06);
            let len = needle_len * rng.range(0.75, 1.12);
            push_stroke(
                out,
                "dian",
                "needle_fan",
                layer_id,
                json!({
                    "brush": "langhao",
                    "size": r1(needle_w),
                    "color": ink_color,
                    "opacity": if fi % 2 == 0 { 0.92 } else { 0.70 },
                    "exit_style": "chufeng",
                    "dry_edge_crispness": 0.72,
                    "ink_floor_luma": 0.10,
                    "wet_ink": { "water": 0.26, "evolve_steps": 0 },
                    "points": [
                        pt(cx, cy, 0.84),
                        pt(cx + ang.cos() * len * 0.55, cy + ang.sin() * len * 0.55, 0.62),
                        pt(cx + ang.cos() * len, cy + ang.sin() * len, 0.16)
                    ]
                }),
            );
        }
    }
}

fn plan_orchid(
    bbox: [f32; 4],
    density: f32,
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    rng: &mut Rng64,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let root_x = bx + bw * 0.42;
    let root_y = by + bh * 0.90;
    let leaf_count = (5.0 * density.clamp(0.6, 1.8)).round() as usize;
    let leaf_w = (bw.min(bh) * 0.022 * scale).clamp(4.0, 14.0);

    for i in 0..leaf_count {
        let dir = if i % 3 == 0 { -1.0 } else { 1.0 };
        let reach_x = root_x + dir * bw * rng.range(0.24, 0.46);
        let peak_y = by + bh * rng.range(0.14, 0.42);
        let tip_y = peak_y + bh * rng.range(0.08, 0.28);
        push_stroke(
            out,
            "gou",
            "leaf",
            layer_id,
            json!({
                "brush": "langhao",
                "size": r1(leaf_w * rng.range(0.85, 1.15)),
                "color": ink_color,
                "opacity": if i < 2 { 0.94 } else { 0.72 },
                "edge_mode": "zhongfeng",
                "entry_style": "lufeng",
                "exit_style": "chufeng",
                "longitudinal_ink_gradient": 0.48,
                "dry_edge_crispness": 0.55,
                "wet_ink": { "water": 0.44, "evolve_steps": 0 },
                "points": [
                    pt(root_x + rng.range(-6.0, 6.0), root_y, 0.72),
                    pt(root_x + (reach_x - root_x) * 0.24, root_y + (peak_y - root_y) * 0.62, 0.90),
                    pt(root_x + (reach_x - root_x) * 0.52, peak_y, 0.68),
                    pt(root_x + (reach_x - root_x) * 0.78, peak_y + (tip_y - peak_y) * 0.42, 0.42),
                    pt(reach_x, tip_y, 0.12)
                ]
            }),
        );
    }
}

fn plan_shrimp(
    bbox: [f32; 4],
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let head_x = bx + bw * 0.34;
    let head_y = by + bh * 0.36;
    let body_w = (bw.min(bh) * 0.085 * scale).clamp(16.0, 48.0);

    // 1) 虾头三笔（齐白石浓淡三色 + 水线排斥防粘连）
    for &(dy, w_mul, grad) in &[
        (0.0f32, 1.0f32, 0.78f32),
        (-0.42, 0.72, 0.62),
        (0.42, 0.72, 0.62),
    ] {
        let oy = head_y + body_w * dy;
        push_stroke(
            out,
            "ran",
            "shrimp_head",
            layer_id,
            json!({
                "brush": "yanghao",
                "size": r1(body_w * w_mul),
                "color": "#262422",
                "opacity": 0.76,
                "tip_side": "both_edges",
                "side_ink_gradient": 0.55,
                "longitudinal_ink_gradient": grad,
                "water_backrun_strength": 0.68,
                "wet_ink": { "water": 0.68, "evolve_steps": 2 },
                "points": [
                    pt(head_x, oy, 0.90),
                    pt(head_x + bw * 0.14, oy + bh * 0.04, 0.72),
                    pt(head_x + bw * 0.24, oy + bh * 0.08, 0.42)
                ]
            }),
        );
    }

    // 2) 虾身五节（保留 side_ink_gradient=0.22 立体透光与 side_ink_min_ratio=0.28 防白缝）
    for si in 0..5 {
        let t = si as f32 / 4.0;
        let sx = head_x + bw * (0.24 + t * 0.32);
        let sy = head_y + bh * (0.09 + t * 0.26 + t * t * 0.08);
        let sw = (body_w * (0.76 - t * 0.34)).max(8.0);
        let seg_opacity = r1(0.76 - t * 0.12);
        push_stroke(
            out,
            "ran",
            "shrimp_segment",
            layer_id,
            json!({
                "brush": "yanghao",
                "size": r1(sw),
                "color": "#343230",
                "opacity": seg_opacity,
                "side_ink_gradient": 0.22,
                "side_ink_min_ratio": 0.28,
                "longitudinal_ink_gradient": 0.42,
                "water_backrun_strength": 0.72,
                "wet_ink": { "water": 0.62, "evolve_steps": 1 },
                "points": [
                    pt(sx, sy - sw * 0.42, 0.84),
                    pt(sx + sw * 0.36, sy + sw * 0.42, 0.64)
                ]
            }),
        );
    }

    // 3) 浓墨虾眼 + 飘逸虾须
    push_stroke(
        out,
        "dian",
        "shrimp_eye",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1((body_w * 0.22).clamp(4.0, 10.0)),
            "color": ink_color,
            "dry_edge_crispness": 0.80,
            "wet_ink": { "water": 0.20, "evolve_steps": 0 },
            "points": [
                pt(head_x - body_w * 0.18, head_y - body_w * 0.36, 0.92),
                pt(head_x - body_w * 0.06, head_y - body_w * 0.30, 0.80)
            ]
        }),
    );
    for &sgn in &[-1.0f32, 1.0] {
        push_stroke(
            out,
            "gou",
            "antenna",
            layer_id,
            json!({
                "brush": "langhao",
                "size": r1((body_w * 0.09).clamp(2.0, 4.5)),
                "color": ink_color,
                "opacity": 0.85,
                "exit_style": "chufeng",
                "wet_ink": { "water": 0.34, "evolve_steps": 0 },
                "points": [
                    pt(head_x - body_w * 0.22, head_y + sgn * body_w * 0.18, 0.72),
                    pt(head_x - bw * 0.16, head_y + sgn * bh * 0.12, 0.44),
                    pt(head_x - bw * 0.28, head_y + sgn * bh * 0.24, 0.10)
                ]
            }),
        );
    }
}

/// 生成高层写意国画笔迹规划（全部为标准 `brush_stroke` 参数，可直接送入 `batch_ops` 逐笔绘制与延时回放）。
pub fn plan_xieyi_strokes(req: &PlanXieyiStrokesRequest) -> XieyiStrokePlan {
    let subject = req.subject.trim().to_ascii_lowercase();
    let style = req
        .style
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| match subject.as_str() {
            "tree_branches" => "lujiao".to_string(),
            "bamboo" => "upright".to_string(),
            _ => "classic".to_string(),
        });
    let bbox = req.bbox.unwrap_or([160.0, 140.0, 680.0, 720.0]);
    let density = req.density.unwrap_or(1.0).clamp(0.3, 2.0);
    let scale = req.scale.unwrap_or(1.0).clamp(0.4, 2.5);
    let ink_color = req.ink_color.as_deref().unwrap_or("#1A1816");
    let layer_id = req.layer_id.as_deref().unwrap_or("ink_main");
    let mut rng = Rng64::new(req.seed.unwrap_or(1300));
    let mut strokes = Vec::new();

    match subject.as_str() {
        "bamboo" => plan_bamboo(
            bbox,
            &style,
            density,
            scale,
            ink_color,
            layer_id,
            &mut rng,
            &mut strokes,
        ),
        "rock_fupi" => plan_rock_cun(
            bbox,
            false,
            density,
            scale,
            ink_color,
            layer_id,
            &mut rng,
            &mut strokes,
        ),
        "rock_zhedai" => plan_rock_cun(
            bbox,
            true,
            density,
            scale,
            ink_color,
            layer_id,
            &mut rng,
            &mut strokes,
        ),
        "pine_cluster" => plan_pine_cluster(
            bbox,
            density,
            scale,
            ink_color,
            layer_id,
            &mut rng,
            &mut strokes,
        ),
        "orchid" => plan_orchid(
            bbox,
            density,
            scale,
            ink_color,
            layer_id,
            &mut rng,
            &mut strokes,
        ),
        "shrimp" => plan_shrimp(bbox, scale, ink_color, layer_id, &mut strokes),
        _ => plan_tree_branches(
            bbox,
            &style,
            density,
            scale,
            ink_color,
            layer_id,
            &mut rng,
            &mut strokes,
        ),
    }

    let mut gou = 0usize;
    let mut cun = 0usize;
    let mut ran = 0usize;
    let mut dian = 0usize;
    for st in &strokes {
        match st.stage.as_str() {
            "gou" => gou += 1,
            "cun" => cun += 1,
            "ran" => ran += 1,
            _ => dian += 1,
        }
    }

    XieyiStrokePlan {
        subject: if matches!(
            subject.as_str(),
            "tree_branches"
                | "bamboo"
                | "rock_fupi"
                | "rock_zhedai"
                | "pine_cluster"
                | "orchid"
                | "shrimp"
        ) {
            subject
        } else {
            "tree_branches".to_string()
        },
        style,
        bbox,
        total_strokes: strokes.len(),
        stage_counts: json!({ "gou": gou, "cun": cun, "ran": ran, "dian": dian }),
        strokes,
    }
}
