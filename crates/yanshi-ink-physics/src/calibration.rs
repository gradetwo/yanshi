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
}
