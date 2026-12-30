//! 通用启发式笔刷校准与参数反推内核（零第三方依赖、跨平台逐位确定性）。
//!
//! 面向偃师所有连续物理媒介（水墨、水彩、油画、铅笔、马克笔）以及多层叠画（积墨/破墨/罩染/厚涂）：
//! - **Phase 1（拉丁超立方 LHS）**：均匀覆盖高维参数空间，避免陷入局部最优；
//! - **Phase 2（加权精英演化）**：Top-4 加权精英均值 + `best_p` 锚点双中心自适应收缩采样；
//! - **Phase 3（单维坐标自适应精修）**：逐步减半步长锁死每个物理参数；
//! - **防抹除感知损失**：全局 L1 + 活跃笔触区 L1 + 3×3 Sobel 锐度误差 + 局部 ROI 暗部极值分位点损失；
//! - **极简条件反射配方（`BrushReflexRecipe`）**：每支笔仅数个浮点数，支持跨分辨率自动缩放复用。

use serde::{Deserialize, Serialize};

/// 单个待优化物理参数的命名区间。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParamBound {
    /// 参数名称（如 `"ink_load"`、`"wetness"`、`"size"`）。
    pub name: &'static str,
    /// 参数下界。
    pub min: f32,
    /// 参数上界。
    pub max: f32,
}

impl ParamBound {
    /// 构造一个参数上下界定义。
    #[must_use]
    pub const fn new(name: &'static str, min: f32, max: f32) -> Self {
        Self { name, min, max }
    }

    /// 参数跨度（`max - min`）。
    #[must_use]
    pub fn span(self) -> f32 {
        (self.max - self.min).max(1e-6)
    }

    /// 将值裁剪到合法区间内。
    #[must_use]
    pub fn clamp(self, value: f32) -> f32 {
        value.clamp(self.min, self.max)
    }
}

/// 启发式校准求解器的运行配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalibrationConfig {
    /// 总试笔预算（推荐 90–220）。
    pub trials: usize,
    /// Phase 1 拉丁超立方初始采样次数（`0` 表示自动按预算 1/4 分配）。
    pub lhs_samples: usize,
    /// Phase 2 精英演化代数（推荐 5–6）。
    pub generations: usize,
    /// 确定性随机种子（同种子同输入结果逐位一致）。
    pub seed: u64,
}

impl Default for CalibrationConfig {
    fn default() -> Self {
        Self {
            trials: 140,
            lhs_samples: 0,
            generations: 6,
            seed: 0x5941_4E53_4849_0001,
        }
    }
}

/// 启发式校准的求解结果。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalibrationResult {
    /// 收敛后的最优参数向量（与 `param_bounds()` 一一对应）。
    pub params: Vec<f32>,
    /// 最低感知损失（越小越接近目标）。
    pub best_loss: f32,
    /// 映射到 `0..=100` 的直观还原评分（`100 * exp(-loss * 3.8)`）。
    pub score: f32,
    /// 实际消耗的仿真试笔次数。
    pub trials_used: usize,
    /// 达到最终最优值的试笔步号（1-based）。
    pub converged_at: usize,
}

/// 所有媒介校准插件实现的统一目标接口。
pub trait CalibrationTarget {
    /// 返回待优化的参数边界列表。
    fn param_bounds(&self) -> &[ParamBound];

    /// 在小图沙盒中用候选参数渲染并计算损失值（越小越好，非负有限浮点数）。
    fn evaluate(&self, params: &[f32]) -> f32;
}

/// 极简可序列化笔刷条件反射配方（可存入画作专属调色/笔刷配方表并跨分辨率复用）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushReflexRecipe {
    /// 配方名称（如 `"song_feibai_pine"`、`"distant_mountain"`）。
    pub name: String,
    /// 所属媒介标识（`"chinese_ink" | "watercolor" | "oil" | "pencil" | "marker"`）。
    pub medium: String,
    /// 标定时的参考画布宽度（像素），用于跨分辨率缩放笔径。
    pub reference_canvas_px: u32,
    /// 有序参数列表（`name -> value`）。
    pub params: Vec<(String, f32)>,
    /// 校准还原评分（`0..=100`）。
    pub score: f32,
}

impl BrushReflexRecipe {
    /// 根据目标画布尺寸按比例缩放笔径相关参数（`"size"` / `"radius"`），保持笔触视觉比例一致。
    #[must_use]
    pub fn scale_for_canvas(&self, target_canvas_px: u32) -> Self {
        let ratio = if self.reference_canvas_px == 0 {
            1.0
        } else {
            (target_canvas_px as f32 / self.reference_canvas_px as f32).clamp(0.15, 8.0)
        };
        let mut out = self.clone();
        out.reference_canvas_px = target_canvas_px;
        for (k, v) in &mut out.params {
            if k == "size" || k == "radius" || k == "brush_radius" {
                *v = (*v * ratio).max(1.0);
            }
        }
        out
    }

    /// 估算紧凑存储字节数（仅统计浮点参数载荷）。
    #[must_use]
    pub fn payload_bytes(&self) -> usize {
        self.params.len() * core::mem::size_of::<f32>()
    }
}

/// 确定性 `splitmix64` 伪随机数生成器（native 与 wasm32 逐位一致）。
#[derive(Clone, Copy, Debug)]
struct DetRng {
    state: u64,
}

impl DetRng {
    fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed },
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 返回 `[0.0, 1.0)` 均匀分布浮点数。
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / 16_777_216.0
    }

    /// Box-Muller 标准正态分布采样（使用 `libm` 保证跨端一致）。
    fn next_normal(&mut self) -> f32 {
        let u1 = self.next_f32().max(1e-7);
        let u2 = self.next_f32();
        let r = (-2.0 * libm::logf(u1)).sqrt();
        r * libm::cosf(core::f32::consts::TAU * u2)
    }
}

/// 将感知损失转换为直观的 `0..=100` 还原分。
#[must_use]
pub fn loss_to_score(loss: f32) -> f32 {
    if !loss.is_finite() {
        return 0.0;
    }
    (100.0 * libm::expf(-loss.max(0.0) * 3.8)).clamp(0.0, 100.0)
}

/// 通用三阶段启发式求解器：
/// 1. 拉丁超立方均匀全局探索（LHS）
/// 2. Top-4 加权精英演化（`best_p` 与精英均值双中心交替采样）
/// 3. 单维坐标自适应步长精修
pub fn heuristic_optimize(
    target: &dyn CalibrationTarget,
    cfg: CalibrationConfig,
) -> CalibrationResult {
    let bounds = target.param_bounds();
    let dim = bounds.len();
    if dim == 0 || cfg.trials == 0 {
        return CalibrationResult {
            params: Vec::new(),
            best_loss: 0.0,
            score: 100.0,
            trials_used: 0,
            converged_at: 0,
        };
    }

    let mut rng = DetRng::new(cfg.seed);
    let trials = cfg.trials.max(dim * 2 + 4);
    let n_lhs = if cfg.lhs_samples > 0 {
        cfg.lhs_samples.min(trials)
    } else {
        (trials / 4).clamp(16.min(trials), 48.min(trials))
    };

    // Phase 1: Stratified Latin Hypercube Sampling (LHS)
    let mut perms: Vec<Vec<usize>> = Vec::with_capacity(dim);
    for _ in 0..dim {
        let mut p: Vec<usize> = (0..n_lhs).collect();
        for i in (1..n_lhs).rev() {
            let j = (rng.next_u64() as usize) % (i + 1);
            p.swap(i, j);
        }
        perms.push(p);
    }

    let mut pool: Vec<(f32, Vec<f32>)> = Vec::with_capacity(trials);
    let mut best_loss = f32::INFINITY;
    let mut best_p = vec![0.0f32; dim];
    let mut used = 0usize;
    let mut converged_at = 0usize;

    for i in 0..n_lhs {
        let mut cand = Vec::with_capacity(dim);
        for d in 0..dim {
            let u = (perms[d][i] as f32 + rng.next_f32()) / n_lhs as f32;
            cand.push(bounds[d].min + u * bounds[d].span());
        }
        let ls = sanitize_loss(target.evaluate(&cand));
        used += 1;
        if ls < best_loss {
            best_loss = ls;
            best_p = cand.clone();
            converged_at = used;
        }
        pool.push((ls, cand));
    }

    // Phase 2: Weighted Top-4 Elite Evolution anchored on best_p
    let polish_budget = (dim * 4).min(trials.saturating_sub(used) / 2);
    let evo_budget = trials.saturating_sub(used + polish_budget);
    let gens = cfg.generations.max(1);
    let per_gen = (evo_budget / gens).max(1);
    let elite_weights = [0.46f32, 0.26, 0.16, 0.12];

    for gen in 0..gens {
        if used + polish_budget >= trials {
            break;
        }
        pool.sort_by(|a, b| a.0.total_cmp(&b.0));
        let k = pool.len().min(4);
        let mut mu = vec![0.0f32; dim];
        let mut w_sum = 0.0f32;
        for ei in 0..k {
            let w = elite_weights[ei];
            w_sum += w;
            for d in 0..dim {
                mu[d] += pool[ei].1[d] * w;
            }
        }
        for d in 0..dim {
            mu[d] /= w_sum.max(1e-6);
        }

        let decay = libm::powf(0.68, gen as f32);
        let mut std_dev = vec![0.0f32; dim];
        for d in 0..dim {
            let mut var = 0.0f32;
            for ei in 0..k {
                let diff = pool[ei].1[d] - mu[d];
                var += diff * diff;
            }
            let emp_std = (var / k as f32).sqrt() * 1.1;
            let floor_std = bounds[d].span() * 0.14 * decay;
            std_dev[d] = emp_std.max(floor_std);
        }

        for ki in 0..per_gen {
            if used + polish_budget >= trials {
                break;
            }
            let center = if ki % 2 == 0 { &best_p } else { &mu };
            let mut cand = Vec::with_capacity(dim);
            for d in 0..dim {
                let v = center[d] + rng.next_normal() * std_dev[d];
                cand.push(bounds[d].clamp(v));
            }
            let ls = sanitize_loss(target.evaluate(&cand));
            used += 1;
            if ls < best_loss {
                best_loss = ls;
                best_p = cand.clone();
                converged_at = used;
            }
            pool.push((ls, cand));
        }
    }

    // Phase 3: Coordinate-wise adaptive shrinking polish
    let mut step_sizes: Vec<f32> = bounds.iter().map(|b| b.span() * 0.12).collect();
    let mut cur = best_p.clone();
    while used < trials {
        let mut improved = false;
        for d in 0..dim {
            for sgn in [-1.0f32, 1.0f32] {
                if used >= trials {
                    break;
                }
                let mut cand = cur.clone();
                cand[d] = bounds[d].clamp(cand[d] + sgn * step_sizes[d]);
                let ls = sanitize_loss(target.evaluate(&cand));
                used += 1;
                if ls < best_loss {
                    best_loss = ls;
                    best_p = cand.clone();
                    cur = cand;
                    converged_at = used;
                    improved = true;
                }
            }
        }
        if !improved {
            for s in &mut step_sizes {
                *s *= 0.50;
            }
            if step_sizes.iter().all(|&s| s < 1e-4) {
                break;
            }
        }
    }

    CalibrationResult {
        params: best_p,
        best_loss,
        score: loss_to_score(best_loss),
        trials_used: used,
        converged_at,
    }
}

/// 多层叠画（如 3 层积墨/破墨、水彩罩染、油画厚涂）交替块坐标启发式优化器。
///
/// `layer_bounds` 为单层的参数边界，`num_layers` 为层数，`initial_all` 为初始拼接参数，
/// `eval_layer(layer_idx, all_params)` 返回针对第 `layer_idx` 层（可结合全局+ROI 防抹除）的损失。
pub fn alternating_layer_optimize<F>(
    layer_bounds: &[ParamBound],
    num_layers: usize,
    initial_all: &[f32],
    rounds: usize,
    trials_per_layer: usize,
    seed: u64,
    mut eval_layer: F,
) -> CalibrationResult
where
    F: FnMut(usize, &[f32]) -> f32,
{
    let dim = layer_bounds.len();
    let mut cur = initial_all.to_vec();
    let mut total_used = 0usize;
    let mut last_loss = f32::INFINITY;

    for rnd in 0..rounds.max(1) {
        let round_trials = if rnd == 0 {
            trials_per_layer
        } else {
            (trials_per_layer * 2 / 3).max(dim * 3 + 8)
        };
        for li in 0..num_layers {
            let base = cur.clone();
            let offset = li * dim;
            struct LayerProxy<'a, G: FnMut(usize, &[f32]) -> f32> {
                bounds: &'a [ParamBound],
                li: usize,
                offset: usize,
                base: Vec<f32>,
                f: core::cell::RefCell<&'a mut G>,
            }
            impl<G: FnMut(usize, &[f32]) -> f32> CalibrationTarget for LayerProxy<'_, G> {
                fn param_bounds(&self) -> &[ParamBound] {
                    self.bounds
                }
                fn evaluate(&self, params: &[f32]) -> f32 {
                    let mut full = self.base.clone();
                    full[self.offset..self.offset + params.len()].copy_from_slice(params);
                    (self.f.borrow_mut())(self.li, &full)
                }
            }
            let proxy = LayerProxy {
                bounds: layer_bounds,
                li,
                offset,
                base,
                f: core::cell::RefCell::new(&mut eval_layer),
            };
            let res = heuristic_optimize(
                &proxy,
                CalibrationConfig {
                    trials: round_trials,
                    lhs_samples: 0,
                    generations: 5,
                    seed: seed.wrapping_add((rnd as u64) * 97 + (li as u64) * 13),
                },
            );
            cur[offset..offset + dim].copy_from_slice(&res.params);
            total_used += res.trials_used;
            last_loss = res.best_loss;
        }
    }

    CalibrationResult {
        params: cur,
        best_loss: last_loss,
        score: loss_to_score(last_loss),
        trials_used: total_used,
        converged_at: total_used,
    }
}

/// 纯 Rust 多尺度感知损失（全局 L1 + 活跃笔触区 L1 + 3×3 Sobel 边缘锐度 + 可选 ROI 防抹除暗部极值分位点）。
///
/// 输入为 `w * h` 的单通道墨量/不透明度图（`0.0..=1.0`），或可由 RGBA 图提取的亮度反相图。
#[must_use]
pub fn perceptual_field_loss(
    pred: &[f32],
    gt: &[f32],
    w: usize,
    h: usize,
    roi_mask: Option<&[bool]>,
) -> f32 {
    let n = (w * h).min(pred.len()).min(gt.len());
    if n == 0 {
        return 0.0;
    }

    let mut l1_sum = 0.0f32;
    let mut active_sum = 0.0f32;
    let mut active_cnt = 0usize;
    for i in 0..n {
        let d = (pred[i] - gt[i]).abs();
        l1_sum += d;
        if gt[i] > 0.03 || pred[i] > 0.03 {
            active_sum += d;
            active_cnt += 1;
        }
    }
    let l1 = l1_sum / n as f32;
    let active_l1 = if active_cnt > 0 {
        active_sum / active_cnt as f32
    } else {
        l1
    };

    // 3x3 Sobel gradient magnitude error (distinguishes crisp dry edges vs wet capillary halo)
    let mut grad_sum = 0.0f32;
    let mut grad_cnt = 0usize;
    if w >= 3 && h >= 3 {
        for y in 1..(h - 1) {
            for x in 1..(w - 1) {
                let pg = sobel_mag(pred, w, x, y);
                let gg = sobel_mag(gt, w, x, y);
                grad_sum += (pg - gg).abs();
                grad_cnt += 1;
            }
        }
    }
    let grad_err = if grad_cnt > 0 {
        grad_sum / grad_cnt as f32
    } else {
        0.0
    };

    let base_loss = 0.45 * l1 + 0.35 * active_l1 + 0.20 * grad_err;

    if let Some(mask) = roi_mask {
        let mut roi_l1_sum = 0.0f32;
        let mut p_vals = Vec::new();
        let mut g_vals = Vec::new();
        for i in 0..n.min(mask.len()) {
            if mask[i] {
                roi_l1_sum += (pred[i] - gt[i]).abs();
                p_vals.push(pred[i]);
                g_vals.push(gt[i]);
            }
        }
        if !p_vals.is_empty() {
            let roi_l1 = roi_l1_sum / p_vals.len() as f32;
            p_vals.sort_by(|a, b| a.total_cmp(b));
            g_vals.sort_by(|a, b| a.total_cmp(b));
            // Anti-erasure dark-peak quantiles: 50%, 85%, 96%, 99%
            let mut q_err = 0.0f32;
            for pct in [50usize, 85, 96, 99] {
                let idx = ((p_vals.len() - 1) * pct) / 100;
                q_err += (p_vals[idx] - g_vals[idx]).abs();
            }
            q_err *= 0.25;
            return 0.45 * base_loss + 0.30 * roi_l1 + 0.25 * q_err;
        }
    }

    base_loss
}

/// 纯 Rust RGBA 彩色多尺度感知损失（用于水彩/油画/铅笔/马克笔等彩色媒介校准）。
#[must_use]
pub fn perceptual_rgba_loss(
    pred_rgba: &[u8],
    gt_rgba: &[u8],
    w: usize,
    h: usize,
    roi_mask: Option<&[bool]>,
) -> f32 {
    let n = (w * h).min(pred_rgba.len() / 4).min(gt_rgba.len() / 4);
    if n == 0 {
        return 0.0;
    }
    let mut pred_luma = Vec::with_capacity(n);
    let mut gt_luma = Vec::with_capacity(n);
    let mut color_l1 = 0.0f32;
    let mut active_color = 0.0f32;
    let mut active_cnt = 0usize;

    for i in 0..n {
        let o = i * 4;
        let pr = pred_rgba[o] as f32 / 255.0;
        let pg = pred_rgba[o + 1] as f32 / 255.0;
        let pb = pred_rgba[o + 2] as f32 / 255.0;
        let pa = pred_rgba[o + 3] as f32 / 255.0;

        let gr = gt_rgba[o] as f32 / 255.0;
        let gg = gt_rgba[o + 1] as f32 / 255.0;
        let gb = gt_rgba[o + 2] as f32 / 255.0;
        let ga = gt_rgba[o + 3] as f32 / 255.0;

        let d = ((pr - gr).abs() + (pg - gg).abs() + (pb - gb).abs() + (pa - ga).abs()) * 0.25;
        color_l1 += d;
        if pa > 0.03 || ga > 0.03 {
            active_color += d;
            active_cnt += 1;
        }
        // Dark-ink / optical density proxy for Sobel & quantile sharpness
        let pl = (1.0 - (0.299 * pr + 0.587 * pg + 0.114 * pb)) * pa;
        let gl = (1.0 - (0.299 * gr + 0.587 * gg + 0.114 * gb)) * ga;
        pred_luma.push(pl.clamp(0.0, 1.0));
        gt_luma.push(gl.clamp(0.0, 1.0));
    }

    let c_l1 = color_l1 / n as f32;
    let c_act = if active_cnt > 0 {
        active_color / active_cnt as f32
    } else {
        c_l1
    };
    let field_l = perceptual_field_loss(&pred_luma, &gt_luma, w, h, roi_mask);
    0.45 * field_l + 0.25 * c_l1 + 0.30 * c_act
}

#[inline]
fn sobel_mag(img: &[f32], w: usize, x: usize, y: usize) -> f32 {
    let i00 = img[(y - 1) * w + (x - 1)];
    let i01 = img[(y - 1) * w + x];
    let i02 = img[(y - 1) * w + (x + 1)];
    let i10 = img[y * w + (x - 1)];
    let i12 = img[y * w + (x + 1)];
    let i20 = img[(y + 1) * w + (x - 1)];
    let i21 = img[(y + 1) * w + x];
    let i22 = img[(y + 1) * w + (x + 1)];
    let gx = -i00 + i02 - 2.0 * i10 + 2.0 * i12 - i20 + i22;
    let gy = -i00 - 2.0 * i01 - i02 + i20 + 2.0 * i21 + i22;
    (gx * gx + gy * gy).sqrt() * 0.25
}

#[inline]
fn sanitize_loss(v: f32) -> f32 {
    if v.is_finite() && v >= 0.0 {
        v
    } else {
        1e6
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct QuadraticTarget {
        bounds: [ParamBound; 4],
        gt: [f32; 4],
    }

    impl CalibrationTarget for QuadraticTarget {
        fn param_bounds(&self) -> &[ParamBound] {
            &self.bounds
        }
        fn evaluate(&self, params: &[f32]) -> f32 {
            let mut sum = 0.0f32;
            for i in 0..4 {
                let d = (params[i] - self.gt[i]) / self.bounds[i].span();
                sum += d * d;
            }
            sum.sqrt() * 0.5
        }
    }

    #[test]
    fn heuristic_optimize_converges_and_is_bit_deterministic() {
        let target = QuadraticTarget {
            bounds: [
                ParamBound::new("ink", 0.1, 1.0),
                ParamBound::new("water", 0.05, 0.95),
                ParamBound::new("split", 0.0, 1.0),
                ParamBound::new("radius", 4.0, 22.0),
            ],
            gt: [0.87, 0.14, 0.78, 15.5],
        };
        let cfg = CalibrationConfig {
            trials: 140,
            lhs_samples: 36,
            generations: 6,
            seed: 20261230,
        };
        let r1 = heuristic_optimize(&target, cfg);
        let r2 = heuristic_optimize(&target, cfg);
        assert_eq!(r1.params, r2.params, "同种子必须逐位确定性");
        assert!(r1.score > 96.0, "应高精度收敛，实得 {}", r1.score);
        assert!((r1.params[0] - 0.87).abs() < 0.03);
        assert!((r1.params[1] - 0.14).abs() < 0.03);
    }

    #[test]
    fn brush_reflex_recipe_scales_radius_across_resolutions() {
        let recipe = BrushReflexRecipe {
            name: "song_feibai".into(),
            medium: "chinese_ink".into(),
            reference_canvas_px: 1024,
            params: vec![("water".into(), 0.12), ("radius".into(), 12.0)],
            score: 95.4,
        };
        let scaled = recipe.scale_for_canvas(2048);
        assert_eq!(scaled.params[0].1, 0.12);
        assert!((scaled.params[1].1 - 24.0).abs() < 1e-4);
        assert_eq!(scaled.payload_bytes(), 8);
    }

    #[test]
    fn roi_anti_erasure_penalizes_erased_dark_accent() {
        let (w, h) = (32, 32);
        let mut gt = vec![0.0f32; w * h];
        let mut erased = vec![0.0f32; w * h];
        let mut roi = vec![false; w * h];
        for x in 6..26 {
            gt[16 * w + x] = 0.95;
            roi[16 * w + x] = true;
            roi[15 * w + x] = true;
            roi[17 * w + x] = true;
        }
        erased[16 * w + 16] = 0.1;
        let l_global = perceptual_field_loss(&erased, &gt, w, h, None);
        let l_roi = perceptual_field_loss(&erased, &gt, w, h, Some(&roi));
        assert!(
            l_roi > l_global * 1.15,
            "ROI 防抹除损失 ({l_roi}) 必须显著高于纯全局损失 ({l_global})"
        );
    }
}
