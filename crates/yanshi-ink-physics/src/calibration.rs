//! 国画水墨启发式试笔校准、多笔联合反推与 3 层叠墨（积墨/破墨）联合反推模块。
//!
//! 基于 `yanshi_core::calibration` 通用求解器，提供纯 Rust、跨平台逐位确定性的宣纸水墨沙盒：
//! - **单笔试笔校准**（`calibrate_ink_single`）
//! - **多笔联合反推**（`calibrate_ink_multi_stroke`，消除细淡笔的参数多解并提升新笔画泛化）
//! - **3 层真实叠墨联合反推**（`invert_ink_3layer`：底层淡湿底染 + 中层湿墨破墨 + 顶层焦墨枯笔飞白）

use serde::{Deserialize, Serialize};
use yanshi_core::calibration::{
    alternating_layer_optimize, heuristic_optimize, loss_to_score, perceptual_field_loss,
    BrushReflexRecipe, CalibrationConfig, CalibrationTarget, ParamBound,
};

/// 6 维国画水墨毛笔物理参数边界。
pub const INK_PARAM_BOUNDS: [ParamBound; 6] = [
    ParamBound::new("ink_load", 0.12, 1.00),
    ParamBound::new("water", 0.05, 0.95),
    ParamBound::new("bristle_split", 0.00, 1.00),
    ParamBound::new("radius", 3.5, 24.0),
    ParamBound::new("speed", 0.15, 1.00),
    ParamBound::new("pressure", 0.25, 1.00),
];

/// 5 维单层叠墨参数边界（固定中等按压，适合 3 层共 15 维交替反推）。
pub const INK_LAYER_BOUNDS: [ParamBound; 5] = [
    ParamBound::new("ink_load", 0.12, 1.00),
    ParamBound::new("water", 0.05, 0.95),
    ParamBound::new("bristle_split", 0.00, 1.00),
    ParamBound::new("radius", 4.0, 26.0),
    ParamBound::new("speed", 0.15, 1.00),
];

/// 国画常见目标笔墨风格预设。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InkTargetStyle {
    /// 焦墨枯笔飞白（苍松、枯枝、山石皴擦）。
    FeibaiDry,
    /// 浓墨湿染（泼墨巨石、重墨荷叶）。
    WetWash,
    /// 淡墨云雾（远山虚染、烟岚）。
    MistyDistant,
    /// 中锋锐利（竹叶、兰叶劲撇）。
    CrispBamboo,
}

impl InkTargetStyle {
    /// 按名称解析预设风格。
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "feibai_dry" | "dry" | "feibai" => Some(Self::FeibaiDry),
            "wet_wash" | "wet" | "boulder" => Some(Self::WetWash),
            "misty_distant" | "misty" | "distant" => Some(Self::MistyDistant),
            "crisp_bamboo" | "crisp_tip" | "bamboo" => Some(Self::CrispBamboo),
            _ => None,
        }
    }

    /// 该风格对应的参考物理笔刷真值（供无外部参考图时的自校准试笔使用）。
    #[must_use]
    pub const fn reference_params(self) -> [f32; 6] {
        match self {
            Self::FeibaiDry => [0.94, 0.10, 0.84, 13.0, 0.85, 0.72],
            Self::WetWash => [0.88, 0.78, 0.18, 16.0, 0.32, 0.85],
            Self::MistyDistant => [0.30, 0.82, 0.08, 19.0, 0.30, 0.65],
            Self::CrispBamboo => [0.92, 0.11, 0.10, 7.5, 0.72, 0.62],
        }
    }
}

/// 国画水墨 6 维物理笔刷配方。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct InkBrushParams {
    /// 载墨浓淡（`0.12` 极淡 .. `1.0` 焦黑）。
    pub ink_load: f32,
    /// 含水量（`0.05` 极枯 .. `0.95` 泼墨大湿）。
    pub water: f32,
    /// 散锋飞白度（`0.0` 聚锋 .. `1.0` 散锋枯笔）。
    pub bristle_split: f32,
    /// 笔腹半径（像素）。
    pub radius: f32,
    /// 运笔速度（`0.15` 慢洇 .. `1.0` 疾扫）。
    pub speed: f32,
    /// 按压力度（`0.25` 轻提 .. `1.0` 重按）。
    pub pressure: f32,
}

impl InkBrushParams {
    /// 从 6 维切片构造。
    #[must_use]
    pub fn from_slice(v: &[f32]) -> Self {
        Self {
            ink_load: v.first().copied().unwrap_or(0.65),
            water: v.get(1).copied().unwrap_or(0.40),
            bristle_split: v.get(2).copied().unwrap_or(0.20),
            radius: v.get(3).copied().unwrap_or(11.0),
            speed: v.get(4).copied().unwrap_or(0.55),
            pressure: v.get(5).copied().unwrap_or(0.68),
        }
    }

    /// 转为 6 维数组。
    #[must_use]
    pub const fn to_array(self) -> [f32; 6] {
        [
            self.ink_load,
            self.water,
            self.bristle_split,
            self.radius,
            self.speed,
            self.pressure,
        ]
    }

    /// 转为通用 `BrushReflexRecipe` 以便跨分辨率复用与 JSON 存储。
    #[must_use]
    pub fn to_reflex_recipe(self, name: &str, reference_canvas_px: u32, score: f32) -> BrushReflexRecipe {
        BrushReflexRecipe {
            name: name.to_owned(),
            medium: "chinese_ink".to_owned(),
            reference_canvas_px,
            params: vec![
                ("ink_load".into(), self.ink_load),
                ("water".into(), self.water),
                ("bristle_split".into(), self.bristle_split),
                ("radius".into(), self.radius),
                ("speed".into(), self.speed),
                ("pressure".into(), self.pressure),
            ],
            score,
        }
    }
}

/// 沙盒试笔路径类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxStrokeKind {
    /// 兰叶急撇（中等曲率 + 两端提笔收锋）。
    OrchidSweep,
    /// 重按顿挫折钩（检验粗笔按压与浓湿洇边）。
    HeavyHook,
    /// 细锋竹叶（检验极细笔触与聚锋锐边）。
    ThinBamboo,
}

/// 在 `w × h` 生宣局部沙盒中渲染一条多笔毫物理水墨笔触，返回单通道墨量场（`0.0..=1.0`）。
#[must_use]
pub fn simulate_ink_stroke_field(
    w: usize,
    h: usize,
    kind: SandboxStrokeKind,
    params: InkBrushParams,
    speed_mult: f32,
    pressure_mult: f32,
) -> Vec<f32> {
    let mut ink = vec![0.0f32; w * h];
    let steps = 48usize;
    let bristles = 7usize;
    let eff_speed = (params.speed * speed_mult).clamp(0.10, 1.20);
    let eff_press = (params.pressure * pressure_mult).clamp(0.15, 1.20);
    let dryness = libm::powf((1.0 - params.water).clamp(0.0, 1.0), 1.15);
    let skip_drive = dryness * eff_speed * params.bristle_split;
    let r_eff = params.radius * (0.60 + 0.55 * eff_press) * (0.85 + 0.35 * params.water);

    for s in 0..steps {
        let u = s as f32 / (steps - 1) as f32;
        let (cx, cy, nx, ny, taper) = sample_trajectory(kind, w as f32, h as f32, u);
        let r_cur = (r_eff * taper).max(1.2);

        for b in 0..bristles {
            let bf = (b as f32 / (bristles - 1) as f32) * 2.0 - 1.0;
            let ch_starve = 0.5 * (libm::sinf(b as f32 * 2.13 + 0.7) * 0.5 + 0.5) + 0.5 * bf.abs();
            let valley = 0.5 + 0.5 * libm::sinf(s as f32 * 0.41 + b as f32 * 1.87);
            if 0.58 * ch_starve + 0.42 * valley < skip_drive * 0.88 {
                continue;
            }
            let spread = r_cur * (0.62 + 0.36 * params.bristle_split);
            let bx = cx + nx * bf * spread;
            let by = cy + ny * bf * spread;
            let br = ((r_cur / bristles as f32) * (0.95 + 1.45 * params.water)).max(1.0);
            let density = (0.50 + 0.50 * eff_press) * (1.0 - 0.25 * bf.abs());

            let x0 = (bx - br * 1.3).floor().max(0.0) as usize;
            let x1 = (bx + br * 1.3).ceil().min((w - 1) as f32) as usize;
            let y0 = (by - br * 1.3).floor().max(0.0) as usize;
            let y1 = (by + br * 1.3).ceil().min((h - 1) as f32) as usize;
            for py in y0..=y1 {
                for px in x0..=x1 {
                    let dx = px as f32 - bx;
                    let dy = py as f32 - by;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d < br * 1.3 {
                        let fall = 1.0 - d / (br * 1.3);
                        let idx = py * w + px;
                        ink[idx] = (ink[idx] + density * fall * 0.85).min(1.0);
                    }
                }
            }
        }
    }

    // Wet capillary bloom diffusion on raw Xuan paper
    let bleed_passes = ((params.water * params.water * 10.0).round() as usize).min(10);
    if bleed_passes > 0 {
        let k = (0.45 * params.water).clamp(0.05, 0.48);
        let mut scratch = vec![0.0f32; w * h];
        for _ in 0..bleed_passes {
            scratch.copy_from_slice(&ink);
            for y in 1..(h - 1) {
                for x in 1..(w - 1) {
                    let i = y * w + x;
                    let avg = 0.25 * (scratch[i - 1] + scratch[i + 1] + scratch[i - w] + scratch[i + w]);
                    ink[i] = (scratch[i] * (1.0 - k) + avg * k).min(1.0);
                }
            }
        }
    }

    for v in &mut ink {
        *v = (*v * params.ink_load).clamp(0.0, 0.97);
    }
    ink
}

/// 3 层 Beer-Lambert + 湿碰湿叠墨渲染（淡湿底染 + 湿墨破墨 + 焦墨飞白），返回合成墨量场与每层 ROI 掩码。
#[must_use]
pub fn simulate_ink_3layer_field(w: usize, h: usize, p15: &[f32]) -> Vec<f32> {
    let kinds = [
        SandboxStrokeKind::OrchidSweep,
        SandboxStrokeKind::HeavyHook,
        SandboxStrokeKind::ThinBamboo,
    ];
    let mut trans = vec![1.0f32; w * h];
    let mut paper_wet = 0.0f32;

    for li in 0..3 {
        let base = li * 5;
        let raw_water = p15.get(base + 1).copied().unwrap_or(0.4);
        let eff_water = (raw_water + 0.12 * paper_wet * (1.0 - li as f32 * 0.35)).clamp(0.05, 0.95);
        let bp = InkBrushParams {
            ink_load: p15.get(base).copied().unwrap_or(0.5),
            water: eff_water,
            bristle_split: p15.get(base + 2).copied().unwrap_or(0.2),
            radius: p15.get(base + 3).copied().unwrap_or(12.0),
            speed: p15.get(base + 4).copied().unwrap_or(0.5),
            pressure: 0.78,
        };
        let layer = simulate_ink_stroke_field(w, h, kinds[li], bp, 1.0, 1.0);
        let absorb = if li == 2 { 0.94 } else { 0.88 };
        let mut wet_sum = 0.0f32;
        for i in 0..(w * h) {
            trans[i] *= 1.0 - layer[i] * absorb;
            wet_sum += layer[i] * eff_water;
        }
        paper_wet = (wet_sum / (w * h) as f32).clamp(0.0, 1.0);
    }

    trans.into_iter().map(|t| (1.0 - t).clamp(0.0, 0.97)).collect()
}

/// 生成某条沙盒轨迹的局部 ROI 防抹除掩码。
#[must_use]
pub fn stroke_roi_mask(w: usize, h: usize, kind: SandboxStrokeKind, half_width: f32) -> Vec<bool> {
    let mut mask = vec![false; w * h];
    let steps = 48usize;
    let r2 = half_width * half_width;
    for s in 0..steps {
        let u = s as f32 / (steps - 1) as f32;
        let (cx, cy, _, _, _) = sample_trajectory(kind, w as f32, h as f32, u);
        let x0 = (cx - half_width).floor().max(0.0) as usize;
        let x1 = (cx + half_width).ceil().min((w - 1) as f32) as usize;
        let y0 = (cy - half_width).floor().max(0.0) as usize;
        let y1 = (cy + half_width).ceil().min((h - 1) as f32) as usize;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let dx = px as f32 - cx;
                let dy = py as f32 - cy;
                if dx * dx + dy * dy <= r2 {
                    mask[py * w + px] = true;
                }
            }
        }
    }
    mask
}

/// 单笔试笔校准结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InkCalibrationOutput {
    /// 反推得到的 6 维国画笔刷参数。
    pub params: InkBrushParams,
    /// 还原评分（`0..=100`）。
    pub score: f32,
    /// 实际试笔次数。
    pub trials_used: usize,
    /// 可复用极简条件反射配方。
    pub reflex_recipe: BrushReflexRecipe,
}

/// 单笔或 3 笔联合启发式校准（`multi_stroke = true` 时同时联合拟合轻细、重按、顿折 3 笔消除参数多解）。
#[must_use]
pub fn calibrate_ink_brush(
    target_field_primary: &[f32],
    target_fields_extra: Option<(&[f32], &[f32])>,
    w: usize,
    h: usize,
    recipe_name: &str,
    cfg: CalibrationConfig,
) -> InkCalibrationOutput {
    struct InkTarget<'a> {
        w: usize,
        h: usize,
        gt1: &'a [f32],
        extra: Option<(&'a [f32], &'a [f32])>,
    }

    impl CalibrationTarget for InkTarget<'_> {
        fn param_bounds(&self) -> &[ParamBound] {
            &INK_PARAM_BOUNDS
        }
        fn evaluate(&self, params: &[f32]) -> f32 {
            let bp = InkBrushParams::from_slice(params);
            let p1 = simulate_ink_stroke_field(self.w, self.h, SandboxStrokeKind::OrchidSweep, bp, 1.0, 1.0);
            let l1 = perceptual_field_loss(&p1, self.gt1, self.w, self.h, None);
            if let Some((gt2, gt3)) = self.extra {
                let p2 = simulate_ink_stroke_field(self.w, self.h, SandboxStrokeKind::HeavyHook, bp, 0.75, 1.15);
                let p3 = simulate_ink_stroke_field(self.w, self.h, SandboxStrokeKind::ThinBamboo, bp, 1.15, 0.75);
                let l2 = perceptual_field_loss(&p2, gt2, self.w, self.h, None);
                let l3 = perceptual_field_loss(&p3, gt3, self.w, self.h, None);
                (l1 + l2 + l3) / 3.0
            } else {
                l1
            }
        }
    }

    let target = InkTarget {
        w,
        h,
        gt1: target_field_primary,
        extra: target_fields_extra,
    };
    let res = heuristic_optimize(&target, cfg);
    let bp = InkBrushParams::from_slice(&res.params);
    InkCalibrationOutput {
        params: bp,
        score: res.score,
        trials_used: res.trials_used,
        reflex_recipe: bp.to_reflex_recipe(recipe_name, w as u32, res.score),
    }
}

/// 3 层真实叠墨（底染 + 破墨 + 焦墨飞白）15 维参数交替启发式联合反推（含局部 ROI 防抹除）。
#[must_use]
pub fn invert_ink_3layer(
    gt_composite: &[f32],
    w: usize,
    h: usize,
    rounds: usize,
    trials_per_layer: usize,
    seed: u64,
) -> (Vec<InkBrushParams>, f32, usize) {
    let rois = [
        stroke_roi_mask(w, h, SandboxStrokeKind::OrchidSweep, 14.0),
        stroke_roi_mask(w, h, SandboxStrokeKind::HeavyHook, 14.0),
        stroke_roi_mask(w, h, SandboxStrokeKind::ThinBamboo, 12.0),
    ];
    let init = vec![
        0.55, 0.50, 0.20, 14.0, 0.50,
        0.55, 0.50, 0.20, 14.0, 0.50,
        0.55, 0.50, 0.20, 14.0, 0.50,
    ];
    let res = alternating_layer_optimize(
        &INK_LAYER_BOUNDS,
        3,
        &init,
        rounds,
        trials_per_layer,
        seed,
        |li, all15| {
            let pred = simulate_ink_3layer_field(w, h, all15);
            perceptual_field_loss(&pred, gt_composite, w, h, Some(&rois[li]))
        },
    );
    let final_pred = simulate_ink_3layer_field(w, h, &res.params);
    let final_score = loss_to_score(perceptual_field_loss(&final_pred, gt_composite, w, h, None));
    let mut layers = Vec::with_capacity(3);
    for li in 0..3 {
        let base = li * 5;
        layers.push(InkBrushParams {
            ink_load: res.params[base],
            water: res.params[base + 1],
            bristle_split: res.params[base + 2],
            radius: res.params[base + 3],
            speed: res.params[base + 4],
            pressure: 0.78,
        });
    }
    (layers, final_score, res.trials_used)
}

fn sample_trajectory(kind: SandboxStrokeKind, w: f32, h: f32, u: f32) -> (f32, f32, f32, f32, f32) {
    let pi = core::f32::consts::PI;
    let (cx, cy, tx, ty, taper) = match kind {
        SandboxStrokeKind::OrchidSweep => {
            let x = w * (0.14 + 0.72 * u);
            let y = h * (0.76 - 0.50 * u - 0.14 * libm::sinf(u * pi));
            let dx = 0.72 * w;
            let dy = -0.50 * h - 0.14 * pi * libm::cosf(u * pi) * h;
            let t = (u / 0.14).min(1.0) * ((1.0 - u) / 0.22).min(1.0);
            (x, y, dx, dy, t.max(0.18))
        }
        SandboxStrokeKind::HeavyHook => {
            if u < 0.55 {
                let s = u / 0.55;
                let x = w * (0.18 + 0.58 * s);
                let y = h * (0.28 + 0.10 * libm::sinf(u * pi));
                (x, y, 0.58 * w, 0.10 * h, 0.72)
            } else {
                let s = (u - 0.55) / 0.45;
                let x = w * (0.76 - 0.28 * s);
                let y = h * (0.34 + 0.48 * s);
                (x, y, -0.28 * w, 0.48 * h, (0.95 - 0.55 * s).max(0.22))
            }
        }
        SandboxStrokeKind::ThinBamboo => {
            let x = w * (0.16 + 0.68 * u);
            let y = h * (0.24 + 0.54 * u);
            let t = libm::powf(libm::sinf(u * pi).max(0.0), 0.75) * 0.68;
            (x, y, 0.68 * w, 0.54 * h, t.max(0.14))
        }
    };
    let len = (tx * tx + ty * ty).sqrt().max(1e-4);
    (cx, cy, -ty / len, tx / len, taper)
}


// ============================================================================
// 书法留白章法与印章位自动排版（optimize_calligraphy_layout）
// ============================================================================

/// 书法题诗排版结果（含自动预留的落款印章安全区）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalligraphyLayoutResult {
    /// 题诗区域右上角 X（像素）。
    pub right_x: f32,
    /// 题诗区域顶部 Y（像素）。
    pub top_y: f32,
    /// 推荐单字字号（像素）。
    pub font_px: f32,
    /// 列间距倍率。
    pub col_gap_mult: f32,
    /// 题诗包围盒 `[x0, y0, x1, y1]`（含底部预留印章位）。
    pub bbox: [f32; 4],
    /// 压景重叠率（`0.0` 表示严格零压景）。
    pub overlap_ratio: f32,
    /// 距最近墨迹的安全留白距离（像素）。
    pub min_clearance_px: f32,
    /// 综合章法评分（`0..=100`）。
    pub score: f32,
}

/// 在 `w × h` 二值墨迹掩码（`true` = 已画墨迹，`false` = 干净宣纸留白）上，
/// 启发式搜索最佳竖排题诗落位（2-pass Chamfer 距离场 + 严格零压景 + 上天留白 + 印章位预留 + 重心平衡）。
#[must_use]
pub fn optimize_calligraphy_layout(
    ink_mask: &[bool],
    w: usize,
    h: usize,
    num_cols: usize,
    chars_per_col: usize,
    trials: usize,
    seed: u64,
) -> CalligraphyLayoutResult {
    let cols = num_cols.max(1) as f32;
    let rows = chars_per_col.max(1) as f32;

    let mut sum_x = 0.0f32;
    let mut cnt = 0.0f32;
    for y in 0..h {
        for x in 0..w {
            if ink_mask[y * w + x] {
                sum_x += x as f32;
                cnt += 1.0;
            }
        }
    }
    let ink_cx = if cnt > 0.0 {
        (sum_x / cnt) / w.max(1) as f32
    } else {
        0.5
    };
    let ideal_x = if ink_cx < 0.5 { 0.80 } else { 0.22 };

    let mut dist = vec![999.0f32; w * h];
    for i in 0..(w * h) {
        if ink_mask[i] {
            dist[i] = 0.0;
        }
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut d = dist[i];
            if x > 0 {
                d = d.min(dist[i - 1] + 1.0);
            }
            if y > 0 {
                d = d.min(dist[i - w] + 1.0);
            }
            dist[i] = d;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            let mut d = dist[i];
            if x + 1 < w {
                d = d.min(dist[i + 1] + 1.0);
            }
            if y + 1 < h {
                d = d.min(dist[i + w] + 1.0);
            }
            dist[i] = d;
        }
    }

    let min_font = (w.min(h) as f32 * 0.032).clamp(8.0, 40.0);
    let max_font = (w.min(h) as f32 * 0.075).clamp(min_font + 4.0, 64.0);
    let target_font = (min_font + max_font) * 0.48;

    let bounds = [
        ParamBound::new("right_x_frac", 0.16, 0.95),
        ParamBound::new("top_y_frac", 0.04, 0.52),
        ParamBound::new("font_px", min_font, max_font),
        ParamBound::new("col_gap_mult", 0.35, 0.85),
    ];

    struct CalligTarget<'a> {
        ink_mask: &'a [bool],
        dist: &'a [f32],
        w: usize,
        h: usize,
        cols: f32,
        rows: f32,
        ideal_x: f32,
        target_font: f32,
        bounds: [ParamBound; 4],
    }

    impl CalligTarget<'_> {
        fn inspect(&self, p: &[f32]) -> (f32, [f32; 4], f32, f32) {
            let rx = p[0] * self.w as f32;
            let ty = p[1] * self.h as f32;
            let fpx = p[2];
            let gap = fpx * p[3];
            let bw = fpx * self.cols + gap * (self.cols - 1.0).max(0.0);
            let bh = fpx * (self.rows * 1.05 + 1.15);
            let x0 = rx - bw;
            let y0 = ty;
            let x1 = rx;
            let y1 = ty + bh;
            let margin = (self.w.min(self.h) as f32 * 0.03).max(4.0);
            if x0 < margin
                || y0 < margin
                || x1 > self.w as f32 - margin
                || y1 > self.h as f32 - margin
            {
                return (10.0, [x0, y0, x1, y1], 1.0, 0.0);
            }

            let ix0 = x0.floor() as usize;
            let ix1 = (x1.ceil() as usize).min(self.w);
            let iy0 = y0.floor() as usize;
            let iy1 = (y1.ceil() as usize).min(self.h);
            let mut hits = 0usize;
            let mut total = 0usize;
            let mut min_clr = 999.0f32;
            for py in iy0..iy1 {
                for px in ix0..ix1 {
                    let idx = py * self.w + px;
                    if self.ink_mask[idx] {
                        hits += 1;
                    }
                    min_clr = min_clr.min(self.dist[idx]);
                    total += 1;
                }
            }
            let overlap = if total > 0 {
                hits as f32 / total as f32
            } else {
                1.0
            };
            let target_clr = (self.w.min(self.h) as f32 * 0.035).max(4.0);
            let clr_pen = ((target_clr - min_clr).max(0.0)) / target_clr;
            let bal_err = ((x0 + x1) * 0.5 / self.w as f32 - self.ideal_x).abs();
            let size_err = (fpx - self.target_font).abs() / self.target_font.max(1.0);
            let sky_pen = (y0 / self.h as f32 - 0.28).max(0.0);
            let loss = overlap * 25.0 + clr_pen * 1.6 + bal_err * 0.35 + size_err * 0.20 + sky_pen * 1.1;
            (loss, [x0, y0, x1, y1], overlap, min_clr)
        }
    }

    impl CalibrationTarget for CalligTarget<'_> {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, params: &[f32]) -> f32 {
            self.inspect(params).0
        }
    }

    let target = CalligTarget {
        ink_mask,
        dist: &dist,
        w,
        h,
        cols,
        rows,
        ideal_x,
        target_font,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(140),
            lhs_samples: 0,
            generations: 6,
            seed,
        },
    );
    let (_, bbox, overlap, min_clr) = target.inspect(&res.params);
    CalligraphyLayoutResult {
        right_x: res.params[0] * w as f32,
        top_y: res.params[1] * h as f32,
        font_px: res.params[2],
        col_gap_mult: res.params[3],
        bbox,
        overlap_ratio: overlap,
        min_clearance_px: min_clr,
        score: res.score,
    }
}

// ============================================================================
// KM8 8 波段光谱矿物颜料配比反推（带 L1 稀疏主配方约束）
// ============================================================================

/// 5 种经典国画矿物/植物颜料名称。
pub const KM8_PIGMENT_NAMES: [&str; 5] = ["花青", "石绿", "石青", "赭石", "朱砂"];

const KM8_REFLECTANCE: [[f32; 8]; 5] = [
    [0.18, 0.24, 0.28, 0.20, 0.10, 0.06, 0.05, 0.07],
    [0.12, 0.22, 0.48, 0.56, 0.42, 0.18, 0.10, 0.08],
    [0.42, 0.52, 0.36, 0.16, 0.07, 0.05, 0.06, 0.08],
    [0.08, 0.10, 0.14, 0.20, 0.32, 0.46, 0.52, 0.54],
    [0.07, 0.07, 0.08, 0.10, 0.24, 0.62, 0.78, 0.80],
];

const SPEC_TO_RGB: [[f32; 3]; 8] = [
    [0.08 / 1.06, 0.02 / 1.06, 0.38 / 1.04],
    [0.02 / 1.06, 0.08 / 1.06, 0.42 / 1.04],
    [0.00 / 1.06, 0.24 / 1.06, 0.20 / 1.04],
    [0.04 / 1.06, 0.38 / 1.06, 0.04 / 1.04],
    [0.18 / 1.06, 0.24 / 1.06, 0.00 / 1.04],
    [0.36 / 1.06, 0.08 / 1.06, 0.00 / 1.04],
    [0.24 / 1.06, 0.02 / 1.06, 0.00 / 1.04],
    [0.14 / 1.06, 0.00 / 1.06, 0.00 / 1.04],
];

/// 按 8 波段 Kubelka-Munk 物理混色公式计算 5 种国画颜料混合后的 sRGB 颜色（`0..=1`）。
#[must_use]
pub fn km8_mix_srgb(weights: [f32; 5], dilution: f32) -> [f32; 3] {
    let sum: f32 = weights.iter().map(|v| v.max(0.0)).sum();
    let inv = if sum > 1e-6 { 1.0 / sum } else { 0.2 };
    let dil = dilution.clamp(0.05, 1.0);
    let mut rgb = [0.0f32; 3];
    for band in 0..8 {
        let mut ks = 0.0f32;
        for pig in 0..5 {
            let r = KM8_REFLECTANCE[pig][band].max(0.02);
            let ks_p = (1.0 - r) * (1.0 - r) / (2.0 * r);
            ks += (weights[pig].max(0.0) * inv) * ks_p;
        }
        let ks_eff = ks * dil + 0.02 * (1.0 - dil);
        let r_mix = 1.0 + ks_eff - (ks_eff * ks_eff + 2.0 * ks_eff).sqrt();
        for c in 0..3 {
            rgb[c] += r_mix * SPEC_TO_RGB[band][c];
        }
    }
    [
        rgb[0].clamp(0.0, 1.0).sqrt(),
        rgb[1].clamp(0.0, 1.0).sqrt(),
        rgb[2].clamp(0.0, 1.0).sqrt(),
    ]
}

/// KM8 光谱颜料反推结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Km8PigmentRecipe {
    /// 归一化后的 5 颜料权重 `[花青, 石绿, 石青, 赭石, 朱砂]`。
    pub weights: [f32; 5],
    /// 浓度/稀释度（`0.12..=1.0`）。
    pub dilution: f32,
    /// 反推配方混出的 sRGB（`0..=1`）。
    pub reconstructed_rgb: [f32; 3],
    /// 颜色欧氏色差 ΔE（0..100 尺度，越小越准）。
    pub delta_e: f32,
    /// 综合匹配评分（`0..=100`）。
    pub score: f32,
}

/// 给定目标 sRGB 颜色，在 8 波段 KM 光谱空间中启发式反推干净稀疏的矿物颜料配比（带 L1 主配方稀疏约束）。
#[must_use]
pub fn invert_km8_pigment_recipe(
    target_srgb: [f32; 3],
    trials: usize,
    seed: u64,
) -> Km8PigmentRecipe {
    let bounds = [
        ParamBound::new("hua_qing", 0.0, 1.0),
        ParamBound::new("shi_lv", 0.0, 1.0),
        ParamBound::new("shi_qing", 0.0, 1.0),
        ParamBound::new("zhe_shi", 0.0, 1.0),
        ParamBound::new("zhu_sha", 0.0, 1.0),
        ParamBound::new("dilution", 0.12, 1.0),
    ];

    struct KmTarget {
        gt: [f32; 3],
        bounds: [ParamBound; 6],
    }

    impl CalibrationTarget for KmTarget {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, p: &[f32]) -> f32 {
            let w = [p[0], p[1], p[2], p[3], p[4]];
            let rgb = km8_mix_srgb(w, p[5]);
            let dr = rgb[0] - self.gt[0];
            let dg = rgb[1] - self.gt[1];
            let db = rgb[2] - self.gt[2];
            let color_err = (dr * dr + dg * dg + db * db).sqrt();
            let sum: f32 = w.iter().sum::<f32>().max(1e-6);
            let mut active_pen = 0.0f32;
            for &v in &w {
                active_pen += (v / sum).sqrt();
            }
            let sparsity = (active_pen - 1.42).max(0.0) * 0.008;
            color_err + sparsity
        }
    }

    let target = KmTarget {
        gt: target_srgb,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(200),
            lhs_samples: 0,
            generations: 6,
            seed,
        },
    );
    let sum: f32 = res.params[..5].iter().sum::<f32>().max(1e-6);
    let mut norm_w = [0.0f32; 5];
    for i in 0..5 {
        norm_w[i] = res.params[i] / sum;
    }
    let rec = km8_mix_srgb(norm_w, res.params[5]);
    let de = ((rec[0] - target_srgb[0]).powi(2)
        + (rec[1] - target_srgb[1]).powi(2)
        + (rec[2] - target_srgb[2]).powi(2))
    .sqrt()
        * 100.0;
    Km8PigmentRecipe {
        weights: norm_w,
        dilution: res.params[5],
        reconstructed_rgb: rec,
        delta_e: de,
        score: res.score,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_multi_stroke_joint_inversion_recovers_dry_feibai_brush() {
        let (w, h) = (72, 72);
        let gt = InkBrushParams::from_slice(&InkTargetStyle::FeibaiDry.reference_params());
        let gt1 = simulate_ink_stroke_field(w, h, SandboxStrokeKind::OrchidSweep, gt, 1.0, 1.0);
        let gt2 = simulate_ink_stroke_field(w, h, SandboxStrokeKind::HeavyHook, gt, 0.75, 1.15);
        let gt3 = simulate_ink_stroke_field(w, h, SandboxStrokeKind::ThinBamboo, gt, 1.15, 0.75);

        let out = calibrate_ink_brush(
            &gt1,
            Some((&gt2, &gt3)),
            w,
            h,
            "feibai_dry",
            CalibrationConfig {
                trials: 160,
                lhs_samples: 32,
                generations: 5,
                seed: 77,
            },
        );
        assert!(out.score > 85.0, "多笔联合反推得分应 > 85，实得 {}", out.score);
        assert!(out.params.water < 0.30, "枯笔反推含水应偏低，实得 {}", out.params.water);
        assert!(out.params.ink_load > 0.70, "焦墨反推载墨应偏高，实得 {}", out.params.ink_load);
    }

    #[test]
    fn ink_3layer_alternating_inversion_preserves_top_dry_accent() {
        let (w, h) = (64, 64);
        let gt15 = [
            0.30, 0.80, 0.08, 16.0, 0.30,
            0.66, 0.56, 0.22, 12.0, 0.45,
            0.94, 0.10, 0.72, 9.0, 0.78,
        ];
        let gt_comp = simulate_ink_3layer_field(w, h, &gt15);
        let (layers, score, _used) = invert_ink_3layer(&gt_comp, w, h, 2, 55, 88);
        assert!(score > 80.0, "3 层叠墨联合反推得分应 > 80，实得 {score}");
        assert!(layers[2].ink_load > 0.45, "顶层焦墨不得被抹除，实得 {}", layers[2].ink_load);
    }

    #[test]
    fn calligraphy_layout_and_km8_spectral_inversion_pass() {
        let (w, h) = (160, 120);
        let mut mask = vec![false; w * h];
        for y in 25..h {
            for x in 0..85 {
                mask[y * w + x] = true;
            }
        }
        let lay = optimize_calligraphy_layout(&mask, w, h, 2, 5, 160, 101);
        assert_eq!(lay.overlap_ratio, 0.0, "题诗应严格零压景");
        assert!(lay.min_clearance_px >= 4.0);

        let gt = km8_mix_srgb([0.05, 0.55, 0.40, 0.0, 0.0], 0.85);
        let rec = invert_km8_pigment_recipe(gt, 220, 202);
        assert!(rec.delta_e < 1.5, "KM8 光谱反推色差应 < 1.5，实得 {}", rec.delta_e);
    }
}
