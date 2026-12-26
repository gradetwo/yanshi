//! 2D 径向/轴向 9×6 多色蓄墨网格（“一笔蘸三色”）与笔—纸双向毛细传输（蓝图问题 6）。

use crate::spectral_engine::fiber_tensor::{exp_neg_fast_lut, exp_neg_lut};
use crate::spectral_engine::km8::TileSlotSpec;
use crate::spectral_engine::xpbd_bristle::{
    MultiTuftBristleState, NODES_PER_TUFT, NUM_BRIDGES, NUM_TUFTS,
};

pub const MAX_BRUSH_PIGMENTS: usize = 4;

/// 9 束 × 6 节三维毛细多孔蓄墨池（支持最多 4 种颜料同步输运与双向沾染拖色）。
#[repr(C, align(64))]
#[derive(Clone, Debug)]
pub struct GridReservoirState {
    pub brush_pigments: [TileSlotSpec; MAX_BRUSH_PIGMENTS],
    /// 各腔室水量 [mm³]。
    pub water_mm3: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    /// 各腔室静态孔隙容积 [mm³]。
    pub max_capacity_mm3: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    /// 各腔室中各颜料质量。
    pub pigment_mass: [[[f32; NODES_PER_TUFT]; NUM_TUFTS]; MAX_BRUSH_PIGMENTS],
    /// 向笔尖递增的毛细吸力基势。
    pub suction_potential_base: [f32; NODES_PER_TUFT],
    /// 湿水稀释与纸→笔反向沾染强度（`0.0` 禁止反向吸墨/剪切刮白，`0..=1` 柔和拖色/水破墨）。
    pub water_dilutes_ink: f32,
}

#[inline(always)]
pub(crate) fn pow_one_minus_1p3_lut() -> &'static [f32; 513] {
    static LUT: std::sync::OnceLock<[f32; 513]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f32; 513];
        for (i, slot) in t.iter_mut().enumerate() {
            let u = 1.0 - (i as f32) * (1.0 / 512.0);
            *slot = libm::powf(u.max(0.0), 1.3);
        }
        t
    })
}

#[inline(always)]
pub(crate) fn pow_one_minus_1p4_lut() -> &'static [f32; 513] {
    static LUT: std::sync::OnceLock<[f32; 513]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f32; 513];
        for (i, slot) in t.iter_mut().enumerate() {
            let u = 1.0 - (i as f32) * (1.0 / 512.0);
            *slot = libm::powf(u.max(0.0), 1.4);
        }
        t
    })
}

#[inline(always)]
fn pow_one_minus_1p3(x: f32) -> f32 {
    let idx = (x.clamp(0.0, 1.0) * 512.0 + 0.5) as usize;
    pow_one_minus_1p3_lut()[idx.min(512)]
}

#[inline(always)]
fn pow_one_minus_1p4(x: f32) -> f32 {
    let idx = (x.clamp(0.0, 1.0) * 512.0 + 0.5) as usize;
    pow_one_minus_1p4_lut()[idx.min(512)]
}

impl GridReservoirState {
    pub fn new(belly_radius_mm: f32, water_capacity_mul: f32) -> Self {
        // 真实毛笔圆锥笔腹容积标定（含水腔室覆盖 300-500mm 常规单笔不断墨）
        let base_vol =
            (2.60 * belly_radius_mm * belly_radius_mm * water_capacity_mul.clamp(0.4, 4.0))
                .max(0.18);
        let mut max_cap = [[0.0f32; NODES_PER_TUFT]; NUM_TUFTS];
        let mut suction = [0.0f32; NODES_PER_TUFT];
        for j in 0..NODES_PER_TUFT {
            let u = (j as f32) / ((NODES_PER_TUFT - 1) as f32);
            // 笔肚容积大、笔尖细但毛细吸力势更强
            let vol_profile = 1.0 - 0.72 * u * u;
            suction[j] = 0.8 + 1.8 * u;
            for k in 0..NUM_TUFTS {
                let tuft_w = if k == 0 { 1.35 } else { 0.85 };
                max_cap[k][j] = base_vol * vol_profile * tuft_w;
            }
        }
        Self {
            brush_pigments: [TileSlotSpec::empty(); MAX_BRUSH_PIGMENTS],
            water_mm3: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            max_capacity_mm3: max_cap,
            pigment_mass: [[[0.0; NODES_PER_TUFT]; NUM_TUFTS]; MAX_BRUSH_PIGMENTS],
            suction_potential_base: suction,
            water_dilutes_ink: 0.72,
        }
    }

    /// 分配或查找笔内颜料槽。
    pub fn ensure_brush_pigment(&mut self, spec: TileSlotSpec) -> usize {
        for p in 0..MAX_BRUSH_PIGMENTS {
            if self.brush_pigments[p].is_active()
                && self.brush_pigments[p].pigment_id == spec.pigment_id
            {
                return p;
            }
        }
        for p in 0..MAX_BRUSH_PIGMENTS {
            if !self.brush_pigments[p].is_active() {
                self.brush_pigments[p] = spec;
                self.brush_pigments[p].active = 1;
                return p;
            }
        }
        // 4 槽满时合并至动力学最接近槽
        let mut best_p = 0;
        let mut best_d = f32::INFINITY;
        for p in 0..MAX_BRUSH_PIGMENTS {
            let d = self.brush_pigments[p].transport_distance(&spec);
            if d < best_d {
                best_d = d;
                best_p = p;
            }
        }
        self.brush_pigments[best_p].merge_linear_km(&spec, 0.35);
        best_p
    }

    /// 国画标准“一笔蘸三色”初始化协议：
    /// 1. 整笔蓄底水/淡色（j = 0..6）；
    /// 2. 笔腰蘸中色（j = 2..6，可带侧向偏角 `side_angle_rad`）；
    /// 3. 笔尖点重色/焦墨（j = 5）。
    #[allow(clippy::too_many_arguments)]
    pub fn dip_three_tone(
        &mut self,
        water_saturation: f32,
        base_pigment: Option<(TileSlotSpec, f32)>,
        waist_pigment: Option<(TileSlotSpec, f32, f32)>,
        tip_pigment: Option<(TileSlotSpec, f32)>,
    ) {
        let sat = water_saturation.clamp(0.05, 1.0);
        for p in 0..MAX_BRUSH_PIGMENTS {
            self.brush_pigments[p] = TileSlotSpec::empty();
            for k in 0..NUM_TUFTS {
                self.pigment_mass[p][k].fill(0.0);
            }
        }
        for k in 0..NUM_TUFTS {
            for j in 0..NODES_PER_TUFT {
                self.water_mm3[k][j] = self.max_capacity_mm3[k][j] * sat;
            }
        }

        if let Some((spec, conc)) = base_pigment {
            let slot = self.ensure_brush_pigment(spec);
            for k in 0..NUM_TUFTS {
                for j in 0..NODES_PER_TUFT {
                    self.pigment_mass[slot][k][j] = self.water_mm3[k][j] * conc.max(0.0);
                }
            }
        }

        if let Some((spec, conc, side_bias)) = waist_pigment {
            let slot = self.ensure_brush_pigment(spec);
            let bias = side_bias.clamp(0.0, 1.0);
            for k in 0..NUM_TUFTS {
                let side_w = if k == 0 {
                    0.75
                } else {
                    let ang = ((k - 1) as f32) * (core::f32::consts::TAU / 8.0);
                    1.0 - bias * 0.5 * (1.0 - libm::cosf(ang))
                };
                for j in 2..NODES_PER_TUFT {
                    self.pigment_mass[slot][k][j] += self.water_mm3[k][j] * conc.max(0.0) * side_w;
                }
            }
        }

        if let Some((spec, conc)) = tip_pigment {
            let slot = self.ensure_brush_pigment(spec);
            let tip = NODES_PER_TUFT - 1;
            let c_tip = conc.max(0.0);
            for k in 0..NUM_TUFTS {
                // 笔尖直接高浓点色（覆盖 j=5 全量 + j=4 主量），确保起笔段鲜明呈现笔尖色（如胭脂/焦墨）
                self.pigment_mass[slot][k][tip] += 2.6 * self.water_mm3[k][tip] * c_tip;
                self.pigment_mass[slot][k][tip - 1] += 1.05 * self.water_mm3[k][tip - 1] * c_tip;
            }
        }
    }

    /// 向后兼容转换：将旧 `InkStrokeRequest` 的 `side_ink_gradient` 与 `longitudinal_ink_gradient`
    /// 自动编译为 2D 腔室装填分布（默认按纯黑墨色反求 Beer-Lambert 浓度）。
    pub fn from_legacy_gradients(
        belly_radius_mm: f32,
        water_load: f32,
        pigment: TileSlotSpec,
        tip_ink: f32,
        belly_ink: f32,
        side_grad: f32,
        long_grad: f32,
    ) -> Self {
        Self::from_legacy_gradients_calibrated(
            belly_radius_mm,
            1.0,
            water_load,
            pigment,
            [0, 0, 0],
            [0, 0, 0],
            tip_ink,
            belly_ink,
            side_grad,
            long_grad,
        )
    }

    /// 结合颜料自身 K-M 吸收强度与目标 RGB/不透明度，按 Beer-Lambert 非线性反算真实质量浓度，
    /// 保证五墨（清/淡/中/浓/焦）与淡赭石/花青/藤黄等矿物植物色层次分明。
    #[allow(clippy::too_many_arguments)]
    pub fn from_legacy_gradients_calibrated(
        belly_radius_mm: f32,
        water_capacity_mul: f32,
        water_load: f32,
        pigment: TileSlotSpec,
        tip_rgb: [u8; 3],
        belly_rgb: [u8; 3],
        tip_ink: f32,
        belly_ink: f32,
        side_grad: f32,
        long_grad: f32,
    ) -> Self {
        Self::from_legacy_gradients_calibrated_ex(
            belly_radius_mm,
            water_capacity_mul,
            water_load,
            pigment,
            tip_rgb,
            belly_rgb,
            tip_ink,
            belly_ink,
            side_grad,
            0.28,
            long_grad,
            0.72,
        )
    }

    /// 完整版蓄墨池标定：同时接入 `side_ink_min_ratio`（防止侧锋淡侧过低留下白缝）与 `water_dilutes_ink`。
    #[allow(clippy::too_many_arguments)]
    pub fn from_legacy_gradients_calibrated_ex(
        belly_radius_mm: f32,
        water_capacity_mul: f32,
        water_load: f32,
        pigment: TileSlotSpec,
        tip_rgb: [u8; 3],
        belly_rgb: [u8; 3],
        tip_ink: f32,
        belly_ink: f32,
        side_grad: f32,
        side_min_ratio: f32,
        long_grad: f32,
        water_dilutes_ink: f32,
    ) -> Self {
        let mut r = Self::new(belly_radius_mm, water_capacity_mul);
        r.water_dilutes_ink = water_dilutes_ink.clamp(0.0, 1.0);
        let slot = r.ensure_brush_pigment(pigment);
        let sat = water_load.clamp(0.08, 1.0);

        let k_avg = (pigment.k_spec.iter().sum::<f32>()
            / (crate::spectral_engine::km8::KM_BANDS as f32))
            .max(0.35);
        // 炭墨类（油烟/松烟/宿墨/宿墨淡晕）由 RGB 明度 + opacity 共同决定五墨浓淡
        let is_carbon_ink = matches!(pigment.pigment_id, 1 | 2 | 3 | 12);
        let rgb_to_lin_luma = |rgb: [u8; 3]| -> f32 {
            let rl = crate::spectral_engine::km8::srgb_u8_to_linear(rgb[0]);
            let gl = crate::spectral_engine::km8::srgb_u8_to_linear(rgb[1]);
            let bl = crate::spectral_engine::km8::srgb_u8_to_linear(rgb[2]);
            (0.2126 * rl + 0.7152 * gl + 0.0722 * bl).clamp(0.0, 1.0)
        };
        let tip_luma_lin = rgb_to_lin_luma(tip_rgb);
        let belly_luma_lin = rgb_to_lin_luma(belly_rgb);

        // 极细笔（如 1.5..4px 界画/松针/小楷，belly_radius_mm <= 1.2mm）接触时间短、单位像素注墨量小，
        // 需按笔腹半径做物理补偿，避免细线退化为淡铅笔灰
        let fine_brush_boost = (1.25 / belly_radius_mm.max(0.35)).clamp(1.0, 3.2);
        let is_mineral_grade = matches!(pigment.pigment_id, 8 | 9 | 14 | 15 | 16 | 17);
        let target_conc = |ink_op: f32, luma_lin: f32| -> f32 {
            let op = ink_op.clamp(0.0, 1.0);
            if op <= 1e-4 {
                return 0.0;
            }
            if is_carbon_ink {
                // 非线性五墨标定曲线：dan(darkness~0.39) 保持通透淡灰，nong/jiao(darkness>=0.85) 陡升至深沉乌黑(luma<25)
                let darkness = (op * (1.0 - luma_lin)).clamp(0.0, 1.0);
                let t_target = (1.0 - darkness).clamp(0.003, 0.98);
                let tau = -libm::logf(t_target);
                let deep_excess = ((darkness - 0.50).max(0.0)) / 0.50;
                let deep_boost = 1.0 + 7.5 * libm::powf(deep_excess, 2.1);
                (tau * deep_boost * fine_brush_boost / (2.0 * k_avg * 0.21)).clamp(0.03, 28.0)
            } else if is_mineral_grade {
                // 石青/石绿（头青二青三青、头绿二绿三绿）：保留各自真实的 K/S 浓淡分层，不再被 k_avg 抵消
                let t_target = (1.0 - 0.90 * op).clamp(0.03, 0.96);
                let tau = -libm::logf(t_target);
                (tau * fine_brush_boost / (2.0 * 1.45 * 0.14)).clamp(0.06, 9.5)
            } else {
                // 其余植物/矿物彩色颜料按不透明度非线性反算
                let t_target = (1.0 - 0.88 * op).clamp(0.05, 0.96);
                let tau = -libm::logf(t_target);
                (tau * fine_brush_boost / (2.0 * k_avg * 0.16)).clamp(0.04, 6.0)
            }
        };

        let conc_tip = target_conc(tip_ink, tip_luma_lin);
        let conc_belly = target_conc(belly_ink, belly_luma_lin);

        let sg = side_grad.clamp(0.0, 1.0);
        let side_floor = side_min_ratio.clamp(0.08, 0.85);
        for k in 0..NUM_TUFTS {
            let side_mul = if k == 0 {
                (1.0 - 0.35 * sg).max(side_floor)
            } else {
                let ang = ((k - 1) as f32) * (core::f32::consts::TAU / 8.0);
                let s = 0.5 * (1.0 + libm::cosf(ang));
                (1.0 + 0.18 * sg * s - sg * (1.0 - s) * 0.84).max(side_floor)
            };
            for j in 0..NODES_PER_TUFT {
                let u = (j as f32) / ((NODES_PER_TUFT - 1) as f32);
                // 笔尖浓、笔肚淡时采用向笔尖陡升的非线性曲线，增强写意宽笔横向与轴向反差
                let u_profile = if conc_tip > conc_belly {
                    u * (0.65 + 0.35 * u)
                } else {
                    u
                };
                let base_conc = conc_belly + (conc_tip - conc_belly) * u_profile;
                let long_mul = (1.0 + long_grad.clamp(-1.0, 1.0) * (u - 0.5)).clamp(0.20, 1.85);
                r.water_mm3[k][j] = r.max_capacity_mm3[k][j] * sat;
                let conc_cal = (base_conc * side_mul * long_mul).max(0.0);
                // 干笔焦墨（低含水 sat < 0.50）单位水含墨浓度更高，避免随水量线性塌陷成淡铅笔灰
                let dry_ink_vol = r.max_capacity_mm3[k][j] * sat.max(0.50);
                r.pigment_mass[slot][k][j] = dry_ink_vol * conc_cal;
            }
        }
        r
    }

    /// 计算各节点含水饱和度矩阵 $S_{k,j} \in [0, 1]$（供 XPBD 湿润软化与液桥断裂使用）。
    pub fn saturation_grid(&self) -> [[f32; NODES_PER_TUFT]; NUM_TUFTS] {
        let mut sat = [[0.0f32; NODES_PER_TUFT]; NUM_TUFTS];
        for k in 0..NUM_TUFTS {
            for j in 0..NODES_PER_TUFT {
                sat[k][j] =
                    (self.water_mm3[k][j] / self.max_capacity_mm3[k][j].max(1e-6)).clamp(0.0, 1.0);
            }
        }
        sat
    }

    /// 笔毫内部轴向毛细下渗 + 受液桥 `bridge_state` 门控的径向束间混色（严格质量守恒）。
    pub fn step_internal_capillary(&mut self, bristle: &MultiTuftBristleState, dt_s: f32) {
        let sat = self.saturation_grid();
        let mut psi = [[0.0f32; NODES_PER_TUFT]; NUM_TUFTS];
        for k in 0..NUM_TUFTS {
            for j in 0..NODES_PER_TUFT {
                // 毛细吸力势 + 按压挤出正压势
                psi[k][j] = -self.suction_potential_base[j] * pow_one_minus_1p4(sat[k][j])
                    + 0.45 * bristle.normal_force[k][j];
            }
        }

        // 1. 轴向补墨（笔肚 -> 笔腰 -> 笔尖，适度保留笔尖浓/笔肚淡层次）
        let g_axial = 2.85;
        for k in 0..NUM_TUFTS {
            for j in 0..(NODES_PER_TUFT - 1) {
                let dpsi = psi[k][j] - psi[k][j + 1];
                let mut q = g_axial * dpsi * dt_s;
                if q > 0.0 {
                    let room =
                        (self.max_capacity_mm3[k][j + 1] - self.water_mm3[k][j + 1]).max(0.0);
                    q = q.min(0.35 * self.water_mm3[k][j]).min(room);
                    if q > 1e-8 && self.water_mm3[k][j] > 1e-8 {
                        let frac = (q / self.water_mm3[k][j]).clamp(0.0, 0.35);
                        self.water_mm3[k][j] -= q;
                        self.water_mm3[k][j + 1] += q;
                        for p in 0..MAX_BRUSH_PIGMENTS {
                            if self.brush_pigments[p].is_active() {
                                let dm = self.pigment_mass[p][k][j] * frac;
                                self.pigment_mass[p][k][j] -= dm;
                                self.pigment_mass[p][k][j + 1] += dm;
                            }
                        }
                    }
                } else if q < 0.0 {
                    let q_back = (-q)
                        .min(0.35 * self.water_mm3[k][j + 1])
                        .min((self.max_capacity_mm3[k][j] - self.water_mm3[k][j]).max(0.0));
                    if q_back > 1e-8 && self.water_mm3[k][j + 1] > 1e-8 {
                        let frac = (q_back / self.water_mm3[k][j + 1]).clamp(0.0, 0.35);
                        self.water_mm3[k][j + 1] -= q_back;
                        self.water_mm3[k][j] += q_back;
                        for p in 0..MAX_BRUSH_PIGMENTS {
                            if self.brush_pigments[p].is_active() {
                                let dm = self.pigment_mass[p][k][j + 1] * frac;
                                self.pigment_mass[p][k][j + 1] -= dm;
                                self.pigment_mass[p][k][j] += dm;
                            }
                        }
                    }
                }
            }
        }

        // 2. 径向束间混色（受液桥 bridge_state 门控：分叉飞白后两束不再串流）
        let g_radial = 0.10;
        for b in 0..NUM_BRIDGES {
            let bs = bristle.bridge_state[b];
            if bs <= 0.02 {
                continue;
            }
            let (ka, kb) = (
                bristle.bridge_pairs[b].0 as usize,
                bristle.bridge_pairs[b].1 as usize,
            );
            for j in 1..NODES_PER_TUFT {
                let dpsi = psi[ka][j] - psi[kb][j];
                let q = bs * g_radial * dpsi * dt_s;
                if q > 1e-8 && self.water_mm3[ka][j] > 1e-8 {
                    let qa = q
                        .min(0.25 * self.water_mm3[ka][j])
                        .min((self.max_capacity_mm3[kb][j] - self.water_mm3[kb][j]).max(0.0));
                    let frac = (qa / self.water_mm3[ka][j]).clamp(0.0, 0.25);
                    self.water_mm3[ka][j] -= qa;
                    self.water_mm3[kb][j] += qa;
                    for p in 0..MAX_BRUSH_PIGMENTS {
                        if self.brush_pigments[p].is_active() {
                            let dm = self.pigment_mass[p][ka][j] * frac;
                            self.pigment_mass[p][ka][j] -= dm;
                            self.pigment_mass[p][kb][j] += dm;
                        }
                    }
                } else if q < -1e-8 && self.water_mm3[kb][j] > 1e-8 {
                    let qb = (-q)
                        .min(0.25 * self.water_mm3[kb][j])
                        .min((self.max_capacity_mm3[ka][j] - self.water_mm3[ka][j]).max(0.0));
                    let frac = (qb / self.water_mm3[kb][j]).clamp(0.0, 0.25);
                    self.water_mm3[kb][j] -= qb;
                    self.water_mm3[ka][j] += qb;
                    for p in 0..MAX_BRUSH_PIGMENTS {
                        if self.brush_pigments[p].is_active() {
                            let dm = self.pigment_mass[p][kb][j] * frac;
                            self.pigment_mass[p][kb][j] -= dm;
                            self.pigment_mass[p][ka][j] += dm;
                        }
                    }
                }
            }
        }
    }

    /// 笔—纸双向毛细交换（严格质量守恒）：
    /// - 纸面饱和时抑制继续释墨；
    /// - 笔过未干重色水洼（`paper_h_surf > 0`）时自然回吸颜料并带入后续笔划形成拖色。
    ///
    /// 返回 `(delta_paper_water_mm3, [delta_paper_pigment; MAX_BRUSH_PIGMENTS])`（正值表示笔→纸，负值表示纸→笔）。
    #[allow(clippy::too_many_arguments)]
    pub fn exchange_with_paper_cell(
        &mut self,
        tuft_k: usize,
        node_j: usize,
        normal_force: f32,
        slip_speed_mm_s: f32,
        contact_area_mm2: f32,
        paper_h_surf_mm: f32,
        paper_theta_cap: f32,
        paper_mobile_mass_by_brush_slot: &[f32; MAX_BRUSH_PIGMENTS],
        dt_s: f32,
    ) -> (f32, [f32; MAX_BRUSH_PIGMENTS]) {
        let w_b = self.water_mm3[tuft_k][node_j];
        let cap_b = self.max_capacity_mm3[tuft_k][node_j].max(1e-6);
        let sat_b = (w_b / cap_b).clamp(0.0, 1.0);

        let psi_brush = -self.suction_potential_base[node_j] * pow_one_minus_1p4(sat_b)
            + 0.65 * normal_force.max(0.0);
        // 纸面水膜平衡反压：已润湿至 ~0.075mm 水膜的像素自动趋近毛细平衡，防止子步加密/多束重叠重复抽空笔尖
        let psi_paper = 36.0 * paper_h_surf_mm - 1.95 * pow_one_minus_1p3(paper_theta_cap);

        let dil = self.water_dilutes_ink.clamp(0.0, 1.0);
        let paper_w_vol = paper_h_surf_mm * contact_area_mm2;
        let g_bp = 0.58;
        let raw_jw = g_bp * contact_area_mm2 * (psi_brush - psi_paper) * dt_s;
        let max_drain = 0.16 * w_b;
        // 接触角滞后与纸纤维毛细锁水：正常行笔单向释水为主，禁止后落细笔像干海绵抽空底层湿墨；
        // water_dilutes_ink == 0 时完全禁止纸→笔反向回吸。
        let (eff_raw_jw, max_rev_w) = if dil <= 0.01 {
            (raw_jw.max(0.0), 0.0)
        } else {
            let adj = if raw_jw < 0.0 {
                raw_jw * (0.10 * dil)
            } else {
                raw_jw
            };
            (adj, 0.03 * dil * paper_w_vol)
        };
        let jw = eff_raw_jw
            .clamp(-max_rev_w, max_drain)
            .clamp(-(cap_b - w_b).max(0.0), max_drain);

        self.water_mm3[tuft_k][node_j] = (w_b - jw).max(0.0);

        let mut delta_paper_c = [0.0f32; MAX_BRUSH_PIGMENTS];
        let wet_pick = paper_h_surf_mm / (paper_h_surf_mm + 0.012);

        for p in 0..MAX_BRUSH_PIGMENTS {
            if !self.brush_pigments[p].is_active() {
                continue;
            }
            let mb = self.pigment_mass[p][tuft_k][node_j];
            let mp = paper_mobile_mass_by_brush_slot[p];
            let conc_b = mb / (w_b + 1e-6);
            let conc_p = mp / (paper_w_vol + 1e-6);

            let adv_c = if jw >= 0.0 { jw * conc_b } else { jw * conc_p };
            // 仅在允许湿稀释且纸面浓度显著高于笔尖时允许微量剪切拖色，绝不沿笔道刮出白裂纹
            let dc = if dil <= 0.01 {
                adv_c.clamp(0.0, 0.45 * mb)
            } else {
                let is_clear_water = conc_b <= 1e-4;
                let k_pickup = if is_clear_water {
                    0.004 * dil
                } else {
                    0.002 * dil
                };
                let conc_diff = if is_clear_water {
                    conc_p
                } else {
                    (conc_p - 1.5 * conc_b).max(0.0)
                };
                let shear_pickup =
                    k_pickup * slip_speed_mm_s * contact_area_mm2 * wet_pick * conc_diff * dt_s;
                let max_rev_c = if is_clear_water {
                    0.035 * dil * mp
                } else {
                    0.012 * dil * mp
                };
                (adv_c - shear_pickup).clamp(-max_rev_c, 0.45 * mb)
            };
            self.pigment_mass[p][tuft_k][node_j] = (mb - dc).max(0.0);
            delta_paper_c[p] = dc;
        }

        (jw, delta_paper_c)
    }

    /// 去重合并多胶囊后的单像素精确指数毛细平衡交换（1 次调用等效 N 次重叠接触，零过冲、严格守恒）。
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn exchange_with_paper_cell_dedup(
        &mut self,
        tuft_k: usize,
        node_j: usize,
        normal_force: f32,
        slip_speed_mm_s: f32,
        px_area_mm2: f32,
        cov_sum: f32,
        paper_h_surf_mm: f32,
        paper_theta_cap: f32,
        paper_mobile_mass_by_brush_slot: &[f32; MAX_BRUSH_PIGMENTS],
        active_bps: &[usize],
        dt_s: f32,
        lut13: &[f32; 513],
        lut14: &[f32; 513],
    ) -> (f32, [f32; MAX_BRUSH_PIGMENTS]) {
        let w_b = self.water_mm3[tuft_k][node_j];
        let cap_b = self.max_capacity_mm3[tuft_k][node_j].max(1e-6);
        let sat_b = (w_b / cap_b).clamp(0.0, 1.0);
        let exp_lut = exp_neg_lut();

        let p14 = lut14[((sat_b * 512.0 + 0.5) as usize).min(512)];
        let p13 = lut13[((paper_theta_cap.clamp(0.0, 1.0) * 512.0 + 0.5) as usize).min(512)];
        let psi_brush = -self.suction_potential_base[node_j] * p14 + 0.65 * normal_force.max(0.0);
        let psi_paper = 36.0 * paper_h_surf_mm - 1.95 * p13;

        let dil = self.water_dilutes_ink.clamp(0.0, 1.0);
        let g_bp = 0.58;
        let k_eq = 36.0 * g_bp * cov_sum * dt_s;
        let raw_jw = (px_area_mm2 * (1.0 / 36.0))
            * (psi_brush - psi_paper)
            * (1.0 - exp_neg_fast_lut(exp_lut, k_eq));
        let paper_w_vol = paper_h_surf_mm * px_area_mm2 * cov_sum.min(1.0);
        let max_drain = (1.0 - exp_neg_fast_lut(exp_lut, 0.16 * cov_sum.max(1.0))) * w_b;
        let (eff_raw_jw, max_rev_w) = if dil <= 0.01 {
            (raw_jw.max(0.0), 0.0)
        } else {
            let adj = if raw_jw < 0.0 {
                raw_jw * (0.10 * dil)
            } else {
                raw_jw
            };
            (adj, 0.03 * dil * paper_w_vol)
        };
        let jw = eff_raw_jw
            .clamp(-max_rev_w, max_drain)
            .clamp(-(cap_b - w_b).max(0.0), max_drain);

        self.water_mm3[tuft_k][node_j] = (w_b - jw).max(0.0);

        let mut delta_paper_c = [0.0f32; MAX_BRUSH_PIGMENTS];
        let wet_pick = paper_h_surf_mm / (paper_h_surf_mm + 0.012);
        let inv_wb = 1.0 / (w_b + 1e-6);
        let inv_pw = 1.0 / (paper_w_vol + 1e-6);
        let shear_base = slip_speed_mm_s * px_area_mm2 * cov_sum.min(2.5) * wet_pick * dt_s;

        for &p in active_bps {
            let mb = self.pigment_mass[p][tuft_k][node_j];
            let mp = paper_mobile_mass_by_brush_slot[p];
            let conc_b = mb * inv_wb;
            let conc_p = mp * inv_pw;
            let adv_c = if jw >= 0.0 { jw * conc_b } else { jw * conc_p };
            let dc = if dil <= 0.01 {
                adv_c.clamp(0.0, 0.45 * mb)
            } else {
                let is_clear_water = conc_b <= 1e-4;
                let k_pickup = if is_clear_water {
                    0.004 * dil
                } else {
                    0.002 * dil
                };
                let conc_diff = if is_clear_water {
                    conc_p
                } else {
                    (conc_p - 1.5 * conc_b).max(0.0)
                };
                let shear_pickup = k_pickup * shear_base * conc_diff;
                let max_rev_c = if is_clear_water {
                    0.035 * dil * mp
                } else {
                    0.012 * dil * mp
                };
                (adv_c - shear_pickup).clamp(-max_rev_c, 0.45 * mb)
            };
            self.pigment_mass[p][tuft_k][node_j] = (mb - dc).max(0.0);
            delta_paper_c[p] = dc;
        }

        (jw, delta_paper_c)
    }

    pub fn total_water_mm3(&self) -> f64 {
        let mut s = 0.0f64;
        for k in 0..NUM_TUFTS {
            for j in 0..NODES_PER_TUFT {
                s += self.water_mm3[k][j] as f64;
            }
        }
        s
    }

    pub fn total_pigment_mass(&self, slot: usize) -> f64 {
        let mut s = 0.0f64;
        for k in 0..NUM_TUFTS {
            for j in 0..NODES_PER_TUFT {
                s += self.pigment_mass[slot][k][j] as f64;
            }
        }
        s
    }
}
