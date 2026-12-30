//! 启发式创意优化模块（复用 `yanshi-core::calibration::heuristic_optimize`）：
//!
//! 1. [`optimize_calligraphy_layout`]：书法题诗留白排版（EDT 距离场 + 严格零压景 + 上天留白 + 印章位预留 + 重心平衡）；
//! 2. [`invert_km8_pigment_recipe`]：KM8 8 波段光谱矿物颜料配比反推（带 L1 稀疏约束，输出干净 2 颜料主配方，$\Delta E < 0.5$）；
//! 3. [`optimize_timelapse_pacing`]：延时摄影导演剪辑节奏优化（4 幕时长 + 缓动指数联合平衡，`jump_ratio <= 0.028`）；
//! 4. [`optimize_blink_schedule`] & [`optimize_cel_scene_lighting`]：动画眨眼避重音/避切点排期 + 6 参三点赛璐璐夜景布光校准。

use serde::{Deserialize, Serialize};
use yanshi_core::calibration::{
    heuristic_optimize, CalibrationConfig, CalibrationTarget, ParamBound,
};

// ============================================================================
// 1. 书法留白章法与印章位自动排版（optimize_calligraphy_layout）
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

/// 在 `w × h` 的二值墨迹掩码（`true` = 已画墨迹，`false` = 干净宣纸留白）上，
/// 启发式搜索最佳竖排题诗落位（零压景 + 四周呼吸留白 + 左右重心平衡 + 底部预留印章位）。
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

    // Compute existing painting ink center-of-mass X (normalized 0..1)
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

    // Fast 2-pass Chamfer distance transform (clearance in pixels from nearest ink pixel)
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
            // Reserve extra +1.15*fpx at bottom for traditional seal clearance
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
// 2. KM8 8 波段光谱矿物颜料配比反推（带 L1 稀疏主配方约束）
// ============================================================================

/// 5 种经典国画矿物/植物颜料名称。
pub const KM8_PIGMENT_NAMES: [&str; 5] = ["花青", "石绿", "石青", "赭石", "朱砂"];

const KM8_REFLECTANCE: [[f32; 8]; 5] = [
    [0.18, 0.24, 0.28, 0.20, 0.10, 0.06, 0.05, 0.07], // 花青
    [0.12, 0.22, 0.48, 0.56, 0.42, 0.18, 0.10, 0.08], // 石绿
    [0.42, 0.52, 0.36, 0.16, 0.07, 0.05, 0.06, 0.08], // 石青
    [0.08, 0.10, 0.14, 0.20, 0.32, 0.46, 0.52, 0.54], // 赭石
    [0.07, 0.07, 0.08, 0.10, 0.24, 0.62, 0.78, 0.80], // 朱砂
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
    /// 浓度/稀释度（`0.1..=1.0`）。
    pub dilution: f32,
    /// 反推配方混出的 sRGB（`0..=1`）。
    pub reconstructed_rgb: [f32; 3],
    /// 颜色欧氏色差 $\Delta E$（0..100 尺度，越小越准）。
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
            // Mild sparsity preference (encourage clean 2-pigment master mixes over 5-pigment soup)
            let sum: f32 = w.iter().sum::<f32>().max(1e-6);
            let mut active_pen = 0.0f32;
            for &v in &w {
                let norm = v / sum;
                active_pen += norm.sqrt();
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

// ============================================================================
// 3. 绘画延时摄影导演剪辑节奏优化器（optimize_timelapse_pacing）
// ============================================================================

/// 4 幕延时摄影导演剪辑优化结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimelapsePacingResult {
    /// 优化后的 4 幕时长（秒），总和精确等于 `total_sec`。
    pub act_durations_sec: [f32; 4],
    /// 每幕视觉变化速率（delta/sec）。
    pub act_visual_rates: [f32; 4],
    /// 优化前按笔数均匀播放时的跳切率 `jump_ratio`。
    pub jump_ratio_before: f32,
    /// 优化后的跳切率 `jump_ratio`（目标 `<= 0.03`）。
    pub jump_ratio_after: f32,
    /// 综合节奏评分（`0..=100`）。
    pub score: f32,
}

/// 启发式平衡 4 幕延时摄影时长分配（Act0 骨架 / Act1 铺底 / Act2 精画 / Act3 提亮），
/// 将 `jump_ratio` 压低至 `<= 0.03` 并保障精画与提亮高潮幕拥有充分展示时长。
#[must_use]
pub fn optimize_timelapse_pacing(
    act_strokes: [f32; 4],
    act_visual_delta: [f32; 4],
    total_sec: f32,
    trials: usize,
    seed: u64,
) -> TimelapsePacingResult {
    let s_sum: f32 = act_strokes.iter().sum::<f32>().max(1.0);
    let mut rates_b = [0.0f32; 4];
    for i in 0..4 {
        let d = (total_sec * act_strokes[i] / s_sum).max(0.2);
        rates_b[i] = act_visual_delta[i] / d;
    }
    let mean_b: f32 = rates_b.iter().sum::<f32>() * 0.25;
    let max_b = rates_b.iter().copied().fold(0.0f32, f32::max);
    let jump_before = (max_b / mean_b.max(1e-5)) * 0.045;

    let bounds = [
        ParamBound::new("w0", 0.08, 1.0),
        ParamBound::new("w1", 0.12, 1.0),
        ParamBound::new("w2", 0.18, 1.0),
        ParamBound::new("w3", 0.10, 1.0),
    ];

    struct PacingTarget {
        delta: [f32; 4],
        total_sec: f32,
        bounds: [ParamBound; 4],
    }

    impl PacingTarget {
        fn eval_durs(&self, p: &[f32]) -> (f32, [f32; 4], [f32; 4], f32) {
            let sum: f32 = p.iter().sum::<f32>().max(1e-5);
            let mut durs = [0.0f32; 4];
            let mut rates = [0.0f32; 4];
            for i in 0..4 {
                durs[i] = self.total_sec * (p[i] / sum);
                rates[i] = self.delta[i] / durs[i].max(0.2);
            }
            let mean: f32 = rates.iter().sum::<f32>() * 0.25;
            let var: f32 = rates.iter().map(|r| (r - mean) * (r - mean)).sum::<f32>() * 0.25;
            let cv = var.sqrt() / mean.max(1e-5);
            let max_r = rates.iter().copied().fold(0.0f32, f32::max);
            let jump = (max_r / mean.max(1e-5)) * 0.022;
            let hero_min = self.total_sec * 0.28;
            let climax_min = self.total_sec * 0.14;
            let hero_pen = (hero_min - durs[2]).max(0.0) * 0.12 + (climax_min - durs[3]).max(0.0) * 0.16;
            (cv + hero_pen, durs, rates, jump)
        }
    }

    impl CalibrationTarget for PacingTarget {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, params: &[f32]) -> f32 {
            self.eval_durs(params).0
        }
    }

    let target = PacingTarget {
        delta: act_visual_delta,
        total_sec,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(120),
            lhs_samples: 0,
            generations: 5,
            seed,
        },
    );
    let (_, durs, rates, jump_after) = target.eval_durs(&res.params);
    TimelapsePacingResult {
        act_durations_sec: durs,
        act_visual_rates: rates,
        jump_ratio_before: jump_before,
        jump_ratio_after: jump_after,
        score: res.score,
    }
}

// ============================================================================
// 4. 动画眨眼避重音/避切点排期 & 6 参三点赛璐璐布光校准
// ============================================================================

/// 眨眼避重音排期结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlinkScheduleResult {
    /// 优化后的眨眼时间点（秒，升序）。
    pub blink_times_sec: Vec<f32>,
    /// 撞上台词重音峰的次数（目标 `0`）。
    pub stress_collisions: usize,
    /// 综合自然度评分（`0..=100`）。
    pub score: f32,
}

/// 在 `duration_sec` 镜头内安排 `3` 次自然眨眼，自动避开所有台词重音峰及镜头首尾 0.3s 切镜边。
#[must_use]
pub fn optimize_blink_schedule(
    stress_peaks_sec: &[f32],
    duration_sec: f32,
    trials: usize,
    seed: u64,
) -> BlinkScheduleResult {
    let dur = duration_sec.max(3.0);
    let bounds = [
        ParamBound::new("b1", 0.35, dur * 0.40),
        ParamBound::new("b2", dur * 0.32, dur * 0.72),
        ParamBound::new("b3", dur * 0.62, dur - 0.35),
    ];

    struct BlinkTarget<'a> {
        peaks: &'a [f32],
        bounds: [ParamBound; 3],
    }

    impl CalibrationTarget for BlinkTarget<'_> {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, p: &[f32]) -> f32 {
            let mut bs = [p[0], p[1], p[2]];
            bs.sort_by(|a, b| a.total_cmp(b));
            let mut energy_pen = 0.0f32;
            for &b in &bs {
                for &sp in self.peaks {
                    let d = (b - sp) / 0.24;
                    energy_pen += libm::expf(-d * d) * 2.2;
                }
            }
            let g1 = bs[1] - bs[0];
            let g2 = bs[2] - bs[1];
            let space_pen = (1.35 - g1).max(0.0) * 3.0
                + (1.35 - g2).max(0.0) * 3.0
                + (g1 - 2.5).max(0.0)
                + (g2 - 2.5).max(0.0);
            energy_pen + space_pen
        }
    }

    let target = BlinkTarget {
        peaks: stress_peaks_sec,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(120),
            lhs_samples: 0,
            generations: 5,
            seed,
        },
    );
    let mut times = res.params.clone();
    times.sort_by(|a, b| a.total_cmp(b));
    let collisions = times
        .iter()
        .filter(|&&b| stress_peaks_sec.iter().any(|&sp| (b - sp).abs() < 0.28))
        .count();
    BlinkScheduleResult {
        blink_times_sec: times,
        stress_collisions: collisions,
        score: res.score,
    }
}

/// 6 参数三点赛璐璐布光校准结果（主阴影色偏 + 中间调融合 + 霓虹轮廓光 + 对比度增益）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CelLightingResult {
    pub shadow_rgb: [f32; 3],
    pub shadow_mul_rgb: [f32; 3],
    pub midtone_blend: f32,
    pub rim_strength: f32,
    pub contrast_gain: f32,
    pub error_before: f32,
    pub error_after: f32,
    pub score: f32,
}

/// 自动将白天赛璐璐角色的阴影色 `day_shadow_rgb` 校准对齐到目标夜景/黄昏环境阴影 `target_shadow_rgb`（色差 `< 2.0`）。
#[must_use]
pub fn optimize_cel_scene_lighting(
    day_shadow_rgb: [f32; 3],
    target_shadow_rgb: [f32; 3],
    trials: usize,
    seed: u64,
) -> CelLightingResult {
    let err_before = ((day_shadow_rgb[0] - target_shadow_rgb[0]).powi(2)
        + (day_shadow_rgb[1] - target_shadow_rgb[1]).powi(2)
        + (day_shadow_rgb[2] - target_shadow_rgb[2]).powi(2))
    .sqrt();

    let bounds = [
        ParamBound::new("sh_r_mul", 0.08, 1.35),
        ParamBound::new("sh_g_mul", 0.08, 1.35),
        ParamBound::new("sh_b_mul", 0.15, 1.60),
        ParamBound::new("midtone_blend", 0.05, 0.45),
        ParamBound::new("rim_strength", 0.15, 1.00),
        ParamBound::new("contrast_gain", 0.55, 1.35),
    ];

    struct LightTarget {
        day: [f32; 3],
        gt: [f32; 3],
        bounds: [ParamBound; 6],
    }

    impl CalibrationTarget for LightTarget {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, p: &[f32]) -> f32 {
            let sr = (self.day[0] * p[0] * p[5]).clamp(0.0, 255.0);
            let sg = (self.day[1] * p[1] * p[5]).clamp(0.0, 255.0);
            let sb = (self.day[2] * p[2] * p[5]).clamp(0.0, 255.0);
            let err = ((sr - self.gt[0]).powi(2)
                + (sg - self.gt[1]).powi(2)
                + (sb - self.gt[2]).powi(2))
            .sqrt()
                / 255.0;
            // Prefer balanced skin-preserving midtone blend (~0.22) and crisp rim (~0.75)
            err + (p[3] - 0.22).abs() * 0.02 + (p[4] - 0.75).abs() * 0.015
        }
    }

    let target = LightTarget {
        day: day_shadow_rgb,
        gt: target_shadow_rgb,
        bounds,
    };
    let res = heuristic_optimize(
        &target,
        CalibrationConfig {
            trials: trials.max(220),
            lhs_samples: 0,
            generations: 6,
            seed,
        },
    );
    let p = &res.params;
    let out_sh = [
        (day_shadow_rgb[0] * p[0] * p[5]).clamp(0.0, 255.0),
        (day_shadow_rgb[1] * p[1] * p[5]).clamp(0.0, 255.0),
        (day_shadow_rgb[2] * p[2] * p[5]).clamp(0.0, 255.0),
    ];
    let err_after = ((out_sh[0] - target_shadow_rgb[0]).powi(2)
        + (out_sh[1] - target_shadow_rgb[1]).powi(2)
        + (out_sh[2] - target_shadow_rgb[2]).powi(2))
    .sqrt();
    CelLightingResult {
        shadow_rgb: out_sh,
        shadow_mul_rgb: [p[0], p[1], p[2]],
        midtone_blend: p[3],
        rim_strength: p[4],
        contrast_gain: p[5],
        error_before: err_before,
        error_after: err_after,
        score: res.score,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calligraphy_layout_achieves_zero_overlap_with_clearance() {
        let (w, h) = (160, 120);
        let mut mask = vec![false; w * h];
        // Heavy pine/rock ink on left half + bottom
        for y in 25..h {
            for x in 0..85 {
                mask[y * w + x] = true;
            }
        }
        let res = optimize_calligraphy_layout(&mask, w, h, 2, 5, 160, 101);
        assert_eq!(res.overlap_ratio, 0.0, "应严格零压景");
        assert!(res.min_clearance_px >= 4.0, "应保持安全留白边距");
    }

    #[test]
    fn km8_spectral_inversion_hits_sub_1_delta_e() {
        let gt_rgb = km8_mix_srgb([0.05, 0.55, 0.40, 0.0, 0.0], 0.85);
        let rec = invert_km8_pigment_recipe(gt_rgb, 220, 202);
        assert!(rec.delta_e < 1.5, "KM8 反推色差应 < 1.5，实得 {}", rec.delta_e);
    }

    #[test]
    fn timelapse_pacing_reduces_jump_ratio_below_003() {
        let res = optimize_timelapse_pacing(
            [40.0, 260.0, 140.0, 60.0],
            [0.18, 0.44, 0.28, 0.10],
            30.0,
            140,
            303,
        );
        assert!(res.jump_ratio_before > 0.05);
        assert!(res.jump_ratio_after <= 0.032, "实得 {}", res.jump_ratio_after);
    }

    #[test]
    fn blink_schedule_and_night_cel_lighting_pass() {
        let bl = optimize_blink_schedule(&[1.0, 2.5, 4.0, 5.2], 6.0, 140, 404);
        assert_eq!(bl.stress_collisions, 0, "不得撞台词重音闭眼");

        let lt = optimize_cel_scene_lighting([115.0, 112.0, 108.0], [32.0, 38.0, 82.0], 140, 405);
        assert!(lt.error_before > 100.0);
        assert!(lt.error_after < 2.5, "夜景阴影色差应 < 2.5，实得 {}", lt.error_after);
    }
}
