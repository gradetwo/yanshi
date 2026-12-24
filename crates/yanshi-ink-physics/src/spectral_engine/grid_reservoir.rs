//! 2D 径向/轴向 9×6 多色蓄墨网格（“一笔蘸三色”）与笔—纸双向毛细传输（蓝图问题 6）。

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
}

impl GridReservoirState {
    pub fn new(belly_radius_mm: f32, water_capacity_mul: f32) -> Self {
        let base_vol = (0.58 * belly_radius_mm * belly_radius_mm * water_capacity_mul.clamp(0.4, 2.5))
            .max(0.05);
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
    /// 自动编译为 2D 腔室装填分布。
    pub fn from_legacy_gradients(
        belly_radius_mm: f32,
        water_load: f32,
        pigment: TileSlotSpec,
        tip_ink: f32,
        belly_ink: f32,
        side_grad: f32,
        long_grad: f32,
    ) -> Self {
        let mut r = Self::new(belly_radius_mm, 1.0);
        let slot = r.ensure_brush_pigment(pigment);
        let sat = water_load.clamp(0.08, 1.0);
        for k in 0..NUM_TUFTS {
            let side_mul = if k == 0 {
                1.0 - 0.25 * side_grad.clamp(0.0, 1.0)
            } else {
                let ang = ((k - 1) as f32) * (core::f32::consts::TAU / 8.0);
                let s = 0.5 * (1.0 + libm::cosf(ang));
                1.0 - side_grad.clamp(0.0, 1.0) * (1.0 - s) * 0.72
            };
            for j in 0..NODES_PER_TUFT {
                let u = (j as f32) / ((NODES_PER_TUFT - 1) as f32);
                let base_ink = belly_ink + (tip_ink - belly_ink) * u;
                let long_mul = (1.0 + long_grad.clamp(-1.0, 1.0) * (u - 0.5)).clamp(0.15, 1.85);
                r.water_mm3[k][j] = r.max_capacity_mm3[k][j] * sat;
                // 标定到经典五墨（dan/zhong/nong/jiao）光学浓淡尺度
                let conc_cal = 2.4 * (base_ink * side_mul * long_mul).max(0.0);
                r.pigment_mass[slot][k][j] = r.water_mm3[k][j] * conc_cal;
            }
        }
        r
    }

    /// 计算各节点含水饱和度矩阵 $S_{k,j} \in [0, 1]$（供 XPBD 湿润软化与液桥断裂使用）。
    pub fn saturation_grid(&self) -> [[f32; NODES_PER_TUFT]; NUM_TUFTS] {
        let mut sat = [[0.0f32; NODES_PER_TUFT]; NUM_TUFTS];
        for k in 0..NUM_TUFTS {
            for j in 0..NODES_PER_TUFT {
                sat[k][j] = (self.water_mm3[k][j] / self.max_capacity_mm3[k][j].max(1e-6))
                    .clamp(0.0, 1.0);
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
                psi[k][j] = -self.suction_potential_base[j]
                    * libm::powf((1.0 - sat[k][j]).max(0.0), 1.4)
                    + 0.45 * bristle.normal_force[k][j];
            }
        }

        // 1. 轴向补墨（笔肚 -> 笔腰 -> 笔尖）
        let g_axial = 0.95;
        for k in 0..NUM_TUFTS {
            for j in 0..(NODES_PER_TUFT - 1) {
                let dpsi = psi[k][j] - psi[k][j + 1];
                let mut q = g_axial * dpsi * dt_s;
                if q > 0.0 {
                    let room = (self.max_capacity_mm3[k][j + 1] - self.water_mm3[k][j + 1]).max(0.0);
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
        let g_radial = 0.16;
        for b in 0..NUM_BRIDGES {
            let bs = bristle.bridge_state[b];
            if bs <= 0.02 {
                continue;
            }
            let (ka, kb) = (bristle.bridge_pairs[b].0 as usize, bristle.bridge_pairs[b].1 as usize);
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

        let psi_brush = -self.suction_potential_base[node_j]
            * libm::powf((1.0 - sat_b).max(0.0), 1.4)
            + 0.65 * normal_force.max(0.0);
        let psi_paper =
            2.2 * paper_h_surf_mm - 1.95 * libm::powf(1.0 - paper_theta_cap.clamp(0.0, 1.0), 1.3);

        let paper_w_vol = paper_h_surf_mm * contact_area_mm2;
        let g_bp = 1.45;
        let raw_jw = g_bp * contact_area_mm2 * (psi_brush - psi_paper) * dt_s;
        let jw = raw_jw
            .clamp(-0.45 * paper_w_vol, 0.45 * w_b)
            .clamp(-(cap_b - w_b).max(0.0), 0.45 * w_b);

        self.water_mm3[tuft_k][node_j] = (w_b - jw).max(0.0);

        let mut delta_paper_c = [0.0f32; MAX_BRUSH_PIGMENTS];
        let k_pickup = 0.018;
        let wet_pick = paper_h_surf_mm / (paper_h_surf_mm + 0.012);

        for p in 0..MAX_BRUSH_PIGMENTS {
            if !self.brush_pigments[p].is_active() {
                continue;
            }
            let mb = self.pigment_mass[p][tuft_k][node_j];
            let mp = paper_mobile_mass_by_brush_slot[p];
            let conc_b = mb / (w_b + 1e-6);
            let conc_p = mp / (paper_w_vol + 1e-6);

            let adv_c = if jw >= 0.0 {
                jw * conc_b
            } else {
                jw * conc_p
            };
            // 剪切搅动沾染项：正表示纸→笔回吸，故从 delta_paper_c 中减去
            let shear_pickup = k_pickup
                * slip_speed_mm_s
                * contact_area_mm2
                * wet_pick
                * (conc_p - conc_b)
                * dt_s;
            let raw_dc = adv_c - shear_pickup;
            let dc = raw_dc.clamp(-0.45 * mp, 0.45 * mb);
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
