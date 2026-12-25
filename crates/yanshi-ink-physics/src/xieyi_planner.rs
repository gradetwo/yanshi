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

#[allow(clippy::too_many_arguments)]
fn plan_leash_ink_idiom(
    subject: &str,
    bbox: [f32; 4],
    density: f32,
    scale: f32,
    ink_color: &str,
    ink_tone_tier: Option<&str>,
    layer_id: &str,
    seed: u64,
    out: &mut Vec<PlannedXieyiStroke>,
) {
    use crate::spectral_engine::{synthesize_ink_idiom, InkIdiomSpec};

    let [bx, by, bw, bh] = bbox;
    let min_dim = bw.min(bh).max(40.0);
    let spec = match subject {
        "mountain_zigzag_wash" => InkIdiomSpec::MountainZigzagWash {
            ridge_mm: vec![
                [bx + bw * 0.05, by + bh * 0.44],
                [bx + bw * 0.22, by + bh * 0.26],
                [bx + bw * 0.38, by + bh * 0.12],
                [bx + bw * 0.58, by + bh * 0.20],
                [bx + bw * 0.78, by + bh * 0.28],
                [bx + bw * 0.95, by + bh * 0.46],
            ],
            slope_depth_mm: bh * 0.52,
            brush_width_mm: (min_dim * 0.15 * scale).clamp(16.0, 110.0),
            initial_load: 0.74,
            pigment: "sumi".to_string(),
            seed,
        },
        "pima_cun" => InkIdiomSpec::PimaCun {
            ridge_mm: vec![
                [bx + bw * 0.08, by + bh * 0.36],
                [bx + bw * 0.26, by + bh * 0.22],
                [bx + bw * 0.42, by + bh * 0.12],
                [bx + bw * 0.64, by + bh * 0.18],
                [bx + bw * 0.88, by + bh * 0.32],
            ],
            slope_angle_rad: 1.15,
            stroke_length_mm: (bh * 0.46).max(26.0),
            count: ((14.0 * density).round() as usize).clamp(6, 40),
            brush_width_mm: (min_dim * 0.036 * scale).clamp(4.0, 28.0),
            pigment: "sumi".to_string(),
            seed,
        },
        "moss_dots" => {
            let count = ((9.0 * density).round() as usize).clamp(3, 32);
            let mut rng = Rng64::new(seed ^ 0xD075_9001);
            let mut centers = Vec::with_capacity(count);
            for i in 0..count {
                let t = (i as f32 + 0.5) / (count as f32);
                let cx = bx + bw * (0.12 + 0.76 * t) + rng.range(-bw * 0.06, bw * 0.06);
                let cy = by + bh * (0.28 + 0.38 * rng.f32());
                centers.push([cx, cy]);
            }
            InkIdiomSpec::MossDots {
                centers_mm: centers,
                radius_mm: (min_dim * 0.042 * scale).clamp(5.0, 26.0),
                pigment: "sumi".to_string(),
                seed,
            }
        }
        "bamboo_leaf" => InkIdiomSpec::BambooLeaf {
            base_mm: [bx + bw * 0.16, by + bh * 0.42],
            angle_rad: -0.22,
            length_mm: (bw * 0.68).max(36.0),
            max_width_mm: (min_dim * 0.075 * scale).clamp(6.0, 48.0),
            droop: 0.32,
            pigment: "sumi".to_string(),
            seed,
        },
        _ => InkIdiomSpec::PlumBlossom {
            center_mm: [bx + bw * 0.50, by + bh * 0.50],
            radius_mm: (min_dim * 0.26 * scale).clamp(14.0, 120.0),
            rotation_rad: 0.18,
            petal_pigment: "cinnabar".to_string(),
            stamen_pigment: "sumi".to_string(),
            seed,
        },
    };

    let strokes = synthesize_ink_idiom(&spec);
    for (idx, st) in strokes.iter().enumerate() {
        let mut t_ms = 0.0f32;
        let pts: Vec<Value> = st
            .samples
            .iter()
            .map(|s| {
                t_ms += s.dt_s * 1000.0;
                let tilt_mag =
                    ((std::f32::consts::FRAC_PI_2 - s.altitude_rad) / 0.95).clamp(0.0, 1.0);
                json!({
                    "x": r1(s.x_mm),
                    "y": r1(s.y_mm),
                    "pressure": (s.pressure.clamp(0.05, 1.0) * 100.0).round() / 100.0,
                    "time_ms": r1(t_ms),
                    "tilt_x": r2(s.azimuth[0] * tilt_mag),
                    "tilt_y": r2(s.azimuth[1] * tilt_mag),
                })
            })
            .collect();

        let (stage, role, brush, default_tone, color, exit_style, speed_ink) = match subject {
            "mountain_zigzag_wash" => (
                "ran",
                "mountain_wash",
                "maobi-yanghao-wash",
                "dan",
                ink_color,
                "mist_fade",
                0.45,
            ),
            "pima_cun" => (
                "cun",
                "pima_cun",
                "maobi-langhao",
                "zhong",
                ink_color,
                "chu_feng",
                0.78,
            ),
            "moss_dots" => (
                "dian",
                "moss_dot",
                "maobi-jianhao",
                "jiao",
                ink_color,
                "hui_feng",
                0.20,
            ),
            "bamboo_leaf" => (
                "gou",
                "bamboo_leaf",
                "maobi-langhao",
                "nong",
                ink_color,
                "chu_feng",
                0.55,
            ),
            _ => {
                if idx < 5 {
                    (
                        "dian",
                        "plum_petal",
                        "maobi-jianhao",
                        "zhong",
                        "#C83B2B",
                        "hui_feng",
                        0.25,
                    )
                } else {
                    (
                        "gou",
                        "plum_stamen",
                        "maobi-langhao",
                        "jiao",
                        ink_color,
                        "chui_lu",
                        0.30,
                    )
                }
            }
        };

        let tone = ink_tone_tier.unwrap_or(default_tone);
        // 墨阶必须真降浓：leash_cfg 的蓄墨与颜料浓度随档位缩放，
        // 不能只写 ink_tone 字符串（dan 淡墨顶部曾仍是浓黑死块）。
        let (load_mul, pigment_mul) = match tone {
            "dan" | "淡" | "淡墨" => (0.52, 0.30),
            "zhong" | "重" | "重墨" => (0.78, 0.62),
            "jiao" | "焦" | "焦墨" => (1.0, 1.18),
            _ => (1.0, 1.0),
        };
        let mut leash_cfg = st.cfg;
        leash_cfg.initial_load = (leash_cfg.initial_load * load_mul).clamp(0.03, 1.0);
        leash_cfg.pigment_strength = (leash_cfg.pigment_strength * pigment_mul).clamp(0.02, 3.0);
        let mut payload = json!({
            "brush": brush,
            "size": r1(st.cfg.max_width_mm),
            "color": color,
            "ink_tone": tone,
            "exit_style": exit_style,
            "speed_ink": speed_ink,
            "blend_mode": "ink_wet_merge",
            "points": pts,
            "leash_cfg": leash_cfg,
        });
        if subject == "mountain_zigzag_wash" {
            payload["wet_ink"] = json!({ "water": 0.65, "evolve_steps": 6 });
        } else if subject == "plum_blossom" && idx < 5 {
            payload["wet_ink"] = json!({ "water": 0.62, "evolve_steps": 8 });
        }
        push_stroke(out, stage, role, layer_id, payload);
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
        "mountain_zigzag_wash" | "pima_cun" | "moss_dots" | "bamboo_leaf" | "plum_blossom" => {
            plan_leash_ink_idiom(
                &subject,
                bbox,
                density,
                scale,
                ink_color,
                req.ink_tone_tier.as_deref(),
                layer_id,
                req.seed.unwrap_or(1300),
                &mut strokes,
            )
        }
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
            "tree_branches"
            | "bamboo"
            | "rock_fupi"
            | "rock_zhedai"
            | "pine_cluster"
            | "orchid"
            | "shrimp"
            | "foliage"
            | "plumage"
            | "shrimp_shell"
            | "beast_mass"
            | "mountain_zigzag_wash"
            | "pima_cun"
            | "moss_dots"
            | "bamboo_leaf"
            | "plum_blossom" => subject,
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
fn default_tone_tiers_xieyi() -> Vec<String> {
    vec![
        "dan".to_string(),
        "zhong".to_string(),
        "nong".to_string(),
        "jiao".to_string(),
    ]
}

#[derive(Debug, Clone)]
pub struct FitXieyiRegionRequest {
    /// 目标语义解剖区 `[x, y, w, h]`（像素坐标）。
    pub roi_bbox: [u32; 4],
    /// 严格长笔数上限（`1..=128`，默认 `6`，严禁碎补丁）。
    pub stroke_budget: usize,
    /// 是否保留尖角与折角（默认 `true`，禁止全局平滑抹杀尖角）。
    pub preserve_corners: bool,
    /// 反碎块最小笔长（像素，默认 `12.0`）。
    pub min_stroke_length_px: f32,
    /// 墨色分割阈值（`0.05..=0.85`，相对局部纸白亮度，默认 `0.18`）。
    pub ink_threshold: f32,
    /// 目标图层 ID（仅用于输出可直接投喂 `brush_stroke` 的 `params`）。
    pub layer_id: Option<String>,
    /// 多墨阶分层提取序列（默认 `["dan", "zhong", "nong", "jiao"]`，按浅→深顺序出笔）。
    pub tone_tiers: Vec<String>,
    /// 是否启用内部留白/负形窗口保护（默认 `true`，自动保护鼻梁高光、胸口白窗、虾节透明缝等）。
    pub protect_negative_space: bool,
    /// 是否分离细骨通道（`maobi-langhao`）与宽染通道（`maobi-yanghao-wash`/`maobi-jianhao`，默认 `true`）。
    pub separate_thin_bones: bool,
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
            tone_tiers: default_tone_tiers_xieyi(),
            protect_negative_space: true,
            separate_thin_bones: true,
        }
    }
}

/// 单条逆向拟合写意长笔结果（含可直接投喂 `brush_stroke` / `batch_ops` 的参数）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FittedXieyiStroke {
    pub stroke_index: usize,
    pub brush: String,
    pub ink_tone: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub is_chromatic: bool,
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
    #[serde(default)]
    pub negative_space_px: usize,
    #[serde(default)]
    pub chromatic_strokes: usize,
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

/// 沿指定点与法向双向测宽，遇到邻墨波谷/暗度重新抬升、受保护留白负形窗或白边立即截断。
#[allow(clippy::too_many_arguments)]
fn measure_normal_isolated_width(
    ink: &[f32],
    neg_mask: &[u8],
    rw: usize,
    rh: usize,
    px: f32,
    py: f32,
    nx: f32,
    ny: f32,
    max_half: f32,
    thresh: f32,
) -> (f32, f32, f32, f32) {
    let sample_at = |x: f32, y: f32| -> (f32, bool) {
        let ix = x.round() as i32;
        let iy = y.round() as i32;
        if ix < 0 || iy < 0 || ix >= rw as i32 || iy >= rh as i32 {
            (0.0, false)
        } else {
            let idx = iy as usize * rw + ix as usize;
            (ink[idx], !neg_mask.is_empty() && neg_mask[idx] != 0)
        }
    };
    let max_steps = max_half.ceil().clamp(2.0, 96.0) as usize;
    let scan_side = |sign: f32| -> (f32, f32) {
        let (mut prev, _) = sample_at(px, py);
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
            let (v, is_neg) = sample_at(px + nx * sign * d, py + ny * sign * d);
            if is_neg {
                // 严禁跨入受保护内部白窗/留白缝隙
                break;
            }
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

/// 自动检测内部负形留白窗口（被墨包围的内部亮窗 + 夹在浓墨之间的窄亮缝/鼻梁高光/尾风裂隙）。
fn detect_internal_negative_space(
    luma: &[f32],
    ink: &[f32],
    rw: usize,
    rh: usize,
    paper_luma: f32,
    thresh: f32,
) -> (Vec<u8>, Vec<f32>, bool) {
    let n = rw * rh;
    let bright_thresh = paper_luma * 0.78;
    let dark_thresh = thresh.max(0.22);
    let mut bright = vec![0u8; n];
    for i in 0..n {
        if luma[i] >= bright_thresh && ink[i] < thresh {
            bright[i] = 1;
        }
    }
    // 1. 从 ROI 四边向内泛洪标记外部纸白，未被外部泛洪触达的亮像素即内部封闭留白窗
    let mut exterior = vec![0u8; n];
    let mut queue = std::collections::VecDeque::new();
    for x in 0..rw {
        for &y in &[0usize, rh - 1] {
            let idx = y * rw + x;
            if bright[idx] != 0 && exterior[idx] == 0 {
                exterior[idx] = 1;
                queue.push_back(idx);
            }
        }
    }
    for y in 0..rh {
        for &x in &[0usize, rw - 1] {
            let idx = y * rw + x;
            if bright[idx] != 0 && exterior[idx] == 0 {
                exterior[idx] = 1;
                queue.push_back(idx);
            }
        }
    }
    while let Some(cur) = queue.pop_front() {
        let cx = cur % rw;
        let cy = cur / rw;
        if cx > 0 {
            let nb = cur - 1;
            if bright[nb] != 0 && exterior[nb] == 0 {
                exterior[nb] = 1;
                queue.push_back(nb);
            }
        }
        if cx + 1 < rw {
            let nb = cur + 1;
            if bright[nb] != 0 && exterior[nb] == 0 {
                exterior[nb] = 1;
                queue.push_back(nb);
            }
        }
        if cy > 0 {
            let nb = cur - rw;
            if bright[nb] != 0 && exterior[nb] == 0 {
                exterior[nb] = 1;
                queue.push_back(nb);
            }
        }
        if cy + 1 < rh {
            let nb = cur + rw;
            if bright[nb] != 0 && exterior[nb] == 0 {
                exterior[nb] = 1;
                queue.push_back(nb);
            }
        }
    }

    // 2. 合并内部封闭亮窗 + 被双侧深墨夹持的开放亮缝（如马鼻梁白条、马尾风缝、虾节透明缝）
    let mut neg_mask = vec![0u8; n];
    let mut neg_cnt = 0usize;
    let probe_max = 14i32;
    const AXES: [(i32, i32); 4] = [(1, 0), (0, 1), (1, 1), (1, -1)];
    for y in 0..rh {
        let row = y * rw;
        for x in 0..rw {
            let idx = row + x;
            if bright[idx] == 0 {
                continue;
            }
            if exterior[idx] == 0 {
                neg_mask[idx] = 1;
                neg_cnt += 1;
                continue;
            }
            // 检查是否被两侧暗墨夹持形成负形亮沟
            let mut pinched = false;
            for &(ax, ay) in &AXES {
                let mut hit_pos = false;
                let mut hit_neg = false;
                for d in 1..=probe_max {
                    let px = x as i32 + ax * d;
                    let py = y as i32 + ay * d;
                    if px >= 0
                        && py >= 0
                        && px < rw as i32
                        && py < rh as i32
                        && ink[py as usize * rw + px as usize] >= dark_thresh
                    {
                        hit_pos = true;
                        break;
                    }
                }
                if !hit_pos {
                    continue;
                }
                for d in 1..=probe_max {
                    let px = x as i32 - ax * d;
                    let py = y as i32 - ay * d;
                    if px >= 0
                        && py >= 0
                        && px < rw as i32
                        && py < rh as i32
                        && ink[py as usize * rw + px as usize] >= dark_thresh
                    {
                        hit_neg = true;
                        break;
                    }
                }
                if hit_neg {
                    pinched = true;
                    break;
                }
            }
            if pinched {
                neg_mask[idx] = 1;
                neg_cnt += 1;
            }
        }
    }
    // 过滤枯笔/飞白产生的 1~2px 微小纸纹露白噪点（仅保留面积 >= 12px 的语义留白窗/亮缝）
    if neg_cnt > 0 {
        let mut vis = vec![0u8; n];
        let mut q = std::collections::VecDeque::new();
        let mut comp = Vec::new();
        let mut kept_neg = 0usize;
        for start in 0..n {
            if neg_mask[start] == 0 || vis[start] != 0 {
                continue;
            }
            comp.clear();
            vis[start] = 1;
            q.push_back(start);
            while let Some(cur) = q.pop_front() {
                comp.push(cur);
                let cx = cur % rw;
                let cy = cur / rw;
                let nbs = [
                    (cx > 0).then(|| cur - 1),
                    (cx + 1 < rw).then(|| cur + 1),
                    (cy > 0).then(|| cur - rw),
                    (cy + 1 < rh).then(|| cur + rw),
                ];
                for nb in nbs.into_iter().flatten() {
                    if neg_mask[nb] != 0 && vis[nb] == 0 {
                        vis[nb] = 1;
                        q.push_back(nb);
                    }
                }
            }
            if comp.len() < 12 {
                for &c in &comp {
                    neg_mask[c] = 0;
                }
            } else {
                kept_neg += comp.len();
            }
        }
        neg_cnt = kept_neg;
    }
    if neg_cnt == 0 {
        return (neg_mask, vec![999.0f32; n], false);
    }
    // 计算每个非留白像素到最近受保护留白窗的距离（复用 chamfer_edt_roi）
    let mut non_neg = vec![1u8; n];
    for i in 0..n {
        if neg_mask[i] != 0 {
            non_neg[i] = 0;
        }
    }
    let neg_dist = chamfer_edt_roi(&non_neg, rw, rh);
    (neg_mask, neg_dist, true)
}

#[derive(Clone, Copy)]
struct ToneTierSpec {
    name: &'static str,
    ink_lo: f32,
    ink_hi: f32,
    default_opacity: f32,
    hex_color: &'static str,
    is_wash: bool,
    ink_floor_luma: f32,
    width_shrink: f32,
}

fn default_floor_luma_for_tone(ink_tone: &str) -> f32 {
    match ink_tone {
        "jiao" => 0.0,
        "nong" => 0.03,
        "zhong" => 0.12,
        "dan" => 0.24,
        "qing" => 0.42,
        _ => 0.04,
    }
}

fn sim_max_density_for_tone(ink_tone: &str) -> f32 {
    match ink_tone {
        "jiao" => 1.0,
        "nong" => 0.86,
        "zhong" => 0.66,
        "dan" => 0.46,
        "qing" => 0.28,
        _ => 0.86,
    }
}

/// 估计原画 ROI 内实际最浓墨的纸白归一化亮度底限：
/// 仅在入墨遮罩内取亮度相对纸白比值（纸白=1.0），取 1% 分位以滤除孤立扫描噪点，
/// 避免淡墨/旧纸/高调设色作品被固定 0.0 的焦墨底限强行压成死黑。
fn estimate_observed_min_luma(luma: &[f32], mask: &[u8], inv_paper: f32) -> f32 {
    let mut samples: Vec<f32> = (0..luma.len())
        .filter(|&i| mask.get(i).copied().unwrap_or(0) != 0)
        .map(|i| (luma[i] * inv_paper).clamp(0.0, 1.0))
        .collect();
    if samples.is_empty() {
        return 0.0;
    }
    let idx = (((samples.len() - 1) as f32) * 0.01).round() as usize;
    let (_, v, _) = samples.select_nth_unstable_by(idx, |a, b| a.total_cmp(b));
    *v
}

/// 将固定墨阶底限（0=纯黑..1=纸白）线性映射到原画真实亮度域：
/// 焦墨 0.0 对齐原画真实最低亮度，纸白 1.0 保持不变，中间各墨阶按相对位置等比压缩，
/// 从而保证任何墨阶都不会渲染得比原画实际最浓墨更黑。
fn map_floor_luma_to_painting(base_floor: f32, observed_min_luma: f32) -> f32 {
    let min_luma = observed_min_luma.clamp(0.0, 0.95);
    let base = base_floor.clamp(0.0, 1.0);
    (min_luma + (1.0 - min_luma) * base).clamp(0.0, 1.0)
}

fn resolve_tone_tier_spec(tier: &str, base_thresh: f32) -> Option<ToneTierSpec> {
    match tier.trim().to_ascii_lowercase().as_str() {
        "qing" | "清" | "清墨" => Some(ToneTierSpec {
            name: "qing",
            ink_lo: base_thresh,
            ink_hi: 0.26,
            default_opacity: 0.24,
            hex_color: "#8E8B86",
            is_wash: true,
            ink_floor_luma: 0.42,
            width_shrink: 0.86,
        }),
        "dan" | "淡" | "淡墨" => Some(ToneTierSpec {
            name: "dan",
            ink_lo: base_thresh,
            ink_hi: 0.44,
            default_opacity: 0.30,
            hex_color: "#6A6762",
            is_wash: true,
            ink_floor_luma: 0.24,
            width_shrink: 0.86,
        }),
        "zhong" | "中" | "中墨" => Some(ToneTierSpec {
            name: "zhong",
            ink_lo: 0.36_f32.max(base_thresh),
            ink_hi: 0.64,
            default_opacity: 0.50,
            hex_color: "#3F3D39",
            is_wash: true,
            ink_floor_luma: 0.12,
            width_shrink: 0.84,
        }),
        "nong" | "浓" | "浓墨" => Some(ToneTierSpec {
            name: "nong",
            ink_lo: 0.56_f32.max(base_thresh),
            ink_hi: 0.84,
            default_opacity: 0.80,
            hex_color: "#1F1D1B",
            is_wash: false,
            ink_floor_luma: 0.03,
            width_shrink: 0.78,
        }),
        "jiao" | "焦" | "焦墨" => Some(ToneTierSpec {
            name: "jiao",
            ink_lo: 0.76_f32.max(base_thresh),
            ink_hi: 1.01,
            default_opacity: 0.96,
            hex_color: "#100F0E",
            is_wash: false,
            ink_floor_luma: 0.0,
            width_shrink: 0.72,
        }),
        _ => None,
    }
}

/// 轻量级光学代理画布 L1 门控：
/// 在 ROI 局部包围盒内将候选笔画的胶囊覆盖光栅化到 `sim_ink`（含湿笔外扩羽化与墨阶下限 `ink_floor_luma`），
/// 仅当该笔能真实降低像素 L1 误差（`delta_l1 < -1e-3`）时才提交到 `sim_ink` 并返回 `true`，
/// 防止高预算下外扩发胖或反复叠加压糊导致 L1 反向恶化。
#[allow(clippy::too_many_arguments)]
fn eval_and_commit_xieyi_surrogate_l1(
    kept: &[(f32, f32)],
    widths: &[f32],
    rw: usize,
    rh: usize,
    target_ink: &[f32],
    sim_ink: &mut [f32],
    eff_opacity: f32,
    ink_floor_luma: f32,
    is_wash: bool,
    eff_wet_ink: bool,
) -> bool {
    if kept.len() < 2 || kept.len() != widths.len() || rw == 0 || rh == 0 {
        return false;
    }
    let feather = if eff_wet_ink { 1.5f32 } else { 0.6f32 };
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (&(px, py), &w) in kept.iter().zip(widths.iter()) {
        let pad = (w * 0.5).max(0.75) + feather + 1.0;
        min_x = min_x.min(px - pad);
        min_y = min_y.min(py - pad);
        max_x = max_x.max(px + pad);
        max_y = max_y.max(py + pad);
    }
    let bx0 = (min_x.floor() as i32).clamp(0, rw as i32 - 1) as usize;
    let by0 = (min_y.floor() as i32).clamp(0, rh as i32 - 1) as usize;
    let bx1 = (max_x.ceil() as i32).clamp(0, rw as i32 - 1) as usize;
    let by1 = (max_y.ceil() as i32).clamp(0, rh as i32 - 1) as usize;
    if bx1 < bx0 || by1 < by0 {
        return false;
    }
    let bw = bx1 - bx0 + 1;
    let bh = by1 - by0 + 1;
    let mut cov_buf = vec![0.0f32; bw * bh];

    for i in 0..(kept.len() - 1) {
        let (ax, ay) = kept[i];
        let (bx, by) = kept[i + 1];
        let ra = (widths[i] * 0.5).max(0.75);
        let rb = (widths[i + 1] * 0.5).max(0.75);
        let pad = ra.max(rb) + feather + 1.0;
        let sx0 = ((ax.min(bx) - pad).floor() as i32).clamp(bx0 as i32, bx1 as i32) as usize;
        let sy0 = ((ay.min(by) - pad).floor() as i32).clamp(by0 as i32, by1 as i32) as usize;
        let sx1 = ((ax.max(bx) + pad).ceil() as i32).clamp(bx0 as i32, bx1 as i32) as usize;
        let sy1 = ((ay.max(by) + pad).ceil() as i32).clamp(by0 as i32, by1 as i32) as usize;
        let abx = bx - ax;
        let aby = by - ay;
        let ab_len2 = abx * abx + aby * aby;
        for py in sy0..=sy1 {
            let fy = py as f32;
            let lrow = (py - by0) * bw;
            for px in sx0..=sx1 {
                let fx = px as f32;
                let t = if ab_len2 > 1e-6 {
                    (((fx - ax) * abx + (fy - ay) * aby) / ab_len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cx = ax + abx * t;
                let cy = ay + aby * t;
                let rad = ra + (rb - ra) * t;
                let dist = ((fx - cx) * (fx - cx) + (fy - cy) * (fy - cy)).sqrt();
                if dist <= rad + feather {
                    let c = if dist <= rad {
                        1.0
                    } else {
                        (1.0 - (dist - rad) / feather).clamp(0.0, 1.0)
                    };
                    let lidx = lrow + (px - bx0);
                    if c > cov_buf[lidx] {
                        cov_buf[lidx] = c;
                    }
                }
            }
        }
    }

    let alpha = (eff_opacity * if is_wash { 0.72 } else { 0.90 }).clamp(0.08, 0.98);
    let max_density = (1.0 - ink_floor_luma).clamp(0.18, 1.0);
    let mut delta_l1 = 0.0f32;
    for ly in 0..bh {
        let grow = (by0 + ly) * rw;
        let lrow = ly * bw;
        for lx in 0..bw {
            let c = cov_buf[lrow + lx];
            if c <= 1e-3 {
                continue;
            }
            let gidx = grow + (bx0 + lx);
            let prev = sim_ink[gidx];
            let next = (prev + (1.0 - prev) * c * alpha).min(max_density.max(prev));
            let tgt = target_ink[gidx];
            delta_l1 += (next - tgt).abs() - (prev - tgt).abs();
        }
    }

    if delta_l1 >= -1e-3 {
        return false;
    }

    for ly in 0..bh {
        let grow = (by0 + ly) * rw;
        let lrow = ly * bw;
        for lx in 0..bw {
            let c = cov_buf[lrow + lx];
            if c <= 1e-3 {
                continue;
            }
            let gidx = grow + (bx0 + lx);
            let prev = sim_ink[gidx];
            sim_ink[gidx] = (prev + (1.0 - prev) * c * alpha).min(max_density.max(prev));
        }
    }
    true
}

/// 写意局部逆向拟合（`fit_xieyi_region_strokes`）：
/// 从任意参考图像 ROI 中提取 `<= stroke_budget` 条带内部留白保护、多墨阶分层、
/// 细骨/宽染分通道、尖角保留与法向隔离变宽的写意长笔序列。
pub fn fit_xieyi_region_strokes(
    reference_rgba: &[u8],
    width: u32,
    height: u32,
    req: &FitXieyiRegionRequest,
) -> FitXieyiRegionResult {
    let budget = req.stroke_budget.clamp(1, 128);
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
            negative_space_px: 0,
            chromatic_strokes: 0,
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

    // 1. 采样亮度与 RGB，并估计局部纸白（90 分位亮度与纸底 RGB）
    let mut luma = Vec::with_capacity(n);
    let mut roi_rgb = Vec::with_capacity(n);
    for ry in 0..rh {
        let row = (y0 + ry) * iw;
        for rx in 0..rw {
            let p = (row + x0 + rx) * 4;
            let r = reference_rgba[p] as f32 * (1.0 / 255.0);
            let g = reference_rgba[p + 1] as f32 * (1.0 / 255.0);
            let b = reference_rgba[p + 2] as f32 * (1.0 / 255.0);
            let a = reference_rgba[p + 3] as f32 * (1.0 / 255.0);
            let cr = r * a + (1.0 - a);
            let cg = g * a + (1.0 - a);
            let cb = b * a + (1.0 - a);
            let y = 0.299 * cr + 0.587 * cg + 0.114 * cb;
            luma.push(y);
            roi_rgb.push([cr, cg, cb]);
        }
    }
    let mut sorted = luma.clone();
    let p90_idx = (n.saturating_sub(1) * 9) / 10;
    let (_, p90_val, _) = sorted.select_nth_unstable_by(p90_idx, |a, b| a.total_cmp(b));
    let paper_luma = (*p90_val).clamp(0.45, 1.0);
    let inv_paper = 1.0 / paper_luma.max(1e-3);

    // 估计纸底参考 RGB（取亮于 0.96*paper_luma 的像素均值）
    let mut pr_sum = 0.0f32;
    let mut pg_sum = 0.0f32;
    let mut pb_sum = 0.0f32;
    let mut p_cnt = 0usize;
    let p_thr = paper_luma * 0.96;
    for i in 0..n {
        if luma[i] >= p_thr {
            pr_sum += roi_rgb[i][0];
            pg_sum += roi_rgb[i][1];
            pb_sum += roi_rgb[i][2];
            p_cnt += 1;
        }
    }
    let (paper_r, paper_g, paper_b) = if p_cnt > 0 {
        let inv = 1.0 / p_cnt as f32;
        (pr_sum * inv, pg_sum * inv, pb_sum * inv)
    } else {
        (paper_luma, paper_luma, paper_luma)
    };

    let mut ink = vec![0.0f32; n];
    let mut mask = vec![0u8; n];
    let mut total_ink_px = 0usize;
    for i in 0..n {
        let luma_drop = ((paper_luma - luma[i]) * inv_paper).clamp(0.0, 1.0);
        // 正交色度偏离：纯水墨灰度图上 dr==dg==db => chroma_dev==0，零偏移；设色图上可稳定捕捉朱砂/藤黄/花青等高明度色块
        let dr = roi_rgb[i][0] - paper_r;
        let dg = roi_rgb[i][1] - paper_g;
        let db = roi_rgb[i][2] - paper_b;
        let dm = (dr + dg + db) * (1.0 / 3.0);
        let chroma_dev = (((dr - dm).powi(2) + (dg - dm).powi(2) + (db - dm).powi(2)).sqrt()
            * 1.15)
            .clamp(0.0, 1.0);
        let d = luma_drop.max(chroma_dev).clamp(0.0, 1.0);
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
            negative_space_px: 0,
            chromatic_strokes: 0,
        };
    }

    let observed_min_luma = estimate_observed_min_luma(&luma, &mask, inv_paper);

    // 1b. 内部负形/留白窗口保护（马鼻梁白条、胸口双白窗、尾风留白、虾节透明缝）
    let (neg_mask, neg_dist, has_neg_space) = if req.protect_negative_space {
        detect_internal_negative_space(&luma, &ink, rw, rh, paper_luma, thresh)
    } else {
        (Vec::new(), Vec::new(), false)
    };

    let edt_all = chamfer_edt_roi(&mask, rw, rh);
    let mut global_residual = mask.clone();
    let mut sim_ink = vec![0.0f32; n];
    let layer_id = req.layer_id.as_deref().unwrap_or("main");

    // 通用单通道脊线提取闭包：支持指定 trace_mask、seed_mask、预算、最小笔长、墨阶覆盖、细骨/极淡飞白通道与代理 L1 门控
    #[allow(clippy::too_many_arguments)]
    let extract_channel = |trace_mask: &[u8],
                           seed_mask: &[u8],
                           channel_edt: &[f32],
                           channel_budget: usize,
                           channel_min_len: f32,
                           tier_override: Option<ToneTierSpec>,
                           is_thin_bone_channel: bool,
                           is_whisper_channel: bool,
                           global_residual: &mut [u8],
                           sim_ink: &mut [f32],
                           out_strokes: &mut Vec<FittedXieyiStroke>| {
        if channel_budget == 0 {
            return;
        }
        let mut residual = seed_mask.to_vec();
        let mut added = 0usize;
        let mut consecutive_rejects = 0usize;
        // 种子评分只依赖静态 ink/EDT，提前按“分数降序、索引升序”排好一次，
        // 后续每笔仅推进游标跳过已被 residual 抹除的像素，避免每笔 O(n) 全图重扫。
        let mut seed_candidates: Vec<(f32, u32)> = Vec::new();
        for i in 0..n {
            if residual[i] == 0 {
                continue;
            }
            let sc = if is_thin_bone_channel {
                (0.5 + ink[i]) * (4.0 - channel_edt[i].min(3.8)).max(0.5)
            } else {
                channel_edt[i] * (0.4 + 0.6 * ink[i])
            };
            if sc > 0.0 {
                seed_candidates.push((sc, i as u32));
            }
        }
        seed_candidates.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut seed_cursor = 0usize;

        for _attempt in 0..(channel_budget * 3) {
            if added >= channel_budget {
                break;
            }
            let mut best_idx = None;
            while seed_cursor < seed_candidates.len() {
                let idx = seed_candidates[seed_cursor].1 as usize;
                if residual[idx] != 0 {
                    best_idx = Some(idx);
                    break;
                }
                seed_cursor += 1;
            }
            let Some(seed_idx) = best_idx else {
                break;
            };
            let sx = (seed_idx % rw) as f32;
            let sy = (seed_idx / rw) as f32;
            let seed_r = channel_edt[seed_idx].max(1.0);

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
            let step_probe = if is_thin_bone_channel {
                2.0
            } else {
                seed_r.clamp(2.0, 8.0)
            };
            for &(dx, dy) in &DIR8 {
                let mut sc = 0.0f32;
                for sign in [-1.0f32, 1.0f32] {
                    let px = (sx + dx * sign * step_probe).round() as i32;
                    let py = (sy + dy * sign * step_probe).round() as i32;
                    if px >= 0 && py >= 0 && px < rw as i32 && py < rh as i32 {
                        let idx = py as usize * rw + px as usize;
                        if trace_mask[idx] != 0 {
                            sc += channel_edt[idx] * (0.3 + 0.7 * ink[idx]);
                        }
                    }
                }
                if sc > best_dir_sc {
                    best_dir_sc = sc;
                    best_dir = (dx, dy);
                }
            }

            let trace_dir = |init_dx: f32, init_dy: f32| -> Vec<(f32, f32)> {
                let mut pts = Vec::new();
                let mut cx = sx;
                let mut cy = sy;
                let mut dx = init_dx;
                let mut dy = init_dy;
                let max_steps = (rw + rh) * 2;
                let stride = if is_thin_bone_channel {
                    1.5
                } else {
                    (seed_r * 0.45).clamp(1.5, 4.0)
                };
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
                        if trace_mask[idx] == 0 {
                            continue;
                        }
                        // 负形保护：禁止跨过受保护留白窗（检查终点与中点）
                        if has_neg_space {
                            if neg_mask[idx] != 0 {
                                continue;
                            }
                            let mx = ((cx + nx) * 0.5).round() as i32;
                            let my = ((cy + ny) * 0.5).round() as i32;
                            if mx >= 0
                                && my >= 0
                                && mx < rw as i32
                                && my < rh as i32
                                && neg_mask[my as usize * rw + mx as usize] != 0
                            {
                                continue;
                            }
                        }
                        let res_bonus = if residual[idx] != 0 { 1.0 } else { 0.35 };
                        let sc = (channel_edt[idx] * 0.65 + ink[idx] * 2.5) * res_bonus * mom_bonus;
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

            let width_shrink = if is_thin_bone_channel {
                0.92
            } else {
                tier_override.map_or(0.84, |t| t.width_shrink)
            };

            // 先仅抹除当前通道的局部 residual（避免重复采同一种子）；global_residual 在通过 L1 门控后再扣减
            for &(px, py) in &back {
                let ix = px.round() as i32;
                let iy = py.round() as i32;
                if ix >= 0 && iy >= 0 && ix < rw as i32 && iy < rh as i32 {
                    let idx0 = iy as usize * rw + ix as usize;
                    let mut rad_f = (channel_edt[idx0] * width_shrink.max(0.82))
                        .ceil()
                        .clamp(1.0, 24.0);
                    if has_neg_space {
                        rad_f = rad_f.min((neg_dist[idx0] - 0.5).max(1.0));
                    }
                    let rad = rad_f as i32;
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

            let mut arc_len = 0.0f32;
            for w in back.windows(2) {
                let dx = w[1].0 - w[0].0;
                let dy = w[1].1 - w[0].1;
                arc_len += (dx * dx + dy * dy).sqrt();
            }
            if arc_len < channel_min_len || back.len() < 3 {
                continue;
            }

            // 保角重采样
            let mut kept: Vec<(f32, f32)> = Vec::with_capacity(back.len().min(28));
            let mut corner_indices = Vec::new();
            kept.push(back[0]);
            let min_step_px = if is_thin_bone_channel {
                (arc_len / 24.0).clamp(2.0, 10.0)
            } else {
                (arc_len / 20.0).clamp(3.0, 14.0)
            };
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
                let is_corner = req.preserve_corners && cos_turn < 0.883;
                let d_last =
                    ((p_cur.0 - last_kept.0).powi(2) + (p_cur.1 - last_kept.1).powi(2)).sqrt();
                if is_corner || d_last >= min_step_px {
                    if is_corner {
                        corner_indices.push(kept.len());
                    }
                    kept.push(p_cur);
                    last_kept = p_cur;
                }
            }
            kept.push(*back.last().unwrap());

            // 逐点法向隔离测宽 + 负形留白窗安全半径钳制
            let mut widths = Vec::with_capacity(kept.len());
            let mut ink_vals = Vec::with_capacity(kept.len());
            let mut trans_l_sum = 0.0f32;
            let mut trans_r_sum = 0.0f32;
            let mut grad_l_sum = 0.0f32;
            let mut grad_r_sum = 0.0f32;
            let mut inner_skip_hits = 0usize;
            let mut inner_skip_total = 0usize;
            let mut stroke_rs: Vec<f32> = Vec::with_capacity(kept.len());
            let mut stroke_gs: Vec<f32> = Vec::with_capacity(kept.len());
            let mut stroke_bs: Vec<f32> = Vec::with_capacity(kept.len());
            let local_thresh = if is_whisper_channel {
                tier_override.map_or(0.075, |t| t.ink_lo)
            } else {
                tier_override.map_or(thresh, |t| t.ink_lo.max(thresh))
            };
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
                let pidx = iy * rw + ix;
                let max_half = if is_thin_bone_channel {
                    (channel_edt[pidx] * 2.0).clamp(2.0, 9.0)
                } else {
                    (channel_edt[pidx] * 1.65).clamp(3.0, 48.0)
                };
                let (mut w_iso, wl, tl_px, tr_px) = measure_normal_isolated_width(
                    &ink,
                    &neg_mask,
                    rw,
                    rh,
                    px,
                    py,
                    nx,
                    ny,
                    max_half,
                    local_thresh,
                );
                // 反外扩钳制：宽笔块面严格受限于当前中心到剪影边界的 2*EDT*shrink，消除外缘连续蓝边发胖；
                // 极细飞白劈毫筋（channel_edt <= 3.0 且 w_iso <= 8.5）保留自然跨缝笔宽以免压灭 bristle_split
                if channel_edt[pidx] > 3.0 || w_iso > 8.5 {
                    let edt_diam_cap = (channel_edt[pidx] * 2.0 * width_shrink).max(4.0);
                    w_iso = w_iso.min(edt_diam_cap);
                }
                if has_neg_space {
                    let safe_w = ((neg_dist[pidx] - 0.75).max(0.75) * 2.0).max(1.5);
                    w_iso = w_iso.min(safe_w);
                }
                if is_thin_bone_channel {
                    w_iso = w_iso.min(8.5);
                }
                widths.push(r1(w_iso));
                ink_vals.push(ink[pidx]);
                trans_l_sum += tl_px;
                trans_r_sum += tr_px;
                let probe = (wl * 0.65).max(1.5);
                let lx = ((px + nx * probe).round() as i32).clamp(0, rw as i32 - 1) as usize;
                let ly = ((py + ny * probe).round() as i32).clamp(0, rh as i32 - 1) as usize;
                let rx = ((px - nx * probe).round() as i32).clamp(0, rw as i32 - 1) as usize;
                let ry = ((py - ny * probe).round() as i32).clamp(0, rh as i32 - 1) as usize;
                grad_l_sum += ink[ly * rw + lx];
                grad_r_sum += ink[ry * rw + rx];
                if ink[pidx] >= local_thresh * 0.75 {
                    stroke_rs.push(roi_rgb[pidx][0]);
                    stroke_gs.push(roi_rgb[pidx][1]);
                    stroke_bs.push(roi_rgb[pidx][2]);
                }
                // 采样笔画内部横截面露白比例（同时捕捉微纸纹漏白与 1~3px 纵向飞白劈毫缝，不把笔画外纸白计入）
                if w_iso >= 2.0 {
                    let half_span = (w_iso * 0.85).clamp(7.0, 15.0).round() as i32;
                    let mut first_ink: Option<i32> = None;
                    let mut last_ink: Option<i32> = None;
                    let mut prof = [0u8; 31];
                    let mut prof_len = 0usize;
                    for d in -half_span..=half_span {
                        let sx =
                            ((px + nx * d as f32).round() as i32).clamp(0, rw as i32 - 1) as usize;
                        let sy =
                            ((py + ny * d as f32).round() as i32).clamp(0, rh as i32 - 1) as usize;
                        let is_ink = ink[sy * rw + sx] >= thresh * 0.85;
                        if prof_len < prof.len() {
                            prof[prof_len] = u8::from(is_ink);
                            if is_ink {
                                if first_ink.is_none() {
                                    first_ink = Some(prof_len as i32);
                                }
                                last_ink = Some(prof_len as i32);
                            }
                            prof_len += 1;
                        }
                    }
                    if let (Some(lo), Some(hi)) = (first_ink, last_ink) {
                        if hi > lo + 1 {
                            for &v in &prof[(lo as usize)..=(hi as usize)] {
                                inner_skip_total += 1;
                                if v == 0 {
                                    inner_skip_hits += 1;
                                }
                            }
                        }
                    }
                }
            }

            let max_w = widths.iter().copied().fold(1.5f32, f32::max);
            let mean_ink = ink_vals.iter().copied().sum::<f32>() / ink_vals.len().max(1) as f32;
            let tail_ink = *ink_vals.last().unwrap_or(&mean_ink);
            let inv_n = 1.0 / kept.len().max(1) as f32;
            let mean_tl = trans_l_sum * inv_n;
            let mean_tr = trans_r_sum * inv_n;
            let side_edge_asym =
                ((mean_tr - mean_tl) / (mean_tr + mean_tl + 1e-4)).clamp(-1.0, 1.0);
            let tip_side = if grad_l_sum >= grad_r_sum {
                "left"
            } else {
                "right"
            };
            let side_ink_grad = ((grad_l_sum - grad_r_sum).abs()
                / (grad_l_sum + grad_r_sum + 1e-4))
                .clamp(0.0, 1.0);

            let (ink_tone, eff_opacity, hex_color, is_wash_tier, ink_floor_luma) = if let Some(ts) =
                tier_override
            {
                let op = if is_whisper_channel {
                    (ts.default_opacity * 0.65 + mean_ink.min(ts.ink_hi) * 0.60).clamp(0.16, 0.32)
                } else if ts.is_wash {
                    let op_hi = if ts.name == "dan" {
                        0.38
                    } else if ts.name == "zhong" {
                        0.58
                    } else {
                        0.32
                    };
                    (ts.default_opacity * 0.72 + mean_ink.min(ts.ink_hi) * 0.28).clamp(0.18, op_hi)
                } else {
                    (ts.default_opacity * 0.58 + mean_ink * 0.42).clamp(0.68, 0.98)
                };
                (
                    ts.name,
                    op,
                    ts.hex_color,
                    ts.is_wash,
                    map_floor_luma_to_painting(ts.ink_floor_luma, observed_min_luma),
                )
            } else if mean_ink >= 0.78 {
                (
                    "jiao",
                    mean_ink.clamp(0.84, 0.98),
                    "#100F0E",
                    false,
                    map_floor_luma_to_painting(
                        default_floor_luma_for_tone("jiao"),
                        observed_min_luma,
                    ),
                )
            } else if mean_ink >= 0.58 {
                (
                    "nong",
                    mean_ink.clamp(0.68, 0.92),
                    "#1F1D1B",
                    false,
                    map_floor_luma_to_painting(
                        default_floor_luma_for_tone("nong"),
                        observed_min_luma,
                    ),
                )
            } else if mean_ink >= 0.36 {
                (
                    "zhong",
                    mean_ink.clamp(0.40, 0.60),
                    "#3F3D39",
                    true,
                    map_floor_luma_to_painting(
                        default_floor_luma_for_tone("zhong"),
                        observed_min_luma,
                    ),
                )
            } else if mean_ink >= 0.20 {
                (
                    "dan",
                    mean_ink.clamp(0.24, 0.40),
                    "#6A6762",
                    true,
                    map_floor_luma_to_painting(
                        default_floor_luma_for_tone("dan"),
                        observed_min_luma,
                    ),
                )
            } else {
                (
                    "qing",
                    mean_ink.clamp(0.16, 0.30),
                    "#8E8B86",
                    true,
                    map_floor_luma_to_painting(
                        default_floor_luma_for_tone("qing"),
                        observed_min_luma,
                    ),
                )
            };

            // 局部真实色彩判定：若笔画中位色相明显偏离无彩灰，则保留真实设色 #RRGGBB
            let (final_hex_color, is_chromatic) = if !stroke_rs.is_empty() {
                stroke_rs.sort_by(|a, b| a.total_cmp(b));
                stroke_gs.sort_by(|a, b| a.total_cmp(b));
                stroke_bs.sort_by(|a, b| a.total_cmp(b));
                let mid = stroke_rs.len() / 2;
                let mr = (stroke_rs[mid] * 255.0).round().clamp(0.0, 255.0) as u8;
                let mg = (stroke_gs[mid] * 255.0).round().clamp(0.0, 255.0) as u8;
                let mb = (stroke_bs[mid] * 255.0).round().clamp(0.0, 255.0) as u8;
                let cmax = mr.max(mg).max(mb);
                let cmin = mr.min(mg).min(mb);
                let chroma = cmax - cmin;
                let sat = if cmax > 0 {
                    chroma as f32 / cmax as f32
                } else {
                    0.0
                };
                if chroma >= 20 && sat >= 0.14 {
                    (format!("#{mr:02X}{mg:02X}{mb:02X}"), true)
                } else {
                    (hex_color.to_string(), false)
                }
            } else {
                (hex_color.to_string(), false)
            };

            let fade_dry = (mean_ink - tail_ink).max(0.0) * 1.4;
            let skip_ratio = if inner_skip_total > 0 {
                inner_skip_hits as f32 / inner_skip_total as f32
            } else {
                0.0
            };
            let skip_dry = (skip_ratio - 0.05).max(0.0) * 2.9;
            let mut dry_brush = fade_dry.max(skip_dry).clamp(0.0, 0.85);
            if is_whisper_channel {
                dry_brush = dry_brush.max(0.44);
            }
            let bristle_split = if max_w >= 4.0 && dry_brush > 0.22 {
                (0.42 + dry_brush * 0.58).clamp(0.0, 0.92)
            } else {
                0.0
            };
            let split_channel_depth = if bristle_split > 0.0 {
                (0.26 + dry_brush * 0.42).clamp(0.0, 0.62)
            } else {
                0.0
            };
            let eff_wet_ink = !is_whisper_channel && is_wash_tier && dry_brush < 0.35;

            // 代理画布像素 L1 门控：拒绝会扩大外扩误差或过度压暗的冗余笔画
            let sim_floor_luma = (1.0 - sim_max_density_for_tone(ink_tone)).max(ink_floor_luma);
            if !eval_and_commit_xieyi_surrogate_l1(
                &kept,
                &widths,
                rw,
                rh,
                &ink,
                sim_ink,
                eff_opacity,
                sim_floor_luma,
                is_wash_tier,
                eff_wet_ink,
            ) {
                consecutive_rejects += 1;
                if consecutive_rejects >= 8 {
                    break;
                }
                continue;
            }
            consecutive_rejects = 0;

            // 仅在笔画通过 L1 门控后扣减 global_residual
            if !is_whisper_channel {
                for &(px, py) in &back {
                    let ix = px.round() as i32;
                    let iy = py.round() as i32;
                    if ix >= 0 && iy >= 0 && ix < rw as i32 && iy < rh as i32 {
                        let idx0 = iy as usize * rw + ix as usize;
                        let mut rad_f = (channel_edt[idx0] * width_shrink.max(0.82))
                            .ceil()
                            .clamp(1.0, 24.0);
                        if has_neg_space {
                            rad_f = rad_f.min((neg_dist[idx0] - 0.5).max(1.0));
                        }
                        let rad = rad_f as i32;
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
                                    global_residual[row + xx as usize] = 0;
                                }
                            }
                        }
                    }
                }
            }

            let brush = if is_thin_bone_channel || max_w <= 8.5 {
                "maobi-langhao"
            } else if max_w >= 24.0 && eff_wet_ink {
                "maobi-yanghao-wash"
            } else if max_w >= 44.0 {
                "maobi-yanghao"
            } else {
                "maobi-jianhao"
            };
            let blend_mode = if eff_wet_ink {
                "ink_wet_merge"
            } else {
                "ink_multiply"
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
            // 统一轨道 A 与轨道 B 的连续笔端形态与实测墨色曲线参数
            let head_w_a = widths.first().copied().unwrap_or(max_w);
            let tail_w_a = widths.last().copied().unwrap_or(max_w);
            let entry_taper_a = (head_w_a / max_w.max(1.5)).clamp(0.08, 1.0);
            let tip_taper_a = (tail_w_a / max_w.max(1.5)).clamp(0.08, 1.0);
            let (min_iv, max_iv) = ink_vals
                .iter()
                .copied()
                .fold((1.0f32, 0.0f32), |(lo, hi), v| (lo.min(v), hi.max(v)));
            let mut track_a_ink_curve: Vec<f32> = Vec::new();
            if ink_vals.len() >= 4 && (max_iv - min_iv) >= 0.16 {
                let cn = 10usize;
                track_a_ink_curve.reserve(cn);
                for ci in 0..cn {
                    let pos = (ci as f32 / (cn - 1) as f32) * (ink_vals.len() - 1) as f32;
                    let i0 = (pos.floor() as usize).min(ink_vals.len() - 1);
                    let i1 = (i0 + 1).min(ink_vals.len() - 1);
                    let f = pos - i0 as f32;
                    let v = ink_vals[i0] + (ink_vals[i1] - ink_vals[i0]) * f;
                    track_a_ink_curve.push(r3(v.clamp(0.04, 1.0)));
                }
            }
            let head_iv = ink_vals.first().copied().unwrap_or(mean_ink);
            let tail_fade_a = (head_iv - tail_ink).clamp(0.0, 1.0);
            let track_a_exit_style = if tip_taper_a >= 0.55 && tail_fade_a >= 0.22 {
                "mist_fade"
            } else if tip_taper_a <= 0.30 {
                "chu_feng"
            } else {
                "default"
            };
            let mut params = json!({
                "layer_id": layer_id,
                "brush": brush,
                "size": r1(max_w.clamp(2.0, 160.0)),
                "ink_tone": ink_tone,
                "color": final_hex_color,
                "opacity": r2(eff_opacity),
                "blend_mode": blend_mode,
                "wet_ink": eff_wet_ink,
                "ink_floor_luma": r2(ink_floor_luma),
                "dry_brush": r2(dry_brush),
                "tip_side": tip_side,
                "side_ink_gradient": r2(side_ink_grad),
                "side_edge_asymmetry": r2(side_edge_asym),
                "bristle_split": r2(bristle_split),
                "bristle_split_channel_depth": r2(split_channel_depth),
                "split_onset_t": 0.28,
                "split_transition_width": 0.42,
                "split_fan_spread": 0.32,
                "backrun_rim_strength": if eff_wet_ink { 0.38 } else { 0.0 },
                "backrun_rim_width_px": 1.5,
                "paper_bite": if eff_wet_ink { 0.06 } else { 0.22 },
                "points": points,
                "widths": widths,
            });
            if let Some(obj) = params.as_object_mut() {
                obj.insert("entry_taper_ratio".into(), json!(r2(entry_taper_a)));
                obj.insert("tip_taper_ratio".into(), json!(r2(tip_taper_a)));
                obj.insert("exit_style".into(), json!(track_a_exit_style));
                if !track_a_ink_curve.is_empty() {
                    obj.insert("ink_curve".into(), json!(track_a_ink_curve));
                }
                if track_a_exit_style == "mist_fade" {
                    obj.insert(
                        "lift_fade_length".into(),
                        json!(r2((0.25 + tail_fade_a * 0.45).clamp(0.22, 0.60))),
                    );
                    obj.insert(
                        "exit_feather_spread".into(),
                        json!(r2((1.15 + tail_fade_a * 0.65).clamp(1.0, 1.85))),
                    );
                }
            }
            out_strokes.push(FittedXieyiStroke {
                stroke_index: out_strokes.len(),
                brush: brush.to_string(),
                ink_tone: ink_tone.to_string(),
                color: final_hex_color,
                is_chromatic,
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
                split_transition_width: 0.32,
                split_fan_spread: 0.28,
                backrun_rim_strength: if is_wash_tier { 0.38 } else { 0.0 },
                params,
            });
            added += 1;
        }
    };

    // 2. 细骨通道（maobi-langhao）分离：提取虾须/细腿/枯尾细丝等高长宽比细结构
    let mut thin_strokes = Vec::new();
    let mut thin_mask = vec![0u8; n];
    let mut thin_px = 0usize;
    if req.separate_thin_bones && budget >= 2 {
        for y in 0..rh {
            let row = y * rw;
            for x in 0..rw {
                let idx = row + x;
                if mask[idx] == 0 || edt_all[idx] > 3.5 {
                    continue;
                }
                // 排除紧贴粗墨腹边缘的 3px 过渡带，仅保留真正独立的细骨/须丝
                let mut near_thick = false;
                let y_lo = y.saturating_sub(3);
                let y_hi = (y + 3).min(rh - 1);
                let x_lo = x.saturating_sub(3);
                let x_hi = (x + 3).min(rw - 1);
                'chk: for yy in y_lo..=y_hi {
                    let r = yy * rw;
                    for xx in x_lo..=x_hi {
                        if edt_all[r + xx] > 6.5 {
                            near_thick = true;
                            break 'chk;
                        }
                    }
                }
                if !near_thick {
                    thin_mask[idx] = 1;
                    thin_px += 1;
                }
            }
        }
        if thin_px >= 18 {
            let thin_ratio = thin_px as f32 / total_ink_px.max(1) as f32;
            let thin_budget = (((budget as f32 * thin_ratio * 1.4).round() as usize).max(1))
                .min((budget / 3).max(1))
                .min(24);
            let thin_edt = chamfer_edt_roi(&thin_mask, rw, rh);
            extract_channel(
                &thin_mask,
                &thin_mask,
                &thin_edt,
                thin_budget,
                (min_len * 0.70).max(6.0),
                None,
                true,
                false,
                &mut global_residual,
                &mut sim_ink,
                &mut thin_strokes,
            );
        }
    }

    // 2b. 独立低密度极淡飞白扫墨通道（0.075 <= ink < thresh 且远离主墨块 >= 3px，避免降阈值撑胖底稿）
    let mut whisper_strokes = Vec::new();
    let rem_after_thin = budget.saturating_sub(thin_strokes.len());
    if rem_after_thin >= 4 && thresh > 0.085 {
        let mut whisper_mask = vec![0u8; n];
        let mut whisper_px = 0usize;
        for y in 0..rh {
            let row = y * rw;
            for x in 0..rw {
                let idx = row + x;
                let v = ink[idx];
                if mask[idx] != 0 || v < 0.075 || v >= thresh {
                    continue;
                }
                if has_neg_space && neg_mask[idx] != 0 {
                    continue;
                }
                let mut near_main = false;
                let y_lo = y.saturating_sub(3);
                let y_hi = (y + 3).min(rh - 1);
                let x_lo = x.saturating_sub(3);
                let x_hi = (x + 3).min(rw - 1);
                'wchk: for yy in y_lo..=y_hi {
                    let r = yy * rw;
                    for xx in x_lo..=x_hi {
                        if mask[r + xx] != 0 {
                            near_main = true;
                            break 'wchk;
                        }
                    }
                }
                if !near_main {
                    whisper_mask[idx] = 1;
                    whisper_px += 1;
                }
            }
        }
        if whisper_px >= 24 {
            let whisper_budget = ((budget / 8).clamp(1, 6)).min(rem_after_thin / 3).max(1);
            let whisper_edt = chamfer_edt_roi(&whisper_mask, rw, rh);
            let whisper_spec = ToneTierSpec {
                name: "qing",
                ink_lo: 0.075,
                ink_hi: thresh,
                default_opacity: 0.24,
                hex_color: "#8E8B86",
                is_wash: true,
                ink_floor_luma: 0.42,
                width_shrink: 0.86,
            };
            extract_channel(
                &whisper_mask,
                &whisper_mask,
                &whisper_edt,
                whisper_budget,
                (min_len * 0.75).max(8.0),
                Some(whisper_spec),
                false,
                true,
                &mut global_residual,
                &mut sim_ink,
                &mut whisper_strokes,
            );
        }
    }

    // 3. 多墨阶分层提取（按浅→深：dan -> zhong -> nong -> jiao）
    let body_budget = budget.saturating_sub(thin_strokes.len() + whisper_strokes.len());
    let mut body_strokes = Vec::with_capacity(body_budget);
    let tier_names: Vec<&str> = if req.tone_tiers.is_empty() {
        vec!["dan", "zhong", "nong", "jiao"]
    } else {
        req.tone_tiers.iter().map(String::as_str).collect()
    };
    let mut active_tiers: Vec<(ToneTierSpec, usize)> = Vec::new();
    let min_tier_px = (total_ink_px / 60).max(16);
    for tname in &tier_names {
        if let Some(spec) = resolve_tone_tier_spec(tname, thresh) {
            let cnt = (0..n)
                .filter(|&i| {
                    mask[i] != 0
                        && thin_mask[i] == 0
                        && ink[i] >= spec.ink_lo
                        && ink[i] < spec.ink_hi
                })
                .count();
            if cnt >= min_tier_px {
                active_tiers.push((spec, cnt));
            }
        }
    }

    if active_tiers.len() >= 2 && body_budget >= 2 {
        let sum_cnt: usize = active_tiers.iter().map(|(_, c)| *c).sum::<usize>().max(1);
        let mut allocs: Vec<usize> = vec![0; active_tiers.len()];
        let mut used = 0usize;
        // 优先确保每个活跃墨阶至少 1 笔（若预算充足）
        if body_budget >= active_tiers.len() {
            allocs.fill(1);
            used = active_tiers.len();
        }
        let rem = body_budget.saturating_sub(used);
        if rem > 0 {
            for (i, (_, cnt)) in active_tiers.iter().enumerate() {
                let extra = (rem * *cnt) / sum_cnt;
                allocs[i] += extra;
                used += extra;
            }
            // 将余数分给像素最多的墨阶
            while used < body_budget {
                let best_i = active_tiers
                    .iter()
                    .enumerate()
                    .max_by_key(|(i, (_, c))| (*c) / (allocs[*i] + 1))
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                allocs[best_i] += 1;
                used += 1;
            }
        }

        let mut rollover_budget = 0usize;
        for ((spec, _), base_tier_budget) in active_tiers.into_iter().zip(allocs) {
            let tier_budget = base_tier_budget + rollover_budget;
            rollover_budget = 0;
            if tier_budget == 0 {
                continue;
            }
            let mut tier_trace = vec![0u8; n];
            let mut tier_seed = vec![0u8; n];
            for i in 0..n {
                if mask[i] == 0 || thin_mask[i] != 0 {
                    continue;
                }
                if ink[i] >= spec.ink_lo {
                    // 浅/中墨打底允许覆盖深墨底层（画家先铺淡墨再压浓焦），深/焦墨严格限定于自身阈值之上
                    tier_trace[i] = 1;
                    if ink[i] < spec.ink_hi {
                        tier_seed[i] = 1;
                    }
                }
            }
            let before_len = body_strokes.len();
            let tier_edt = chamfer_edt_roi(&tier_trace, rw, rh);
            extract_channel(
                &tier_trace,
                &tier_seed,
                &tier_edt,
                tier_budget,
                min_len,
                Some(spec),
                false,
                false,
                &mut global_residual,
                &mut sim_ink,
                &mut body_strokes,
            );
            let used_here = body_strokes.len().saturating_sub(before_len);
            rollover_budget = tier_budget.saturating_sub(used_here);
        }
        // 若全部活跃墨阶跑完仍有结转预算且存在明显未覆盖残差，用剩余预算做一次全局残差补全
        if rollover_budget > 0 {
            let mut rem_body_seed = vec![0u8; n];
            let mut body_trace = vec![0u8; n];
            let mut rem_body_px = 0usize;
            for i in 0..n {
                if mask[i] != 0 && thin_mask[i] == 0 {
                    body_trace[i] = 1;
                    if global_residual[i] != 0 {
                        rem_body_seed[i] = 1;
                        rem_body_px += 1;
                    }
                }
            }
            if rem_body_px >= 24 {
                let rem_edt = chamfer_edt_roi(&body_trace, rw, rh);
                extract_channel(
                    &body_trace,
                    &rem_body_seed,
                    &rem_edt,
                    rollover_budget,
                    min_len,
                    None,
                    false,
                    false,
                    &mut global_residual,
                    &mut sim_ink,
                    &mut body_strokes,
                );
            }
        }
    } else if body_budget > 0 {
        // 单一墨阶图像回退：使用全部剩余预算提取主体长笔
        let mut body_mask = vec![0u8; n];
        for i in 0..n {
            if mask[i] != 0 && thin_mask[i] == 0 {
                body_mask[i] = 1;
            }
        }
        let body_edt = if thin_strokes.is_empty() {
            edt_all.clone()
        } else {
            chamfer_edt_roi(&body_mask, rw, rh)
        };
        let single_tier_spec = active_tiers.first().map(|(spec, _)| *spec);
        extract_channel(
            &body_mask,
            &body_mask,
            &body_edt,
            body_budget,
            min_len,
            single_tier_spec,
            false,
            false,
            &mut global_residual,
            &mut sim_ink,
            &mut body_strokes,
        );
    }

    // 4. 合并并按绘画顺序重排索引（极淡飞白 -> 浅染 -> 中墨 -> 浓墨 -> 焦墨 -> 细骨提神）
    let mut strokes = whisper_strokes;
    strokes.extend(body_strokes);
    strokes.extend(thin_strokes);
    for (idx, st) in strokes.iter_mut().enumerate() {
        st.stroke_index = idx;
    }

    let rem_ink_px = global_residual.iter().filter(|&&v| v != 0).count();
    let residual_coverage = (rem_ink_px as f32 / total_ink_px.max(1) as f32).clamp(0.0, 1.0);
    let negative_space_px = neg_mask.iter().filter(|&&v| v != 0).count();
    let chromatic_strokes = strokes.iter().filter(|s| s.is_chromatic).count();
    FitXieyiRegionResult {
        roi_bbox,
        stroke_budget: budget,
        preserve_corners: req.preserve_corners,
        strokes,
        residual_coverage: r2(residual_coverage),
        paper_luma: r2(paper_luma),
        negative_space_px,
        chromatic_strokes,
    }
}

// ============================================================================
// 模块 3：双轨反演规划器（轨道 B：fit_delta_strokes）与通用笔触 IR
// ============================================================================

#[inline]
fn r3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

/// 跨题材通用笔触中间表示（书法、写意花鸟/动物/山水、水彩与教学延时共用同一反演与回放契约）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UniversalStrokeIR {
    pub stroke_index: usize,
    pub brush: String,
    pub ink_tone: String,
    pub color: String,
    pub opacity: f32,
    pub blend_mode: String,
    pub ink_floor_luma: f32,
    pub size_px: f32,
    pub points: Vec<[f32; 2]>,
    pub widths: Vec<f32>,
    /// 实测沿弧长均匀采样的归一化亮度曲线 `0.0..=1.0`（0=纯黑，1=纸白）。
    pub luma_curve: Vec<f32>,
    /// 实测沿弧长均匀采样的归一化墨浓度曲线 `0.0..=1.0`（1=最浓，0=纸白），可直接投喂 `brush_stroke.ink_curve`。
    pub ink_curve: Vec<f32>,
    pub entry_style: String,
    pub exit_style: String,
    pub entry_taper_ratio: f32,
    pub tip_taper_ratio: f32,
    pub lift_fade_length: f32,
    pub exit_feather_spread: f32,
    pub dry_brush: f32,
    pub splay_boost: f32,
    pub edge_soft: f32,
    pub paper_bite: f32,
    pub water_load: f32,
    pub area_px: usize,
    pub pigment_type: String,
    pub is_chromatic: bool,
    /// 可直接投喂 `brush_stroke` / `batch_ops` / `replay_jsonl` 的完整参数对象（仅含白名单参数）。
    pub params: serde_json::Value,
}

/// 轨道 B（单步增量反演 `fit_delta_strokes`）请求参数。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FitDeltaStrokesRequest {
    /// 可选限定 ROI（为 `None` 时扫描全图）。
    pub roi_bbox: Option<[u32; 4]>,
    /// 目标图层 ID（仅用于输出可直接投喂 `brush_stroke` 的 `params`）。
    pub layer_id: Option<String>,
    /// 期望提取的真实新增笔画数上限（默认 `3`，范围 `1..=16`）。
    pub stroke_budget: usize,
    /// 相似变换配准最大搜索平移像素（默认 `64`，范围 `0..=256`，设为 `0` 跳过配准）。
    pub max_shift_px: i32,
    /// 相似变换配准最大旋转角度搜索范围（度，默认 `6.0`，设为 `0.0` 仅搜索平移+缩放）。
    pub max_angle_deg: f32,
    /// 相似变换配准最大等比缩放偏差（默认 `0.06` 即 `0.94..=1.06`，设为 `0.0` 禁用缩放搜索）。
    pub max_scale_delta: f32,
    /// 旧墨边界形态学膨胀抑制半径（像素，默认 `2`，范围 `0..=6`，消除 1-2px 配准残留描边伪影）。
    pub prev_edge_tolerance_px: u32,
    /// 新增墨迹差分判定阈值（归一化墨浓度 `0.0..=1.0`，默认 `0.10`）。
    pub delta_threshold: f32,
    /// 单笔最小弧长像素阈值（默认 `10.0`）。
    pub min_stroke_length_px: f32,
    /// 纵向曲线采样点数（默认 `12`，范围 `4..=32`）。
    pub curve_samples: usize,
    /// 是否将输出的笔画点集直接对齐到 `prev_image` 坐标系（默认 `true`）；设为 `false` 则输出到 `target_image` 坐标系。
    pub output_in_prev_frame: bool,
}

impl Default for FitDeltaStrokesRequest {
    fn default() -> Self {
        Self {
            roi_bbox: None,
            layer_id: None,
            stroke_budget: 3,
            max_shift_px: 64,
            max_angle_deg: 6.0,
            max_scale_delta: 0.06,
            prev_edge_tolerance_px: 2,
            delta_threshold: 0.10,
            min_stroke_length_px: 10.0,
            curve_samples: 12,
            output_in_prev_frame: true,
        }
    }
}

/// 轨道 B（单步增量反演 `fit_delta_strokes`）输出。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FitDeltaStrokesResult {
    pub roi_bbox: [u32; 4],
    pub output_in_prev_frame: bool,
    pub aligned_shift_px: [i32; 2],
    pub dx: f32,
    pub dy: f32,
    pub angle_deg: f32,
    pub scale: f32,
    pub pivot_xy: [f32; 2],
    /// 2x3 行主序仿射矩阵 `[a, b, tx, c, d, ty]`：将 `prev_image` 像素 `(x, y)` 映射到 `target_image`。
    pub prev_to_target_matrix: [f32; 6],
    /// 2x3 行主序仿射逆矩阵 `[a, b, tx, c, d, ty]`：将 `target_image` 像素 `(x, y)` 逆变换回 `prev_image`（支持多步链式累乘统一到首帧画布）。
    pub target_to_prev_matrix: [f32; 6],
    pub alignment_score: f32,
    pub alignment_confidence: f32,
    pub delta_ink_px: usize,
    pub paper_luma: f32,
    pub strokes: Vec<UniversalStrokeIR>,
}

#[derive(Clone, Copy, Debug)]
struct SimilarityTransform {
    cx: f32,
    cy: f32,
    dx: f32,
    dy: f32,
    cos_a: f32,
    sin_a: f32,
    scale: f32,
}

impl SimilarityTransform {
    #[inline]
    fn from_params(w: usize, h: usize, dx: f32, dy: f32, angle_deg: f32, scale: f32) -> Self {
        let rad = angle_deg.to_radians();
        Self {
            cx: w as f32 * 0.5,
            cy: h as f32 * 0.5,
            dx,
            dy,
            cos_a: rad.cos(),
            sin_a: rad.sin(),
            scale,
        }
    }

    #[inline]
    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        let rx = x - self.cx;
        let ry = y - self.cy;
        let tx = self.cx + self.scale * (self.cos_a * rx - self.sin_a * ry) + self.dx;
        let ty = self.cy + self.scale * (self.sin_a * rx + self.cos_a * ry) + self.dy;
        (tx, ty)
    }

    #[inline]
    fn prev_to_target_matrix(&self) -> [f32; 6] {
        let a = self.scale * self.cos_a;
        let b = -self.scale * self.sin_a;
        let c = self.scale * self.sin_a;
        let d = self.scale * self.cos_a;
        let tx = self.cx + self.dx - (a * self.cx + b * self.cy);
        let ty = self.cy + self.dy - (c * self.cx + d * self.cy);
        [a, b, tx, c, d, ty]
    }

    #[inline]
    fn target_to_prev_matrix(&self) -> [f32; 6] {
        let inv_s = 1.0 / self.scale.max(1e-4);
        let a = inv_s * self.cos_a;
        let b = inv_s * self.sin_a;
        let c = -inv_s * self.sin_a;
        let d = inv_s * self.cos_a;
        let scx = self.cx + self.dx;
        let scy = self.cy + self.dy;
        let tx = self.cx - (a * scx + b * scy);
        let ty = self.cy - (c * scx + d * scy);
        [a, b, tx, c, d, ty]
    }
}

#[inline]
fn sample_bilinear_f32(img: &[f32], w: usize, h: usize, x: f32, y: f32) -> Option<f32> {
    if x < 0.0 || y < 0.0 || x > (w - 1) as f32 || y > (h - 1) as f32 {
        return None;
    }
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let v00 = img[y0 * w + x0];
    let v10 = img[y0 * w + x1];
    let v01 = img[y1 * w + x0];
    let v11 = img[y1 * w + x1];
    let top = v00 + (v10 - v00) * fx;
    let bot = v01 + (v11 - v01) * fx;
    Some(top + (bot - top) * fy)
}

fn downsample_box_f32(src: &[f32], w: usize, h: usize, ds: usize) -> (Vec<f32>, usize, usize) {
    if ds <= 1 {
        return (src.to_vec(), w, h);
    }
    let cw = (w / ds).max(1);
    let ch = (h / ds).max(1);
    let mut out = vec![0.0f32; cw * ch];
    let inv_area = 1.0 / (ds * ds) as f32;
    for cy in 0..ch {
        let y0 = cy * ds;
        for cx in 0..cw {
            let x0 = cx * ds;
            let mut sum = 0.0f32;
            for oy in 0..ds {
                let row = (y0 + oy) * w + x0;
                for ox in 0..ds {
                    sum += src[row + ox];
                }
            }
            out[cy * cw + cx] = sum * inv_area;
        }
    }
    (out, cw, ch)
}

/// O(rw·rh) 可分离一维滑动窗口最大膨胀，用于在对齐后抑制旧墨边界 1-3px 配准伪影。
fn dilate_separable_max(src: &[f32], rw: usize, rh: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || rw == 0 || rh == 0 {
        return src.to_vec();
    }
    let mut tmp = vec![0.0f32; rw * rh];
    let mut out = vec![0.0f32; rw * rh];
    // 小半径（1..=4px）全行主序 SIMD 友好快路径：避免列主序跨步缓存未命中与 VecDeque 堆队列开销
    if radius <= 4 {
        for y in 0..rh {
            let s_row = &src[y * rw..(y + 1) * rw];
            let t_row = &mut tmp[y * rw..(y + 1) * rw];
            t_row.copy_from_slice(s_row);
            for d in 1..=radius {
                if d < rw {
                    for x in d..rw {
                        let v = s_row[x - d];
                        if v > t_row[x] {
                            t_row[x] = v;
                        }
                    }
                    for x in 0..(rw - d) {
                        let v = s_row[x + d];
                        if v > t_row[x] {
                            t_row[x] = v;
                        }
                    }
                }
            }
        }
        for y in 0..rh {
            let y_lo = y.saturating_sub(radius);
            let y_hi = (y + radius).min(rh - 1);
            let o_row = &mut out[y * rw..(y + 1) * rw];
            o_row.copy_from_slice(&tmp[y_lo * rw..(y_lo + 1) * rw]);
            for yy in (y_lo + 1)..=y_hi {
                let t_row = &tmp[yy * rw..(yy + 1) * rw];
                for (o, &v) in o_row.iter_mut().zip(t_row.iter()) {
                    if v > *o {
                        *o = v;
                    }
                }
            }
        }
        return out;
    }
    let mut deque: std::collections::VecDeque<usize> =
        std::collections::VecDeque::with_capacity(radius * 2 + 2);

    // 水平滑动最大
    for y in 0..rh {
        let row = y * rw;
        deque.clear();
        let mut right = 0usize;
        for x in 0..rw {
            let x_hi = (x + radius).min(rw - 1);
            while right <= x_hi {
                let v = src[row + right];
                while let Some(&back) = deque.back() {
                    if src[row + back] <= v {
                        deque.pop_back();
                    } else {
                        break;
                    }
                }
                deque.push_back(right);
                right += 1;
            }
            let x_lo = x.saturating_sub(radius);
            while let Some(&front) = deque.front() {
                if front < x_lo {
                    deque.pop_front();
                } else {
                    break;
                }
            }
            tmp[row + x] = deque.front().map_or(src[row + x], |&idx| src[row + idx]);
        }
    }

    // 垂直滑动最大
    for x in 0..rw {
        deque.clear();
        let mut bottom = 0usize;
        for y in 0..rh {
            let y_hi = (y + radius).min(rh - 1);
            while bottom <= y_hi {
                let v = tmp[bottom * rw + x];
                while let Some(&back) = deque.back() {
                    if tmp[back * rw + x] <= v {
                        deque.pop_back();
                    } else {
                        break;
                    }
                }
                deque.push_back(bottom);
                bottom += 1;
            }
            let y_lo = y.saturating_sub(radius);
            while let Some(&front) = deque.front() {
                if front < y_lo {
                    deque.pop_front();
                } else {
                    break;
                }
            }
            out[y * rw + x] = deque
                .front()
                .map_or(tmp[y * rw + x], |&idx| tmp[idx * rw + x]);
        }
    }
    out
}

/// 两阶段粗到精相似变换配准（大范围平移 + 旋转 + 等比缩放）：
/// 满足 `target(T(x, y))` 与 `prev(x, y)` 对齐，返回 `(dx, dy, angle_deg, scale, score)`。
fn register_similarity_coarse_to_fine(
    prev_dark: &[f32],
    target_dark: &[f32],
    w: usize,
    h: usize,
    max_shift: i32,
    max_angle_deg: f32,
    max_scale_delta: f32,
) -> (f32, f32, f32, f32, f32) {
    if max_shift <= 0 || w < 16 || h < 16 {
        return (0.0, 0.0, 0.0, 1.0, 1.0);
    }
    let prev_energy: f64 = prev_dark.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    if prev_energy < 25.0 {
        // 首步（prev 为空白宣纸）无需配准
        return (0.0, 0.0, 0.0, 1.0, 1.0);
    }

    let max_shift_eff = max_shift.clamp(1, (w.min(h) as i32 / 2).clamp(1, 256));
    let max_ang = max_angle_deg.clamp(0.0, 15.0);
    let max_sc = max_scale_delta.clamp(0.0, 0.15);

    let collect_anchors = |img: &[f32],
                           iw: usize,
                           ih: usize,
                           stride: usize,
                           probe: usize|
     -> (Vec<(f32, f32, f32)>, f64) {
        let mut anchors = Vec::new();
        let mut e_p = 0.0f64;
        let pad = probe.max(1);
        if iw <= pad * 2 + 2 || ih <= pad * 2 + 2 {
            return (anchors, e_p);
        }
        let mut y = pad;
        while y < ih - pad {
            let row = y * iw;
            let mut x = pad;
            while x < iw - pad {
                let p = img[row + x];
                let near_ink = p > 0.05
                    || img[(y - pad) * iw + x] > 0.05
                    || img[(y + pad) * iw + x] > 0.05
                    || img[row + (x - pad)] > 0.05
                    || img[row + (x + pad)] > 0.05;
                if near_ink {
                    anchors.push((x as f32, y as f32, p));
                    e_p += f64::from(p).max(0.15);
                }
                x += stride;
            }
            y += stride;
        }
        (anchors, e_p)
    };

    let eval_sim = |anchors: &[(f32, f32, f32)],
                    e_p: f64,
                    tgt: &[f32],
                    tw: usize,
                    th: usize,
                    tf: SimilarityTransform|
     -> f32 {
        if anchors.is_empty() || e_p < 1e-6 {
            return 0.0;
        }
        let mut err = 0.0f64;
        let mut oob = 0usize;
        let max_x = (tw - 1) as f32;
        let max_y = (th - 1) as f32;
        for &(x, y, p) in anchors {
            let (tx, ty) = tf.map(x, y);
            if tx < 0.0 || ty < 0.0 || tx > max_x || ty > max_y {
                oob += 1;
                err += f64::from(p).max(0.25);
                continue;
            }
            let t = f64::from(sample_bilinear_f32(tgt, tw, th, tx, ty).unwrap_or(0.0));
            let pf = f64::from(p);
            if pf > 0.05 {
                err += (pf - t).abs();
            } else {
                err += t.min(0.65) * 0.45;
            }
        }
        if oob * 3 > anchors.len() {
            return 0.0;
        }
        (1.0 - err / e_p).clamp(0.0, 1.0) as f32
    };

    // 阶段 1：降采样金字塔粗搜大范围平移 + 旋转 + 缩放（<= 128px 边长，毫秒级覆盖 ±160px）
    let ds = (w.max(h) / 128).max(1);
    let (prev_c, cw, ch) = downsample_box_f32(prev_dark, w, h, ds);
    let (tgt_c, _, _) = downsample_box_f32(target_dark, w, h, ds);
    let c_stride = if cw.max(ch) > 96 { 2 } else { 1 };
    let (c_anchors, c_ep) = collect_anchors(&prev_c, cw, ch, c_stride, 2);
    if c_anchors.len() < 6 {
        return (0.0, 0.0, 0.0, 1.0, 1.0);
    }

    let c_max_shift =
        ((max_shift_eff as f32 / ds as f32).ceil() as i32).clamp(1, (cw.min(ch) as i32 / 2).max(1));
    let c_step = if c_max_shift > 18 { 2 } else { 1 };

    let coarse_angles: Vec<f32> = if max_ang >= 2.0 {
        vec![-max_ang, -max_ang * 0.5, 0.0, max_ang * 0.5, max_ang]
    } else if max_ang >= 0.4 {
        vec![-max_ang, 0.0, max_ang]
    } else {
        vec![0.0]
    };

    let mut best_cdx = 0.0f32;
    let mut best_cdy = 0.0f32;
    let mut best_ang = 0.0f32;
    let mut best_scale = 1.0f32;
    let mut best_cscore = eval_sim(
        &c_anchors,
        c_ep,
        &tgt_c,
        cw,
        ch,
        SimilarityTransform::from_params(cw, ch, 0.0, 0.0, 0.0, 1.0),
    );

    for &ang in &coarse_angles {
        // 旋转三角函数外提至角度层，避免内层 (dx, dy) 网格重复计算 cos/sin
        let base_tf = SimilarityTransform::from_params(cw, ch, 0.0, 0.0, ang, 1.0);
        let mut dy = -c_max_shift;
        while dy <= c_max_shift {
            let mut dx = -c_max_shift;
            while dx <= c_max_shift {
                let mut tf_cur = base_tf;
                tf_cur.dx = dx as f32;
                tf_cur.dy = dy as f32;
                let s = eval_sim(&c_anchors, c_ep, &tgt_c, cw, ch, tf_cur);
                if s > best_cscore + 1e-4 {
                    best_cscore = s;
                    best_cdx = dx as f32;
                    best_cdy = dy as f32;
                    best_ang = ang;
                }
                dx += c_step;
            }
            dy += c_step;
        }
    }

    // 粗层局部细化（步长 1 + 粗缩放 + 细角度）
    if c_step > 1 {
        let (bdx, bdy) = (best_cdx, best_cdy);
        for ddy in -2..=2 {
            for ddx in -2..=2 {
                let ndx = (bdx + ddx as f32).clamp(-c_max_shift as f32, c_max_shift as f32);
                let ndy = (bdy + ddy as f32).clamp(-c_max_shift as f32, c_max_shift as f32);
                let s = eval_sim(
                    &c_anchors,
                    c_ep,
                    &tgt_c,
                    cw,
                    ch,
                    SimilarityTransform::from_params(cw, ch, ndx, ndy, best_ang, best_scale),
                );
                if s > best_cscore + 1e-5 {
                    best_cscore = s;
                    best_cdx = ndx;
                    best_cdy = ndy;
                }
            }
        }
    }
    if max_sc >= 0.01 {
        for &sc in &[
            1.0 - max_sc,
            1.0 - max_sc * 0.5,
            1.0,
            1.0 + max_sc * 0.5,
            1.0 + max_sc,
        ] {
            let s = eval_sim(
                &c_anchors,
                c_ep,
                &tgt_c,
                cw,
                ch,
                SimilarityTransform::from_params(cw, ch, best_cdx, best_cdy, best_ang, sc),
            );
            if s > best_cscore + 1e-4 {
                best_cscore = s;
                best_scale = sc;
            }
        }
    }

    // 阶段 2：全分辨率稀疏边界锚点坐标下降精配准（1px 级精度 + 0.25° 角度 + 0.005 缩放）
    let mut best_dx = (best_cdx * ds as f32).clamp(-max_shift_eff as f32, max_shift_eff as f32);
    let mut best_dy = (best_cdy * ds as f32).clamp(-max_shift_eff as f32, max_shift_eff as f32);
    // 紧贴墨迹边界采样（stride=1 保证奇偶坐标均覆盖，再按确定性步长上限抽样至 <= 3600 锚点兼顾精度与速度）
    let (raw_f_anchors, _) = collect_anchors(prev_dark, w, h, 1, 2);
    if raw_f_anchors.len() < 8 {
        return (best_dx, best_dy, best_ang, best_scale, best_cscore);
    }
    let anchor_step = (raw_f_anchors.len() / 3600).max(1);
    let mut f_anchors = Vec::with_capacity(raw_f_anchors.len() / anchor_step + 1);
    let mut f_ep = 0.0f64;
    for (idx, &(ax, ay, ap)) in raw_f_anchors.iter().enumerate() {
        if idx % anchor_step == 0 {
            f_anchors.push((ax, ay, ap));
            f_ep += f64::from(ap).max(0.15);
        }
    }

    let mut best_score = eval_sim(
        &f_anchors,
        f_ep,
        target_dark,
        w,
        h,
        SimilarityTransform::from_params(w, h, best_dx, best_dy, best_ang, best_scale),
    );

    // 2a. 平移精搜（先跨 ±ds 步长 2，再 ±2 步长 1）
    let rad_xy = (ds as i32 + 1).clamp(2, 10);
    let (base_x, base_y) = (best_dx, best_dy);
    let mut ddy = -rad_xy;
    while ddy <= rad_xy {
        let mut ddx = -rad_xy;
        while ddx <= rad_xy {
            let ndx = (base_x + ddx as f32).clamp(-max_shift_eff as f32, max_shift_eff as f32);
            let ndy = (base_y + ddy as f32).clamp(-max_shift_eff as f32, max_shift_eff as f32);
            let s = eval_sim(
                &f_anchors,
                f_ep,
                target_dark,
                w,
                h,
                SimilarityTransform::from_params(w, h, ndx, ndy, best_ang, best_scale),
            );
            if s > best_score + 1e-5 {
                best_score = s;
                best_dx = ndx;
                best_dy = ndy;
            }
            ddx += 2;
        }
        ddy += 2;
    }

    // 2a-fine: 先做一轮 1px 平移对齐，避免角度/缩放用虚假偏移补偿 1px 平移误差
    let (fx_pre, fy_pre) = (best_dx, best_dy);
    for ddy in -2..=2 {
        for ddx in -2..=2 {
            let ndx = (fx_pre + ddx as f32).clamp(-max_shift_eff as f32, max_shift_eff as f32);
            let ndy = (fy_pre + ddy as f32).clamp(-max_shift_eff as f32, max_shift_eff as f32);
            let s = eval_sim(
                &f_anchors,
                f_ep,
                target_dark,
                w,
                h,
                SimilarityTransform::from_params(w, h, ndx, ndy, best_ang, best_scale),
            );
            if s > best_score + 1e-5 {
                best_score = s;
                best_dx = ndx;
                best_dy = ndy;
            }
        }
    }

    // 2b. 角度与缩放多尺度坐标下降（从纯平移出发需显著增益才偏离 0°/1.0）
    if max_ang >= 0.25 {
        for &step_a in &[1.2f32, 0.5, 0.25] {
            let base_a = best_ang;
            for k in -2..=2 {
                if k == 0 {
                    continue;
                }
                let na = (base_a + k as f32 * step_a).clamp(-max_ang, max_ang);
                let s = eval_sim(
                    &f_anchors,
                    f_ep,
                    target_dark,
                    w,
                    h,
                    SimilarityTransform::from_params(w, h, best_dx, best_dy, na, best_scale),
                );
                let min_gain = if best_ang.abs() < 1e-4 { 3.0e-4 } else { 1e-5 };
                if s > best_score + min_gain {
                    best_score = s;
                    best_ang = na;
                }
            }
        }
    }
    if max_sc >= 0.005 {
        for &step_s in &[0.02f32, 0.01, 0.005] {
            let base_s = best_scale;
            for k in -2..=2 {
                if k == 0 {
                    continue;
                }
                let ns = (base_s + k as f32 * step_s).clamp(1.0 - max_sc, 1.0 + max_sc);
                let s = eval_sim(
                    &f_anchors,
                    f_ep,
                    target_dark,
                    w,
                    h,
                    SimilarityTransform::from_params(w, h, best_dx, best_dy, best_ang, ns),
                );
                let min_gain = if (best_scale - 1.0).abs() < 1e-4 {
                    3.0e-4
                } else {
                    1e-5
                };
                if s > best_score + min_gain {
                    best_score = s;
                    best_scale = ns;
                }
            }
        }
    }

    // 若极微小角度/缩放几乎无提升，先归零为纯平移再做最终 1px 收口
    if best_ang.abs() < 0.20 {
        best_ang = 0.0;
    }
    if (best_scale - 1.0).abs() < 0.004 {
        best_scale = 1.0;
    }
    best_score = eval_sim(
        &f_anchors,
        f_ep,
        target_dark,
        w,
        h,
        SimilarityTransform::from_params(w, h, best_dx, best_dy, best_ang, best_scale),
    );

    // 2c. 最终 1px 平移收口
    let (fx0, fy0) = (best_dx, best_dy);
    for ddy in -2..=2 {
        for ddx in -2..=2 {
            let ndx = (fx0 + ddx as f32).clamp(-max_shift_eff as f32, max_shift_eff as f32);
            let ndy = (fy0 + ddy as f32).clamp(-max_shift_eff as f32, max_shift_eff as f32);
            let s = eval_sim(
                &f_anchors,
                f_ep,
                target_dark,
                w,
                h,
                SimilarityTransform::from_params(w, h, ndx, ndy, best_ang, best_scale),
            );
            if s > best_score + 1e-5 {
                best_score = s;
                best_dx = ndx;
                best_dy = ndy;
            }
        }
    }

    (
        best_dx,
        best_dy,
        best_ang,
        best_scale,
        best_score.clamp(0.0, 1.0),
    )
}

/// 在连通分量紧包围盒内，从 EDT 全局脊线峰值出发沿主轴双向追踪真实笔心骨架，
/// 彻底避免无权 BFS 沿大块墨迹外轮廓贴边走导致“厚实墨块被抽成 2px 细线”的缺陷。
fn trace_edt_ridge_centerline(
    comp_mask: &[u8],
    edt: &[f32],
    cw: usize,
    ch: usize,
    seed_x: usize,
    seed_y: usize,
) -> Vec<(f32, f32, f32)> {
    let peak_r = edt[seed_y * cw + seed_x].max(1.0);
    // 1. 局部结构张量（协方差主特征向量）估算起点处笔画主方向
    let cov_rad = (peak_r * 2.4).clamp(6.0, 32.0).round() as i32;
    let mut sum_w = 0.0f64;
    let mut mx = 0.0f64;
    let mut my = 0.0f64;
    let x_lo = (seed_x as i32 - cov_rad).max(0) as usize;
    let x_hi = (seed_x as i32 + cov_rad).min(cw as i32 - 1) as usize;
    let y_lo = (seed_y as i32 - cov_rad).max(0) as usize;
    let y_hi = (seed_y as i32 + cov_rad).min(ch as i32 - 1) as usize;
    let r2_lim = (cov_rad * cov_rad) as f64;
    for y in y_lo..=y_hi {
        let dy = y as f64 - seed_y as f64;
        let row = y * cw;
        for x in x_lo..=x_hi {
            if comp_mask[row + x] == 0 {
                continue;
            }
            let dx = x as f64 - seed_x as f64;
            if dx * dx + dy * dy > r2_lim {
                continue;
            }
            let wt = f64::from(edt[row + x]).max(0.5);
            sum_w += wt;
            mx += wt * x as f64;
            my += wt * y as f64;
        }
    }
    let (mut vx, mut vy) = (1.0f32, 0.0f32);
    if sum_w > 1e-3 {
        mx /= sum_w;
        my /= sum_w;
        let mut sxx = 0.0f64;
        let mut sxy = 0.0f64;
        let mut syy = 0.0f64;
        for y in y_lo..=y_hi {
            let dy = y as f64 - seed_y as f64;
            let row = y * cw;
            for x in x_lo..=x_hi {
                if comp_mask[row + x] == 0 {
                    continue;
                }
                let dx = x as f64 - seed_x as f64;
                if dx * dx + dy * dy > r2_lim {
                    continue;
                }
                let wt = f64::from(edt[row + x]).max(0.5);
                let rx = x as f64 - mx;
                let ry = y as f64 - my;
                sxx += wt * rx * rx;
                sxy += wt * rx * ry;
                syy += wt * ry * ry;
            }
        }
        let theta = 0.5 * (2.0 * sxy).atan2(sxx - syy);
        vx = theta.cos() as f32;
        vy = theta.sin() as f32;
    }

    let sample_edt = |fx: f32, fy: f32| -> f32 {
        let ix = fx.round() as i32;
        let iy = fy.round() as i32;
        if ix < 0 || iy < 0 || ix >= cw as i32 || iy >= ch as i32 {
            return 0.0;
        }
        edt[iy as usize * cw + ix as usize]
    };

    // 沿局部法向微调回 EDT 脊线极大值，保持轨迹始终贴紧笔心
    let snap_to_ridge = |fx: f32, fy: f32, dir_x: f32, dir_y: f32, cur_r: f32| -> (f32, f32, f32) {
        let nx = -dir_y;
        let ny = dir_x;
        let mut best_x = fx;
        let mut best_y = fy;
        let mut best_e = sample_edt(fx, fy);
        let span = (cur_r * 0.45).clamp(1.0, 6.0).round() as i32;
        for k in -span..=span {
            if k == 0 {
                continue;
            }
            let cx = fx + nx * k as f32;
            let cy = fy + ny * k as f32;
            let e = sample_edt(cx, cy);
            if e > best_e + 0.08 {
                best_e = e;
                best_x = cx;
                best_y = cy;
            }
        }
        (best_x, best_y, best_e)
    };

    let cand_angles: [f32; 9] = [0.0, -0.22, 0.22, -0.44, 0.44, -0.68, 0.68, -0.92, 0.92];
    let max_steps = ((cw + ch) / 2).clamp(24, 512);

    let trace_dir = |init_dx: f32, init_dy: f32| -> Vec<(f32, f32, f32)> {
        let mut pts = Vec::new();
        let mut cx = seed_x as f32;
        let mut cy = seed_y as f32;
        let mut dx = init_dx;
        let mut dy = init_dy;
        let mut cur_r = peak_r;
        let mut visited_pts: Vec<(f32, f32)> = vec![(cx, cy)];

        for _ in 0..max_steps {
            let step = (cur_r * 0.46).clamp(2.0, 8.0);
            let mut best_score = 0.0f32;
            let mut best_next: Option<(f32, f32, f32, f32, f32)> = None;
            for &ang in &cand_angles {
                let ca = ang.cos();
                let sa = ang.sin();
                let ndx = dx * ca - dy * sa;
                let ndy = dx * sa + dy * ca;
                let nx = cx + ndx * step;
                let ny = cy + ndy * step;
                let e = sample_edt(nx, ny);
                if e < 0.85 {
                    continue;
                }
                // 同时检查中点也在笔画内，防止跨越空白缺口
                let em = sample_edt(cx + ndx * step * 0.5, cy + ndy * step * 0.5);
                if em < 0.65 {
                    continue;
                }
                let dir_w = 0.72 + 0.28 * ca;
                let score = e * dir_w;
                if score > best_score {
                    best_score = score;
                    best_next = Some((nx, ny, ndx, ndy, e));
                }
            }
            let Some((nx, ny, ndx, ndy, ne)) = best_next else {
                break;
            };
            let (sx, sy, se) = snap_to_ridge(nx, ny, ndx, ndy, ne);
            // 防折返死循环
            let revisit = visited_pts.iter().rev().skip(2).take(18).any(|&(px, py)| {
                let rx = sx - px;
                let ry = sy - py;
                rx * rx + ry * ry < (step * 0.65).powi(2)
            });
            if revisit {
                break;
            }
            let adx = sx - cx;
            let ady = sy - cy;
            let alen = (adx * adx + ady * ady).sqrt().max(1e-4);
            // 平滑切向惯性
            let smx = dx * 0.35 + (adx / alen) * 0.65;
            let smy = dy * 0.35 + (ady / alen) * 0.65;
            let sml = (smx * smx + smy * smy).sqrt().max(1e-4);
            dx = smx / sml;
            dy = smy / sml;
            cx = sx;
            cy = sy;
            cur_r = se.max(1.0);
            pts.push((cx, cy, cur_r));
            visited_pts.push((cx, cy));
        }
        pts
    };

    let mut back = trace_dir(-vx, -vy);
    back.reverse();
    let fwd = trace_dir(vx, vy);
    let mut full = Vec::with_capacity(back.len() + 1 + fwd.len());
    full.extend(back);
    full.push((seed_x as f32, seed_y as f32, peak_r));
    full.extend(fwd);

    // 若为紧凑圆厚墨块（如虾眼、宽头点瓣），沿主轴两端在掩码内微延半径以构成有效宽笔
    if full.len() < 2 && peak_r >= 2.5 {
        let ext = (peak_r * 0.55).clamp(2.0, 12.0);
        let p0x = (seed_x as f32 - vx * ext).clamp(0.0, (cw - 1) as f32);
        let p0y = (seed_y as f32 - vy * ext).clamp(0.0, (ch - 1) as f32);
        let p1x = (seed_x as f32 + vx * ext).clamp(0.0, (cw - 1) as f32);
        let p1y = (seed_y as f32 + vy * ext).clamp(0.0, (ch - 1) as f32);
        return vec![
            (p0x, p0y, sample_edt(p0x, p0y).max(peak_r * 0.6)),
            (seed_x as f32, seed_y as f32, peak_r),
            (p1x, p1y, sample_edt(p1x, p1y).max(peak_r * 0.6)),
        ];
    }
    full
}

/// 沿局部法向双侧射线实测真实墨宽（受 `2.4 * edt` 约束防串入相邻分叉）。
#[inline]
#[allow(clippy::too_many_arguments)]
fn measure_bilateral_width_in_mask(
    comp_mask: &[u8],
    cw: usize,
    ch: usize,
    px: f32,
    py: f32,
    nx: f32,
    ny: f32,
    edt_r: f32,
) -> f32 {
    let max_probe = (edt_r * 1.45 + 2.0).clamp(3.0, 96.0).ceil() as i32;
    let mut pos_d = 0.0f32;
    for d in 1..=max_probe {
        let ix = (px + nx * d as f32).round() as i32;
        let iy = (py + ny * d as f32).round() as i32;
        if ix < 0 || iy < 0 || ix >= cw as i32 || iy >= ch as i32 {
            break;
        }
        if comp_mask[iy as usize * cw + ix as usize] == 0 {
            break;
        }
        pos_d = d as f32;
    }
    let mut neg_d = 0.0f32;
    for d in 1..=max_probe {
        let ix = (px - nx * d as f32).round() as i32;
        let iy = (py - ny * d as f32).round() as i32;
        if ix < 0 || iy < 0 || ix >= cw as i32 || iy >= ch as i32 {
            break;
        }
        if comp_mask[iy as usize * cw + ix as usize] == 0 {
            break;
        }
        neg_d = d as f32;
    }
    let ray_w = (pos_d + neg_d + 1.0).max(2.0);
    let edt_w = (edt_r * 2.0).max(2.0);
    ray_w.min(edt_w * 1.28).max(edt_w * 0.85)
}

/// 细长笔画专项测地线追踪（针对 `w = 1.5..5px` 的虾须、前步足、兰草、叶脉等纤细线条）：
/// 通过 8-邻域两趟 BFS 沿连通域真实像素求最长测地直径路径，彻底避免步进式脊线追踪跨出 1.5px 细斜线。
fn trace_thin_component_geodesic(
    comp_mask: &[u8],
    edt: &[f32],
    cw: usize,
    ch: usize,
    seed_x: usize,
    seed_y: usize,
) -> Vec<(f32, f32, f32)> {
    let n = cw * ch;
    let bfs_farthest = |sx: usize, sy: usize| -> (usize, usize, Vec<i32>) {
        let mut parent = vec![-1i32; n];
        let mut dist = vec![-1i32; n];
        let mut q = std::collections::VecDeque::new();
        let s_idx = sy * cw + sx;
        dist[s_idx] = 0;
        q.push_back((sx, sy));
        let mut far_x = sx;
        let mut far_y = sy;
        let mut far_d = 0i32;
        while let Some((cx, cy)) = q.pop_front() {
            let ci = cy * cw + cx;
            let cd = dist[ci];
            if cd > far_d {
                far_d = cd;
                far_x = cx;
                far_y = cy;
            }
            for oy in -1i32..=1 {
                for ox in -1i32..=1 {
                    if ox == 0 && oy == 0 {
                        continue;
                    }
                    let nx = cx as i32 + ox;
                    let ny = cy as i32 + oy;
                    if nx >= 0 && ny >= 0 && nx < cw as i32 && ny < ch as i32 {
                        let ni = ny as usize * cw + nx as usize;
                        if comp_mask[ni] != 0 && dist[ni] < 0 {
                            dist[ni] = cd + 1;
                            parent[ni] = ci as i32;
                            q.push_back((nx as usize, ny as usize));
                        }
                    }
                }
            }
        }
        (far_x, far_y, parent)
    };

    let (ux, uy, _) = bfs_farthest(seed_x, seed_y);
    let (vx, vy, parent) = bfs_farthest(ux, uy);
    let mut path = Vec::new();
    let mut cur = (vy * cw + vx) as i32;
    let mut guard = 0usize;
    while cur >= 0 && guard <= n {
        let cu = cur as usize;
        let px = cu % cw;
        let py = cu / cw;
        path.push((px as f32, py as f32, edt[cu].max(0.85)));
        cur = parent[cu];
        guard += 1;
    }
    path.reverse();
    path
}

/// 轨道 B：两帧单步增量反演规划器（`fit_delta_strokes`）。
///
/// 针对有步骤对照的示范画（前一步 `prev_rgba` → 当前步 `target_rgba`），
/// 经两阶段相似变换配准（平移 + 旋转 + 等比缩放）与旧墨边界形态学膨胀抑制后，
/// 在大块墨迹内通过 EDT 脊线峰值追踪 + 宽笔包络剥离，用足 `stroke_budget`
/// 提取与真实墨宽匹配的 1..=budget 条宽笔/细笔 `UniversalStrokeIR`。
pub fn fit_delta_strokes(
    prev_rgba: &[u8],
    target_rgba: &[u8],
    img_w: u32,
    img_h: u32,
    req: &FitDeltaStrokesRequest,
) -> FitDeltaStrokesResult {
    let w = img_w as usize;
    let h = img_h as usize;
    let budget = req.stroke_budget.clamp(1, 16);
    let curve_n = req.curve_samples.clamp(4, 32);

    let [rx0, ry0, rw, rh] = if let Some([x, y, bw, bh]) = req.roi_bbox {
        let x0 = (x as usize).min(w.saturating_sub(1));
        let y0 = (y as usize).min(h.saturating_sub(1));
        let w0 = (bw as usize).min(w.saturating_sub(x0));
        let h0 = (bh as usize).min(h.saturating_sub(y0));
        [x0, y0, w0, h0]
    } else {
        [0, 0, w, h]
    };
    let clamped_roi = [rx0 as u32, ry0 as u32, rw as u32, rh as u32];

    if w == 0
        || h == 0
        || rw == 0
        || rh == 0
        || prev_rgba.len() < w * h * 4
        || target_rgba.len() < w * h * 4
    {
        let id_mat = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        return FitDeltaStrokesResult {
            roi_bbox: clamped_roi,
            output_in_prev_frame: req.output_in_prev_frame,
            aligned_shift_px: [0, 0],
            dx: 0.0,
            dy: 0.0,
            angle_deg: 0.0,
            scale: 1.0,
            pivot_xy: [w as f32 * 0.5, h as f32 * 0.5],
            prev_to_target_matrix: id_mat,
            target_to_prev_matrix: id_mat,
            alignment_score: 0.0,
            alignment_confidence: 0.0,
            delta_ink_px: 0,
            paper_luma: 244.0,
            strokes: Vec::new(),
        };
    }

    // 1. 估算宣纸基底亮度与基底 RGB（90% 分位，O(N) select_nth 替代全排序），单次融合扫描计算亮度与感知暗度图
    let total_px = w * h;
    let mut luma_samples = Vec::with_capacity((total_px / 16).max(64));
    let mut idx_s = 0usize;
    while idx_s < total_px {
        let o = idx_s * 4;
        let tl = 0.299 * f32::from(target_rgba[o])
            + 0.587 * f32::from(target_rgba[o + 1])
            + 0.114 * f32::from(target_rgba[o + 2]);
        luma_samples.push((tl, target_rgba[o], target_rgba[o + 1], target_rgba[o + 2]));
        idx_s += 16;
    }
    let (paper_luma, paper_r, paper_g, paper_b) = if !luma_samples.is_empty() {
        let k = ((luma_samples.len() * 90) / 100).min(luma_samples.len() - 1);
        let (_, &mut (l, r, g, b), _) =
            luma_samples.select_nth_unstable_by(k, |a, b| a.0.total_cmp(&b.0));
        (
            l.clamp(160.0, 255.0),
            f32::from(r),
            f32::from(g),
            f32::from(b),
        )
    } else {
        (244.0, 244.0, 240.0, 232.0)
    };
    let inv_paper = 1.0 / paper_luma.max(32.0);
    const INV_CHROMA_NORM: f32 = 1.0 / 320.0;
    const CHROMA_SCALE: f32 = 0.78 * INV_CHROMA_NORM;
    const CHROMA_SCALE_SQ: f32 = CHROMA_SCALE * CHROMA_SCALE;

    let mut target_luma_all = vec![244.0f32; total_px];
    let mut prev_dark = vec![0.0f32; total_px];
    let mut target_dark = vec![0.0f32; total_px];
    let fill_chunk = |p_rgba: &[u8],
                      t_rgba: &[u8],
                      p_out: &mut [f32],
                      t_out: &mut [f32],
                      tl_out: &mut [f32]|
     -> f64 {
        let mut energy = 0.0f64;
        for (i, ((pd_s, td_s), tl_s)) in p_out
            .iter_mut()
            .zip(t_out.iter_mut())
            .zip(tl_out.iter_mut())
            .enumerate()
        {
            let o = i * 4;
            let pr = f32::from(p_rgba[o]);
            let pg = f32::from(p_rgba[o + 1]);
            let pb = f32::from(p_rgba[o + 2]);
            let pl = 0.299 * pr + 0.587 * pg + 0.114 * pb;
            let p_luma_d = ((paper_luma - pl) * inv_paper).clamp(0.0, 1.0);
            let p_dr = pr - paper_r;
            let p_dg = pg - paper_g;
            let p_db = pb - paper_b;
            let p_d2 = p_dr * p_dr + p_dg * p_dg + p_db * p_db;
            let pd = if p_d2 * CHROMA_SCALE_SQ > p_luma_d * p_luma_d {
                (p_d2.sqrt() * INV_CHROMA_NORM).clamp(0.0, 1.0) * 0.78
            } else {
                p_luma_d
            };
            *pd_s = pd;
            energy += f64::from(pd) * f64::from(pd);

            let tr = f32::from(t_rgba[o]);
            let tg = f32::from(t_rgba[o + 1]);
            let tb = f32::from(t_rgba[o + 2]);
            let tl = 0.299 * tr + 0.587 * tg + 0.114 * tb;
            *tl_s = tl;
            let t_luma_d = ((paper_luma - tl) * inv_paper).clamp(0.0, 1.0);
            let t_dr = tr - paper_r;
            let t_dg = tg - paper_g;
            let t_db = tb - paper_b;
            let t_d2 = t_dr * t_dr + t_dg * t_dg + t_db * t_db;
            *td_s = if t_d2 * CHROMA_SCALE_SQ > t_luma_d * t_luma_d {
                (t_d2.sqrt() * INV_CHROMA_NORM).clamp(0.0, 1.0) * 0.78
            } else {
                t_luma_d
            };
        }
        energy
    };
    let prev_ink_energy: f64 = {
        #[cfg(feature = "parallel")]
        {
            if total_px >= 65_536 {
                use rayon::prelude::*;
                const CHUNK_PX: usize = 16_384;
                prev_dark
                    .par_chunks_mut(CHUNK_PX)
                    .zip(target_dark.par_chunks_mut(CHUNK_PX))
                    .zip(target_luma_all.par_chunks_mut(CHUNK_PX))
                    .zip(prev_rgba.par_chunks(CHUNK_PX * 4))
                    .zip(target_rgba.par_chunks(CHUNK_PX * 4))
                    .map(|((((p_out, t_out), tl_out), p_rgba), t_rgba)| {
                        fill_chunk(p_rgba, t_rgba, p_out, t_out, tl_out)
                    })
                    .sum()
            } else {
                fill_chunk(
                    prev_rgba,
                    target_rgba,
                    &mut prev_dark,
                    &mut target_dark,
                    &mut target_luma_all,
                )
            }
        }
        #[cfg(not(feature = "parallel"))]
        {
            fill_chunk(
                prev_rgba,
                target_rgba,
                &mut prev_dark,
                &mut target_dark,
                &mut target_luma_all,
            )
        }
    };

    // 2. 两阶段相似变换配准（平移 + 旋转 + 等比缩放）
    let (dx, dy, angle_deg, scale, align_score) = if prev_ink_energy < 25.0 {
        (0.0, 0.0, 0.0, 1.0, 1.0)
    } else {
        register_similarity_coarse_to_fine(
            &prev_dark,
            &target_dark,
            w,
            h,
            req.max_shift_px,
            req.max_angle_deg,
            req.max_scale_delta,
        )
    };
    let tf = SimilarityTransform::from_params(w, h, dx, dy, angle_deg, scale);

    // 3. 在 ROI 内对齐 prev 与 target，并对旧墨做 2-3px 形态学膨胀抑制以消除边界错位描边伪影
    let d_thresh = req.delta_threshold.clamp(0.03, 0.55);
    let rn = rw * rh;
    let mut prev_roi = vec![0.0f32; rn];
    let mut tgt_roi = vec![0.0f32; rn];
    let mut tgt_luma_roi = vec![paper_luma; rn];
    for ly in 0..rh {
        let gy = ry0 + ly;
        let row_r = ly * rw;
        let row_p = gy * w;
        for lx in 0..rw {
            let gx = rx0 + lx;
            prev_roi[row_r + lx] = prev_dark[row_p + gx];
            let (tx, ty) = tf.map(gx as f32, gy as f32);
            if let Some(td) = sample_bilinear_f32(&target_dark, w, h, tx, ty) {
                tgt_roi[row_r + lx] = td;
            }
            if let Some(tl) = sample_bilinear_f32(&target_luma_all, w, h, tx, ty) {
                tgt_luma_roi[row_r + lx] = tl;
            }
        }
    }

    let has_prev_ink = prev_ink_energy >= 25.0;
    let eff_tol = if !has_prev_ink {
        0usize
    } else {
        let base_tol = req.prev_edge_tolerance_px.min(6) as usize;
        if base_tol > 0
            && (angle_deg.abs() > 0.5 || (scale - 1.0).abs() > 0.01 || align_score < 0.88)
        {
            (base_tol + 1).min(6)
        } else {
            base_tol
        }
    };
    let prev_suppressed = dilate_separable_max(&prev_roi, rw, rh, eff_tol);

    let mut delta_ink = vec![0.0f32; rn];
    let mut raw_mask = vec![0u8; rn];
    for i in 0..rn {
        let diff = (tgt_roi[i] - prev_suppressed[i]).max(0.0);
        if diff >= d_thresh {
            delta_ink[i] = tgt_roi[i].max(diff);
            raw_mask[i] = 1;
        }
    }

    // 3x3 孤立噪点剔除
    let mut mask = vec![0u8; rn];
    let mut delta_ink_px = 0usize;
    for ly in 0..rh {
        for lx in 0..rw {
            let idx = ly * rw + lx;
            if raw_mask[idx] == 0 {
                continue;
            }
            let mut nb = 0u8;
            for oy in -1i32..=1 {
                for ox in -1i32..=1 {
                    if ox == 0 && oy == 0 {
                        continue;
                    }
                    let nx = lx as i32 + ox;
                    let ny = ly as i32 + oy;
                    if nx >= 0 && ny >= 0 && nx < rw as i32 && ny < rh as i32 {
                        nb += raw_mask[ny as usize * rw + nx as usize];
                    }
                }
            }
            if nb >= 2 {
                mask[idx] = 1;
                delta_ink_px += 1;
            }
        }
    }

    let prev_to_target_mat = tf.prev_to_target_matrix();
    let target_to_prev_mat = tf.target_to_prev_matrix();
    let pivot_xy = [r1(tf.cx), r1(tf.cy)];

    if delta_ink_px < 10 {
        return FitDeltaStrokesResult {
            roi_bbox: clamped_roi,
            output_in_prev_frame: req.output_in_prev_frame,
            aligned_shift_px: [dx.round() as i32, dy.round() as i32],
            dx: r2(dx),
            dy: r2(dy),
            angle_deg: r2(angle_deg),
            scale: r3(scale),
            pivot_xy,
            prev_to_target_matrix: prev_to_target_mat,
            target_to_prev_matrix: target_to_prev_mat,
            alignment_score: r3(align_score),
            alignment_confidence: r3(align_score),
            delta_ink_px,
            paper_luma: r2(paper_luma),
            strokes: Vec::new(),
        };
    }

    // 4. 迭代式 EDT 脊线峰值追踪（宽笔）+ 测地线专项通道（细长笔画）+ 紧包围盒加速剥离
    let min_len = req.min_stroke_length_px.max(4.0);
    let mut strokes = Vec::with_capacity(budget);
    let mut work_mask = mask.clone();
    let mut total_delta_mass = 0.0f32;
    let mut active_x0 = rw;
    let mut active_y0 = rh;
    let mut active_x1 = 0usize;
    let mut active_y1 = 0usize;
    for ly in 0..rh {
        let row = ly * rw;
        for lx in 0..rw {
            let idx = row + lx;
            if mask[idx] != 0 {
                total_delta_mass += delta_ink[idx];
                if lx < active_x0 {
                    active_x0 = lx;
                }
                if ly < active_y0 {
                    active_y0 = ly;
                }
                if lx + 1 > active_x1 {
                    active_x1 = lx + 1;
                }
                if ly + 1 > active_y1 {
                    active_y1 = ly + 1;
                }
            }
        }
    }
    if active_x0 >= active_x1 || active_y0 >= active_y1 {
        active_x0 = 0;
        active_y0 = 0;
        active_x1 = rw;
        active_y1 = rh;
    }
    // 记录每个 ROI 像素已被画上的最大近似不透明度，用于大块淡墨壳内的重墨核二阶补笔
    let mut covered_ink = vec![0.0f32; rn];
    let mut visited = vec![0u8; rn];
    let mut q = std::collections::VecDeque::new();

    type ExtractedDeltaStroke = (UniversalStrokeIR, Vec<(f32, f32, f32)>, f32);
    // 内部提取闭包：从给定掩码中按 EDT 脊线追踪一条完整笔画并返回 (IR, 覆盖半径序列)
    let extract_one_stroke = |active_mask: &[u8],
                              covered_ink: &[f32],
                              prefer_dark_only: bool,
                              is_secondary_peel: bool,
                              visited: &mut [u8],
                              q: &mut std::collections::VecDeque<(usize, usize)>|
     -> Option<ExtractedDeltaStroke> {
        for ly in active_y0..active_y1 {
            let row = ly * rw;
            visited[row + active_x0..row + active_x1].fill(0);
        }
        let mut best_score = 0.0f32;
        let mut best_mass = 0.0f32;
        let mut best_pixels: Vec<(usize, usize)> = Vec::new();
        let mut best_bbox = (rw, rh, 0usize, 0usize);
        for ly in active_y0..active_y1 {
            let row = ly * rw;
            for lx in active_x0..active_x1 {
                let start = row + lx;
                if active_mask[start] == 0 || visited[start] != 0 {
                    continue;
                }
                visited[start] = 1;
                q.push_back((lx, ly));
                let mut pixels = Vec::new();
                let mut mass_sum = 0.0f32;
                let mut c_min_x = lx;
                let mut c_min_y = ly;
                let mut c_max_x = lx;
                let mut c_max_y = ly;
                while let Some((cx, cy)) = q.pop_front() {
                    let ci = cy * rw + cx;
                    pixels.push((cx, cy));
                    mass_sum += delta_ink[ci];
                    if cx < c_min_x {
                        c_min_x = cx;
                    }
                    if cy < c_min_y {
                        c_min_y = cy;
                    }
                    if cx > c_max_x {
                        c_max_x = cx;
                    }
                    if cy > c_max_y {
                        c_max_y = cy;
                    }
                    for oy in -1i32..=1 {
                        for ox in -1i32..=1 {
                            if ox == 0 && oy == 0 {
                                continue;
                            }
                            let nx = cx as i32 + ox;
                            let ny = cy as i32 + oy;
                            if nx >= active_x0 as i32
                                && ny >= active_y0 as i32
                                && nx < active_x1 as i32
                                && ny < active_y1 as i32
                            {
                                let ni = ny as usize * rw + nx as usize;
                                if active_mask[ni] != 0 && visited[ni] == 0 {
                                    visited[ni] = 1;
                                    q.push_back((nx as usize, ny as usize));
                                }
                            }
                        }
                    }
                }
                let diag = ((c_max_x - c_min_x) as f32).hypot((c_max_y - c_min_y) as f32);
                let mean_delta = mass_sum / pixels.len().max(1) as f32;
                let is_elongated_thin = pixels.len() >= 10
                    && diag >= min_len * 0.72
                    && (pixels.len() as f32 / diag.max(1.0)) <= 6.5;
                if (pixels.len() >= 14 || is_elongated_thin) && mass_sum > 0.0 {
                    // 对比度显著性排序：高对比细长笔画（前步足/虾须/叶脉）优先于大面积低对比配准漂移残影
                    let rank_score =
                        if is_elongated_thin && diag >= 20.0 && mean_delta >= d_thresh * 1.25 {
                            mass_sum * 3.5 + diag * mean_delta * 6.5
                        } else if is_elongated_thin {
                            mass_sum * 1.8 + diag * 0.85
                        } else if mean_delta < d_thresh * 1.65 {
                            // 轻微配准残差/光照浮灰（低 mean_delta 大块面）降权，防止抢占预算
                            let haze_ratio =
                                (mean_delta / (d_thresh * 1.65).max(1e-4)).clamp(0.18, 1.0);
                            mass_sum * haze_ratio * haze_ratio
                        } else {
                            mass_sum
                        };
                    if rank_score > best_score {
                        best_score = rank_score;
                        best_mass = mass_sum;
                        best_pixels = pixels;
                        best_bbox = (c_min_x, c_min_y, c_max_x, c_max_y);
                    }
                }
            }
        }
        if best_pixels.is_empty() {
            return None;
        }

        // 紧包围盒裁剪（+2px 边距）
        let (min_px, min_py, max_px, max_py) = best_bbox;
        let bbox_diag = ((max_px - min_px) as f32).hypot((max_py - min_py) as f32);
        let bx0 = min_px.saturating_sub(2);
        let by0 = min_py.saturating_sub(2);
        let bx1 = (max_px + 3).min(rw);
        let by1 = (max_py + 3).min(rh);
        let cw = bx1.saturating_sub(bx0).max(1);
        let ch = by1.saturating_sub(by0).max(1);

        let mut comp_mask = vec![0u8; cw * ch];
        for &(px, py) in &best_pixels {
            comp_mask[(py - by0) * cw + (px - bx0)] = 1;
        }
        let edt = chamfer_edt_roi(&comp_mask, cw, ch);

        // 找 EDT 全局最大值作为笔心种子
        let mut seed_x = 0usize;
        let mut seed_y = 0usize;
        let mut peak_r = 0.0f32;
        for &(px, py) in &best_pixels {
            let cx = px - bx0;
            let cy = py - by0;
            let e = edt[cy * cw + cx];
            if e > peak_r {
                peak_r = e;
                seed_x = cx;
                seed_y = cy;
            }
        }
        if peak_r < 0.85 {
            return None;
        }

        let aspect_ratio = bbox_diag / (peak_r * 2.0).max(1.5);
        let is_thin_filament = peak_r <= 3.0 && bbox_diag >= min_len * 0.72 && aspect_ratio >= 2.8;

        // 区分真正向空白宣纸伸出的细长新增笔画（虾须/步足/叶脉）与紧贴旧墨边缘的 1-2px 配准残影细带
        if is_thin_filament
            && (dx.abs() > 0.5
                || dy.abs() > 0.5
                || angle_deg.abs() > 0.1
                || (scale - 1.0).abs() > 0.002)
        {
            let mut hug_cnt = 0usize;
            for &(px, py) in &best_pixels {
                let mut touches_prev = false;
                'nb: for oy in -2i32..=2 {
                    let ny = py as i32 + oy;
                    if ny < 0 || ny >= rh as i32 {
                        continue;
                    }
                    let row = ny as usize * rw;
                    for ox in -2i32..=2 {
                        let nx = px as i32 + ox;
                        if nx >= 0
                            && nx < rw as i32
                            && prev_suppressed[row + nx as usize] > d_thresh * 0.85
                        {
                            touches_prev = true;
                            break 'nb;
                        }
                    }
                }
                if touches_prev {
                    hug_cnt += 1;
                }
            }
            if hug_cnt as f32 / best_pixels.len().max(1) as f32 > 0.72 {
                return None;
            }
        }

        // 二次及以上剥离时：若细长片段紧贴已剥离笔画（covered_ink）边缘，说明是宽笔剥离残留的 1-2px 边皮而非独立细线
        if is_secondary_peel && is_thin_filament {
            let mut cov_hug = 0usize;
            for &(px, py) in &best_pixels {
                let mut touches_cov = false;
                'cnb: for oy in -2i32..=2 {
                    let ny = py as i32 + oy;
                    if ny < 0 || ny >= rh as i32 {
                        continue;
                    }
                    let row = ny as usize * rw;
                    for ox in -2i32..=2 {
                        let nx = px as i32 + ox;
                        if nx >= 0 && nx < rw as i32 && covered_ink[row + nx as usize] > 0.05 {
                            touches_cov = true;
                            break 'cnb;
                        }
                    }
                }
                if touches_cov {
                    cov_hug += 1;
                }
            }
            if cov_hug as f32 / best_pixels.len().max(1) as f32 > 0.65 {
                return None;
            }
        }

        // 二次及以上剥离时过滤宽笔包络边缘残留的紧凑碎角（豁免独立细长新增笔画如前步足/虾须/叶脉）
        if is_secondary_peel
            && !is_thin_filament
            && best_mass < total_delta_mass * 0.035
            && best_pixels.len() < 80
        {
            return None;
        }

        let raw_ridge = if is_thin_filament {
            trace_thin_component_geodesic(&comp_mask, &edt, cw, ch, seed_x, seed_y)
        } else {
            trace_edt_ridge_centerline(&comp_mask, &edt, cw, ch, seed_x, seed_y)
        };
        if raw_ridge.len() < 2 {
            return None;
        }

        let mut cum_len = vec![0.0f32; raw_ridge.len()];
        for i in 1..raw_ridge.len() {
            let ddx = raw_ridge[i].0 - raw_ridge[i - 1].0;
            let ddy = raw_ridge[i].1 - raw_ridge[i - 1].1;
            cum_len[i] = cum_len[i - 1] + (ddx * ddx + ddy * ddy).sqrt();
        }
        let total_len = *cum_len.last().unwrap_or(&0.0);
        let min_len_eff = if is_thin_filament {
            min_len * 0.72
        } else {
            min_len
        };
        if total_len < min_len_eff && peak_r < 3.5 {
            return None;
        }

        let sample_ridge_u = |u: f32| -> (f32, f32, f32, f32, f32) {
            let target_s = u.clamp(0.0, 1.0) * total_len;
            let mut seg = 0usize;
            while seg + 1 < cum_len.len() && cum_len[seg + 1] < target_s {
                seg += 1;
            }
            let next = (seg + 1).min(raw_ridge.len() - 1);
            let span = (cum_len[next] - cum_len[seg]).max(1e-4);
            let t = ((target_s - cum_len[seg]) / span).clamp(0.0, 1.0);
            let x = raw_ridge[seg].0 + (raw_ridge[next].0 - raw_ridge[seg].0) * t;
            let y = raw_ridge[seg].1 + (raw_ridge[next].1 - raw_ridge[seg].1) * t;
            let r = raw_ridge[seg].2 + (raw_ridge[next].2 - raw_ridge[seg].2) * t;
            let tdx = raw_ridge[next].0 - raw_ridge[seg].0;
            let tdy = raw_ridge[next].1 - raw_ridge[seg].1;
            let tlen = (tdx * tdx + tdy * tdy).sqrt().max(1e-4);
            (x, y, r.max(1.0), tdx / tlen, tdy / tlen)
        };

        let pt_count = ((total_len / 14.0).round() as usize).clamp(8, 18);
        let mut pts = Vec::with_capacity(pt_count);
        let mut widths = Vec::with_capacity(pt_count);
        let mut peel_disks: Vec<(f32, f32, f32)> = Vec::with_capacity(pt_count);

        for i in 0..pt_count {
            let u = i as f32 / (pt_count - 1) as f32;
            let (cx, cy, er, tx_dir, ty_dir) = sample_ridge_u(u);
            let nx = -ty_dir;
            let ny = tx_dir;
            let w_px = measure_bilateral_width_in_mask(&comp_mask, cw, ch, cx, cy, nx, ny, er);
            let gx = (rx0 + bx0) as f32 + cx;
            let gy = (ry0 + by0) as f32 + cy;
            pts.push([gx, gy]);
            widths.push(w_px);
            let peel_scale = if i == 0 || i + 1 == pt_count {
                0.72
            } else {
                0.56
            };
            let peel_pad = if i == 0 || i + 1 == pt_count {
                1.5
            } else {
                1.0
            };
            peel_disks.push((
                bx0 as f32 + cx,
                by0 as f32 + cy,
                (w_px * peel_scale + peel_pad).max(2.0),
            ));
        }

        // 轻度拉普拉斯平滑中轴点（保留首尾端位置）
        if pts.len() >= 4 {
            let orig = pts.clone();
            for i in 1..(pts.len() - 1) {
                pts[i][0] = orig[i - 1][0] * 0.20 + orig[i][0] * 0.60 + orig[i + 1][0] * 0.20;
                pts[i][1] = orig[i - 1][1] * 0.20 + orig[i][1] * 0.60 + orig[i + 1][1] * 0.20;
            }
        }

        // 沿笔心实测纵向亮度曲线 luma_curve[] 与墨浓度曲线 ink_curve[]
        let mut luma_curve = Vec::with_capacity(curve_n);
        let mut ink_curve = Vec::with_capacity(curve_n);
        for i in 0..curve_n {
            let u = i as f32 / (curve_n - 1) as f32;
            let (cx, cy, er, _, _) = sample_ridge_u(u);
            let rad = ((er * 0.52).round() as i32).clamp(1, 6);
            let lcx = cx.round() as i32;
            let lcy = cy.round() as i32;
            let mut l_sum = 0.0f32;
            let mut d_sum = 0.0f32;
            let mut cnt = 0usize;
            for oy in -rad..=rad {
                for ox in -rad..=rad {
                    let nlx = lcx + ox;
                    let nly = lcy + oy;
                    if nlx < 0 || nly < 0 || nlx >= cw as i32 || nly >= ch as i32 {
                        continue;
                    }
                    if comp_mask[nly as usize * cw + nlx as usize] == 0 {
                        continue;
                    }
                    let rx = bx0 + nlx as usize;
                    let ry = by0 + nly as usize;
                    let ridx = ry * rw + rx;
                    l_sum += tgt_luma_roi[ridx] / 255.0;
                    d_sum += tgt_roi[ridx];
                    cnt += 1;
                }
            }
            let avg_l = if cnt > 0 { l_sum / cnt as f32 } else { 0.85 };
            let avg_d = if cnt > 0 { d_sum / cnt as f32 } else { 0.15 };
            luma_curve.push(r3(avg_l.clamp(0.0, 1.0)));
            ink_curve.push(r3(avg_d.clamp(0.02, 1.0)));
        }

        // 若尾段明显比首段浓，翻转以符合自然行笔方向
        let head_ink =
            ink_curve[0..3.min(curve_n)].iter().sum::<f32>() / 3.0f32.min(curve_n as f32);
        let tail_ink =
            ink_curve[curve_n.saturating_sub(3)..].iter().sum::<f32>() / 3.0f32.min(curve_n as f32);
        if tail_ink > head_ink + 0.14 {
            pts.reverse();
            widths.reverse();
            luma_curve.reverse();
            ink_curve.reverse();
        }

        let mut sorted_w = widths.clone();
        sorted_w.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let p80_w = sorted_w[(sorted_w.len() * 80) / 100].max(2.0);
        let head_w = widths[0];
        let tail_w = widths[widths.len() - 1];
        let entry_taper_ratio = (head_w / p80_w).clamp(0.08, 1.0);
        let tip_taper_ratio = (tail_w / p80_w).clamp(0.08, 1.0);

        let peak_ink = ink_curve.iter().copied().fold(0.0f32, f32::max);
        let mean_ink = ink_curve.iter().sum::<f32>() / ink_curve.len().max(1) as f32;
        let tail_fade = (ink_curve[0] - ink_curve[curve_n - 1]).clamp(0.0, 1.0);
        // 直接取 target_image 中心脊线中段（15%..85%）的 75% 分位真实墨浓度作为核心浓淡判据，
        // 避免首尾淡晕或上一帧淡墨叠加拉低 opacity / ink_tone 导致重墨虾腹回放发灰
        let mut core_ink_samples: Vec<f32> = ink_curve
            .iter()
            .enumerate()
            .filter(|&(i, _)| {
                let u = i as f32 / (curve_n.saturating_sub(1).max(1)) as f32;
                (0.12..=0.88).contains(&u) || curve_n <= 4
            })
            .map(|(_, &v)| v)
            .collect();
        core_ink_samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let core_ink = if !core_ink_samples.is_empty() {
            core_ink_samples[(core_ink_samples.len() * 75) / 100].max(mean_ink)
        } else {
            peak_ink
        };
        // 归一化纵向墨浓度曲线（峰值为 1.0），防止 ink_tone × opacity × ink_curve 三重乘法把实黑压成浅灰
        let inv_peak_ink = if peak_ink > 0.12 { 1.0 / peak_ink } else { 1.0 };
        let norm_ink_curve: Vec<f32> = ink_curve
            .iter()
            .map(|&v| r3((v * inv_peak_ink).clamp(0.08, 1.0)))
            .collect();

        // 优先从 target_image 中心脊线像素采样真实主色 RGB（再回退到剥离包络最浓像素），避免边缘混入纸白发灰
        let mut r_sum = 0.0f64;
        let mut g_sum = 0.0f64;
        let mut b_sum = 0.0f64;
        let mut col_cnt = 0usize;
        let ridge_cut = (core_ink * 0.72).max(d_thresh);
        for i in 0..curve_n {
            let u = i as f32 / (curve_n - 1) as f32;
            let (cx, cy, _, _, _) = sample_ridge_u(u);
            let rx = (bx0 as f32 + cx).round().clamp(0.0, (rw - 1) as f32) as usize;
            let ry = (by0 as f32 + cy).round().clamp(0.0, (rh - 1) as f32) as usize;
            let ridx = ry * rw + rx;
            if tgt_roi[ridx] >= ridge_cut {
                let (tx, ty) = tf.map((rx0 + rx) as f32, (ry0 + ry) as f32);
                let ix = (tx.round() as i32).clamp(0, w as i32 - 1) as usize;
                let iy = (ty.round() as i32).clamp(0, h as i32 - 1) as usize;
                let o = (iy * w + ix) * 4;
                r_sum += f64::from(target_rgba[o]);
                g_sum += f64::from(target_rgba[o + 1]);
                b_sum += f64::from(target_rgba[o + 2]);
                col_cnt += 1;
            }
        }
        let dark_cut = (peak_ink * 0.72).max(d_thresh);
        let mut dry_white_px = 0usize;
        let mut footprint_px = 0usize;
        for &(lx, ly) in &best_pixels {
            let ridx = ly * rw + lx;
            let d = tgt_roi[ridx];
            footprint_px += 1;
            if col_cnt < 4 && d >= dark_cut {
                let (tx, ty) = tf.map((rx0 + lx) as f32, (ry0 + ly) as f32);
                let ix = (tx.round() as i32).clamp(0, w as i32 - 1) as usize;
                let iy = (ty.round() as i32).clamp(0, h as i32 - 1) as usize;
                let o = (iy * w + ix) * 4;
                r_sum += f64::from(target_rgba[o]);
                g_sum += f64::from(target_rgba[o + 1]);
                b_sum += f64::from(target_rgba[o + 2]);
                col_cnt += 1;
            } else if d < 0.22 {
                dry_white_px += 1;
            }
        }
        let avg_r = if col_cnt > 0 {
            (r_sum / col_cnt as f64).round() as u8
        } else {
            20
        };
        let avg_g = if col_cnt > 0 {
            (g_sum / col_cnt as f64).round() as u8
        } else {
            19
        };
        let avg_b = if col_cnt > 0 {
            (b_sum / col_cnt as f64).round() as u8
        } else {
            18
        };
        let color_hex = format!("#{avg_r:02X}{avg_g:02X}{avg_b:02X}");
        let max_ch = avg_r.max(avg_g).max(avg_b);
        let min_ch = avg_r.min(avg_g).min(avg_b);
        let is_chromatic = max_ch.saturating_sub(min_ch) >= 28;
        let inferred_pigment = if !is_chromatic {
            "ink"
        } else if avg_r > 180 && avg_g > 140 && avg_b < 90 {
            "teng_huang"
        } else if avg_r > 165 && avg_g < 105 && avg_b < 95 {
            "zhu_biao"
        } else if avg_b > avg_r + 22 && avg_g >= avg_r {
            "hua_qing"
        } else if avg_g > avg_r + 18 && avg_g > avg_b + 12 {
            "shi_lv"
        } else {
            "zhe_shi"
        };

        let dry_ratio = (dry_white_px as f32 / footprint_px.max(1) as f32).clamp(0.0, 1.0);
        let dry_brush = if !prefer_dark_only && dry_ratio > 0.22 {
            ((dry_ratio - 0.18) * 1.4).clamp(0.10, 0.72)
        } else {
            0.0
        };
        let splay_boost = if dry_brush > 0.18 && p80_w >= 14.0 {
            (dry_brush * 0.85).clamp(0.0, 0.65)
        } else {
            0.0
        };

        let (brush, ink_tone, blend_mode, water_load, edge_soft, paper_bite, ink_floor_luma) =
            if p80_w <= 10.0 {
                let tone = if core_ink >= 0.70 { "jiao" } else { "nong" };
                ("maobi-langhao", tone, "ink_multiply", 0.30, 0.08, 0.20, 0.0)
            } else if dry_brush >= 0.24 {
                ("maobi-kubi", "nong", "ink_multiply", 0.18, 0.10, 0.36, 0.0)
            } else if core_ink >= 0.70 {
                let b = if p80_w >= 24.0 {
                    "maobi-jianhao"
                } else {
                    "maobi-langhao"
                };
                (b, "jiao", "ink_multiply", 0.34, 0.22, 0.20, 0.0)
            } else if core_ink >= 0.52 {
                let b = if p80_w >= 24.0 {
                    "maobi-jianhao"
                } else {
                    "maobi-langhao"
                };
                (b, "nong", "ink_multiply", 0.40, 0.28, 0.20, 0.0)
            } else if core_ink < 0.34 && p80_w >= 20.0 {
                (
                    "maobi-yanghao-wash",
                    "dan",
                    "ink_wet_merge",
                    0.72,
                    0.65,
                    0.24,
                    0.16,
                )
            } else {
                (
                    "maobi-yanghao-wash",
                    "zhong",
                    "ink_wet_merge",
                    0.56,
                    0.42,
                    0.20,
                    0.04,
                )
            };

        let opacity = if core_ink >= 0.72 {
            (0.90 + (core_ink - 0.72) * 0.35).clamp(0.90, 0.98)
        } else if core_ink >= 0.54 {
            (0.80 + (core_ink - 0.54) * 0.55).clamp(0.80, 0.92)
        } else {
            (peak_ink * 0.55 + core_ink * 0.45).clamp(0.22, 0.84)
        };
        let entry_style = if entry_taper_ratio <= 0.32 {
            "lu_feng"
        } else if entry_taper_ratio >= 0.75 {
            "cang_feng"
        } else {
            "default"
        };
        let (exit_style, lift_fade_length, exit_feather_spread) =
            if tip_taper_ratio >= 0.55 && tail_fade >= 0.25 {
                (
                    "mist_fade",
                    (0.28 + tail_fade * 0.40).clamp(0.25, 0.65),
                    (1.20 + tail_fade * 0.65).clamp(1.0, 1.85),
                )
            } else if tip_taper_ratio <= 0.30 {
                ("chu_feng", 0.18, 1.0)
            } else {
                ("default", 0.20, 1.0)
            };

        // 若调用方要求输出到 target_image 坐标系，将 prev 坐标系点集与笔宽前向映射至 target_image
        let out_scale = if req.output_in_prev_frame {
            1.0
        } else {
            tf.scale
        };
        let out_pts: Vec<[f32; 2]> = if req.output_in_prev_frame {
            pts
        } else {
            pts.into_iter()
                .map(|p| {
                    let (tx, ty) = tf.map(p[0], p[1]);
                    [tx, ty]
                })
                .collect()
        };
        let out_widths: Vec<f32> = widths
            .into_iter()
            .map(|w_px| (w_px * out_scale).max(1.2))
            .collect();
        let out_p80_w = (p80_w * out_scale).max(1.5);

        let pts_json: Vec<serde_json::Value> = out_pts
            .iter()
            .zip(out_widths.iter())
            .map(|(p, &w_px)| {
                serde_json::json!({
                    "x": r1(p[0]),
                    "y": r1(p[1]),
                    "width": r1(w_px),
                    "pressure": r2((w_px / out_p80_w).clamp(0.15, 1.0)),
                })
            })
            .collect();

        let mut params = serde_json::json!({
            "brush": brush,
            "size": r2(out_p80_w),
            "ink_tone": ink_tone,
            "color": color_hex,
            "opacity": r2(opacity),
            "blend_mode": blend_mode,
            "ink_floor_luma": r2(ink_floor_luma),
            "entry_style": entry_style,
            "exit_style": exit_style,
            "entry_taper_ratio": r2(entry_taper_ratio),
            "tip_taper_ratio": r2(tip_taper_ratio),
            "lift_fade_length": r2(lift_fade_length),
            "exit_feather_spread": r2(exit_feather_spread),
            "pigment_type": inferred_pigment,
            "ink_curve": norm_ink_curve,
            "dry_brush": r2(dry_brush),
            "splay_boost": r2(splay_boost),
            "edge_soft": r2(edge_soft),
            "paper_bite": r2(paper_bite),
            "bristle_physics": true,
            "points": pts_json,
        });
        if let Some(lid) = req.layer_id.as_deref() {
            if let Some(obj) = params.as_object_mut() {
                obj.insert("layer_id".to_string(), serde_json::json!(lid));
            }
        }

        let ir = UniversalStrokeIR {
            stroke_index: 0,
            brush: brush.to_string(),
            ink_tone: ink_tone.to_string(),
            color: color_hex,
            opacity: r2(opacity),
            blend_mode: blend_mode.to_string(),
            ink_floor_luma: r2(ink_floor_luma),
            size_px: r2(out_p80_w),
            points: out_pts.into_iter().map(|p| [r1(p[0]), r1(p[1])]).collect(),
            widths: out_widths.into_iter().map(r1).collect(),
            luma_curve,
            ink_curve,
            entry_style: entry_style.to_string(),
            exit_style: exit_style.to_string(),
            entry_taper_ratio: r2(entry_taper_ratio),
            tip_taper_ratio: r2(tip_taper_ratio),
            lift_fade_length: r2(lift_fade_length),
            exit_feather_spread: r2(exit_feather_spread),
            dry_brush: r2(dry_brush),
            splay_boost: r2(splay_boost),
            edge_soft: r2(edge_soft),
            paper_bite: r2(paper_bite),
            water_load: r2(water_load),
            area_px: footprint_px,
            pigment_type: inferred_pigment.to_string(),
            is_chromatic,
            params,
        };
        Some((ir, peel_disks, opacity))
    };

    // 主循环：按 EDT 脊线逐笔剥离残差掩码，直到用足预算或残差覆盖完毕
    while strokes.len() < budget {
        let Some((mut ir, peel_disks, op)) = extract_one_stroke(
            &work_mask,
            &covered_ink,
            false,
            !strokes.is_empty(),
            &mut visited,
            &mut q,
        ) else {
            break;
        };
        // 从 work_mask 剥离当前笔画宽笔包络，并更新 covered_ink
        for &(cx, cy, rad) in &peel_disks {
            let r_i = rad.ceil() as i32;
            let r2 = rad * rad;
            let x_lo = (cx.round() as i32 - r_i).max(0) as usize;
            let x_hi = (cx.round() as i32 + r_i).min(rw as i32 - 1) as usize;
            let y_lo = (cy.round() as i32 - r_i).max(0) as usize;
            let y_hi = (cy.round() as i32 + r_i).min(rh as i32 - 1) as usize;
            for yy in y_lo..=y_hi {
                let dy = yy as f32 - cy;
                let row = yy * rw;
                for xx in x_lo..=x_hi {
                    let dx = xx as f32 - cx;
                    if dx * dx + dy * dy <= r2 {
                        let idx = row + xx;
                        work_mask[idx] = 0;
                        if op > covered_ink[idx] {
                            covered_ink[idx] = op;
                        }
                    }
                }
            }
        }
        ir.stroke_index = strokes.len();
        strokes.push(ir);
    }

    // 二阶重墨核补笔：若大面积淡墨块内含明显未压深的重墨核（如虾头重墨眼/首节虾腹）且仍有剩余预算，补抽重墨核
    if strokes.len() < budget {
        let mut dark_core_mask = vec![0u8; rn];
        let mut dark_core_px = 0usize;
        for i in 0..rn {
            if mask[i] != 0 && delta_ink[i] >= 0.60 && covered_ink[i] < 0.50 {
                dark_core_mask[i] = 1;
                dark_core_px += 1;
            }
        }
        if dark_core_px >= 40 {
            while strokes.len() < budget {
                let Some((mut ir, peel_disks, _)) = extract_one_stroke(
                    &dark_core_mask,
                    &covered_ink,
                    true,
                    false,
                    &mut visited,
                    &mut q,
                ) else {
                    break;
                };
                for &(cx, cy, rad) in &peel_disks {
                    let r_i = rad.ceil() as i32;
                    let r2 = rad * rad;
                    let x_lo = (cx.round() as i32 - r_i).max(0) as usize;
                    let x_hi = (cx.round() as i32 + r_i).min(rw as i32 - 1) as usize;
                    let y_lo = (cy.round() as i32 - r_i).max(0) as usize;
                    let y_hi = (cy.round() as i32 + r_i).min(rh as i32 - 1) as usize;
                    for yy in y_lo..=y_hi {
                        let dy = yy as f32 - cy;
                        let row = yy * rw;
                        for xx in x_lo..=x_hi {
                            let dx = xx as f32 - cx;
                            if dx * dx + dy * dy <= r2 {
                                dark_core_mask[row + xx] = 0;
                            }
                        }
                    }
                }
                ir.stroke_index = strokes.len();
                strokes.push(ir);
            }
        }
    }

    FitDeltaStrokesResult {
        roi_bbox: clamped_roi,
        output_in_prev_frame: req.output_in_prev_frame,
        aligned_shift_px: [dx.round() as i32, dy.round() as i32],
        dx: r2(dx),
        dy: r2(dy),
        angle_deg: r2(angle_deg),
        scale: r3(scale),
        pivot_xy,
        prev_to_target_matrix: prev_to_target_mat,
        target_to_prev_matrix: target_to_prev_mat,
        alignment_score: r3(align_score),
        alignment_confidence: r3(align_score),
        delta_ink_px,
        paper_luma: r2(paper_luma),
        strokes,
    }
}
