#![allow(clippy::needless_range_loop)]
//! 模块 4：有状态笔肚蓄墨—耗墨—蘸墨状态机。
//!
//! 模拟画师“蘸一次墨 → 连续挥毫 4–6 笔（焦 → 浓 → 淡 → 枯）→ 再蘸水/墨”的自然行笔节奏。

use serde::{Deserialize, Serialize};

/// `dip_ink` 蘸墨操作参数（对应 `AtomKind::DipInk` 载荷）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DipInkParams {
    /// 笔槽标识（默认 `"primary"`）。
    #[serde(default = "default_brush_slot")]
    pub brush_slot: String,
    /// 笔肚清水储备 `0.0..=1.0`。
    #[serde(default = "default_water_load")]
    pub water_load: f32,
    /// 笔肚淡墨储备 `0.0..=1.0`。
    #[serde(default = "default_belly_ink")]
    pub belly_ink: f32,
    /// 笔尖浓墨储备 `0.0..=1.0`。
    #[serde(default = "default_tip_ink")]
    pub tip_ink: f32,
    /// 笔尖主色 RGB。
    #[serde(default = "default_ink_rgb")]
    pub tip_rgb: [u8; 3],
    /// 笔肚底色 RGB（可同色不同浓淡，或色墨同蘸如花青+墨）。
    #[serde(default = "default_ink_rgb")]
    pub belly_rgb: [u8; 3],
    /// 关联模块 5 颜料物理类型（如 `"pine_soot"`, `"shi_qing"`）。
    #[serde(default = "default_pigment_type")]
    pub pigment_type: String,
    /// 舔笔/掭笔刮去多余水分与浮墨比例 `0.0..=0.8`。
    #[serde(default)]
    pub wipe_excess: f32,
    /// V6.0 掭笔理锋：是否在蘸墨时顺带聚拢散开的笔锋并清零绞锋扭力（默认 `true`）。
    #[serde(default = "default_reshape_tip")]
    pub reshape_tip: bool,
}

fn default_reshape_tip() -> bool {
    true
}

fn default_brush_slot() -> String {
    "primary".to_string()
}
fn default_water_load() -> f32 {
    0.72
}
fn default_belly_ink() -> f32 {
    0.28
}
fn default_tip_ink() -> f32 {
    0.90
}
fn default_ink_rgb() -> [u8; 3] {
    [14, 13, 12]
}
fn default_pigment_type() -> String {
    "pine_soot".to_string()
}

impl Default for DipInkParams {
    fn default() -> Self {
        Self {
            brush_slot: default_brush_slot(),
            water_load: default_water_load(),
            belly_ink: default_belly_ink(),
            tip_ink: default_tip_ink(),
            tip_rgb: default_ink_rgb(),
            belly_rgb: default_ink_rgb(),
            pigment_type: default_pigment_type(),
            wipe_excess: 0.0,
            reshape_tip: true,
        }
    }
}

/// 挂接在文档物理世界中的有状态毛笔蓄墨器（按 `brush_slot` 持久化，支持 Atom 重放回滚）。
/// V6.0 跨笔锋势记忆（行草书“笔断意连、顺锋切入、借势翻锋”与散锋累积状态）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushTipCarryover {
    pub last_end_pos: [f32; 2],
    pub last_dir: [f32; 2],
    pub tip_torsion: f32,
    pub splay_accum: f32,
    pub valid: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushReservoirState {
    pub tip_ink: f32,
    pub belly_ink: f32,
    pub water_load: f32,
    pub tip_rgb: [u8; 3],
    pub belly_rgb: [u8; 3],
    pub pigment_id: String,
    pub total_travel_px: f32,
    /// V6.0 跨笔锋势与散锋记忆状态（按 brush_slot 持久化）。
    #[serde(default)]
    pub carryover: BrushTipCarryover,
}

impl Default for BrushReservoirState {
    fn default() -> Self {
        Self::from_dip(&DipInkParams::default())
    }
}

impl BrushReservoirState {
    /// 由一次 `dip_ink` 初始化/重置蓄墨器。
    pub fn from_dip(p: &DipInkParams) -> Self {
        let keep = (1.0 - p.wipe_excess.clamp(0.0, 0.85)).max(0.15);
        Self {
            tip_ink: (p.tip_ink.clamp(0.0, 1.0) * (0.35 + 0.65 * keep)).clamp(0.0, 1.0),
            belly_ink: (p.belly_ink.clamp(0.0, 1.0) * (0.45 + 0.55 * keep)).clamp(0.0, 1.0),
            water_load: (p.water_load.clamp(0.0, 1.0) * keep).clamp(0.0, 1.0),
            tip_rgb: p.tip_rgb,
            belly_rgb: p.belly_rgb,
            pigment_id: p.pigment_type.clone(),
            total_travel_px: 0.0,
            carryover: BrushTipCarryover::default(),
        }
    }

    /// V6.0 蘸墨更新现有蓄墨器（保留或按 `reshape_tip` 聚拢笔锋状态）。
    pub fn apply_dip(&mut self, p: &DipInkParams) {
        let prev_carryover = self.carryover;
        *self = Self::from_dip(p);
        if !p.reshape_tip {
            self.carryover = prev_carryover;
        }
    }

    /// 沿笔画单步耗墨：
    /// - `tip_ink` 消耗最快，并由笔肚水分向笔尖缓慢毛细稀释补充；
    /// - `water_load` 次之；
    /// - `belly_ink` 最慢；
    ///
    /// 返回当前步的 `(有效笔尖墨浓, 有效笔肚墨浓, 有效含水量)`。
    #[inline]
    pub fn deplete_step(
        &mut self,
        step_px: f32,
        contact_width_px: f32,
        paper_absorb_rate: f32,
    ) -> (f32, f32, f32) {
        let eff_tip = self.tip_ink.clamp(0.0, 1.0);
        let eff_belly = self.belly_ink.clamp(0.0, 1.0);
        let eff_water = self.water_load.clamp(0.0, 1.0);

        if step_px <= 0.0 {
            return (eff_tip, eff_belly, eff_water);
        }

        // 归一化纸面吸墨强度（生宣 0.18 -> ~1.0，熟宣 0.03 -> ~0.35）
        let absorb_factor = (0.25 + paper_absorb_rate * 4.2).clamp(0.25, 1.5);
        // 大号宽笔（斗笔/大羊毫）笔肚蓄墨容积随笔径增大，使用平方根亚线性缩放（0.45..1.20）
        let area_factor = (contact_width_px / 16.0).max(0.01).sqrt().clamp(0.45, 1.20);
        // 颜料悬浮黏度调制：重矿物颗粒挂纸更快（~1.16x），植物透明色流动性更强（~0.92x）
        let pigment_drain_mul = match self.pigment_id.as_str() {
            "shi_qing" | "tou_qing" | "er_qing" | "shi_lv" | "tou_lv" | "er_lv" | "zhu_sha"
            | "hu_fen" | "zhe_shi" => 1.15,
            "hua_qing" | "teng_huang" | "yan_zhi" | "shu_hong" => 0.92,
            _ => 1.0,
        };
        let base_drain = step_px * 0.00020 * absorb_factor * area_factor * pigment_drain_mul;

        // 1. 笔尖消耗最快（~1.65x）
        self.tip_ink = (self.tip_ink - base_drain * 1.65).max(0.0);
        // 2. 水分次之（~0.95x）
        self.water_load = (self.water_load - base_drain * 0.95).max(0.0);
        // 3. 笔肚淡墨最慢（~0.55x）
        self.belly_ink = (self.belly_ink - base_drain * 0.55).max(0.0);

        // 4. 双向毛细均衡：
        //    - 笔尖浓、笔肚淡时，笔肚清水向笔尖毛细稀释；
        //    - 笔尖耗竭而笔肚仍有余墨余水时，笔腹向笔尖微弱续墨（笔腹补墨）
        if self.water_load > 0.05 {
            if self.tip_ink > self.belly_ink {
                let dilute = (base_drain * 0.45 * self.water_load).min(0.15);
                self.tip_ink += (self.belly_ink - self.tip_ink) * dilute;
            } else if self.water_load > 0.14 && self.belly_ink > self.tip_ink + 0.02 {
                let replenish = (base_drain * 0.28 * self.water_load).min(0.08);
                self.tip_ink += (self.belly_ink - self.tip_ink) * replenish;
            }
        }

        let prev_tick = (self.total_travel_px * 0.08) as u32;
        self.total_travel_px += step_px;
        let next_tick = (self.total_travel_px * 0.08) as u32;

        // 5. 一笔双色/三色毛细混色：高含水行笔时，笔肚底色沿笔毫缓慢向笔尖洇融
        if self.tip_rgb != self.belly_rgb && self.water_load > 0.14 && next_tick > prev_tick {
            let ticks = (next_tick - prev_tick).min(16) as i32;
            let step_rate = (0.018 * absorb_factor * self.water_load).clamp(0.002, 0.06);
            let blend = (1.0 - (1.0 - step_rate).powi(ticks)).clamp(0.0, 0.22);
            for ch in 0..3 {
                let t_c = self.tip_rgb[ch] as i32;
                let b_c = self.belly_rgb[ch] as i32;
                let diff = b_c - t_c;
                if diff != 0 {
                    let mut delta = (diff as f32 * blend).round() as i32;
                    if delta == 0 && diff.abs() >= 10 && self.water_load > 0.28 {
                        delta = diff.signum();
                    }
                    self.tip_rgb[ch] = (t_c + delta).clamp(0, 255) as u8;
                }
            }
        }

        // 6. 散锋动态演化：渴墨/枯笔阶段笔毫散锋累积；饱水行笔时毛细表面张力促使散锋局部自然聚拢
        if self.water_load < 0.34 {
            let dry_rate = ((0.34 - self.water_load) / 0.34).clamp(0.0, 1.0);
            self.carryover.splay_accum =
                (self.carryover.splay_accum + step_px * 0.00055 * dry_rate).clamp(0.0, 0.85);
        } else if self.water_load > 0.58 && self.carryover.splay_accum > 0.0 {
            let wet_cohesion = ((self.water_load - 0.58) / 0.42).clamp(0.0, 1.0);
            self.carryover.splay_accum =
                (self.carryover.splay_accum - step_px * 0.00028 * wet_cohesion).max(0.0);
        }

        (eff_tip, eff_belly, eff_water)
    }

    /// V4.6 一蘸多字“涨—润—渴—枯”阶段判定，辅助连续书写的蘸墨与枯飞白节奏。
    pub fn zhuang_ku_phase(&self) -> &'static str {
        let energy = self.tip_ink * 0.55 + self.water_load * 0.45;
        if energy >= 0.72 {
            "saturated_run"
        } else if energy >= 0.46 {
            "rich_nong"
        } else if energy >= 0.24 {
            "thirsty_ke"
        } else {
            "dry_feibai"
        }
    }

    /// 导出给 MCP `brush_stroke` 回执的简洁余量结构。
    pub fn remaining_json(&self) -> serde_json::Value {
        serde_json::json!({
            "tip_ink": (self.tip_ink * 1000.0).round() / 1000.0,
            "belly_ink": (self.belly_ink * 1000.0).round() / 1000.0,
            "water_load": (self.water_load * 1000.0).round() / 1000.0,
            "total_travel_px": (self.total_travel_px * 10.0).round() / 10.0,
            "pigment_type": self.pigment_id,
            "zhuang_ku_phase": self.zhuang_ku_phase(),
            "splay_accum": (self.carryover.splay_accum * 1000.0).round() / 1000.0,
            "tip_torsion": (self.carryover.tip_torsion * 1000.0).round() / 1000.0,
        })
    }
}

/// 归一化接触通量下的双舱蓄墨双指数解析基函数 $(\Psi_{    ext{tip}}, \Psi_{    ext{belly}})$。
///
/// 由双舱线性常微分方程组：
/// $$rac{d I_{    ext{tip}}}{d    ilde{\Phi}} = -(\delta_{    ext{dep}} + k_c) I_{    ext{tip}} + k_c I_{    ext{belly}},\quad
/// rac{d I_{    ext{belly}}}{d    ilde{\Phi}} = eta_{tb} k_c (I_{    ext{tip}} - I_{    ext{belly}})$$
/// 精确求解矩阵指数，实现 $I_{    ext{tip}}(    ilde{\Phi}) = \Psi_{    ext{tip}}(    ilde{\Phi}) I_{    ext{tip},0} + \Psi_{    ext{belly}}(    ilde{\Phi}) I_{    ext{belly},0}$。
#[inline]
pub fn reservoir_biexp_basis(phi_norm: f32, depletion: f32, water_cap_mul: f32) -> (f32, f32) {
    let beta_tb = 0.25_f32;
    let dep = depletion.clamp(0.02, 2.5);
    let kc = 0.18_f32 / water_cap_mul.clamp(0.3, 2.5);
    let tr = dep + (1.0 + beta_tb) * kc;
    let det = beta_tb * kc * dep;
    let disc = (tr * tr - 4.0 * det).max(1e-8).sqrt();

    let lam1 = 0.5 * (tr + disc);
    let lam2 = 0.5 * (tr - disc);

    let phi = phi_norm.max(0.0);
    let e1 = (-lam1 * phi).exp();
    let e2 = (-lam2 * phi).exp();

    let inv_gap = 1.0 / disc;
    let psi_tip = ((lam1 - dep - kc) * e2 - (lam2 - dep - kc) * e1) * inv_gap;
    let psi_belly = (kc * (e2 - e1)) * inv_gap;
    (psi_tip.clamp(0.0, 1.5), psi_belly.clamp(0.0, 1.5))
}

/// 给定区间采样点 $(    ilde{\Phi}_m, Y_m)$，闭式求解有界最优初值 $(I_{    ext{tip},0}, I_{    ext{belly},0}) \in [    ext{min\_ink}, 1.0]^2$
/// 及拟合残差平方和（RSS）。
pub fn fit_segment_initial_ink_closed_form(
    samples_phi_y: &[(f32, f32)],
    depletion: f32,
    water_cap_mul: f32,
    min_ink: f32,
) -> (f32, f32, f32) {
    if samples_phi_y.is_empty() {
        return (0.85, 0.70, 0.0);
    }
    let lo = min_ink.clamp(0.05, 0.95);
    let (mut g11, mut g12, mut g22, mut b1, mut b2) = (1e-4_f32, 0.0, 1e-4_f32, 0.0, 0.0);
    for &(phi, y) in samples_phi_y {
        let (p1, p2) = reservoir_biexp_basis(phi, depletion, water_cap_mul);
        g11 += p1 * p1;
        g12 += p1 * p2;
        g22 += p2 * p2;
        b1 += p1 * y;
        b2 += p2 * y;
    }
    let det = (g11 * g22 - g12 * g12).max(1e-8);
    let mut it0 = (g22 * b1 - g12 * b2) / det;
    let mut ib0 = (g11 * b2 - g12 * b1) / det;

    if it0 < lo || it0 > 1.0 {
        it0 = it0.clamp(lo, 1.0);
        ib0 = ((b2 - g12 * it0) / g22).clamp(lo, 1.0);
    }
    if ib0 < lo || ib0 > 1.0 {
        ib0 = ib0.clamp(lo, 1.0);
        it0 = ((b1 - g12 * ib0) / g11).clamp(lo, 1.0);
    }

    let mut rss = 0.0_f32;
    for &(phi, y) in samples_phi_y {
        let (p1, p2) = reservoir_biexp_basis(phi, depletion, water_cap_mul);
        let err = y - (p1 * it0 + p2 * ib0);
        rss += err * err;
    }
    (it0, ib0, rss)
}

/// 整版/整字一次蘸墨区间拟合结果。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DipSegmentFit {
    pub segment_id: usize,
    pub start_idx: usize,
    pub end_idx: usize,
    pub tip_ink_init: f32,
    pub belly_ink_init: f32,
    pub rss: f32,
}

/// 1D Potts / PELT 精确动态规划蘸墨重置点检测：
/// 输入按书写顺序排列的每笔 `(接触通量增量 d_phi, 观测墨度 y)`，
/// 全局最优划分蘸墨区间，返回各段初始蓄墨量与蘸墨边界。
pub fn detect_plate_dip_ink_resets_dp(
    stroke_dphi_y: &[(f32, f32)],
    depletion: f32,
    water_cap_mul: f32,
    dip_penalty: f32,
    min_ink: f32,
) -> Vec<DipSegmentFit> {
    let n = stroke_dphi_y.len();
    if n == 0 {
        return Vec::new();
    }
    let pen = dip_penalty.max(1e-4);
    let mut dp = vec![f32::INFINITY; n + 1];
    let mut prev = vec![0usize; n + 1];
    let mut seg_params = vec![(0.85_f32, 0.70_f32, 0.0_f32); n + 1];
    dp[0] = -pen;

    let mut seg_buf: Vec<(f32, f32)> = Vec::with_capacity(n);
    for q in 1..=n {
        // 限制最大单蘸窗口 48 笔，保持 O(N) 亚毫秒耗时
        let r_start = q.saturating_sub(48);
        for r in r_start..q {
            seg_buf.clear();
            let mut cum_phi = 0.0_f32;
            for idx in r..q {
                let (dphi, y) = stroke_dphi_y[idx];
                cum_phi += dphi.max(0.0);
                seg_buf.push((cum_phi, y));
            }
            let (it0, ib0, rss) =
                fit_segment_initial_ink_closed_form(&seg_buf, depletion, water_cap_mul, min_ink);
            // 蘸墨重置约束：若非首段且蘸墨后初墨并未高于前一段末观测墨度，附加小惩罚防伪切分
            let non_jump_pen = if r > 0 {
                let prev_y = stroke_dphi_y[r - 1].1;
                let cur_y = stroke_dphi_y[r].1;
                if cur_y < prev_y + 0.04 {
                    pen * 0.75
                } else {
                    0.0
                }
            } else {
                0.0
            };
            let cand = dp[r] + rss + pen + non_jump_pen;
            if cand < dp[q] {
                dp[q] = cand;
                prev[q] = r;
                seg_params[q] = (it0, ib0, rss);
            }
        }
    }

    let mut raw_segs = Vec::new();
    let mut cur = n;
    while cur > 0 {
        let r = prev[cur];
        let (it0, ib0, rss) = seg_params[cur];
        raw_segs.push((r, cur - 1, it0, ib0, rss));
        cur = r;
    }
    raw_segs.reverse();
    raw_segs
        .into_iter()
        .enumerate()
        .map(|(seg_id, (s, e, it0, ib0, rss))| DipSegmentFit {
            segment_id: seg_id,
            start_idx: s,
            end_idx: e,
            tip_ink_init: it0,
            belly_ink_init: ib0,
            rss,
        })
        .collect()
}

/// 笔间空中移位 Minimum-Jerk（五次 Hermite 最小加加速度）解析结果。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PenUpMinJerkResult {
    pub duration_ms: f32,
    pub peak_lift_z: f32,
    pub distance_em: f32,
}

/// 计算相邻两笔间的物理最小加加速度（Minimum-Jerk）空中移位时长与最高提笔高度。
///
/// 依据 Flash & Hogan (1985) 五次多项式最小急动度模型：
/// $$T_{    ext{air}}^* = T_0 + lpha_d \sqrt{\|\Delta \mathbf{p}\|_{    ext{em}}} + eta_    heta (1 - \cos\Delta    heta)$$
/// 并随书体节奏系数缩放（草书/行书更紧凑，楷书/隶书更沉稳）。
pub fn compute_penup_min_jerk(
    p_end_em: [f32; 2],
    dir_end: [f32; 2],
    p_start_em: [f32; 2],
    dir_start: [f32; 2],
    script: &str,
) -> PenUpMinJerkResult {
    let dx = p_start_em[0] - p_end_em[0];
    let dy = p_start_em[1] - p_end_em[1];
    let dist = dx.hypot(dy);
    let e_len = dir_end[0].hypot(dir_end[1]).max(1e-5);
    let s_len = dir_start[0].hypot(dir_start[1]).max(1e-5);
    let cos_th = ((dir_end[0] * dir_start[0] + dir_end[1] * dir_start[1]) / (e_len * s_len))
        .clamp(-1.0, 1.0);

    let tempo_scale = match script.to_ascii_lowercase().as_str() {
        "caoshu" => 0.65,
        "xingshu" => 0.80,
        "kaishu" => 1.05,
        "lishu" | "zhuanshu" => 1.20,
        _ => 1.0,
    };
    let raw_ms = (32.0 + 4.8 * dist.sqrt() + 18.0 * (1.0 - cos_th)) * tempo_scale;
    let duration_ms = raw_ms.clamp(18.0, 420.0);
    // 距离越大提笔越高；近距离连带（< 80 em）保持低空掠纸
    let peak_lift_z = (0.72 + 0.28 * (dist / 350.0).clamp(0.0, 1.0)).clamp(0.70, 1.0);
    PenUpMinJerkResult {
        duration_ms,
        peak_lift_z,
        distance_em: dist,
    }
}

#[cfg(test)]
mod reservoir_inverse_tests {
    use super::*;

    #[test]
    fn biexp_closed_form_recovers_ground_truth_initial_ink() {
        let dep = 0.28_f32;
        let mu_w = 1.15_f32;
        let true_tip = 0.92_f32;
        let true_belly = 0.68_f32;
        let samples: Vec<(f32, f32)> = (0..12)
            .map(|i| {
                let phi = i as f32 * 0.45;
                let (p1, p2) = reservoir_biexp_basis(phi, dep, mu_w);
                (phi, p1 * true_tip + p2 * true_belly)
            })
            .collect();
        let (est_tip, est_belly, rss) =
            fit_segment_initial_ink_closed_form(&samples, dep, mu_w, 0.10);
        assert!((est_tip - true_tip).abs() < 0.015, "tip: {est_tip}");
        assert!((est_belly - true_belly).abs() < 0.025, "belly: {est_belly}");
        assert!(rss < 1e-4, "rss: {rss}");
    }

    #[test]
    fn dp_detects_exact_dip_ink_changepoint() {
        let dep = 0.30_f32;
        let mu_w = 1.0_f32;
        let mut obs = Vec::new();
        // 第一蘸：6 笔，从 (0.94, 0.72) 衰减
        let mut phi = 0.0_f32;
        for _ in 0..6 {
            phi += 0.75;
            let (p1, p2) = reservoir_biexp_basis(phi, dep, mu_w);
            obs.push((0.75, p1 * 0.94 + p2 * 0.72));
        }
        // 第二蘸：6 笔，在索引 6 处重新蘸墨回到 (0.96, 0.78)
        phi = 0.0;
        for _ in 0..6 {
            phi += 0.75;
            let (p1, p2) = reservoir_biexp_basis(phi, dep, mu_w);
            obs.push((0.75, p1 * 0.96 + p2 * 0.78));
        }
        let segs = detect_plate_dip_ink_resets_dp(&obs, dep, mu_w, 0.015, 0.10);
        assert_eq!(segs.len(), 2, "expected 2 dip segments, got {:?}", segs);
        assert_eq!(segs[0].start_idx, 0);
        assert_eq!(segs[0].end_idx, 5);
        assert_eq!(segs[1].start_idx, 6);
        assert_eq!(segs[1].end_idx, 11);
    }

    #[test]
    fn penup_min_jerk_scales_with_distance_and_script() {
        let r_short = compute_penup_min_jerk(
            [100.0, 100.0],
            [1.0, 0.0],
            [140.0, 100.0],
            [1.0, 0.0],
            "xingshu",
        );
        let r_long = compute_penup_min_jerk(
            [100.0, 100.0],
            [1.0, 0.0],
            [600.0, 500.0],
            [-1.0, 0.0],
            "kaishu",
        );
        assert!(r_long.duration_ms > r_short.duration_ms * 1.5);
        assert!(r_long.peak_lift_z > r_short.peak_lift_z);
    }
}
