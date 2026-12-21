//! 高层写意国画笔迹规划器（`plan_xieyi_strokes`）：
//! 按传统写意构型法（树分四岐、竹竿双边浓+竹节+个/介字叶、三面体块斧劈/折带石、非对称松针云盖、
//! 兰叶起承转合、齐白石浓淡三色虾）生成可直接送入 `brush_stroke` / `batch_ops` 的真实物理手绘笔迹序列。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlanXieyiStrokesRequest {
    /// 题材：`tree_branches` | `bamboo` | `rock_fupi` | `rock_zhedai` | `pine_cluster` | `orchid` | `shrimp` | `horse`（徐悲鸿奔马）| `foliage` | `plumage` | `shrimp_shell` | `beast_mass`
    pub subject: String,
    /// 可选目标图层 ID（填入输出的每条 `brush_stroke_args.layer_id`）
    #[serde(default)]
    pub layer_id: Option<String>,
    /// 目标绘制区域 `[x, y, w, h]`（默认 `[160, 140, 680, 720]`）
    #[serde(default)]
    pub bbox: Option<[f32; 4]>,
    /// 可选风格子项（如树枝 `lujiao` 鹿角 / `xiezhao` 蟹爪 / `kushu` 枯树；竹 `wind` / `upright`；虾 `qi_baishi`；马 `xu_beihong`）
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
    /// 大师解剖蓝图可选头部锚点 `[x, y]`（虾头/马首位置覆盖，默认按 `bbox` 自动推导）
    #[serde(default)]
    pub head_pos: Option<[f32; 2]>,
    /// 大师解剖蓝图可选脊柱弯度 `-1.0..=1.0`（正值向下弓弯，负值向上弓弯，默认 0.35）
    #[serde(default)]
    pub spine_curve: Option<f32>,
    /// 大师解剖蓝图可选墨色阶位：`nong`（浓墨前景）/ `zhong`（重墨中景）/ `dan`（淡墨远景）
    #[serde(default)]
    pub ink_tone_tier: Option<String>,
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

fn r2(v: f32) -> f32 {
    (v * 100.0).round() * 0.01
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

/// 生成带自然颤笔与节疤顿挫的有机枝干折线（6..12 个采样点，彻底消除 3 点直木棍感）
#[allow(clippy::too_many_arguments)]
fn build_organic_branch_pts(
    x0: f32,
    y0: f32,
    ang0: f32,
    len: f32,
    bend: f32,
    segments: usize,
    p_start: f32,
    p_end: f32,
    rng: &mut Rng64,
) -> (Vec<Value>, Vec<(f32, f32, f32)>) {
    let segs = segments.max(5);
    let mut pts = Vec::with_capacity(segs + 1);
    let mut spine = Vec::with_capacity(segs + 1);
    let mut cx = x0;
    let mut cy = y0;
    let mut ang = ang0;
    let step_len = len / segs as f32;
    let knot_idx = (segs / 2).max(2);
    pts.push(pt(cx, cy, p_start));
    spine.push((cx, cy, ang));
    for i in 1..=segs {
        let t = i as f32 / segs as f32;
        let kink = if i == knot_idx {
            rng.range(-0.24, 0.24)
        } else {
            rng.range(-0.11, 0.11)
        };
        ang += bend / segs as f32 + kink;
        let seg_l = step_len * rng.range(0.84, 1.18);
        cx += ang.cos() * seg_l;
        cy += ang.sin() * seg_l;
        let base_p = p_start + (p_end - p_start) * t;
        let knot_press = if i == knot_idx {
            0.11
        } else {
            rng.range(-0.04, 0.04)
        };
        let pr = (base_p + knot_press).clamp(0.18, 0.98);
        pts.push(pt(cx, cy, pr));
        spine.push((cx, cy, ang));
    }
    (pts, spine)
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
    let trunk_h = bh * 0.46;
    let trunk_w = (bw.min(bh) * 0.088 * scale).clamp(14.0, 56.0);

    // 1) 主干：双边苍劲树皮轮廓（左实右虚、带节疤顿挫的 9 点折线）+ 内部干笔树皮皴擦，告别塑料圆管感
    let trunk_ang = -std::f32::consts::FRAC_PI_2 + rng.range(-0.14, 0.14);
    let trunk_bend = rng.range(-0.36, 0.36);
    let (trunk_pts, trunk_spine) = build_organic_branch_pts(
        base_x, base_y, trunk_ang, trunk_h, trunk_bend, 8, 0.94, 0.58, rng,
    );
    push_stroke(
        out,
        "gou",
        "trunk",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1((trunk_w * 0.62).max(5.0)),
            "color": ink_color,
            "edge_mode": "zhongfeng",
            "side_ink_gradient": 0.58,
            "side_ink_min_ratio": 0.26,
            "tip_side": "left",
            "dry_edge_crispness": 0.76,
            "ink_floor_luma": 0.10,
            "corner_style": "fangzhe",
            "wet_ink": { "water": 0.28, "evolve_steps": 1 },
            "points": trunk_pts
        }),
    );
    let mut right_pts = Vec::with_capacity(trunk_spine.len());
    for (idx, &(sx, sy, sang)) in trunk_spine.iter().enumerate() {
        let t = idx as f32 / (trunk_spine.len().saturating_sub(1).max(1)) as f32;
        let nx = -sang.sin();
        let ny = sang.cos();
        let offset = trunk_w * (0.70 - 0.34 * t) + rng.range(-2.4, 2.4);
        let p = (0.78 - 0.26 * t + if idx == 4 { 0.10 } else { 0.0 }).clamp(0.24, 0.90);
        right_pts.push(pt(sx + nx * offset, sy + ny * offset, p));
    }
    push_stroke(
        out,
        "gou",
        "trunk_right",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1((trunk_w * 0.44).max(3.8)),
            "color": ink_color,
            "opacity": 0.84,
            "edge_mode": "cefeng",
            "dry_edge_crispness": 0.82,
            "ink_floor_luma": 0.11,
            "wet_ink": { "water": 0.20, "evolve_steps": 0 },
            "points": right_pts
        }),
    );
    if trunk_spine.len() >= 6 {
        let mut bark_pts = Vec::with_capacity(6);
        for &(sx, sy, sang) in trunk_spine.iter().skip(1).take(6) {
            let nx = -sang.sin();
            let ny = sang.cos();
            let off = trunk_w * rng.range(0.14, 0.36);
            bark_pts.push(pt(sx + nx * off, sy + ny * off, rng.range(0.42, 0.68)));
        }
        push_stroke(
            out,
            "ca",
            "trunk_bark",
            layer_id,
            json!({
                "brush": "doubi",
                "size": r1((trunk_w * 0.52).max(5.0)),
                "color": "#34302C",
                "opacity": 0.46,
                "edge_mode": "cefeng",
                "dry_edge_crispness": 0.86,
                "ink_floor_luma": 0.13,
                "wet_ink": { "water": 0.18, "tip_ink": 0.48, "belly_ink": 0.28, "evolve_steps": 0 },
                "points": bark_pts
            }),
        );
        for &ki in &[2usize, 5usize] {
            if let Some(&(kx, ky, kang)) = trunk_spine.get(ki) {
                let nx = -kang.sin();
                let ny = kang.cos();
                let off = trunk_w * 0.24;
                push_stroke(
                    out,
                    "dian",
                    "trunk_knot",
                    layer_id,
                    json!({
                        "brush": "langhao",
                        "size": r1((trunk_w * 0.34).max(3.5)),
                        "color": ink_color,
                        "dry_edge_crispness": 0.80,
                        "ink_floor_luma": 0.09,
                        "wet_ink": { "water": 0.22, "evolve_steps": 0 },
                        "points": [
                            pt(kx + nx * off - 3.0, ky + ny * off - 2.0, 0.88),
                            pt(kx + nx * off + 3.0, ky + ny * off + 2.5, 0.72),
                            pt(kx + nx * off + 1.0, ky + ny * off + 5.0, 0.45)
                        ]
                    }),
                );
            }
        }
    }

    // 2) 递归分枝（树分四岐，每根枝条 6..8 个采样点，带肘节顿挫与枯笔飞白）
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
        let t_idx = ((trunk_spine.len() - 1) as f32
            * (0.48 + (i as f32 / main_branch_count.max(1) as f32) * 0.50))
            .round() as usize;
        let (sx, sy, _) = trunk_spine[t_idx.min(trunk_spine.len() - 1)];
        let base_ang = if is_xiezhao {
            -std::f32::consts::FRAC_PI_2 + side * rng.range(0.55, 1.05)
        } else {
            -std::f32::consts::FRAC_PI_2 + side * rng.range(0.32, 0.84)
        };
        stack.push(BranchSeed {
            x: sx,
            y: sy,
            angle: base_ang,
            len: bh * rng.range(0.21, 0.31),
            width: trunk_w * rng.range(0.36, 0.50),
            depth: 1,
        });
    }

    let max_depth: u8 = if density >= 1.2 { 3 } else { 2 };
    while let Some(br) = stack.pop() {
        let segs = if br.depth == 1 { 7 } else { 6 };
        let bend = if is_xiezhao && br.depth >= 2 {
            if br.angle.cos() >= 0.0 {
                rng.range(0.55, 0.95)
            } else {
                rng.range(-0.95, -0.55)
            }
        } else {
            rng.range(-0.42, 0.42)
        };
        let (b_pts, b_spine) = build_organic_branch_pts(
            br.x,
            br.y,
            br.angle,
            br.len,
            bend,
            segs,
            0.84,
            if br.depth >= 2 { 0.24 } else { 0.42 },
            rng,
        );
        let role = if br.depth == 1 { "branch" } else { "twig" };
        push_stroke(
            out,
            "gou",
            role,
            layer_id,
            json!({
                "brush": "langhao",
                "size": r1(br.width.max(2.4)),
                "color": ink_color,
                "edge_mode": if br.depth == 1 { "zhongfeng" } else { "cefeng" },
                "corner_style": "fangzhe",
                "dry_edge_crispness": if br.depth >= 2 { 0.84 } else { 0.72 },
                "ink_floor_luma": 0.10,
                "exit_style": if br.depth >= 2 { "chufeng" } else { "huifeng" },
                "wet_ink": { "water": (0.30 - f32::from(br.depth) * 0.06).max(0.14), "evolve_steps": 0 },
                "points": b_pts
            }),
        );
        if br.depth < max_depth && b_spine.len() >= 4 {
            let children = 2usize;
            for c in 0..children {
                let sgn = if c % 2 == 0 { -1.0 } else { 1.0 };
                let anchor_idx = if c == 0 {
                    b_spine.len() / 2
                } else {
                    b_spine.len() - 2
                };
                let (cx, cy, cang) = b_spine[anchor_idx];
                stack.push(BranchSeed {
                    x: cx,
                    y: cy,
                    angle: cang + sgn * rng.range(0.38, 0.78),
                    len: br.len * rng.range(0.56, 0.74),
                    width: (br.width * 0.58).max(2.1),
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

/// 将粗略石块多边形骨架细分为带地质棱角与运笔顿挫的有机折线（消除 M 形直折铁丝框）
fn fractal_rock_polyline(
    anchors: &[(f32, f32)],
    subs_per_seg: usize,
    roughness: f32,
    p_base: f32,
    rng: &mut Rng64,
) -> (Vec<Value>, Vec<(f32, f32)>) {
    let mut pts_json = Vec::new();
    let mut pts_xy = Vec::new();
    let subs = subs_per_seg.max(2);
    for seg in anchors.windows(2) {
        let (x0, y0) = seg[0];
        let (x1, y1) = seg[1];
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = dx.hypot(dy).max(1.0);
        let nx = -dy / len;
        let ny = dx / len;
        let start_k = if pts_xy.is_empty() { 0 } else { 1 };
        for k in start_k..=subs {
            let t = k as f32 / subs as f32;
            let env = (t * std::f32::consts::PI).sin();
            let disp = if k == 0 || k == subs {
                0.0
            } else {
                rng.range(-roughness, roughness) * len * env
            };
            let px = x0 + dx * t + nx * disp;
            let py = y0 + dy * t + ny * disp;
            let pr = if k == 0 || k == subs {
                (p_base + 0.14).clamp(0.45, 0.94)
            } else {
                (p_base + rng.range(-0.14, 0.08)).clamp(0.32, 0.88)
            };
            pts_xy.push((px, py));
            pts_json.push(pt(px, py, pr));
        }
    }
    (pts_json, pts_xy)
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
    let left_anchors = [
        (
            bx + bw * rng.range(0.06, 0.11),
            by + bh * rng.range(0.76, 0.83),
        ),
        (
            bx + bw * rng.range(0.14, 0.21),
            by + bh * rng.range(0.46, 0.54),
        ),
        (
            bx + bw * rng.range(0.28, 0.36),
            by + bh * rng.range(0.17, 0.23),
        ),
        (
            bx + bw * rng.range(0.45, 0.52),
            by + bh * rng.range(0.22, 0.28),
        ),
    ];
    let right_anchors = [
        left_anchors[3],
        (
            bx + bw * rng.range(0.62, 0.70),
            by + bh * rng.range(0.26, 0.34),
        ),
        (
            bx + bw * rng.range(0.80, 0.87),
            by + bh * rng.range(0.46, 0.55),
        ),
        (
            bx + bw * rng.range(0.88, 0.94),
            by + bh * rng.range(0.72, 0.80),
        ),
    ];
    let ridge_anchors = [
        left_anchors[2],
        (
            bx + bw * rng.range(0.40, 0.48),
            by + bh * rng.range(0.42, 0.50),
        ),
        (
            bx + bw * rng.range(0.46, 0.55),
            by + bh * rng.range(0.64, 0.72),
        ),
        (
            bx + bw * rng.range(0.41, 0.49),
            by + bh * rng.range(0.82, 0.88),
        ),
    ];
    let base_anchors = [
        (
            bx + bw * rng.range(0.12, 0.18),
            by + bh * rng.range(0.80, 0.86),
        ),
        (
            bx + bw * rng.range(0.42, 0.52),
            by + bh * rng.range(0.84, 0.90),
        ),
        (
            bx + bw * rng.range(0.76, 0.86),
            by + bh * rng.range(0.78, 0.84),
        ),
    ];

    let line_w = (bw.min(bh) * 0.032 * scale).clamp(5.8, 18.0);
    let (left_pts, left_xy) = fractal_rock_polyline(&left_anchors, 3, 0.09, 0.72, rng);
    let (right_pts, right_xy) = fractal_rock_polyline(&right_anchors, 3, 0.08, 0.64, rng);
    let (ridge_pts, ridge_xy) = fractal_rock_polyline(&ridge_anchors, 3, 0.10, 0.70, rng);
    let (base_pts, _) = fractal_rock_polyline(&base_anchors, 3, 0.07, 0.60, rng);

    // 1) 勾：断续分笔勾勒主峰、副肩、主石脊与石脚
    push_stroke(
        out,
        "gou",
        "contour_left",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1(line_w),
            "color": ink_color,
            "edge_mode": "zhongfeng",
            "corner_style": "fangzhe",
            "dry_edge_crispness": 0.80,
            "ink_floor_luma": 0.11,
            "wet_ink": { "water": 0.24, "evolve_steps": 0 },
            "points": left_pts
        }),
    );
    push_stroke(
        out,
        "gou",
        "contour_right",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1(line_w * 0.86),
            "color": ink_color,
            "opacity": 0.88,
            "edge_mode": "cefeng",
            "corner_style": "fangzhe",
            "dry_edge_crispness": 0.82,
            "ink_floor_luma": 0.11,
            "wet_ink": { "water": 0.20, "evolve_steps": 0 },
            "points": right_pts
        }),
    );
    push_stroke(
        out,
        "gou",
        "contour_ridge",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1(line_w * 0.92),
            "color": ink_color,
            "edge_mode": "zhongfeng",
            "corner_style": "fangzhe",
            "dry_edge_crispness": 0.78,
            "ink_floor_luma": 0.11,
            "wet_ink": { "water": 0.22, "evolve_steps": 0 },
            "points": ridge_pts
        }),
    );
    push_stroke(
        out,
        "gou",
        "contour_base",
        layer_id,
        json!({
            "brush": "langhao",
            "size": r1(line_w * 0.80),
            "color": ink_color,
            "opacity": 0.76,
            "edge_mode": "cefeng",
            "dry_edge_crispness": 0.84,
            "ink_floor_luma": 0.12,
            "wet_ink": { "water": 0.18, "evolve_steps": 0 },
            "points": base_pts
        }),
    );

    // 2) 皴：紧贴石脊与外轮廓切入的 5..6 点立体块面皴
    let cun_count = (8.0 * density.clamp(0.5, 2.0)).round() as usize;
    let cun_w = (bw.min(bh) * 0.072 * scale).clamp(13.0, 52.0);
    for i in 0..cun_count {
        let on_left_face = i * 3 < cun_count * 2;
        let src_curve = if on_left_face { &ridge_xy } else { &right_xy };
        let t = (i as f32 + 0.5) / cun_count.max(1) as f32;
        let idx = ((t * (src_curve.len().saturating_sub(1)) as f32).round() as usize)
            .min(src_curve.len().saturating_sub(1));
        let (sx, sy) = src_curve[idx];
        let pts = if is_zhedai {
            let hw = bw * rng.range(0.10, 0.18) * if on_left_face { -1.0 } else { -0.75 };
            let vh = bh * rng.range(0.14, 0.24);
            vec![
                pt(sx, sy, 0.88),
                pt(sx + hw * 0.45, sy + rng.range(-2.5, 2.5), 0.82),
                pt(sx + hw, sy + rng.range(-3.0, 3.0), 0.86),
                pt(sx + hw * 0.96, sy + vh * 0.38, 0.68),
                pt(sx + hw * 0.92, sy + vh * 0.74, 0.48),
                pt(sx + hw * 0.88, sy + vh, 0.28),
            ]
        } else {
            let dx = -bw * rng.range(0.10, 0.18);
            let dy = bh * rng.range(0.12, 0.22);
            let clamp_x = |x: f32| x.clamp(bx + bw * 0.15, bx + bw * 0.85);
            let clamp_y = |y: f32| y.clamp(by + bh * 0.22, by + bh * 0.80);
            vec![
                pt(clamp_x(sx), clamp_y(sy), 0.90),
                pt(
                    clamp_x(sx + dx * 0.28),
                    clamp_y(sy + dy * 0.26 + rng.range(-2.0, 2.0)),
                    0.80,
                ),
                pt(
                    clamp_x(sx + dx * 0.58),
                    clamp_y(sy + dy * 0.55 + rng.range(-2.5, 2.5)),
                    0.62,
                ),
                pt(clamp_x(sx + dx * 0.82), clamp_y(sy + dy * 0.80), 0.42),
                pt(clamp_x(sx + dx), clamp_y(sy + dy), 0.22),
            ]
        };
        push_stroke(
            out,
            "cun",
            if on_left_face {
                "cun_shadow"
            } else {
                "cun_mid"
            },
            layer_id,
            json!({
                "brush": "doubi",
                "size": r1(cun_w * rng.range(0.75, 1.15)),
                "color": if on_left_face { "#25221F" } else { "#3B3732" },
                "opacity": if on_left_face { rng.range(0.66, 0.86) } else { rng.range(0.46, 0.64) },
                "edge_mode": "cefeng",
                "side_ink_gradient": 0.78,
                "side_ink_min_ratio": 0.28,
                "tip_side": "left",
                "longitudinal_ink_gradient": 0.58,
                "cun_ca": if is_zhedai { "zhedai" } else { "fupi" },
                "dry_edge_crispness": 0.66,
                "ink_floor_luma": 0.12,
                "wet_ink": { "water": 0.36, "tip_ink": if on_left_face { 0.68 } else { 0.48 }, "belly_ink": if on_left_face { 0.44 } else { 0.30 }, "evolve_steps": 1 },
                "points": pts
            }),
        );
    }

    // 3) 擦：枯笔飞白干擦
    let ca_count = (4.0 * density.clamp(0.5, 1.8)).round() as usize;
    for i in 0..ca_count {
        let frac = (i as f32 + 0.5) / ca_count.max(1) as f32;
        let sx = bx + bw * (0.20 + frac * 0.48);
        let sy = by + bh * (0.36 + rng.range(-0.04, 0.14));
        push_stroke(
            out,
            "ca",
            "dry_rub",
            layer_id,
            json!({
                "brush": "doubi",
                "size": r1(cun_w * 0.92),
                "color": "#38342F",
                "opacity": rng.range(0.32, 0.46),
                "edge_mode": "cefeng",
                "dry_edge_crispness": 0.88,
                "ink_floor_luma": 0.14,
                "wet_ink": { "water": 0.16, "tip_ink": 0.42, "belly_ink": 0.24, "evolve_steps": 0 },
                "points": [
                    pt(sx, sy, 0.56),
                    pt(sx - bw * 0.05, sy + bh * 0.08, 0.50),
                    pt(sx - bw * 0.10, sy + bh * 0.16, 0.42),
                    pt(sx - bw * 0.14, sy + bh * 0.24, 0.24)
                ]
            }),
        );
    }

    // 4) 染：淡墨润染暗面与灰面（保留顶亮留白）
    for pass in 0..2usize {
        let (sx, sy, ex, ey, op) = if pass == 0 {
            (
                bx + bw * 0.44,
                by + bh * 0.34,
                bx + bw * 0.18,
                by + bh * 0.74,
                0.32f32,
            )
        } else {
            (
                bx + bw * 0.54,
                by + bh * 0.42,
                bx + bw * 0.80,
                by + bh * 0.72,
                0.24f32,
            )
        };
        push_stroke(
            out,
            "ran",
            "wash_tone",
            layer_id,
            json!({
                "brush": "yanghao",
                "size": r1((cun_w * 1.45).clamp(20.0, 82.0)),
                "color": "#45413C",
                "opacity": op,
                "edge_mode": "cefeng",
                "ink_floor_luma": 0.16,
                "wet_ink": { "water": 0.76, "tip_ink": op, "belly_ink": op * 0.72, "evolve_steps": 2 },
                "points": [
                    pt(sx, sy, 0.72),
                    pt(sx + (ex - sx) * 0.35 + rng.range(-4.0, 4.0), sy + (ey - sy) * 0.35, 0.82),
                    pt(sx + (ex - sx) * 0.70 + rng.range(-4.0, 4.0), sy + (ey - sy) * 0.70, 0.74),
                    pt(ex, ey, 0.46)
                ]
            }),
        );
    }

    // 5) 点：沿主峰与石脊聚散点苔
    let cluster_count = (3.0 * density.clamp(0.5, 2.0)).round() as usize;
    for c in 0..cluster_count {
        let base_curve = if c % 2 == 0 { &left_xy } else { &ridge_xy };
        let anchor_idx = ((rng.range(0.18, 0.82) * (base_curve.len().saturating_sub(1)) as f32)
            .round() as usize)
            .min(base_curve.len().saturating_sub(1));
        let (cx, cy) = base_curve[anchor_idx];
        let dots_in_cluster = 2 + (c % 2);
        for d in 0..dots_in_cluster {
            let dx = cx + rng.range(-line_w * 1.8, line_w * 1.8);
            let dy = cy + rng.range(-line_w * 1.4, line_w * 1.4);
            let dw = (line_w * rng.range(0.85, 1.55)).clamp(4.0, 16.0);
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
                        pt(dx + if d % 2 == 0 { 4.2 } else { -3.8 }, dy + 2.8, 0.68)
                    ]
                }),
            );
        }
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

fn ink_tier_factors(tier: Option<&str>) -> (f32, &'static str, &'static str) {
    match tier.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("nong" | "浓" | "浓墨") => (1.08, "#181614", "#242220"),
        Some("dan" | "淡" | "淡墨") => (0.68, "#4A4846", "#666460"),
        _ => (0.88, "#262422", "#343230"),
    }
}

/// 齐白石 29 笔写意虾解剖蓝图（参数化头位、脊柱曲率、墨色阶位）：
/// 3 笔锥形收尖虾头壳 + 1 笔浓破淡虾脑 + 5 笔定角横按毛边玻璃虾身节 + 3 笔尾扇
/// + 2 笔横点焦墨虾眼 + 2 笔眼柄 + 5 笔带刺泳足 + 4 笔断续竹节双大钳 + 4 笔长须 = 29 笔。
#[allow(clippy::too_many_arguments)]
fn plan_shrimp(
    bbox: [f32; 4],
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    head_pos: Option<[f32; 2]>,
    spine_curve: Option<f32>,
    ink_tone_tier: Option<&str>,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let [head_x, head_y] = head_pos.unwrap_or([bx + bw * 0.34, by + bh * 0.36]);
    let curve = spine_curve.unwrap_or(0.35).clamp(-1.0, 1.0);
    let body_w = (bw.min(bh) * 0.085 * scale).clamp(16.0, 48.0);
    let (tier_op, head_col, seg_col) = ink_tier_factors(ink_tone_tier);

    // 1) 锥形收尖虾头壳 3 笔（中脊宽 + 上下侧壳收尖，一笔分阴阳 + 前浓后淡）
    for &(dy, w_mul, grad, op_base) in &[
        (0.0f32, 1.00f32, 0.78f32, 0.78f32),
        (-0.40, 0.70, 0.64, 0.70),
        (0.40, 0.70, 0.64, 0.70),
    ] {
        let oy = head_y + body_w * dy;
        let tip_y = head_y + body_w * dy * 0.45 + bh * 0.07 * curve;
        push_stroke(
            out,
            "ran",
            "shrimp_head",
            layer_id,
            json!({
                "brush": "maobi-yanghao-wash",
                "bristle_physics": true,
                "size": r1(body_w * w_mul),
                "color": head_col,
                "opacity": r1((op_base * tier_op).clamp(0.35, 0.94)),
                "tip_side": "both_edges",
                "side_ink_gradient": 0.55,
                "longitudinal_ink_gradient": grad,
                "water_backrun_strength": 0.68,
                "wet_ink": { "water": 0.66, "evolve_steps": 3 },
                "points": [
                    pt(head_x, oy, 0.92),
                    pt(head_x + bw * 0.13, (oy + tip_y) * 0.5, 0.74),
                    pt(head_x + bw * 0.23, tip_y, 0.36)
                ]
            }),
        );
    }

    // 2) 趁湿浓破淡虾脑核 1 笔（柔和毛细羽化）
    push_stroke(
        out,
        "ran",
        "shrimp_head_core",
        layer_id,
        json!({
            "brush": "maobi-jianhao",
            "bristle_physics": true,
            "size": r1((body_w * 0.44).clamp(7.0, 22.0)),
            "color": ink_color,
            "opacity": r1((0.88 * tier_op).clamp(0.55, 0.96)),
            "po_mo": "nong_po_dan",
            "wet_ink": {
                "water": 0.58,
                "evolve_steps": 6,
                "pomo_diffusion_radius_px": 8.0,
                "pomo_feather_softness": 0.68
            },
            "points": [
                pt(head_x + bw * 0.05, head_y, 0.82),
                pt(head_x + bw * 0.14, head_y + bh * 0.02 * curve, 0.56)
            ]
        }),
    );

    // 3) 弯月玻璃虾身 5 节（定角横按毛边，随脊柱曲率逐节收小）
    let mut seg_centers = [[0.0f32; 2]; 5];
    for (si, seg_slot) in seg_centers.iter_mut().enumerate() {
        let t = si as f32 / 4.0;
        let sx = head_x + bw * (0.24 + t * 0.31);
        let sy = head_y + bh * (0.07 * curve + t * (0.20 + 0.18 * curve) + t * t * 0.12 * curve);
        *seg_slot = [sx, sy];
        let sw = (body_w * (0.78 - t * 0.36)).max(8.0);
        let seg_opacity = r1(((0.76 - t * 0.12) * tier_op).clamp(0.32, 0.90));
        push_stroke(
            out,
            "ran",
            "shrimp_segment",
            layer_id,
            json!({
                "brush": "maobi-yanghao-wash",
                "bristle_physics": true,
                "size": r1(sw),
                "color": seg_col,
                "opacity": seg_opacity,
                "side_ink_gradient": 0.22,
                "side_ink_min_ratio": 0.28,
                "longitudinal_ink_gradient": 0.42,
                "water_backrun_strength": 0.72,
                "wet_ink": { "water": 0.62, "evolve_steps": 2 },
                "points": [
                    pt(sx - sw * 0.08, sy - sw * 0.44, 0.86),
                    pt(sx + sw * 0.34, sy + sw * 0.44, 0.62)
                ]
            }),
        );
    }

    // 4) 虾尾三叶尾扇 3 笔
    let [tx0, ty0] = seg_centers[4];
    for &ang_off in &[-0.42f32, 0.0, 0.42] {
        let fan_len = body_w * 0.95;
        let base_ang = 0.52 * curve + 0.25;
        let ang = base_ang + ang_off;
        push_stroke(
            out,
            "gou",
            "shrimp_tail",
            layer_id,
            json!({
                "brush": "maobi-jianhao",
                "bristle_physics": true,
                "size": r1((body_w * 0.26).clamp(5.0, 12.0)),
                "color": seg_col,
                "opacity": r1((0.74 * tier_op).clamp(0.36, 0.88)),
                "exit_style": "chufeng",
                "wet_ink": { "water": 0.48, "evolve_steps": 1 },
                "points": [
                    pt(tx0 + body_w * 0.18, ty0 + body_w * 0.10, 0.80),
                    pt(tx0 + body_w * 0.18 + fan_len * libm::cosf(ang), ty0 + body_w * 0.10 + fan_len * libm::sinf(ang), 0.22)
                ]
            }),
        );
    }

    // 5) 横点焦墨双虾眼 2 笔 + 细眼柄 2 笔
    for &sgn in &[-1.0f32, 1.0] {
        let ex = head_x - body_w * 0.14;
        let ey = head_y + sgn * body_w * 0.34;
        push_stroke(
            out,
            "gou",
            "shrimp_eye_stalk",
            layer_id,
            json!({
                "brush": "maobi-gouxian",
                "bristle_physics": true,
                "size": r1((body_w * 0.08).clamp(2.0, 3.8)),
                "color": ink_color,
                "opacity": 0.84,
                "wet_ink": { "water": 0.26, "evolve_steps": 0 },
                "points": [
                    pt(head_x + body_w * 0.02, head_y + sgn * body_w * 0.16, 0.65),
                    pt(ex, ey, 0.45)
                ]
            }),
        );
        push_stroke(
            out,
            "dian",
            "shrimp_eye",
            layer_id,
            json!({
                "brush": "maobi-langhao",
                "bristle_physics": true,
                "size": r1((body_w * 0.22).clamp(4.5, 10.5)),
                "color": "#0C0A08",
                "ink_tone": "jiao",
                "opacity": 0.98,
                "dry_edge_crispness": 0.85,
                "wet_ink": { "water": 0.18, "water_dilutes": false, "evolve_steps": 0 },
                "points": [
                    pt(ex - body_w * 0.10, ey, 0.94),
                    pt(ex + body_w * 0.06, ey + sgn * body_w * 0.03, 0.82)
                ]
            }),
        );
    }

    // 6) 腹下带刺泳足 5 笔（干练短撇出锋）
    for (si, &[sx, sy]) in seg_centers.iter().enumerate() {
        let leg_len = body_w * (0.72 - si as f32 * 0.08);
        push_stroke(
            out,
            "gou",
            "shrimp_pleopod",
            layer_id,
            json!({
                "brush": "maobi-langhao",
                "bristle_physics": true,
                "size": r1((body_w * 0.10).clamp(2.2, 4.5)),
                "color": ink_color,
                "opacity": r1((0.78 * tier_op).clamp(0.45, 0.90)),
                "exit_style": "chufeng",
                "wet_ink": { "water": 0.28, "evolve_steps": 0 },
                "points": [
                    pt(sx + body_w * 0.08, sy + body_w * 0.30, 0.78),
                    pt(sx - leg_len * 0.28, sy + body_w * 0.30 + leg_len * 0.85, 0.16)
                ]
            }),
        );
    }

    // 7) 断续竹节双大钳 4 笔（左右各 2 段：上臂 + 断笔钳节，配转锋顿挫）
    for &sgn in &[-1.0f32, 1.0] {
        let ax0 = head_x + body_w * 0.04;
        let ay0 = head_y + sgn * body_w * 0.22;
        let elbow_x = head_x - bw * 0.14;
        let elbow_y = head_y + sgn * (body_w * 0.56 + bh * 0.05);
        let claw_x = elbow_x - bw * 0.18;
        let claw_y = elbow_y + sgn * bh * 0.03;
        push_stroke(
            out,
            "gou",
            "shrimp_pincer_arm",
            layer_id,
            json!({
                "brush": "maobi-langhao",
                "bristle_physics": true,
                "size": r1((body_w * 0.12).clamp(2.8, 5.5)),
                "color": ink_color,
                "opacity": r1((0.86 * tier_op).clamp(0.55, 0.94)),
                "corner_pivot_flare": 0.65,
                "wet_ink": { "water": 0.26, "evolve_steps": 0 },
                "points": [
                    pt(ax0, ay0, 0.76),
                    pt(elbow_x + body_w * 0.12, elbow_y, 0.68)
                ]
            }),
        );
        push_stroke(
            out,
            "gou",
            "shrimp_pincer_claw",
            layer_id,
            json!({
                "brush": "maobi-langhao",
                "bristle_physics": true,
                "size": r1((body_w * 0.16).clamp(3.6, 7.2)),
                "color": ink_color,
                "ink_tone": "nong",
                "opacity": r1((0.92 * tier_op).clamp(0.60, 0.96)),
                "corner_pivot_flare": 0.72,
                "exit_style": "chufeng",
                "wet_ink": { "water": 0.24, "evolve_steps": 0 },
                "points": [
                    pt(elbow_x - body_w * 0.06, elbow_y, 0.88),
                    pt((elbow_x + claw_x) * 0.5, (elbow_y + claw_y) * 0.5 - sgn * body_w * 0.08, 0.80),
                    pt(claw_x, claw_y, 0.22)
                ]
            }),
        );
    }

    // 8) 飘逸长短虾须 4 笔（2 条主长须 + 2 条副灵动短须，中锋出锋）
    for &(sgn, reach_x, reach_y, w_mul) in &[
        (-1.0f32, 0.34f32, -0.22f32, 0.085f32),
        (1.0, 0.34, 0.26, 0.085),
        (-1.0, 0.24, -0.10, 0.065),
        (1.0, 0.24, 0.14, 0.065),
    ] {
        push_stroke(
            out,
            "gou",
            "antenna",
            layer_id,
            json!({
                "brush": "maobi-gouxian",
                "bristle_physics": true,
                "size": r1((body_w * w_mul).clamp(1.8, 4.2)),
                "color": ink_color,
                "opacity": r1((0.84 * tier_op).clamp(0.50, 0.92)),
                "exit_style": "chufeng",
                "spline_tension": 0.55,
                "smooth": true,
                "wet_ink": { "water": 0.30, "evolve_steps": 0 },
                "points": [
                    pt(head_x - body_w * 0.20, head_y + sgn * body_w * 0.14, 0.72),
                    pt(head_x - bw * (reach_x * 0.52), head_y + bh * (reach_y * 0.45), 0.46),
                    pt(head_x - bw * reach_x, head_y + bh * reach_y, 0.10)
                ]
            }),
        );
    }
}

/// 徐悲鸿奔马写意解剖与骨法铺墨蓝图（先阔笔湿染胸腹臀块面 → 浓墨铁线立骨四蹄 → 大笔干扫飞白鬃尾 → 焦墨点睛提神）。
#[allow(clippy::too_many_arguments)]
fn plan_xu_beihong_horse(
    bbox: [f32; 4],
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    head_pos: Option<[f32; 2]>,
    spine_curve: Option<f32>,
    ink_tone_tier: Option<&str>,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let [hx, hy] = head_pos.unwrap_or([bx + bw * 0.22, by + bh * 0.24]);
    let arch = spine_curve.unwrap_or(0.20).clamp(-1.0, 1.0);
    let unit = (bw.min(bh) * 0.11 * scale).clamp(22.0, 72.0);
    let (tier_op, wash_col, mid_col) = ink_tier_factors(ink_tone_tier);

    let chest_x = hx + bw * 0.18;
    let chest_y = hy + bh * 0.24;
    let rump_x = hx + bw * 0.54;
    let rump_y = hy + bh * (0.20 + 0.05 * arch);

    // 1) 阔笔羊毫湿染躯干四块面（颈项、胸肌、腹背、后臀）
    type HorseMassSpec = (&'static str, [f32; 2], [f32; 2], [f32; 2], f32, f32);
    let body_masses: [HorseMassSpec; 4] = [
        (
            "horse_neck_mass",
            [hx + bw * 0.05, hy + bh * 0.04],
            [hx + bw * 0.12, hy + bh * 0.14],
            [chest_x, chest_y],
            unit * 0.92,
            0.78,
        ),
        (
            "horse_chest_mass",
            [chest_x - bw * 0.04, chest_y - bh * 0.03],
            [chest_x + bw * 0.04, chest_y + bh * 0.08],
            [chest_x + bw * 0.14, chest_y + bh * 0.06],
            unit * 1.15,
            0.84,
        ),
        (
            "horse_barrel_mass",
            [chest_x + bw * 0.08, chest_y + bh * 0.02],
            [
                (chest_x + rump_x) * 0.5,
                chest_y + bh * (0.04 + 0.05 * arch),
            ],
            [rump_x, rump_y + bh * 0.05],
            unit * 1.10,
            0.72,
        ),
        (
            "horse_rump_mass",
            [rump_x - bw * 0.06, rump_y - bh * 0.04],
            [rump_x + bw * 0.04, rump_y + bh * 0.04],
            [rump_x + bw * 0.02, rump_y + bh * 0.16],
            unit * 1.22,
            0.86,
        ),
    ];
    for (role, p0, p1, p2, sz, op) in body_masses {
        push_stroke(
            out,
            "ran",
            role,
            layer_id,
            json!({
                "brush": "maobi-yanghao-wash",
                "bristle_physics": true,
                "size": r1(sz),
                "color": wash_col,
                "opacity": r1((op * tier_op).clamp(0.45, 0.94)),
                "blend_mode": "ink_wet_merge",
                "side_ink_gradient": 0.42,
                "side_ink_min_ratio": 0.30,
                "wet_ink": { "water": 0.58, "evolve_steps": 3 },
                "points": [pt(p0[0], p0[1], 0.86), pt(p1[0], p1[1], 0.92), pt(p2[0], p2[1], 0.62)]
            }),
        );
    }

    // 2) 趁湿浓破淡加强胸肌/臀部暗面骨肉转折（2 笔）
    for &(role, x0, y0, x1, y1, sz) in &[
        (
            "horse_chest_shadow",
            chest_x - bw * 0.02,
            chest_y + bh * 0.05,
            chest_x + bw * 0.08,
            chest_y + bh * 0.11,
            unit * 0.68,
        ),
        (
            "horse_rump_shadow",
            rump_x - bw * 0.02,
            rump_y + bh * 0.03,
            rump_x + bw * 0.05,
            rump_y + bh * 0.14,
            unit * 0.74,
        ),
    ] {
        push_stroke(
            out,
            "ran",
            role,
            layer_id,
            json!({
                "brush": "maobi-jianhao",
                "bristle_physics": true,
                "size": r1(sz),
                "color": ink_color,
                "opacity": r1((0.88 * tier_op).clamp(0.60, 0.95)),
                "po_mo": "nong_po_dan",
                "wet_ink": {
                    "water": 0.54,
                    "evolve_steps": 6,
                    "pomo_diffusion_radius_px": 10.0,
                    "pomo_feather_softness": 0.66
                },
                "points": [pt(x0, y0, 0.85), pt(x1, y1, 0.60)]
            }),
        );
    }

    // 3) 马首轮廓 + 鼻梁颧骨 + 双耳（3 笔）
    push_stroke(
        out,
        "gou",
        "horse_head_profile",
        layer_id,
        json!({
            "brush": "maobi-jianhao",
            "bristle_physics": true,
            "size": r1((unit * 0.36).clamp(8.0, 24.0)),
            "color": ink_color,
            "ink_tone": "nong",
            "opacity": 0.92,
            "corner_pivot_flare": 0.68,
            "wet_ink": { "water": 0.34, "evolve_steps": 1 },
            "points": [
                pt(hx + bw * 0.05, hy - bh * 0.04, 0.84),
                pt(hx - bw * 0.06, hy + bh * 0.09, 0.78),
                pt(hx - bw * 0.03, hy + bh * 0.13, 0.90),
                pt(hx + bw * 0.06, hy + bh * 0.07, 0.66)
            ]
        }),
    );
    for &ear_dx in &[-0.015f32, 0.025] {
        push_stroke(
            out,
            "gou",
            "horse_ear",
            layer_id,
            json!({
                "brush": "maobi-langhao",
                "bristle_physics": true,
                "size": r1((unit * 0.16).clamp(4.0, 10.0)),
                "color": ink_color,
                "opacity": 0.90,
                "exit_style": "chufeng",
                "wet_ink": { "water": 0.25, "evolve_steps": 0 },
                "points": [
                    pt(hx + bw * (0.04 + ear_dx), hy - bh * 0.02, 0.82),
                    pt(hx + bw * (0.05 + ear_dx * 1.4), hy - bh * 0.09, 0.18)
                ]
            }),
        );
    }

    // 4) 奔腾四肢（骨节顿挫 + 焦墨四蹄 = 8 笔）
    let legs: [(&str, [[f32; 2]; 3]); 4] = [
        (
            "horse_foreleg_front",
            [
                [chest_x - bw * 0.02, chest_y + bh * 0.08],
                [chest_x - bw * 0.12, chest_y + bh * 0.24],
                [chest_x - bw * 0.22, chest_y + bh * 0.32],
            ],
        ),
        (
            "horse_foreleg_back",
            [
                [chest_x + bw * 0.04, chest_y + bh * 0.10],
                [chest_x + bw * 0.01, chest_y + bh * 0.28],
                [chest_x - bw * 0.06, chest_y + bh * 0.44],
            ],
        ),
        (
            "horse_hindleg_front",
            [
                [rump_x - bw * 0.02, rump_y + bh * 0.14],
                [rump_x - bw * 0.06, rump_y + bh * 0.31],
                [rump_x - bw * 0.14, rump_y + bh * 0.46],
            ],
        ),
        (
            "horse_hindleg_back",
            [
                [rump_x + bw * 0.04, rump_y + bh * 0.14],
                [rump_x + bw * 0.14, rump_y + bh * 0.30],
                [rump_x + bw * 0.22, rump_y + bh * 0.44],
            ],
        ),
    ];
    for (role, pts) in legs {
        push_stroke(
            out,
            "gou",
            role,
            layer_id,
            json!({
                "brush": "maobi-jianhao",
                "bristle_physics": true,
                "size": r1((unit * 0.26).clamp(6.0, 18.0)),
                "color": mid_col,
                "ink_tone": "nong",
                "opacity": 0.92,
                "corner_pivot_flare": 0.74,
                "dry_edge_crispness": 0.55,
                "wet_ink": { "water": 0.30, "evolve_steps": 0 },
                "points": [
                    pt(pts[0][0], pts[0][1], 0.90),
                    pt(pts[1][0], pts[1][1], 0.68),
                    pt(pts[2][0], pts[2][1], 0.52)
                ]
            }),
        );
        push_stroke(
            out,
            "dian",
            "horse_hoof",
            layer_id,
            json!({
                "brush": "maobi-langhao",
                "bristle_physics": true,
                "size": r1((unit * 0.22).clamp(5.0, 14.0)),
                "color": "#0C0A08",
                "ink_tone": "jiao",
                "opacity": 0.98,
                "dry_edge_crispness": 0.85,
                "wet_ink": { "water": 0.18, "water_dilutes": false, "evolve_steps": 0 },
                "points": [
                    pt(pts[2][0] - unit * 0.08, pts[2][1], 0.95),
                    pt(pts[2][0] + unit * 0.10, pts[2][1] + unit * 0.06, 0.85)
                ]
            }),
        );
    }

    // 5) 大笔疾扫飞白鬃毛与长尾（3 笔，启用动态分叉起势与簇方差）
    push_stroke(
        out,
        "cun",
        "horse_mane",
        layer_id,
        json!({
            "brush": "maobi-kubi-feibai",
            "bristle_physics": true,
            "size": r1((unit * 0.82).clamp(24.0, 64.0)),
            "color": "#0E0C0A",
            "ink_tone": "jiao",
            "opacity": 0.96,
            "splay_boost": 0.72,
            "split_onset_t": 0.24,
            "split_cluster_variance": 0.78,
            "bristle_split_channel_depth": 0.84,
            "exit_style": "chufeng",
            "wet_ink": { "water": 0.22, "water_dilutes": false, "evolve_steps": 0 },
            "points": [
                pt(hx + bw * 0.07, hy - bh * 0.01, 0.92),
                pt(hx + bw * 0.16, hy + bh * 0.06, 0.76),
                pt(hx + bw * 0.28, hy + bh * 0.09, 0.28)
            ]
        }),
    );
    for &(dy_tail, sz_mul) in &[(0.0f32, 0.95f32), (0.04, 0.65)] {
        push_stroke(
            out,
            "cun",
            "horse_tail",
            layer_id,
            json!({
                "brush": "maobi-kubi-feibai",
                "bristle_physics": true,
                "size": r1((unit * sz_mul).clamp(26.0, 72.0)),
                "color": "#0E0C0A",
                "ink_tone": "jiao",
                "opacity": 0.95,
                "splay_boost": 0.78,
                "split_onset_t": 0.22,
                "split_cluster_variance": 0.82,
                "bristle_split_channel_depth": 0.88,
                "exit_style": "chufeng",
                "wet_ink": { "water": 0.20, "water_dilutes": false, "evolve_steps": 0 },
                "points": [
                    pt(rump_x + bw * 0.05, rump_y + bh * (0.02 + dy_tail), 0.94),
                    pt(rump_x + bw * 0.18, rump_y + bh * (0.08 + dy_tail), 0.74),
                    pt(rump_x + bw * 0.28, rump_y + bh * (0.24 + dy_tail), 0.20)
                ]
            }),
        );
    }

    // 6) 焦墨点睛与鼻孔（2 笔）
    push_stroke(
        out,
        "dian",
        "horse_eye",
        layer_id,
        json!({
            "brush": "maobi-langhao",
            "bristle_physics": true,
            "size": r1((unit * 0.14).clamp(3.5, 8.0)),
            "color": "#0A0908",
            "ink_tone": "jiao",
            "opacity": 0.98,
            "wet_ink": { "water": 0.16, "water_dilutes": false, "evolve_steps": 0 },
            "points": [
                pt(hx + bw * 0.01, hy + bh * 0.02, 0.92),
                pt(hx + bw * 0.02, hy + bh * 0.025, 0.80)
            ]
        }),
    );
    push_stroke(
        out,
        "dian",
        "horse_nostril",
        layer_id,
        json!({
            "brush": "maobi-langhao",
            "bristle_physics": true,
            "size": r1((unit * 0.12).clamp(3.0, 7.0)),
            "color": "#0A0908",
            "ink_tone": "jiao",
            "opacity": 0.94,
            "wet_ink": { "water": 0.18, "water_dilutes": false, "evolve_steps": 0 },
            "points": [
                pt(hx - bw * 0.04, hy + bh * 0.10, 0.86),
                pt(hx - bw * 0.035, hy + bh * 0.108, 0.72)
            ]
        }),
    );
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
        "shrimp" | "qi_baishi_shrimp" => plan_shrimp(
            bbox,
            scale,
            ink_color,
            layer_id,
            req.head_pos,
            req.spine_curve,
            req.ink_tone_tier.as_deref(),
            &mut strokes,
        ),
        "horse" | "xu_beihong_horse" | "galloping_horse" => plan_xu_beihong_horse(
            bbox,
            scale,
            ink_color,
            layer_id,
            req.head_pos,
            req.spine_curve,
            req.ink_tone_tier.as_deref(),
            &mut strokes,
        ),
        "foliage" => plan_foliage_primitive(
            bbox,
            density,
            scale,
            ink_color,
            layer_id,
            &mut rng,
            &mut strokes,
        ),
        "plumage" => plan_plumage_primitive(
            bbox,
            density,
            scale,
            ink_color,
            layer_id,
            &mut rng,
            &mut strokes,
        ),
        "shrimp_shell" => {
            plan_shrimp_shell_primitive(bbox, scale, ink_color, layer_id, &mut strokes)
        }
        "beast_mass" => plan_beast_mass_primitive(
            bbox,
            density,
            scale,
            ink_color,
            layer_id,
            &mut rng,
            &mut strokes,
        ),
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
        subject: match subject.as_str() {
            "tree_branches" | "bamboo" | "rock_fupi" | "rock_zhedai" | "pine_cluster"
            | "orchid" | "shrimp" | "foliage" | "plumage" | "shrimp_shell" | "beast_mass" => {
                subject
            }
            "qi_baishi_shrimp" => "shrimp".to_string(),
            "horse" | "xu_beihong_horse" | "galloping_horse" => "horse".to_string(),
            _ => "tree_branches".to_string(),
        },
        style,
        bbox,
        total_strokes: strokes.len(),
        stage_counts: json!({ "gou": gou, "cun": cun, "ran": ran, "dian": dian }),
        strokes,
    }
}

/// 纯笔触大块面写意铺墨规划请求（`plan_wash_strokes`）：
/// 填补 `ink_wash_patch`（过程视频中整块瞬现）与手工排笔之间的空白，
/// 输出 100% 纯 `brush_stroke` 序列（大笔饱水卧扫铺底 → 趁湿无白缝接笔 → 侧锋破墨提骨）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanWashStrokesRequest {
    /// 目标轮廓多边形顶点 `[[x, y], ...]`（至少 3 点；为空时回退至 `bbox`）
    #[serde(default)]
    pub polygon: Vec<[f32; 2]>,
    /// 兜底包围盒 `[x, y, w, h]`
    #[serde(default)]
    pub bbox: Option<[f32; 4]>,
    /// 目标图层 ID（默认 `"ink"`）
    #[serde(default)]
    pub layer_id: Option<String>,
    /// 主墨色（默认 `"#23201D"`）
    #[serde(default)]
    pub ink_color: Option<String>,
    /// 墨韵分布：`flat` | `gradient_top_dark` | `gradient_edge_dark` | `pomo_radial`
    #[serde(default)]
    pub ink_profile: Option<String>,
    /// 铺扫主轴倾角（度；留空则自动按多边形主轴计算）
    #[serde(default)]
    pub axis_deg: Option<f32>,
    /// 含水量（0.35..0.90，默认 0.68）
    #[serde(default)]
    pub water_load: Option<f32>,
    /// 基础铺底笔径（px；留空按目标短边自适应）
    #[serde(default)]
    pub brush_size_px: Option<f32>,
    /// 随机种子
    #[serde(default)]
    pub seed: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WashStrokePlan {
    pub ink_profile: String,
    pub axis_deg: f32,
    pub total_strokes: usize,
    pub strokes: Vec<PlannedXieyiStroke>,
}

fn poly_scanline_intervals(poly: &[[f32; 2]], y: f32) -> Vec<(f32, f32)> {
    let n = poly.len();
    if n < 3 {
        return Vec::new();
    }
    let mut xs = Vec::new();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if (a[1] <= y && b[1] > y) || (b[1] <= y && a[1] > y) {
            let t = (y - a[1]) / (b[1] - a[1]);
            xs.push(a[0] + t * (b[0] - a[0]));
        }
    }
    xs.sort_by(|a, b| a.total_cmp(b));
    let mut intervals = Vec::new();
    for pair in xs.chunks_exact(2) {
        if pair[1] > pair[0] + 2.0 {
            intervals.push((pair[0], pair[1]));
        }
    }
    intervals
}

/// 纯笔触大块面写意铺墨规划器（100% `brush_stroke` 序列，零整块瞬现，原生适配过程视频）。
pub fn plan_wash_strokes(req: &PlanWashStrokesRequest) -> WashStrokePlan {
    let mut rng = Rng64::new(req.seed.unwrap_or(202607));
    let layer_id = req.layer_id.as_deref().unwrap_or("ink");
    let ink_color = req.ink_color.as_deref().unwrap_or("#23201D");
    let profile = req
        .ink_profile
        .as_deref()
        .unwrap_or("gradient_top_dark")
        .to_ascii_lowercase();
    let water = req.water_load.unwrap_or(0.68).clamp(0.35, 0.90);

    let poly: Vec<[f32; 2]> = if req.polygon.len() >= 3 {
        req.polygon.clone()
    } else {
        let [x, y, w, h] = req.bbox.unwrap_or([120.0, 120.0, 320.0, 220.0]);
        vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
    };

    let cx = poly.iter().map(|p| p[0]).sum::<f32>() / poly.len() as f32;
    let cy = poly.iter().map(|p| p[1]).sum::<f32>() / poly.len() as f32;
    let axis_deg = if let Some(a) = req.axis_deg {
        a
    } else {
        let (mut sxx, mut syy, mut sxy) = (0.0f32, 0.0f32, 0.0f32);
        for p in &poly {
            let dx = p[0] - cx;
            let dy = p[1] - cy;
            sxx += dx * dx;
            syy += dy * dy;
            sxy += dx * dy;
        }
        0.5 * (2.0 * sxy).atan2(sxx - syy).to_degrees()
    };
    let rad = axis_deg.to_radians();
    let (ca, sa) = (rad.cos(), rad.sin());

    let local_poly: Vec<[f32; 2]> = poly
        .iter()
        .map(|p| {
            let dx = p[0] - cx;
            let dy = p[1] - cy;
            [dx * ca + dy * sa, -dx * sa + dy * ca]
        })
        .collect();
    let (mut min_u, mut max_u, mut min_v, mut max_v) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for p in &local_poly {
        min_u = min_u.min(p[0]);
        max_u = max_u.max(p[0]);
        min_v = min_v.min(p[1]);
        max_v = max_v.max(p[1]);
    }
    let span_v = (max_v - min_v).max(16.0);
    let _span_u = (max_u - min_u).max(16.0);
    let brush_w = req
        .brush_size_px
        .unwrap_or_else(|| (span_v * 0.28).clamp(24.0, 96.0))
        .clamp(14.0, 140.0);
    let step_v = (brush_w * 0.40).max(7.0);
    let to_world = |u: f32, v: f32| -> (f32, f32) { (cx + u * ca - v * sa, cy + u * sa + v * ca) };

    let mut strokes: Vec<PlannedXieyiStroke> = Vec::new();

    // 阶段 1：大笔饱水卧扫铺底（44% 叠合率，杜绝条带白缝）
    let n_bands = ((span_v / step_v).ceil() as usize).clamp(1, 28);
    let mut seam_vs = Vec::new();
    for bi in 0..n_bands {
        let v_frac = (bi as f32 + 0.5) / n_bands as f32;
        let v = min_v + v_frac * span_v;
        if bi + 1 < n_bands {
            seam_vs.push(v + step_v * 0.5);
        }
        let intervals = poly_scanline_intervals(&local_poly, v);
        let reverse = bi % 2 == 1;
        for (u0_raw, u1_raw) in intervals {
            let inset = (brush_w * 0.36).min((u1_raw - u0_raw) * 0.30);
            let (u_start, u_end) = if reverse {
                (u1_raw - inset, u0_raw + inset)
            } else {
                (u0_raw + inset, u1_raw - inset)
            };
            let op = match profile.as_str() {
                "gradient_top_dark" => (0.76 - 0.42 * v_frac).clamp(0.28, 0.82),
                "gradient_edge_dark" => {
                    let edge_d = (v_frac - 0.5).abs() * 2.0;
                    (0.38 + 0.40 * edge_d).clamp(0.32, 0.82)
                }
                "pomo_radial" => {
                    let center_d = 1.0 - ((v_frac - 0.5).abs() * 2.0).min(1.0);
                    (0.34 + 0.46 * center_d).clamp(0.30, 0.84)
                }
                _ => rng.range(0.46, 0.58),
            };
            let samples = 7usize;
            let mut pts = Vec::with_capacity(samples);
            for si in 0..samples {
                let t = si as f32 / (samples - 1) as f32;
                let u = u_start + (u_end - u_start) * t;
                let angle_jitter = rng.range(-0.04, 0.04) * (u - 0.5 * (u_start + u_end));
                let stagger = rng.range(-brush_w * 0.06, brush_w * 0.06);
                let wobble =
                    (t * std::f32::consts::PI).sin() * rng.range(-brush_w * 0.06, brush_w * 0.06);
                let (wx, wy) = to_world(u + stagger * 0.35, v + wobble + angle_jitter);
                let pr = (0.72 + 0.18 * (t * std::f32::consts::PI).sin()).clamp(0.46, 0.92);
                pts.push(pt(wx, wy, pr));
            }
            let is_soft_wash = matches!(profile.as_str(), "flat" | "dan" | "gradient_top_dark");
            let edge_crisp = if is_soft_wash { 0.10 } else { 0.14 };
            let backrun_s = if is_soft_wash { 0.06 } else { 0.09 };
            push_stroke(
                &mut strokes,
                "ran",
                "base_lay",
                layer_id,
                json!({
                    "brush": "yanghao",
                    "size": r1(brush_w * rng.range(1.06, 1.18)),
                    "color": ink_color,
                    "opacity": r1(op * 100.0) / 100.0,
                    "edge_mode": "cefeng",
                    "symmetric_wash": true,
                    "dry_edge_crispness": edge_crisp,
                    "water_backrun_strength": backrun_s,
                    "side_ink_gradient": 0.0,
                    "side_ink_min_ratio": 0.86,
                    "ink_floor_luma": 0.14,
                    "wet_ink": { "water": r1(water * 100.0) / 100.0, "tip_ink": r1(op * 96.0) / 100.0, "belly_ink": r1(op * 90.0) / 100.0, "evolve_steps": 3 },
                    "points": pts
                }),
            );
        }
    }

    // 阶段 2：趁湿接笔润化（沿相邻笔带接缝轻扫融边）
    for (si, &sv) in seam_vs.iter().step_by(2).enumerate() {
        let intervals = poly_scanline_intervals(&local_poly, sv);
        for (u0, u1) in intervals {
            if u1 - u0 < brush_w * 0.4 {
                continue;
            }
            let (u_s, u_e) = if si % 2 == 0 { (u0, u1) } else { (u1, u0) };
            let mut pts = Vec::with_capacity(5);
            for k in 0..5 {
                let t = k as f32 / 4.0;
                let (wx, wy) = to_world(u_s + (u_e - u_s) * t, sv + rng.range(-2.0, 2.0));
                pts.push(pt(wx, wy, 0.62));
            }
            push_stroke(
                &mut strokes,
                "ran",
                "wet_merge",
                layer_id,
                json!({
                    "brush": "yanghao",
                    "size": r1(brush_w * 1.02),
                    "color": ink_color,
                    "opacity": 0.26,
                    "edge_mode": "cefeng",
                    "symmetric_wash": true,
                    "dry_edge_crispness": 0.08,
                    "water_backrun_strength": 0.05,
                    "ink_floor_luma": 0.16,
                    "wet_ink": { "water": (water + 0.10).min(0.92), "tip_ink": 0.28, "belly_ink": 0.24, "evolve_steps": 3 },
                    "points": pts
                }),
            );
        }
    }

    // 阶段 3：侧锋破墨提骨
    let bone_vs: Vec<f32> = match profile.as_str() {
        "gradient_top_dark" => vec![min_v + span_v * 0.22, min_v + span_v * 0.38],
        "gradient_edge_dark" => vec![min_v + span_v * 0.16, min_v + span_v * 0.84],
        "pomo_radial" => vec![min_v + span_v * 0.46, min_v + span_v * 0.56],
        _ => vec![min_v + span_v * 0.35],
    };
    for &bv in &bone_vs {
        if let Some(&(u0, u1)) = poly_scanline_intervals(&local_poly, bv).first() {
            let span = (u1 - u0).max(8.0);
            let mut pts = Vec::with_capacity(6);
            for k in 0..6 {
                let t = k as f32 / 5.0;
                let u = u0 + span * (0.12 + 0.76 * t);
                let v = bv + (t * std::f32::consts::PI).sin() * rng.range(-4.0, 4.0);
                let (wx, wy) = to_world(u, v);
                let pr = (0.86 - 0.36 * t).clamp(0.32, 0.90);
                pts.push(pt(wx, wy, pr));
            }
            push_stroke(
                &mut strokes,
                "cun",
                "bone_accent",
                layer_id,
                json!({
                    "brush": "doubi",
                    "size": r1((brush_w * 0.56).clamp(10.0, 56.0)),
                    "color": ink_color,
                    "opacity": 0.72,
                    "edge_mode": "cefeng",
                    "side_ink_gradient": 0.72,
                    "side_ink_min_ratio": 0.28,
                    "dry_edge_crispness": 0.62,
                    "ink_floor_luma": 0.11,
                    "wet_ink": { "water": (water - 0.18).max(0.24), "tip_ink": 0.78, "belly_ink": 0.52, "evolve_steps": 1 },
                    "points": pts
                }),
            );
        }
    }

    WashStrokePlan {
        ink_profile: profile,
        axis_deg: r1(axis_deg),
        total_strokes: strokes.len(),
        strokes,
    }
}

/// 写意花叶结构原语：顺叶脉侧锋聚散挥出 3–7 片带侧锋浓淡梯度的宽叶。
fn plan_foliage_primitive(
    bbox: [f32; 4],
    density: f32,
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    rng: &mut Rng64,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let cx = bx + bw * 0.5;
    let cy = by + bh * 0.58;
    let count = ((5.0 * density).round() as usize).clamp(3, 9);
    for i in 0..count {
        let fan_t = if count > 1 {
            i as f32 / (count - 1) as f32 - 0.5
        } else {
            0.0
        };
        let ang = -std::f32::consts::FRAC_PI_2 + fan_t * 2.1 + rng.range(-0.14, 0.14);
        let len = (bw.min(bh) * rng.range(0.36, 0.52)).max(24.0);
        let mut pts = Vec::with_capacity(6);
        for k in 0..6 {
            let t = k as f32 / 5.0;
            let curve = (t * std::f32::consts::PI).sin() * len * rng.range(-0.10, 0.10);
            let x = cx + ang.cos() * len * t - ang.sin() * curve;
            let y = cy + ang.sin() * len * t + ang.cos() * curve;
            let pr = (0.28 + 0.68 * (t * std::f32::consts::PI).sin()).clamp(0.18, 0.96);
            pts.push(pt(x, y, pr));
        }
        let op = if i % 2 == 0 { 0.72 } else { 0.44 };
        push_stroke(
            out,
            "dian_ye",
            "foliage_leaf",
            layer_id,
            json!({
                "brush": "maobi-yanghao",
                "size": r1((len * 0.28 * scale).clamp(12.0, 68.0)),
                "color": ink_color,
                "opacity": op,
                "edge_mode": "cefeng",
                "nib_aspect_ratio": 2.4,
                "preserve_stroke_width": true,
                "side_ink_gradient": 0.58,
                "side_ink_min_ratio": 0.26,
                "points": pts
            }),
        );
    }
}

/// 写意翎毛结构原语：覆背弧羽 + 飞白尾翎，强调顿按出锋与锐利羽缘。
fn plan_plumage_primitive(
    bbox: [f32; 4],
    density: f32,
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    rng: &mut Rng64,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let x0 = bx + bw * 0.18;
    let y0 = by + bh * 0.35;
    let n = ((4.0 * density).round() as usize).clamp(3, 8);
    for i in 0..n {
        let t_off = i as f32 / n.max(1) as f32;
        let len = (bw * rng.range(0.55, 0.78)).max(28.0);
        let spread = (t_off - 0.5) * bh * 0.55;
        let mut pts = Vec::with_capacity(6);
        for k in 0..6 {
            let t = k as f32 / 5.0;
            let x = x0 + len * t;
            let y = y0 + spread * t + (t * std::f32::consts::PI).sin() * bh * 0.08;
            let pr = (0.88 - 0.62 * t).clamp(0.14, 0.92);
            pts.push(pt(x, y, pr));
        }
        push_stroke(
            out,
            "ling_mao",
            "plumage_feather",
            layer_id,
            json!({
                "brush": "maobi-jianhao",
                "size": r1((bh * 0.16 * scale).clamp(8.0, 44.0)),
                "color": ink_color,
                "opacity": r1((0.86 - 0.32 * t_off) * 100.0) / 100.0,
                "edge_mode": "cefeng",
                "nib_aspect_ratio": 2.2,
                "preserve_stroke_width": true,
                "dry_edge_crispness": 0.48,
                "side_ink_gradient": 0.45,
                "points": pts
            }),
        );
    }
}

/// 齐白石式虾身甲壳节律原语：顺脊重按轻提五节水滴 + 钝头三瓣宽尾 + 三笔玻璃头甲。
fn plan_shrimp_shell_primitive(
    bbox: [f32; 4],
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    let cy = by + bh * 0.52;
    let seg_w = (bw * 0.14).max(12.0);
    // 头甲三笔相抱
    for (dy, op) in [(-0.08f32, 0.42), (0.0, 0.68), (0.08, 0.46)] {
        let mut pts = Vec::new();
        for k in 0..5 {
            let t = k as f32 / 4.0;
            pts.push(pt(
                bx + bw * (0.14 + 0.24 * t),
                cy + bh * dy + (t * std::f32::consts::PI).sin() * bh * 0.04,
                0.55 + 0.32 * (t * std::f32::consts::PI).sin(),
            ));
        }
        push_stroke(
            out,
            "jia_ke",
            "shrimp_carapace",
            layer_id,
            json!({
                "brush": "maobi-yanghao",
                "size": r1((bh * 0.18 * scale).clamp(8.0, 42.0)),
                "color": ink_color,
                "opacity": op,
                "edge_mode": "cefeng",
                "nib_aspect_ratio": 2.6,
                "preserve_stroke_width": true,
                "side_ink_gradient": 0.52,
                "points": pts
            }),
        );
    }
    // 五节水滴虾身
    for si in 0..5usize {
        let sx = bx + bw * (0.40 + si as f32 * 0.095);
        let arch = ((si as f32 / 4.0) * std::f32::consts::PI).sin() * bh * -0.06;
        let taper = 1.0 - si as f32 * 0.10;
        let pts = vec![
            pt(sx, cy + arch - bh * 0.09 * taper, 0.85),
            pt(sx + seg_w * 0.45, cy + arch, 0.72),
            pt(sx + seg_w * 0.25, cy + arch + bh * 0.10 * taper, 0.32),
        ];
        push_stroke(
            out,
            "jia_ke",
            "shrimp_segment",
            layer_id,
            json!({
                "brush": "maobi-jianhao",
                "size": r1((seg_w * 0.72 * scale * taper).clamp(7.0, 38.0)),
                "color": ink_color,
                "opacity": 0.56,
                "edge_mode": "cefeng",
                "nib_aspect_ratio": 2.5,
                "preserve_stroke_width": true,
                "side_ink_gradient": 0.48,
                "points": pts
            }),
        );
    }
    // 钝头三瓣宽尾
    let tx = bx + bw * 0.86;
    for ang in [-0.45f32, 0.0, 0.45] {
        let len = (bw * 0.13).max(10.0);
        let pts = vec![
            pt(tx, cy, 0.46),
            pt(tx + len * ang.cos(), cy + len * ang.sin(), 0.78),
        ];
        push_stroke(
            out,
            "jia_ke",
            "shrimp_tail",
            layer_id,
            json!({
                "brush": "maobi-jianhao",
                "size": r1((bh * 0.10 * scale).clamp(6.0, 26.0)),
                "color": ink_color,
                "opacity": 0.78,
                "edge_mode": "zhongfeng",
                "points": pts
            }),
        );
    }
}

/// 走兽大块面与飞白鬃尾原语（如徐悲鸿奔马胸腹块面 + 疾笔飞白鬃尾）。
fn plan_beast_mass_primitive(
    bbox: [f32; 4],
    density: f32,
    scale: f32,
    ink_color: &str,
    layer_id: &str,
    rng: &mut Rng64,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    let [bx, by, bw, bh] = bbox;
    // 1. 胸腹大块面侧锋铺扫（3 笔饱水浑厚体块）
    for (y_frac, op) in [(0.38f32, 0.54), (0.48, 0.42), (0.58, 0.34)] {
        let mut pts = Vec::with_capacity(6);
        for k in 0..6 {
            let t = k as f32 / 5.0;
            let x = bx + bw * (0.22 + 0.54 * t);
            let y =
                by + bh * y_frac + (t * std::f32::consts::PI).sin() * bh * rng.range(-0.04, 0.04);
            pts.push(pt(x, y, 0.74 + 0.16 * (t * std::f32::consts::PI).sin()));
        }
        push_stroke(
            out,
            "ti_kuai",
            "beast_torso_mass",
            layer_id,
            json!({
                "brush": "maobi-yanghao",
                "size": r1((bh * 0.24 * scale).clamp(18.0, 92.0)),
                "color": ink_color,
                "opacity": op,
                "edge_mode": "cefeng",
                "symmetric_wash": true,
                "dry_edge_crispness": 0.12,
                "water_backrun_strength": 0.08,
                "points": pts
            }),
        );
    }
    // 2. 飞白鬃尾（疾笔焦墨枯毫）
    let mane_n = ((3.0 * density).round() as usize).clamp(2, 6);
    for i in 0..mane_n {
        let t0 = i as f32 / mane_n.max(1) as f32;
        let sx = bx + bw * (0.72 + 0.04 * t0);
        let sy = by + bh * (0.36 + 0.14 * t0);
        let mut pts = Vec::with_capacity(5);
        for k in 0..5 {
            let t = k as f32 / 4.0;
            pts.push(pt(
                sx + bw * 0.22 * t,
                sy - bh * 0.08 * t + (t * 2.5).sin() * bh * 0.05,
                (0.82 - 0.56 * t).clamp(0.14, 0.85),
            ));
        }
        push_stroke(
            out,
            "fei_bai",
            "beast_mane_tail",
            layer_id,
            json!({
                "brush": "maobi-jianhao",
                "size": r1((bh * 0.08 * scale).clamp(6.0, 26.0)),
                "color": ink_color,
                "opacity": 0.90,
                "edge_mode": "cefeng",
                "dry_edge_crispness": 0.65,
                "wet_ink": { "water": 0.28, "tip_ink": 0.92, "belly_ink": 0.45, "evolve_steps": 1 },
                "points": pts
            }),
        );
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Gap-D (P1): 写意绘画局部逆向拟合工具（`fit_xieyi_region_strokes`）
// ─────────────────────────────────────────────────────────────────────────────

/// 写意局部逆向拟合请求。
#[derive(Debug, Clone)]
pub struct FitXieyiRegionRequest {
    /// 目标语义解剖区 `[x, y, w, h]`（像素坐标）。
    pub roi_bbox: [u32; 4],
    /// 严格长笔数上限（`1..=16`，默认 `6`，严禁碎补丁）。
    pub stroke_budget: usize,
    /// 是否保留尖角与折角（默认 `true`，禁止全局平滑抹杀尖角）。
    pub preserve_corners: bool,
    /// 反碎块最小笔长（像素，默认 `12.0`）。
    pub min_stroke_length_px: f32,
    /// 墨色分割阈值（`0.05..=0.85`，相对局部纸白亮度，默认 `0.18`）。
    pub ink_threshold: f32,
    /// 目标图层 ID（仅用于输出可直接投喂 `brush_stroke` 的 `params`）。
    pub layer_id: Option<String>,
}

impl Default for FitXieyiRegionRequest {
    fn default() -> Self {
        Self {
            roi_bbox: [0, 0, 0, 0],
            stroke_budget: 6,
            preserve_corners: true,
            min_stroke_length_px: 12.0,
            ink_threshold: 0.18,
            layer_id: None,
        }
    }
}

/// 单条逆向拟合写意长笔结果（含可直接投喂 `brush_stroke` / `batch_ops` 的参数）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FittedXieyiStroke {
    pub stroke_index: usize,
    pub brush: String,
    pub ink_tone: String,
    pub size_px: f32,
    pub length_px: f32,
    /// 画布坐标密集曲率骨架 `[x, y, pressure]`。
    pub points: Vec<[f32; 3]>,
    /// 沿法向隔离邻墨串扰测得的逐点宽度（像素）。
    pub widths: Vec<f32>,
    /// 检测到的保留尖角点索引（相对于 `points`）。
    pub corner_indices: Vec<usize>,
    pub side_ink_gradient: f32,
    pub side_edge_asymmetry: f32,
    pub tip_side: String,
    pub dry_brush: f32,
    pub bristle_split: f32,
    pub split_onset_t: f32,
    pub split_transition_width: f32,
    pub split_fan_spread: f32,
    pub backrun_rim_strength: f32,
    pub params: Value,
}

/// 写意局部逆向拟合完整结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FitXieyiRegionResult {
    pub roi_bbox: [u32; 4],
    pub stroke_budget: usize,
    pub preserve_corners: bool,
    pub strokes: Vec<FittedXieyiStroke>,
    pub residual_coverage: f32,
    pub paper_luma: f32,
}

/// 快速 2-pass Chamfer 距离变换（用于 ROI 内部中轴脊线与笔宽估计）。
fn chamfer_edt_roi(mask: &[u8], rw: usize, rh: usize) -> Vec<f32> {
    const INF: f32 = 1e6;
    let n = rw * rh;
    let mut dist = vec![0.0f32; n];
    for i in 0..n {
        if mask[i] != 0 {
            dist[i] = INF;
        }
    }
    const D1: f32 = 1.0;
    const D2: f32 = core::f32::consts::SQRT_2;
    for y in 0..rh {
        let row = y * rw;
        for x in 0..rw {
            let idx = row + x;
            let mut d = dist[idx];
            if d == 0.0 {
                continue;
            }
            if x > 0 {
                d = d.min(dist[idx - 1] + D1);
            }
            if y > 0 {
                let up = idx - rw;
                d = d.min(dist[up] + D1);
                if x > 0 {
                    d = d.min(dist[up - 1] + D2);
                }
                if x + 1 < rw {
                    d = d.min(dist[up + 1] + D2);
                }
            }
            dist[idx] = d;
        }
    }
    for y in (0..rh).rev() {
        let row = y * rw;
        for x in (0..rw).rev() {
            let idx = row + x;
            let mut d = dist[idx];
            if d == 0.0 {
                continue;
            }
            if x + 1 < rw {
                d = d.min(dist[idx + 1] + D1);
            }
            if y + 1 < rh {
                let dn = idx + rw;
                d = d.min(dist[dn] + D1);
                if x > 0 {
                    d = d.min(dist[dn - 1] + D2);
                }
                if x + 1 < rw {
                    d = d.min(dist[dn + 1] + D2);
                }
            }
            dist[idx] = d;
        }
    }
    dist
}

/// 沿指定点与法向双向测宽，遇到邻墨波谷/暗度重新抬升或白边立即截断以隔离邻墨串扰。
#[allow(clippy::too_many_arguments)]
fn measure_normal_isolated_width(
    ink: &[f32],
    rw: usize,
    rh: usize,
    px: f32,
    py: f32,
    nx: f32,
    ny: f32,
    max_half: f32,
    thresh: f32,
) -> (f32, f32, f32, f32) {
    let sample_at = |x: f32, y: f32| -> f32 {
        let ix = x.round() as i32;
        let iy = y.round() as i32;
        if ix < 0 || iy < 0 || ix >= rw as i32 || iy >= rh as i32 {
            0.0
        } else {
            ink[iy as usize * rw + ix as usize]
        }
    };
    let max_steps = max_half.ceil().clamp(2.0, 96.0) as usize;
    let scan_side = |sign: f32| -> (f32, f32) {
        let mut prev = sample_at(px, py);
        let mut last_valid = 0.0f32;
        let mut falloff_10 = 0.0f32;
        let mut falloff_90 = 0.0f32;
        let peak = prev.max(thresh * 1.2);
        let hi = peak * 0.90;
        let lo = peak * 0.10;
        let mut seen_hi = false;
        let mut seen_lo = false;
        let mut valley_seen = false;
        for step in 1..=max_steps {
            let d = step as f32;
            let v = sample_at(px + nx * sign * d, py + ny * sign * d);
            if !seen_hi && v <= hi {
                falloff_90 = d;
                seen_hi = true;
            }
            if !seen_lo && v <= lo {
                falloff_10 = d;
                seen_lo = true;
            }
            if v < prev - 0.04 && v < peak * 0.55 {
                valley_seen = true;
            } else if valley_seen && v > prev + 0.07 {
                // 遇到邻笔波谷反弹：立即隔离截断
                break;
            }
            if v < thresh {
                break;
            }
            last_valid = d;
            prev = v;
        }
        let trans = if seen_lo && seen_hi {
            (falloff_10 - falloff_90).max(0.5)
        } else {
            (last_valid * 0.35).max(0.5)
        };
        (last_valid, trans)
    };
    let (wl, trans_l) = scan_side(1.0);
    let (wr, trans_r) = scan_side(-1.0);
    ((wl + wr + 1.0).max(1.5), wl, trans_l, trans_r)
}

/// 写意局部逆向拟合（`fit_xieyi_region_strokes`）：
/// 从任意参考图像 ROI 中提取 `<= stroke_budget` 条带尖角保留、法向隔离变宽、
/// 软硬边缘非对称度与分叉参数的写意长笔序列。
pub fn fit_xieyi_region_strokes(
    reference_rgba: &[u8],
    width: u32,
    height: u32,
    req: &FitXieyiRegionRequest,
) -> FitXieyiRegionResult {
    let budget = req.stroke_budget.clamp(1, 16);
    let min_len = req.min_stroke_length_px.clamp(4.0, 2000.0);
    let thresh = req.ink_threshold.clamp(0.05, 0.85);
    let iw = width as usize;
    let ih = height as usize;
    if iw == 0 || ih == 0 || reference_rgba.len() < iw * ih * 4 {
        return FitXieyiRegionResult {
            roi_bbox: req.roi_bbox,
            stroke_budget: budget,
            preserve_corners: req.preserve_corners,
            strokes: Vec::new(),
            residual_coverage: 0.0,
            paper_luma: 1.0,
        };
    }

    let x0 = (req.roi_bbox[0] as usize).min(iw.saturating_sub(1));
    let y0 = (req.roi_bbox[1] as usize).min(ih.saturating_sub(1));
    let raw_w = if req.roi_bbox[2] == 0 {
        iw - x0
    } else {
        req.roi_bbox[2] as usize
    };
    let raw_h = if req.roi_bbox[3] == 0 {
        ih - y0
    } else {
        req.roi_bbox[3] as usize
    };
    let rw = raw_w.min(iw - x0).max(1);
    let rh = raw_h.min(ih - y0).max(1);
    let roi_bbox = [x0 as u32, y0 as u32, rw as u32, rh as u32];
    let n = rw * rh;

    // 1. 采样亮度并估计局部纸白（90 分位亮度）
    let mut luma = Vec::with_capacity(n);
    for ry in 0..rh {
        let row = (y0 + ry) * iw;
        for rx in 0..rw {
            let p = (row + x0 + rx) * 4;
            let r = reference_rgba[p] as f32 * (1.0 / 255.0);
            let g = reference_rgba[p + 1] as f32 * (1.0 / 255.0);
            let b = reference_rgba[p + 2] as f32 * (1.0 / 255.0);
            let a = reference_rgba[p + 3] as f32 * (1.0 / 255.0);
            // 透明背景按纸白合成
            let y = (0.299 * r + 0.587 * g + 0.114 * b) * a + (1.0 - a);
            luma.push(y);
        }
    }
    let mut sorted = luma.clone();
    let p90_idx = (n.saturating_sub(1) * 9) / 10;
    let (_, p90_val, _) = sorted.select_nth_unstable_by(p90_idx, |a, b| a.total_cmp(b));
    let paper_luma = (*p90_val).clamp(0.45, 1.0);
    let inv_paper = 1.0 / paper_luma.max(1e-3);

    let mut ink = vec![0.0f32; n];
    let mut mask = vec![0u8; n];
    let mut total_ink_px = 0usize;
    for i in 0..n {
        let d = ((paper_luma - luma[i]) * inv_paper).clamp(0.0, 1.0);
        ink[i] = d;
        if d >= thresh {
            mask[i] = 1;
            total_ink_px += 1;
        }
    }
    if total_ink_px == 0 {
        return FitXieyiRegionResult {
            roi_bbox,
            stroke_budget: budget,
            preserve_corners: req.preserve_corners,
            strokes: Vec::new(),
            residual_coverage: 0.0,
            paper_luma,
        };
    }

    let edt = chamfer_edt_roi(&mask, rw, rh);
    let mut residual = mask.clone();
    let mut strokes = Vec::with_capacity(budget);
    let layer_id = req.layer_id.as_deref().unwrap_or("main");

    // 2. 迭代提取最多 `budget` 条长笔脊线
    for _attempt in 0..(budget * 3) {
        if strokes.len() >= budget {
            break;
        }
        // 寻找剩余墨区中最厚的脊线种子点
        let mut best_idx = None;
        let mut best_score = 0.0f32;
        for i in 0..n {
            if residual[i] == 0 {
                continue;
            }
            let sc = edt[i] * (0.4 + 0.6 * ink[i]);
            if sc > best_score {
                best_score = sc;
                best_idx = Some(i);
            }
        }
        let Some(seed_idx) = best_idx else {
            break;
        };
        let sx = (seed_idx % rw) as f32;
        let sy = (seed_idx / rw) as f32;
        let seed_r = edt[seed_idx].max(1.0);

        // 估计种子点局部主方向（预计算 8 方向单位向量，零三角函数开销）
        const DIR8: [(f32, f32); 8] = [
            (1.0, 0.0),
            (0.923_879_5, 0.382_683_43),
            (0.707_106_77, 0.707_106_77),
            (0.382_683_43, 0.923_879_5),
            (0.0, 1.0),
            (-0.382_683_43, 0.923_879_5),
            (-0.707_106_77, 0.707_106_77),
            (-0.923_879_5, 0.382_683_43),
        ];
        let mut best_dir = (1.0f32, 0.0f32);
        let mut best_dir_sc = -1.0f32;
        let step_probe = seed_r.clamp(2.0, 8.0);
        for &(dx, dy) in &DIR8 {
            let mut sc = 0.0f32;
            for sign in [-1.0f32, 1.0f32] {
                let px = (sx + dx * sign * step_probe).round() as i32;
                let py = (sy + dy * sign * step_probe).round() as i32;
                if px >= 0 && py >= 0 && px < rw as i32 && py < rh as i32 {
                    let idx = py as usize * rw + px as usize;
                    sc += edt[idx] * (0.3 + 0.7 * ink[idx]);
                }
            }
            if sc > best_dir_sc {
                best_dir_sc = sc;
                best_dir = (dx, dy);
            }
        }

        // 双向沿脊线追踪（保持动量，允许锐利转折）
        let trace_dir = |init_dx: f32, init_dy: f32| -> Vec<(f32, f32)> {
            let mut pts = Vec::new();
            let mut cx = sx;
            let mut cy = sy;
            let mut dx = init_dx;
            let mut dy = init_dy;
            let max_steps = (rw + rh) * 2;
            let stride = (seed_r * 0.45).clamp(1.5, 4.0);
            // 预计算 [-75°, +75°] 11 方向旋转表 (cos, sin, mom_bonus)，彻底消除热循环三角函数
            const FAN11: [(f32, f32, f32); 11] = [
                (0.258_819_04, -0.965_925_8, 0.792_469_3),
                (0.5, -0.866_025_4, 0.86),
                (0.707_106_77, -0.707_106_77, 0.917_989_9),
                (0.866_025_4, -0.5, 0.962_487_1),
                (0.965_925_8, -0.258_819_04, 0.990_459_2),
                (1.0, 0.0, 1.0),
                (0.965_925_8, 0.258_819_04, 0.990_459_2),
                (0.866_025_4, 0.5, 0.962_487_1),
                (0.707_106_77, 0.707_106_77, 0.917_989_9),
                (0.5, 0.866_025_4, 0.86),
                (0.258_819_04, 0.965_925_8, 0.792_469_3),
            ];
            for _ in 0..max_steps {
                let mut best_next: Option<(f32, f32, f32, f32, f32)> = None;
                for &(c, s_rot, mom_bonus) in &FAN11 {
                    let ndx = dx * c - dy * s_rot;
                    let ndy = dx * s_rot + dy * c;
                    let nx = cx + ndx * stride;
                    let ny = cy + ndy * stride;
                    let ix = nx.round() as i32;
                    let iy = ny.round() as i32;
                    if ix < 0 || iy < 0 || ix >= rw as i32 || iy >= rh as i32 {
                        continue;
                    }
                    let idx = iy as usize * rw + ix as usize;
                    if mask[idx] == 0 {
                        continue;
                    }
                    let res_bonus = if residual[idx] != 0 { 1.0 } else { 0.35 };
                    let sc = (edt[idx] * 0.65 + ink[idx] * 2.5) * res_bonus * mom_bonus;
                    if best_next.is_none_or(|b| sc > b.4) {
                        best_next = Some((nx, ny, ndx, ndy, sc));
                    }
                }
                let Some((nx, ny, ndx, ndy, _)) = best_next else {
                    break;
                };
                if ((nx - cx) * (nx - cx) + (ny - cy) * (ny - cy)) < 0.25 {
                    break;
                }
                pts.push((nx, ny));
                cx = nx;
                cy = ny;
                // 保角动量：仅在温和转向时平滑
                let dot = dx * ndx + dy * ndy;
                if req.preserve_corners && dot < 0.78 {
                    dx = ndx;
                    dy = ndy;
                } else {
                    let mx = dx * 0.45 + ndx * 0.55;
                    let my = dy * 0.45 + ndy * 0.55;
                    let ml = (mx * mx + my * my).sqrt().max(1e-4);
                    dx = mx / ml;
                    dy = my / ml;
                }
            }
            pts
        };

        let mut back = trace_dir(-best_dir.0, -best_dir.1);
        back.reverse();
        back.push((sx, sy));
        let fwd = trace_dir(best_dir.0, best_dir.1);
        back.extend(fwd);

        // 抹除已覆盖像素的 residual（防止死循环）
        for &(px, py) in &back {
            let ix = px.round() as i32;
            let iy = py.round() as i32;
            if ix >= 0 && iy >= 0 && ix < rw as i32 && iy < rh as i32 {
                let rad = edt[iy as usize * rw + ix as usize].ceil().clamp(1.0, 24.0) as i32;
                let r2 = rad * rad;
                let x_lo = (ix - rad).max(0);
                let x_hi = (ix + rad).min(rw as i32 - 1);
                let y_lo = (iy - rad).max(0);
                let y_hi = (iy + rad).min(rh as i32 - 1);
                for yy in y_lo..=y_hi {
                    let dy = yy - iy;
                    let row = yy as usize * rw;
                    for xx in x_lo..=x_hi {
                        let dx = xx - ix;
                        if dx * dx + dy * dy <= r2 {
                            residual[row + xx as usize] = 0;
                        }
                    }
                }
            }
        }

        // 计算弧长
        let mut arc_len = 0.0f32;
        for w in back.windows(2) {
            let dx = w[1].0 - w[0].0;
            let dy = w[1].1 - w[0].1;
            arc_len += (dx * dx + dy * dy).sqrt();
        }
        if arc_len < min_len || back.len() < 3 {
            continue;
        }

        // 3. 保角重采样（保持高密度 S 曲线与 >=28° 尖角，不退化为 3 点直线）
        let mut kept: Vec<(f32, f32)> = Vec::with_capacity(back.len().min(28));
        let mut corner_indices = Vec::new();
        kept.push(back[0]);
        let min_step_px = (arc_len / 20.0).clamp(3.0, 14.0);
        let mut last_kept = back[0];
        for i in 1..back.len() - 1 {
            let p_prev = back[i - 1];
            let p_cur = back[i];
            let p_next = back[i + 1];
            let v1x = p_cur.0 - p_prev.0;
            let v1y = p_cur.1 - p_prev.1;
            let v2x = p_next.0 - p_cur.0;
            let v2y = p_next.1 - p_cur.1;
            let l1 = (v1x * v1x + v1y * v1y).sqrt().max(1e-4);
            let l2 = (v2x * v2x + v2y * v2y).sqrt().max(1e-4);
            let cos_turn = ((v1x * v2x + v1y * v2y) / (l1 * l2)).clamp(-1.0, 1.0);
            let is_corner = req.preserve_corners && cos_turn < 0.883; // ~28 deg
            let d_last = ((p_cur.0 - last_kept.0).powi(2) + (p_cur.1 - last_kept.1).powi(2)).sqrt();
            if is_corner || d_last >= min_step_px {
                if is_corner {
                    corner_indices.push(kept.len());
                }
                kept.push(p_cur);
                last_kept = p_cur;
            }
        }
        kept.push(*back.last().unwrap());

        // 4. 逐点法向隔离测宽 + 边缘软硬非对称度 + 侧向墨色梯度估计
        let mut widths = Vec::with_capacity(kept.len());
        let mut ink_vals = Vec::with_capacity(kept.len());
        let mut trans_l_sum = 0.0f32;
        let mut trans_r_sum = 0.0f32;
        let mut grad_l_sum = 0.0f32;
        let mut grad_r_sum = 0.0f32;
        for i in 0..kept.len() {
            let p_prev = kept[i.saturating_sub(1)];
            let p_next = kept[(i + 1).min(kept.len() - 1)];
            let tx = p_next.0 - p_prev.0;
            let ty = p_next.1 - p_prev.1;
            let tl = (tx * tx + ty * ty).sqrt().max(1e-4);
            let nx = -ty / tl;
            let ny = tx / tl;
            let (px, py) = kept[i];
            let ix = (px.round() as usize).min(rw - 1);
            let iy = (py.round() as usize).min(rh - 1);
            let max_half = (edt[iy * rw + ix] * 3.0).clamp(4.0, 64.0);
            let (w_iso, wl, tl_px, tr_px) =
                measure_normal_isolated_width(&ink, rw, rh, px, py, nx, ny, max_half, thresh);
            widths.push(r1(w_iso));
            ink_vals.push(ink[iy * rw + ix]);
            trans_l_sum += tl_px;
            trans_r_sum += tr_px;
            let probe = (wl * 0.65).max(1.5);
            let lx = ((px + nx * probe).round() as i32).clamp(0, rw as i32 - 1) as usize;
            let ly = ((py + ny * probe).round() as i32).clamp(0, rh as i32 - 1) as usize;
            let rx = ((px - nx * probe).round() as i32).clamp(0, rw as i32 - 1) as usize;
            let ry = ((py - ny * probe).round() as i32).clamp(0, rh as i32 - 1) as usize;
            grad_l_sum += ink[ly * rw + lx];
            grad_r_sum += ink[ry * rw + rx];
        }

        let max_w = widths.iter().copied().fold(1.5f32, f32::max);
        let mean_ink = ink_vals.iter().copied().sum::<f32>() / ink_vals.len().max(1) as f32;
        let tail_ink = *ink_vals.last().unwrap_or(&mean_ink);
        let inv_n = 1.0 / kept.len().max(1) as f32;
        let mean_tl = trans_l_sum * inv_n;
        let mean_tr = trans_r_sum * inv_n;
        let side_edge_asym = ((mean_tr - mean_tl) / (mean_tr + mean_tl + 1e-4)).clamp(-1.0, 1.0);
        let tip_side = if grad_l_sum >= grad_r_sum {
            "left"
        } else {
            "right"
        };
        let side_ink_grad =
            ((grad_l_sum - grad_r_sum).abs() / (grad_l_sum + grad_r_sum + 1e-4)).clamp(0.0, 1.0);

        let ink_tone = if mean_ink >= 0.78 {
            "jiao"
        } else if mean_ink >= 0.58 {
            "nong"
        } else if mean_ink >= 0.36 {
            "zhong"
        } else if mean_ink >= 0.20 {
            "dan"
        } else {
            "qing"
        };
        let dry_brush = ((mean_ink - tail_ink).max(0.0) * 1.4).clamp(0.0, 0.75);
        let bristle_split = if max_w >= 28.0 && dry_brush > 0.25 {
            (0.45 + dry_brush * 0.55).clamp(0.0, 0.92)
        } else {
            0.0
        };
        let brush = if max_w >= 44.0 {
            "maobi-yanghao"
        } else {
            "maobi-jianhao"
        };
        let points: Vec<[f32; 3]> = kept
            .iter()
            .zip(widths.iter())
            .map(|(&(px, py), &w)| {
                [
                    r1(x0 as f32 + px),
                    r1(y0 as f32 + py),
                    r2((w / max_w.max(1.0)).clamp(0.14, 1.0)),
                ]
            })
            .collect();
        let params = json!({
            "layer_id": layer_id,
            "brush": brush,
            "size": r1(max_w.clamp(2.0, 160.0)),
            "ink_tone": ink_tone,
            "opacity": r2(mean_ink.clamp(0.25, 0.96)),
            "dry_brush": r2(dry_brush),
            "tip_side": tip_side,
            "side_ink_gradient": r2(side_ink_grad),
            "side_edge_asymmetry": r2(side_edge_asym),
            "bristle_split": r2(bristle_split),
            "split_onset_t": 0.28,
            "split_transition_width": 0.22,
            "split_fan_spread": 0.18,
            "backrun_rim_strength": if mean_ink < 0.52 { 0.45 } else { 0.0 },
            "backrun_rim_width_px": 1.5,
            "paper_bite": if mean_ink < 0.52 { 0.14 } else { 0.26 },
            "points": points,
            "widths": widths,
        });
        strokes.push(FittedXieyiStroke {
            stroke_index: strokes.len(),
            brush: brush.to_string(),
            ink_tone: ink_tone.to_string(),
            size_px: r1(max_w.clamp(2.0, 160.0)),
            length_px: r1(arc_len),
            points,
            widths,
            corner_indices,
            side_ink_gradient: r2(side_ink_grad),
            side_edge_asymmetry: r2(side_edge_asym),
            tip_side: tip_side.to_string(),
            dry_brush: r2(dry_brush),
            bristle_split: r2(bristle_split),
            split_onset_t: 0.28,
            split_transition_width: 0.22,
            split_fan_spread: 0.18,
            backrun_rim_strength: if mean_ink < 0.52 { 0.45 } else { 0.0 },
            params,
        });
    }

    let rem_ink_px = residual.iter().filter(|&&v| v != 0).count();
    let residual_coverage = (rem_ink_px as f32 / total_ink_px.max(1) as f32).clamp(0.0, 1.0);
    FitXieyiRegionResult {
        roi_bbox,
        stroke_budget: budget,
        preserve_corners: req.preserve_corners,
        strokes,
        residual_coverage: r2(residual_coverage),
        paper_luma: r2(paper_luma),
    }
}
