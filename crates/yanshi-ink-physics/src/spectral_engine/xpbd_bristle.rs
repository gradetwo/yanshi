//! 低自由度 9×6 多簇耦合 XPBD 3D 毛笔弹性动力学、Stick-Slip 急折翻锋、
//! 毛细液桥滞后飞白状态机与解析扫描带光栅化（蓝图问题 1）。

use crate::bristle3d::{BristleProfile, BrushHairKind};
use crate::spectral_engine::km8::{CanvasPhysicalSpec, SimMode};

pub const NUM_TUFTS: usize = 9; // 0: 中锋命毫, 1..9: 环向披毫/副毫
pub const NODES_PER_TUFT: usize = 6; // 0..2 笔根锚定, 2..6 自由弹性节点
pub const NUM_BRIDGES: usize = 16; // 8 条辐射邻接 + 8 条环向邻接

/// 16 条固定拓扑邻接边（中心命毫连 8 束副毫 + 8 束副毫环向首尾相连）。
pub const DEFAULT_BRIDGE_PAIRS: [(u8, u8); NUM_BRIDGES] = [
    (0, 1),
    (0, 2),
    (0, 3),
    (0, 4),
    (0, 5),
    (0, 6),
    (0, 7),
    (0, 8),
    (1, 2),
    (2, 3),
    (3, 4),
    (4, 5),
    (5, 6),
    (6, 7),
    (7, 8),
    (8, 1),
];

/// 单帧 6-DoF 笔管控制输入（全部使用真实毫米与弧度物理单位）。
#[derive(Clone, Copy, Debug)]
pub struct BrushHandlePoseMm {
    pub root_x_mm: f32,
    pub root_y_mm: f32,
    /// 笔根箍口距纸面高度 [mm]（压笔越小，触纸节点越多）。
    pub root_z_mm: f32,
    /// 笔管倾角 X/Y（弧度）。
    pub tilt_x_rad: f32,
    pub tilt_y_rad: f32,
    /// 捻管自转角（弧度）。
    pub roll_rad: f32,
    /// 归一化按压力 `0..=1`。
    pub pressure: f32,
    /// 本步时间间隔 [s]。
    pub dt_s: f32,
}

/// 9×6 多簇耦合 XPBD 弹性笔毫状态机（64B 对齐，常驻 L1 缓存）。
#[repr(C, align(64))]
#[derive(Clone, Debug)]
pub struct MultiTuftBristleState {
    pub pos_x: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    pub pos_y: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    pub pos_z: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    pub vel_x: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    pub vel_y: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    pub vel_z: [[f32; NODES_PER_TUFT]; NUM_TUFTS],

    pub anchor_x: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    pub anchor_y: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    pub normal_force: [[f32; NODES_PER_TUFT]; NUM_TUFTS],
    pub is_sticking: [[u8; NODES_PER_TUFT]; NUM_TUFTS],

    /// 液桥断裂-重聚滞后状态机（1.0 = 聚锋液膜连接，0.0 = 断裂独立飞白）。
    pub bridge_state: [f32; NUM_BRIDGES],
    pub bridge_pairs: [(u8, u8); NUM_BRIDGES],

    pub segment_len_mm: f32,
    pub base_radius_mm: [f32; NUM_TUFTS],
    pub dry_ei_mn_mm2: [f32; NODES_PER_TUFT],
    pub wet_softening_beta: f32,
    pub mu_static: f32,
    pub mu_dynamic: f32,
    pub twist_stiffness: f32,
    /// 湿润聚锋毛细内聚倍率（熟宣/楷行书法调高可消除收笔梳齿，干笔飞白/散锋调低）。
    pub wet_cohesion_boost: f32,
    /// 当前子步动态线宽缩放倍率（由 `target_width_mm` 实时驱动，1.0 = 笔毫自然铺毫直径）。
    pub active_width_scale: f32,
    /// 干笔宣纸纤维咬纸留白强度（0.0=熟宣/实心重墨零针孔；1.0=生宣枯笔飞白纤维断口）。
    pub dry_fiber_bite: f32,
}

impl MultiTuftBristleState {
    /// 从现有 `BristleProfile` + 物理尺度构造 9×6 多簇弹性笔毫。
    pub fn from_profile(
        profile: &BristleProfile,
        canvas: CanvasPhysicalSpec,
        initial_pose: BrushHandlePoseMm,
    ) -> Self {
        let belly_mm = canvas.px_to_mm(profile.belly_radius_px).clamp(0.4, 30.0);
        let total_len_mm = canvas.px_to_mm(profile.length_px).clamp(4.0, 65.0);
        let seg_len = total_len_mm / ((NODES_PER_TUFT - 1) as f32);

        let (wet_beta, mu_s, mu_d) = match profile.hair_kind {
            BrushHairKind::YangHao => (0.55, 0.72, 0.42),
            BrushHairKind::LangHao => (0.18, 0.58, 0.34),
            BrushHairKind::JianHao => (0.34, 0.65, 0.38),
            _ => (0.12, 0.52, 0.30),
        };

        let mut base_radius_mm = [0.0f32; NUM_TUFTS];
        base_radius_mm[0] = belly_mm * 0.56;
        for k in 1..NUM_TUFTS {
            base_radius_mm[k] = belly_mm * 0.36;
        }

        // 沿弧长幂律收缩的抗弯刚度 EI_j
        let mut dry_ei = [0.0f32; NODES_PER_TUFT];
        let base_ei = (18.0 + 95.0 * profile.stiffness.clamp(0.05, 1.0)) * (belly_mm / 3.0);
        for j in 0..NODES_PER_TUFT {
            let u = (j as f32) / ((NODES_PER_TUFT - 1) as f32);
            let taper = (1.0 - 0.82 * libm::powf(u, 1.35)).max(0.08);
            dry_ei[j] = base_ei * taper * taper * taper;
        }

        let mut st = Self {
            pos_x: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            pos_y: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            pos_z: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            vel_x: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            vel_y: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            vel_z: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            anchor_x: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            anchor_y: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            normal_force: [[0.0; NODES_PER_TUFT]; NUM_TUFTS],
            is_sticking: [[0; NODES_PER_TUFT]; NUM_TUFTS],
            bridge_state: [1.0; NUM_BRIDGES],
            bridge_pairs: DEFAULT_BRIDGE_PAIRS,
            segment_len_mm: seg_len,
            base_radius_mm,
            dry_ei_mn_mm2: dry_ei,
            wet_softening_beta: wet_beta,
            mu_static: mu_s,
            mu_dynamic: mu_d,
            twist_stiffness: 0.45 + 0.55 * profile.rebound_speed.clamp(0.1, 1.0),
            wet_cohesion_boost: 1.0,
            active_width_scale: 1.0,
            dry_fiber_bite: 1.0,
        };
        st.reset_to_pose(initial_pose);
        st
    }

    /// 沿 6-DoF 笔管姿态初始化 54 个 3D 节点。
    pub fn reset_to_pose(&mut self, pose: BrushHandlePoseMm) {
        let (dx, dy, dz) = handle_axis_dir(pose.tilt_x_rad, pose.tilt_y_rad);
        let (rx, ry, bx, by) = handle_ring_basis(pose.roll_rad);
        let ring_r = self.base_radius_mm[0] * 1.22 * self.active_width_scale.clamp(0.10, 2.5);

        for k in 0..NUM_TUFTS {
            let (ox, oy) = if k == 0 {
                (0.0, 0.0)
            } else {
                let ang = ((k - 1) as f32) * (core::f32::consts::TAU / 8.0);
                let ca = libm::cosf(ang);
                let sa = libm::sinf(ang);
                (ring_r * (ca * rx + sa * bx), ring_r * (ca * ry + sa * by))
            };
            for j in 0..NODES_PER_TUFT {
                let s = (j as f32) * self.segment_len_mm;
                let cone = 1.0 - 0.72 * ((j as f32) / ((NODES_PER_TUFT - 1) as f32));
                self.pos_x[k][j] = pose.root_x_mm + ox * cone + dx * s;
                self.pos_y[k][j] = pose.root_y_mm + oy * cone + dy * s;
                self.pos_z[k][j] = (pose.root_z_mm + dz * s).max(0.0);
                self.anchor_x[k][j] = self.pos_x[k][j];
                self.anchor_y[k][j] = self.pos_y[k][j];
                self.vel_x[k][j] = 0.0;
                self.vel_y[k][j] = 0.0;
                self.vel_z[k][j] = 0.0;
                self.normal_force[k][j] = 0.0;
                self.is_sticking[k][j] = 0;
            }
        }
    }

    /// 推进一帧 XPBD 多簇弹性动力学（自适应 4..24 子步防隧穿）。
    ///
    /// `tuft_saturation[k][j]` 为各节点含水饱和度 $S_{k,j} \in [0, 1]$（驱动湿润软化与毛细液桥断裂）。
    pub fn step_xpbd(
        &mut self,
        pose: BrushHandlePoseMm,
        tuft_saturation: &[[f32; NODES_PER_TUFT]; NUM_TUFTS],
        sim_mode: SimMode,
    ) {
        if !pose.root_x_mm.is_finite()
            || !pose.root_y_mm.is_finite()
            || !pose.root_z_mm.is_finite()
            || !pose.tilt_x_rad.is_finite()
            || !pose.tilt_y_rad.is_finite()
            || !pose.roll_rad.is_finite()
            || !pose.dt_s.is_finite()
        {
            return;
        }
        let prev_rx = self.pos_x[0][0];
        let prev_ry = self.pos_y[0][0];
        let prev_rz = self.pos_z[0][0];
        let move_dx = pose.root_x_mm - prev_rx;
        let move_dy = pose.root_y_mm - prev_ry;
        let move_dist = (move_dx * move_dx + move_dy * move_dy).sqrt();
        let (tan_x, tan_y) = if move_dist > 1e-4 {
            (move_dx / move_dist, move_dy / move_dist)
        } else {
            (0.0, 0.0)
        };
        let handle_speed_mm_s = move_dist / pose.dt_s.max(1e-3);
        let n_sub =
            ((move_dist / (0.5 * self.segment_len_mm).max(0.25)).ceil() as usize).clamp(4, 24);
        let dt_sub = (pose.dt_s.max(1e-4)) / (n_sub as f32);

        let (dir_x, dir_y, dir_z) = handle_axis_dir(pose.tilt_x_rad, pose.tilt_y_rad);
        let (rx, ry, bx, by) = handle_ring_basis(pose.roll_rad);
        let ring_r = self.base_radius_mm[0] * 1.22 * self.active_width_scale.clamp(0.10, 2.5);
        let mut ring_ox = [0.0f32; NUM_TUFTS];
        let mut ring_oy = [0.0f32; NUM_TUFTS];
        for k in 1..NUM_TUFTS {
            let ang = ((k - 1) as f32) * (core::f32::consts::TAU / 8.0);
            let ca = libm::cosf(ang);
            let sa = libm::sinf(ang);
            ring_ox[k] = ring_r * (ca * rx + sa * bx);
            ring_oy[k] = ring_r * (ca * ry + sa * by);
        }
        let cohesion_boost = self.wet_cohesion_boost.clamp(0.2, 3.0);

        for sub in 0..n_sub {
            let frac = ((sub + 1) as f32) / (n_sub as f32);
            let cur_rx = prev_rx + (pose.root_x_mm - prev_rx) * frac;
            let cur_ry = prev_ry + (pose.root_y_mm - prev_ry) * frac;
            let cur_rz = prev_rz + (pose.root_z_mm - prev_rz) * frac;

            let old_x = self.pos_x;
            let old_y = self.pos_y;
            let old_z = self.pos_z;

            // 1. 刚体更新笔根 j=0, 1；自由节点 j=2..M 惯性阻尼预测
            let damp = 1.0 - (14.0 * dt_sub).clamp(0.02, 0.35);
            for k in 0..NUM_TUFTS {
                let (ox, oy) = (ring_ox[k], ring_oy[k]);
                self.pos_x[k][0] = cur_rx + ox;
                self.pos_y[k][0] = cur_ry + oy;
                self.pos_z[k][0] = cur_rz;

                let cone1 = 1.0 - 0.72 / ((NODES_PER_TUFT - 1) as f32);
                self.pos_x[k][1] = cur_rx + ox * cone1 + dir_x * self.segment_len_mm;
                self.pos_y[k][1] = cur_ry + oy * cone1 + dir_y * self.segment_len_mm;
                self.pos_z[k][1] = (cur_rz + dir_z * self.segment_len_mm).max(0.05);

                for j in 2..NODES_PER_TUFT {
                    self.pos_x[k][j] += dt_sub * damp * self.vel_x[k][j];
                    self.pos_y[k][j] += dt_sub * damp * self.vel_y[k][j];
                    self.pos_z[k][j] += dt_sub * damp * self.vel_z[k][j];
                }
            }

            // 2. 子束间液桥毛细内聚力 + 防穿透排斥
            for b in 0..NUM_BRIDGES {
                let (ka, kb) = (
                    self.bridge_pairs[b].0 as usize,
                    self.bridge_pairs[b].1 as usize,
                );
                let bs = self.bridge_state[b];
                for j in 2..NODES_PER_TUFT {
                    let s_avg = 0.5 * (tuft_saturation[ka][j] + tuft_saturation[kb][j]);
                    let taper = 1.0 - 0.65 * ((j as f32) / ((NODES_PER_TUFT - 1) as f32));
                    let ws = self.active_width_scale.clamp(0.10, 2.5);
                    let r_sum = (self.base_radius_mm[ka] + self.base_radius_mm[kb]) * ws * taper;
                    let dx = self.pos_x[kb][j] - self.pos_x[ka][j];
                    let dy = self.pos_y[kb][j] - self.pos_y[ka][j];
                    let dist = (dx * dx + dy * dy).sqrt().max(1e-5);
                    let nx = dx / dist;
                    let ny = dy / dist;

                    if dist < r_sum * 0.65 {
                        // 毫毛防穿透排斥（重按时自然向外铺毫）
                        let push = 0.25 * (r_sum * 0.65 - dist);
                        self.pos_x[ka][j] -= nx * push;
                        self.pos_y[ka][j] -= ny * push;
                        self.pos_x[kb][j] += nx * push;
                        self.pos_y[kb][j] += ny * push;
                    } else if bs > 0.01 && s_avg > 0.05 {
                        // 聚锋毛细液桥内聚力（笔尖 j>=4 受表面张力聚合更强，消除熟宣饱墨收笔梳齿）
                        let tip_w = if j >= NODES_PER_TUFT - 2 { 1.45 } else { 1.0 };
                        let target_gap_mul = if cohesion_boost > 1.2 && j >= NODES_PER_TUFT - 2 {
                            0.55
                        } else {
                            0.85
                        };
                        let gap = (dist - r_sum * target_gap_mul).max(0.0);
                        let pull = (0.18 * cohesion_boost * tip_w * bs * s_avg
                            / (1.0 + gap / (r_sum.max(0.2))))
                        .min(0.45 * gap);
                        self.pos_x[ka][j] += nx * pull;
                        self.pos_y[ka][j] += ny * pull;
                        self.pos_x[kb][j] -= nx * pull;
                        self.pos_y[kb][j] -= ny * pull;
                    }
                }
            }

            // 3. 弯曲柔度恢复 + 不可伸长距离约束投影
            for k in 0..NUM_TUFTS {
                // 分级抗弯刚度向自然延伸方向回弹
                for j in 2..NODES_PER_TUFT {
                    let s_wet = tuft_saturation[k][j].clamp(0.0, 1.0);
                    let ei_eff = self.dry_ei_mn_mm2[j] * (1.0 - self.wet_softening_beta * s_wet);
                    let bend_k = (ei_eff * dt_sub * dt_sub / (self.segment_len_mm.powi(2) + 1.0))
                        .clamp(0.02, 0.55);
                    let target_x = 2.0 * self.pos_x[k][j - 1] - self.pos_x[k][j - 2];
                    let target_y = 2.0 * self.pos_y[k][j - 1] - self.pos_y[k][j - 2];
                    let target_z = 2.0 * self.pos_z[k][j - 1] - self.pos_z[k][j - 2];
                    self.pos_x[k][j] += bend_k * (target_x - self.pos_x[k][j]);
                    self.pos_y[k][j] += bend_k * (target_y - self.pos_y[k][j]);
                    self.pos_z[k][j] += bend_k * (target_z - self.pos_z[k][j]);
                }

                // 不可伸长段长投影（2 次前向扫掠）
                for _ in 0..2 {
                    for j in 1..NODES_PER_TUFT {
                        let dx = self.pos_x[k][j] - self.pos_x[k][j - 1];
                        let dy = self.pos_y[k][j] - self.pos_y[k][j - 1];
                        let dz = self.pos_z[k][j] - self.pos_z[k][j - 1];
                        let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-6);
                        let corr = (len - self.segment_len_mm) / len;
                        if j >= 2 {
                            self.pos_x[k][j] -= dx * corr;
                            self.pos_y[k][j] -= dy * corr;
                            self.pos_z[k][j] -= dz * corr;
                        }
                    }
                }
            }

            // 4. 纸面单边接触 z >= 0 与库仑 Stick-Slip（或 FitSmoothOracle 光滑 Dahl 蠕变）
            let kt = 12.0;
            for k in 0..NUM_TUFTS {
                for j in 2..NODES_PER_TUFT {
                    if self.pos_z[k][j] <= 0.0 {
                        let pen = -self.pos_z[k][j];
                        self.pos_z[k][j] = 0.0;
                        let fn_mn = (pen * 8.0 + pose.pressure * 4.5).max(0.05);
                        self.normal_force[k][j] = fn_mn;

                        let s_wet = tuft_saturation[k][j].clamp(0.0, 1.0);
                        // 水分润滑微降摩擦系数
                        let mu_s_raw = self.mu_static * (1.0 - 0.25 * s_wet);
                        let mu_d = self.mu_dynamic * (1.0 - 0.25 * s_wet);
                        // 高速干笔与饱水湿笔均平滑静/动摩擦过渡：
                        // 干笔防飞白波浪抖动，湿笔（s_wet >= 0.35）水膜润滑消除三色调墨花瓣内局部粘滞粉红斑点
                        let fast_dry_blend = if handle_speed_mm_s > 35.0 || s_wet < 0.42 {
                            ((handle_speed_mm_s - 25.0) / 80.0)
                                .clamp(0.0, 0.85)
                                .max(if s_wet < 0.42 { 0.70 } else { 0.0 })
                        } else {
                            0.0
                        };
                        let wet_lube = ((s_wet - 0.35) / 0.45).clamp(0.0, 1.0);
                        let mu_blend = fast_dry_blend.max(0.85 * wet_lube);
                        let mu_s = mu_s_raw * (1.0 - mu_blend) + mu_d * mu_blend;

                        let ex = self.pos_x[k][j] - self.anchor_x[k][j];
                        let ey = self.pos_y[k][j] - self.anchor_y[k][j];
                        let e_len = (ex * ex + ey * ey).sqrt();
                        let f_tan = kt * e_len;

                        match sim_mode {
                            SimMode::InteractiveExact => {
                                if f_tan <= mu_s * fn_mn {
                                    // Stick 态：干/半干急折蓄势；饱水态按水膜润滑弱化锁死防止点状积色
                                    self.is_sticking[k][j] = 1;
                                    let hold = 0.68 * (1.0 - 0.85 * wet_lube);
                                    self.pos_x[k][j] = self.anchor_x[k][j] + ex * (1.0 - hold);
                                    self.pos_y[k][j] = self.anchor_y[k][j] + ey * (1.0 - hold);
                                } else {
                                    // Slip & Rebound 态：突破静摩擦，动摩擦滑移并释放弹性势能
                                    self.is_sticking[k][j] = 0;
                                    let max_e = (mu_d * fn_mn) / kt;
                                    if e_len > 1e-6 {
                                        let slip = (e_len - max_e).max(0.0) / e_len;
                                        self.anchor_x[k][j] += ex * slip;
                                        self.anchor_y[k][j] += ey * slip;
                                    }
                                }
                            }
                            SimMode::FitSmoothOracle => {
                                // C∞ 光滑弹塑性 Dahl 蠕变模型（消除折角非光滑阶跃）
                                let f_lim = mu_s * fn_mn + 1e-4;
                                let ratio = libm::tanhf(f_tan / f_lim);
                                let hold = 0.65 * (1.0 - ratio);
                                self.pos_x[k][j] = self.anchor_x[k][j] + ex * (1.0 - hold);
                                self.pos_y[k][j] = self.anchor_y[k][j] + ey * (1.0 - hold);
                                self.anchor_x[k][j] += ex * ratio * 0.55;
                                self.anchor_y[k][j] += ey * ratio * 0.55;
                                self.is_sticking[k][j] = if ratio < 0.5 { 1 } else { 0 };
                            }
                        }
                    } else {
                        self.normal_force[k][j] = 0.0;
                        self.is_sticking[k][j] = 0;
                        self.anchor_x[k][j] = self.pos_x[k][j];
                        self.anchor_y[k][j] = self.pos_y[k][j];
                    }
                }
            }

            // 4.5 外圈子毛束径向牵引约束：防止外圈子束在转向或排斥中脱离笔腹形成边缘游离飞溅杂点
            for k in 1..NUM_TUFTS {
                for j in 2..NODES_PER_TUFT {
                    let s_wet = tuft_saturation[k][j].clamp(0.0, 1.0);
                    let cone = 1.0 - 0.55 * ((j as f32) / ((NODES_PER_TUFT - 1) as f32));
                    let max_spread = (ring_r * cone * (1.30 + 0.40 * (1.0 - s_wet))).max(0.12);
                    let cx = self.pos_x[0][j];
                    let cy = self.pos_y[0][j];
                    let rx = self.pos_x[k][j] - cx;
                    let ry = self.pos_y[k][j] - cy;
                    let d = (rx * rx + ry * ry).sqrt();
                    if d > max_spread {
                        let scale = max_spread / d;
                        self.pos_x[k][j] = cx + rx * scale;
                        self.pos_y[k][j] = cy + ry * scale;
                    }
                    let ax = self.anchor_x[k][j] - cx;
                    let ay = self.anchor_y[k][j] - cy;
                    let ad = (ax * ax + ay * ay).sqrt();
                    if ad > max_spread {
                        let scale = max_spread / ad;
                        self.anchor_x[k][j] = cx + ax * scale;
                        self.anchor_y[k][j] = cy + ay * scale;
                    }
                }
            }

            // 5. 速度更新 + 各向异性侧向阻尼（抑制干笔飞白侧向欠阻尼正弦扭动，保持紧绷直丝）
            let inv_dt = 1.0 / dt_sub;
            let has_tangent = move_dist > 0.02;
            for k in 0..NUM_TUFTS {
                for j in 2..NODES_PER_TUFT {
                    let mut vx = (self.pos_x[k][j] - old_x[k][j]) * inv_dt;
                    let mut vy = (self.pos_y[k][j] - old_y[k][j]) * inv_dt;
                    let vz = (self.pos_z[k][j] - old_z[k][j]) * inv_dt;
                    if has_tangent && self.normal_force[k][j] > 0.0 {
                        let s_wet = tuft_saturation[k][j].clamp(0.0, 1.0);
                        // 沿切线保留顺滑拖拽，垂直于行笔方向强阻尼消除波浪面条纹
                        let v_tan = vx * tan_x + vy * tan_y;
                        let v_lat = -vx * tan_y + vy * tan_x;
                        let lat_keep = if s_wet < 0.45 || handle_speed_mm_s > 60.0 {
                            0.12
                        } else {
                            0.42
                        };
                        let v_lat_d = v_lat * lat_keep;
                        vx = v_tan * tan_x - v_lat_d * tan_y;
                        vy = v_tan * tan_y + v_lat_d * tan_x;

                        // 干笔/高速拖曳时给触纸毛束施加切向纤维张紧约束，使分叉子束沿笔道顺直展开
                        if s_wet < 0.50 || handle_speed_mm_s > 65.0 {
                            let cone = 1.0 - 0.55 * ((j as f32) / ((NODES_PER_TUFT - 1) as f32));
                            let expected_lat =
                                -ring_ox[k] * cone * tan_y + ring_oy[k] * cone * tan_x;
                            let rel_x = self.pos_x[k][j] - cur_rx;
                            let rel_y = self.pos_y[k][j] - cur_ry;
                            let cur_lat = -rel_x * tan_y + rel_y * tan_x;
                            let lat_err = cur_lat - expected_lat;
                            let taut_k = if s_wet < 0.40 { 0.28 } else { 0.14 };
                            self.pos_x[k][j] += tan_y * lat_err * taut_k;
                            self.pos_y[k][j] -= tan_x * lat_err * taut_k;
                        }
                    }
                    self.vel_x[k][j] = vx;
                    self.vel_y[k][j] = vy;
                    self.vel_z[k][j] = vz;
                }
            }

            let tip = NODES_PER_TUFT - 1;
            for b in 0..NUM_BRIDGES {
                let (ka, kb) = (
                    self.bridge_pairs[b].0 as usize,
                    self.bridge_pairs[b].1 as usize,
                );
                let s_bar = 0.5 * (tuft_saturation[ka][tip] + tuft_saturation[kb][tip]);
                let r_bar = 0.5 * (self.base_radius_mm[ka] + self.base_radius_mm[kb]);
                let dx = self.pos_x[ka][tip] - self.pos_x[kb][tip];
                let dy = self.pos_y[ka][tip] - self.pos_y[kb][tip];
                let d_kl = (dx * dx + dy * dy).sqrt()
                    - (self.base_radius_mm[ka] + self.base_radius_mm[kb]) * 0.35;
                let v_cbrt = libm::cbrtf((s_bar.max(0.0) * r_bar * r_bar * r_bar).max(1e-7));
                let d_rupture = 0.08 + 1.55 * v_cbrt;
                let d_form = 0.38 * 1.55 * v_cbrt;

                match sim_mode {
                    SimMode::InteractiveExact => {
                        let dry_rupt_s = if cohesion_boost < 0.90 { 0.42 } else { 0.28 };
                        if self.bridge_state[b] >= 0.5 {
                            if d_kl > d_rupture || s_bar < dry_rupt_s {
                                self.bridge_state[b] = 0.0;
                            }
                        } else if d_kl < d_form && s_bar > (dry_rupt_s + 0.22) {
                            self.bridge_state[b] = 1.0;
                        }
                    }
                    SimMode::FitSmoothOracle => {
                        let bs = self.bridge_state[b];
                        let d_crit = d_form + (d_rupture - d_form) * bs;
                        let target = 0.5 * (1.0 + libm::tanhf((d_crit - d_kl) / 0.18));
                        let tau_bridge = 0.015;
                        self.bridge_state[b] =
                            (bs + (dt_sub / tau_bridge).min(1.0) * (target - bs)).clamp(0.0, 1.0);
                    }
                }
            }
        }
    }
}

#[inline]
fn handle_axis_dir(tilt_x: f32, tilt_y: f32) -> (f32, f32, f32) {
    let tx = tilt_x.clamp(-1.35, 1.35);
    let ty = tilt_y.clamp(-1.35, 1.35);
    let sx = libm::sinf(tx);
    let sy = libm::sinf(ty);
    let sz = -((1.0 - (sx * sx + sy * sy).min(0.96)).sqrt());
    let inv = 1.0 / (sx * sx + sy * sy + sz * sz).sqrt();
    (sx * inv, sy * inv, sz * inv)
}

#[inline]
fn handle_ring_basis(roll_rad: f32) -> (f32, f32, f32, f32) {
    let c = libm::cosf(roll_rad);
    let s = libm::sinf(roll_rad);
    (c, s, -s, c)
}

/// 单条扫描带采样片元（由解析 Swept Ribbon 光栅化生成，供双向蓄墨池沉积使用）。
#[derive(Clone, Copy, Debug)]
pub struct RibbonPixelSample {
    pub px: i32,
    pub py: i32,
    pub tuft_idx: u8,
    pub node_idx: u8,
    /// 像素盒滤波覆盖率 $\alpha_k \in (0, 1]$（支持亚像素游丝连续通量）。
    pub coverage: f32,
    /// 归一化扫描参数 $\tau \in [0, 1]$。
    pub tau: f32,
}

/// 解析扫描带光栅化（Swept Ribbon Analytic Integration，替代印章叠加）：
/// - 对每束触纸节点沿 $t_n \to t_{n+1}$ 线段做精确盒滤波距离积分；
/// - 亚像素细丝（$2 w_k < \Delta x$，最低至 $0.035\text{ mm}$）不断线且严格按线宽缩放通量；
/// - 相邻液桥完整（`bridge_state >= 0.5`）时自动填充束间液膜连接网带，断裂时留出连续飞白空隙。
pub fn rasterize_swept_ribbons(
    prev: &MultiTuftBristleState,
    curr: &MultiTuftBristleState,
    canvas: CanvasPhysicalSpec,
    canvas_w: i32,
    canvas_h: i32,
    out: &mut Vec<RibbonPixelSample>,
) {
    out.clear();
    let dx = canvas.dx_mm();

    // 1. 各独立触纸子束扫描带
    for k in 0..NUM_TUFTS {
        for j in 2..NODES_PER_TUFT {
            if curr.normal_force[k][j] <= 0.0 && prev.normal_force[k][j] <= 0.0 {
                continue;
            }
            let x0 = prev.pos_x[k][j];
            let y0 = prev.pos_y[k][j];
            let x1 = curr.pos_x[k][j];
            let y1 = curr.pos_y[k][j];
            let taper = 1.0 - 0.68 * ((j as f32) / ((NODES_PER_TUFT - 1) as f32));
            let ws0 = prev.active_width_scale.clamp(0.10, 2.5);
            let ws1 = curr.active_width_scale.clamp(0.10, 2.5);
            let w0 = (prev.base_radius_mm[k]
                * ws0
                * taper
                * (1.0 + 0.15 * prev.normal_force[k][j].min(4.0)))
            .max(0.0175);
            let w1 = (curr.base_radius_mm[k]
                * ws1
                * taper
                * (1.0 + 0.15 * curr.normal_force[k][j].min(4.0)))
            .max(0.0175);
            emit_analytic_capsule(
                x0, y0, w0, x1, y1, w1, k as u8, j as u8, dx, canvas_w, canvas_h, out,
            );
        }
    }

    // 2. 液桥完整（bridge_state >= 0.45）的相邻束之间在全触纸段（j=2..6）填充连续液膜，
    // 彻底消除湿润笔腹内部的 9 束平行轨道条纹与收笔梳齿；干笔液桥断裂处自然留白成飞白。
    for j in 2..NODES_PER_TUFT {
        for b in 0..NUM_BRIDGES {
            let bs = curr.bridge_state[b];
            if bs < 0.45 {
                continue;
            }
            let (ka, kb) = (
                curr.bridge_pairs[b].0 as usize,
                curr.bridge_pairs[b].1 as usize,
            );
            if (curr.normal_force[ka][j] <= 0.0 && prev.normal_force[ka][j] <= 0.0)
                || (curr.normal_force[kb][j] <= 0.0 && prev.normal_force[kb][j] <= 0.0)
            {
                continue;
            }
            let mx0 = 0.5 * (prev.pos_x[ka][j] + prev.pos_x[kb][j]);
            let my0 = 0.5 * (prev.pos_y[ka][j] + prev.pos_y[kb][j]);
            let mx1 = 0.5 * (curr.pos_x[ka][j] + curr.pos_x[kb][j]);
            let my1 = 0.5 * (curr.pos_y[ka][j] + curr.pos_y[kb][j]);
            let span0 = ((prev.pos_x[ka][j] - prev.pos_x[kb][j]).powi(2)
                + (prev.pos_y[ka][j] - prev.pos_y[kb][j]).powi(2))
            .sqrt();
            let span1 = ((curr.pos_x[ka][j] - curr.pos_x[kb][j]).powi(2)
                + (curr.pos_y[ka][j] - curr.pos_y[kb][j]).powi(2))
            .sqrt();
            let w0 = (0.68 * span0 * bs).max(0.02);
            let w1 = (0.68 * span1 * bs).max(0.02);
            emit_analytic_capsule(
                mx0, my0, w0, mx1, my1, w1, ka as u8, j as u8, dx, canvas_w, canvas_h, out,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_analytic_capsule(
    x0: f32,
    y0: f32,
    w0: f32,
    x1: f32,
    y1: f32,
    w1: f32,
    tuft_idx: u8,
    node_idx: u8,
    dx_mm: f32,
    canvas_w: i32,
    canvas_h: i32,
    out: &mut Vec<RibbonPixelSample>,
) {
    let inv_dx = 1.0 / dx_mm;
    let half_dx = 0.5 * dx_mm;
    let max_w = w0.max(w1) + dx_mm;
    let min_x = (((x0.min(x1) - max_w) * inv_dx).floor() as i32).clamp(0, canvas_w - 1);
    let max_x = (((x0.max(x1) + max_w) * inv_dx).ceil() as i32).clamp(0, canvas_w - 1);
    let min_y = (((y0.min(y1) - max_w) * inv_dx).floor() as i32).clamp(0, canvas_h - 1);
    let max_y = (((y0.max(y1) + max_w) * inv_dx).ceil() as i32).clamp(0, canvas_h - 1);

    let vx = x1 - x0;
    let vy = y1 - y0;
    let len2 = vx * vx + vy * vy;
    let inv_len2 = if len2 > 1e-8 { 1.0 / len2 } else { 0.0 };
    let dw = w1 - w0;

    for py in min_y..=max_y {
        let cy = (py as f32 + 0.5) * dx_mm;
        let dy0 = cy - y0;
        let dy0_vy = dy0 * vy;
        for px in min_x..=max_x {
            let cx = (px as f32 + 0.5) * dx_mm;
            let tau = if inv_len2 > 0.0 {
                (((cx - x0) * vx + dy0_vy) * inv_len2).clamp(0.0, 1.0)
            } else {
                0.5
            };
            let qx = x0 + vx * tau;
            let qy = y0 + vy * tau;
            let d_perp2 = (cx - qx) * (cx - qx) + (cy - qy) * (cy - qy);
            let w_tau = w0 + dw * tau;
            let r = w_tau + half_dx;
            if d_perp2 >= r * r {
                continue;
            }
            let edge_cov = ((r - d_perp2.sqrt()) * inv_dx).clamp(0.0, 1.0);
            let subpixel_scale = (2.0 * w_tau * inv_dx).min(1.0);
            let cov = edge_cov * subpixel_scale;
            if cov > 1e-4 {
                out.push(RibbonPixelSample {
                    px,
                    py,
                    tuft_idx,
                    node_idx,
                    coverage: cov,
                    tau,
                });
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct RibbonCell {
    gen: u32,
    cov_sum: f32,
    best_cov: f32,
    best_tau: f32,
    tuft_idx: u8,
    node_idx: u8,
}

/// 跨子步复用的 L1 去重光栅化暂存网格（消除多束/液桥 ~10x 重复沉积与万级瓦片切换抖动）。
#[derive(Default)]
pub struct RibbonRasterScratch {
    cells: Vec<RibbonCell>,
    cur_gen: u32,
}

/// 去重且按 64×64 瓦片主序输出的解析扫描带光栅化：
/// - 将单子步内 9 束 + 16 液桥重叠胶囊合并为每像素唯一一次沉积采样（累积 `coverage = cov_sum`）；
/// - 瓦片内像素按 64×64 块连续排列，瓦片切换次数由万级降至约十次。
pub fn rasterize_swept_ribbons_dedup(
    prev: &MultiTuftBristleState,
    curr: &MultiTuftBristleState,
    canvas: CanvasPhysicalSpec,
    canvas_w: i32,
    canvas_h: i32,
    scratch: &mut RibbonRasterScratch,
    out: &mut Vec<RibbonPixelSample>,
) {
    out.clear();
    if canvas_w <= 0 || canvas_h <= 0 {
        return;
    }
    let dx = canvas.dx_mm();
    let inv_dx = 1.0 / dx;
    let half_dx = 0.5 * dx;

    #[derive(Clone, Copy)]
    struct Cap {
        x0: f32,
        y0: f32,
        w0: f32,
        x1: f32,
        y1: f32,
        w1: f32,
        min_x: i32,
        max_x: i32,
        min_y: i32,
        max_y: i32,
        tuft_idx: u8,
        node_idx: u8,
    }

    let mut caps = [Cap {
        x0: 0.0,
        y0: 0.0,
        w0: 0.0,
        x1: 0.0,
        y1: 0.0,
        w1: 0.0,
        min_x: 0,
        max_x: -1,
        min_y: 0,
        max_y: -1,
        tuft_idx: 0,
        node_idx: 0,
    }; (NUM_TUFTS + NUM_BRIDGES) * (NODES_PER_TUFT - 2)];
    let mut n_caps = 0usize;

    let mut bb_x0 = canvas_w;
    let mut bb_x1 = -1i32;
    let mut bb_y0 = canvas_h;
    let mut bb_y1 = -1i32;

    let mut push_cap =
        |x0: f32, y0: f32, w0: f32, x1: f32, y1: f32, w1: f32, tuft_idx: u8, node_idx: u8| {
            let max_w = w0.max(w1) + dx;
            let min_x = (((x0.min(x1) - max_w) * inv_dx).floor() as i32).clamp(0, canvas_w - 1);
            let max_x = (((x0.max(x1) + max_w) * inv_dx).ceil() as i32).clamp(0, canvas_w - 1);
            let min_y = (((y0.min(y1) - max_w) * inv_dx).floor() as i32).clamp(0, canvas_h - 1);
            let max_y = (((y0.max(y1) + max_w) * inv_dx).ceil() as i32).clamp(0, canvas_h - 1);
            if min_x > max_x || min_y > max_y {
                return;
            }
            bb_x0 = bb_x0.min(min_x);
            bb_x1 = bb_x1.max(max_x);
            bb_y0 = bb_y0.min(min_y);
            bb_y1 = bb_y1.max(max_y);
            caps[n_caps] = Cap {
                x0,
                y0,
                w0,
                x1,
                y1,
                w1,
                min_x,
                max_x,
                min_y,
                max_y,
                tuft_idx,
                node_idx,
            };
            n_caps += 1;
        };

    let ws0 = prev.active_width_scale.clamp(0.10, 2.5);
    let ws1 = curr.active_width_scale.clamp(0.10, 2.5);

    for k in 0..NUM_TUFTS {
        for j in 2..NODES_PER_TUFT {
            if curr.normal_force[k][j] <= 0.0 && prev.normal_force[k][j] <= 0.0 {
                continue;
            }
            let taper = 1.0 - 0.68 * ((j as f32) / ((NODES_PER_TUFT - 1) as f32));
            let w0 = (prev.base_radius_mm[k]
                * ws0
                * taper
                * (1.0 + 0.15 * prev.normal_force[k][j].min(4.0)))
            .max(0.0175);
            let w1 = (curr.base_radius_mm[k]
                * ws1
                * taper
                * (1.0 + 0.15 * curr.normal_force[k][j].min(4.0)))
            .max(0.0175);
            push_cap(
                prev.pos_x[k][j],
                prev.pos_y[k][j],
                w0,
                curr.pos_x[k][j],
                curr.pos_y[k][j],
                w1,
                k as u8,
                j as u8,
            );
        }
    }

    for j in 2..NODES_PER_TUFT {
        for b in 0..NUM_BRIDGES {
            let bs = curr.bridge_state[b];
            if bs < 0.45 {
                continue;
            }
            let (ka, kb) = (
                curr.bridge_pairs[b].0 as usize,
                curr.bridge_pairs[b].1 as usize,
            );
            if (curr.normal_force[ka][j] <= 0.0 && prev.normal_force[ka][j] <= 0.0)
                || (curr.normal_force[kb][j] <= 0.0 && prev.normal_force[kb][j] <= 0.0)
            {
                continue;
            }
            let mx0 = 0.5 * (prev.pos_x[ka][j] + prev.pos_x[kb][j]);
            let my0 = 0.5 * (prev.pos_y[ka][j] + prev.pos_y[kb][j]);
            let mx1 = 0.5 * (curr.pos_x[ka][j] + curr.pos_x[kb][j]);
            let my1 = 0.5 * (curr.pos_y[ka][j] + curr.pos_y[kb][j]);
            let d0x = prev.pos_x[ka][j] - prev.pos_x[kb][j];
            let d0y = prev.pos_y[ka][j] - prev.pos_y[kb][j];
            let d1x = curr.pos_x[ka][j] - curr.pos_x[kb][j];
            let d1y = curr.pos_y[ka][j] - curr.pos_y[kb][j];
            let w0 = (0.68 * (d0x * d0x + d0y * d0y).sqrt() * bs).max(0.02);
            let w1 = (0.68 * (d1x * d1x + d1y * d1y).sqrt() * bs).max(0.02);
            push_cap(mx0, my0, w0, mx1, my1, w1, ka as u8, j as u8);
        }
    }

    if n_caps == 0 || bb_x0 > bb_x1 || bb_y0 > bb_y1 {
        return;
    }

    let bw = (bb_x1 - bb_x0 + 1) as usize;
    let bh = (bb_y1 - bb_y0 + 1) as usize;
    let area = bw * bh;
    scratch.cur_gen = scratch.cur_gen.wrapping_add(1);
    if scratch.cur_gen == 0 {
        scratch.cells.fill(RibbonCell::default());
        scratch.cur_gen = 1;
    }
    if scratch.cells.len() < area {
        scratch.cells.resize(area, RibbonCell::default());
    }
    let gen = scratch.cur_gen;
    let cells = &mut scratch.cells[..area];

    for c in &caps[..n_caps] {
        let vx = c.x1 - c.x0;
        let vy = c.y1 - c.y0;
        let len2 = vx * vx + vy * vy;
        let inv_len2 = if len2 > 1e-8 { 1.0 / len2 } else { 0.0 };
        let dw = c.w1 - c.w0;
        let cx_start = (c.min_x as f32 + 0.5) * dx;
        let d_dot_x = dx * vx * inv_len2;
        let dot_x0 = (cx_start - c.x0) * vx * inv_len2;
        let has_seg = inv_len2 > 0.0;

        for py in c.min_y..=c.max_y {
            let cy = (py as f32 + 0.5) * dx;
            let dot_y = (cy - c.y0) * vy * inv_len2;
            let row = ((py - bb_y0) as usize) * bw;
            let mut cx = cx_start;
            let mut dot = dot_x0 + dot_y;
            for px in c.min_x..=c.max_x {
                let tau = if has_seg { dot.clamp(0.0, 1.0) } else { 0.5 };
                let dx_q = cx - (c.x0 + vx * tau);
                let dy_q = cy - (c.y0 + vy * tau);
                let d_perp2 = dx_q * dx_q + dy_q * dy_q;
                let w_tau = c.w0 + dw * tau;
                let r = w_tau + half_dx;
                if d_perp2 >= r * r {
                    cx += dx;
                    dot += d_dot_x;
                    continue;
                }
                let r_inner = w_tau - half_dx;
                let cov = if r_inner > 0.0 && d_perp2 <= r_inner * r_inner {
                    1.0
                } else {
                    let edge_cov = ((r - d_perp2.sqrt()) * inv_dx).clamp(0.0, 1.0);
                    let subpixel_scale = (2.0 * w_tau * inv_dx).min(1.0);
                    edge_cov * subpixel_scale
                };
                cx += dx;
                dot += d_dot_x;
                if cov > 1e-4 {
                    let cell = &mut cells[row + (px - bb_x0) as usize];
                    if cell.gen != gen {
                        cell.gen = gen;
                        cell.cov_sum = cov;
                        cell.best_cov = cov;
                        cell.best_tau = tau;
                        cell.tuft_idx = c.tuft_idx;
                        cell.node_idx = c.node_idx;
                    } else {
                        cell.cov_sum += cov;
                        // 笔尖节点优先（保证三色调墨笔尖色不被笔腰覆盖），同节点取覆盖率更大者
                        if cov > cell.best_cov * 1.05
                            || (cov >= cell.best_cov * 0.95 && c.node_idx > cell.node_idx)
                        {
                            cell.best_cov = cov;
                            cell.best_tau = tau;
                            cell.tuft_idx = c.tuft_idx;
                            cell.node_idx = c.node_idx;
                        }
                    }
                }
            }
        }
    }

    // 按 64×64 瓦片主序输出去重采样，最大化缓存命中与单次瓦片借用
    let tx0 = bb_x0 >> 6;
    let tx1 = bb_x1 >> 6;
    let ty0 = bb_y0 >> 6;
    let ty1 = bb_y1 >> 6;
    for ty in ty0..=ty1 {
        let py_lo = (ty << 6).max(bb_y0);
        let py_hi = ((ty << 6) + 63).min(bb_y1);
        for tx in tx0..=tx1 {
            let px_lo = (tx << 6).max(bb_x0);
            let px_hi = ((tx << 6) + 63).min(bb_x1);
            for py in py_lo..=py_hi {
                let row = ((py - bb_y0) as usize) * bw;
                for px in px_lo..=px_hi {
                    let cell = cells[row + (px - bb_x0) as usize];
                    if cell.gen == gen {
                        out.push(RibbonPixelSample {
                            px,
                            py,
                            tuft_idx: cell.tuft_idx,
                            node_idx: cell.node_idx,
                            coverage: cell.cov_sum,
                            tau: cell.best_tau,
                        });
                    }
                }
            }
        }
    }
}
