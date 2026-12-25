//! 写意水墨形状原语（基于笔根牵引泪滴足迹 `leash_stamp`）：
//!
//! 面向 Agent 驱动的水墨山水与花鸟写意构图，将 5 类经典国画形状惯用法统一抽象为
//! 可序列化参数 (`InkIdiomSpec`) -> 牵引曲线序列 (`InkIdiomStroke`) -> 光谱水墨世界沉积：
//! 1. `MountainZigzagWash`：单笔不重叠之字铺山，从山脊浓墨随蓄墨自然耗尽退入山脚雾白；
//! 2. `PimaCun`：干笔侧锋披麻皴，沿山坡走向生成低蓄墨高速平行短线，自然拉开飞白；
//! 3. `MossDots`：焦墨/浓墨点苔，原位微抖高压短停，借单笔 `MAX` 与渗化压出浓淡苔点；
//! 4. `BambooLeaf`：轻入—急按—疾挑三段式压力曲线竹叶，配合 `flickOff` 自动出尖；
//! 5. `PlumBlossom`：五瓣绕心水滴足迹梅花 + 延后细焦墨花丝花药。

use serde::{Deserialize, Serialize};

use crate::spectral_engine::km8::TileSlotSpec;
use crate::spectral_engine::leash_stamp::{LeashBrushConfig, LeashStrokeSample};
use crate::spectral_engine::SpectralInkWorld;

#[inline]
fn xorshift64(state: &mut u64) -> f32 {
    let mut x = if *state == 0 { 0x9E37_79B9_7F4A_7C15 } else { *state };
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    ((x >> 40) as f32) * (1.0 / 16_777_216.0)
}

/// 生成的单笔牵引控制包（可直接传入 `apply_leash_teardrop_stroke` 或导出为 Agent 笔迹）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InkIdiomStroke {
    pub cfg: LeashBrushConfig,
    pub pigment_name: String,
    pub samples: Vec<LeashStrokeSample>,
}

/// 写意水墨形状原语可序列化参数。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "idiom", rename_all = "snake_case")]
pub enum InkIdiomSpec {
    /// 单笔不重叠之字铺山（从山脊浓墨自然耗墨退入山脚雾白）。
    MountainZigzagWash {
        /// 山脊轮廓折线（至少 2 个点，mm）。
        ridge_mm: Vec<[f32; 2]>,
        /// 向下扫坡深度（mm）。
        slope_depth_mm: f32,
        /// 卧笔最大宽度（mm）。
        brush_width_mm: f32,
        /// 起笔初始蓄墨量（0.2..=0.95，控制退墨入雾速度）。
        initial_load: f32,
        /// 颜料名（如 `"sumi"`、`"indigo"`）。
        pigment: String,
        seed: u64,
    },
    /// 干笔侧锋披麻皴。
    PimaCun {
        /// 坡面起笔参考折线（mm）。
        ridge_mm: Vec<[f32; 2]>,
        /// 皴笔下行倾角（弧度，`FRAC_PI_2` 为正向下）。
        slope_angle_rad: f32,
        /// 单根皴笔平均长度（mm）。
        stroke_length_mm: f32,
        /// 皴笔数量。
        count: usize,
        /// 笔宽（mm）。
        brush_width_mm: f32,
        pigment: String,
        seed: u64,
    },
    /// 点苔（焦墨/浓墨原位微抖短停）。
    MossDots {
        centers_mm: Vec<[f32; 2]>,
        radius_mm: f32,
        pigment: String,
        seed: u64,
    },
    /// 竹叶（轻入—急按—疾挑出尖）。
    BambooLeaf {
        base_mm: [f32; 2],
        angle_rad: f32,
        length_mm: f32,
        max_width_mm: f32,
        /// 叶身下垂弧度（-1..=1）。
        droop: f32,
        pigment: String,
        seed: u64,
    },
    /// 五瓣梅花 + 延后焦墨花蕊。
    PlumBlossom {
        center_mm: [f32; 2],
        radius_mm: f32,
        rotation_rad: f32,
        petal_pigment: String,
        stamen_pigment: String,
        seed: u64,
    },
}

/// 执行 `apply_ink_idiom` 的统计回执。
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct InkIdiomReport {
    pub stroke_count: usize,
    pub total_stamps: usize,
    pub total_pinned_mass: f32,
    pub total_mobile_mass: f32,
}

fn sample_polyline(pts: &[[f32; 2]], t: f32) -> [f32; 2] {
    if pts.is_empty() {
        return [0.0, 0.0];
    }
    if pts.len() == 1 {
        return pts[0];
    }
    let tc = t.clamp(0.0, 1.0);
    let mut segs = Vec::with_capacity(pts.len() - 1);
    let mut total = 0.0f32;
    for w in pts.windows(2) {
        let l = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
        segs.push(l);
        total += l;
    }
    if total <= 1e-6 {
        return pts[0];
    }
    let mut target = tc * total;
    for (i, &l) in segs.iter().enumerate() {
        if target <= l || i + 1 == segs.len() {
            let u = if l > 1e-6 { (target / l).clamp(0.0, 1.0) } else { 0.0 };
            return [
                pts[i][0] + (pts[i + 1][0] - pts[i][0]) * u,
                pts[i][1] + (pts[i + 1][1] - pts[i][1]) * u,
            ];
        }
        target -= l;
    }
    pts[pts.len() - 1]
}

/// 将写意水墨形状原语合成为牵引足迹笔迹序列。
pub fn synthesize_ink_idiom(spec: &InkIdiomSpec) -> Vec<InkIdiomStroke> {
    match spec {
        InkIdiomSpec::MountainZigzagWash {
            ridge_mm,
            slope_depth_mm,
            brush_width_mm,
            initial_load,
            pigment,
            seed,
        } => {
            if ridge_mm.len() < 2 || *slope_depth_mm <= 0.1 {
                return Vec::new();
            }
            let mut rng = *seed ^ 0x51A7_1001;
            let bw = brush_width_mm.max(1.5);
            // 紧密重叠行距（0.42 * bw）配合单笔 MAX 融合，彻底消除平行灰带与行间白缝
            let row_pitch = (bw * 0.34).max(0.8);
            let rows = ((*slope_depth_mm / row_pitch).ceil() as usize).clamp(4, 28);
            let cols = 18usize;

            // 找到山峰最高点（y 最小）的归一化位置 u_peak，用于峰顶收束、山脚扇形展开
            let mut u_peak = 0.42f32;
            let mut min_y = f32::INFINITY;
            for k in 0..=20 {
                let u = (k as f32) / 20.0;
                let p = sample_polyline(ridge_mm, u);
                if p[1] < min_y {
                    min_y = p[1];
                    u_peak = u;
                }
            }
            let phase1 = xorshift64(&mut rng) * std::f32::consts::TAU;
            let phase2 = xorshift64(&mut rng) * std::f32::consts::TAU;
            let mut samples = Vec::with_capacity(rows * (cols + 1));

            for r in 0..rows {
                let frac_y = (r as f32) / ((rows - 1).max(1) as f32);
                // 越往山脚横向铺展越宽（山体自然呈梯形/锥形轮廓而非矩形条带）
                let half_span = (0.26 + 0.34 * libm::powf(frac_y, 0.72)).min(0.50);
                let stagger_l = (xorshift64(&mut rng) - 0.5) * 0.08;
                let stagger_r = (xorshift64(&mut rng) - 0.5) * 0.08;
                let u_lo = (u_peak - half_span + stagger_l).clamp(0.0, 0.42);
                let u_hi = (u_peak + half_span + stagger_r).clamp(0.58, 1.0);
                let reverse = r % 2 == 1;

                for c in 0..=cols {
                    let u_raw = (c as f32) / (cols as f32);
                    let u_local = if reverse { 1.0 - u_raw } else { u_raw };
                    let u = u_lo + (u_hi - u_lo) * u_local;
                    // 三点局部平滑消除硬折角
                    let p_l = sample_polyline(ridge_mm, (u - 0.06).clamp(0.0, 1.0));
                    let p_c = sample_polyline(ridge_mm, u);
                    let p_r = sample_polyline(ridge_mm, (u + 0.06).clamp(0.0, 1.0));
                    let base_x = 0.25 * p_l[0] + 0.50 * p_c[0] + 0.25 * p_r[0];
                    let base_y = 0.25 * p_l[1] + 0.50 * p_c[1] + 0.25 * p_r[1];

                    // 山腹随坡面自然起伏 + 山脚云雾不规则羽化
                    let wave = ((u * 5.2 + phase1).sin() * 0.65 + (u * 11.4 + phase2).sin() * 0.35)
                        * bw
                        * (0.14 + 0.22 * frac_y);
                    let edge_drop = (u - u_peak).abs() * slope_depth_mm * 0.22 * frac_y;
                    let y_off = frac_y * slope_depth_mm * 0.92 + edge_drop + wave;

                    // 峰顶重按饱墨 -> 山腹润淡 -> 山脚提笔疾扫化入雾白
                    let bell = 0.75 + 0.25 * (u_raw * std::f32::consts::PI).sin();
                    let p = (0.90 * libm::powf(1.0 - frac_y * 0.76, 1.10) * bell).clamp(0.20, 0.95);
                    let dt = (0.022 - 0.010 * frac_y).clamp(0.010, 0.024);
                    samples.push(LeashStrokeSample {
                        x_mm: base_x,
                        y_mm: base_y + y_off,
                        pressure: p,
                        altitude_rad: 0.54 + 0.14 * frac_y, // 卧笔侧锋扫坡
                        azimuth: [if reverse { 1.0 } else { -1.0 }, -0.45],
                        dt_s: dt,
                    });
                }
            }

            let cfg = LeashBrushConfig {
                max_width_mm: bw,
                softness: 0.82,
                paper_friction: 0.36,
                paper_grain: 0.52,
                initial_load: initial_load.clamp(0.25, 0.95),
                // 与多行紧密扫坡面积匹配，让峰顶沉润、山腰过渡、山脚自然退墨入雾
                capacity: 0.62,
                pigment_strength: 0.78,
                seed: xorshift64(&mut rng),
            };
            vec![InkIdiomStroke {
                cfg,
                pigment_name: pigment.clone(),
                samples,
            }]
        }

        InkIdiomSpec::PimaCun {
            ridge_mm,
            slope_angle_rad,
            stroke_length_mm,
            count,
            brush_width_mm,
            pigment,
            seed,
        } => {
            if ridge_mm.len() < 2 || *count == 0 {
                return Vec::new();
            }
            let mut rng = *seed ^ 0xC047_2002;
            let n = (*count).min(64);
            let mut out = Vec::with_capacity(n);

            // 找到山脊峰顶位置 u_peak，使左右两坡披麻皴顺山势斜披分流，杜绝垂直梳齿
            let mut u_peak = 0.42f32;
            let mut min_y = f32::INFINITY;
            for k in 0..=20 {
                let u = (k as f32) / 20.0;
                let p = sample_polyline(ridge_mm, u);
                if p[1] < min_y {
                    min_y = p[1];
                    u_peak = u;
                }
            }

            // 聚散成组（3~5 簇，阴面偏密、阳面留呼吸空白）
            let num_clusters = (n / 3).clamp(2, 5);
            let mut cluster_centers = Vec::with_capacity(num_clusters);
            for c in 0..num_clusters {
                let base_u = 0.12 + 0.76 * ((c as f32 + 0.5) / (num_clusters as f32));
                // 偏向阴面聚拢并带随机偏移，打破等距网格
                let shift = (xorshift64(&mut rng) - 0.42) * 0.14;
                cluster_centers.push((base_u + shift).clamp(0.08, 0.92));
            }

            let base_len = stroke_length_mm.max(3.0);
            for i in 0..n {
                let cid = i % num_clusters;
                let member_rank = i / num_clusters; // 0=主干长皴, 1=伴随中皴, 2+=短枯辅皴
                let u_center = cluster_centers[cid];
                let u = (u_center + (xorshift64(&mut rng) - 0.5) * 0.11).clamp(0.04, 0.96);
                let ridge_pt = sample_polyline(ridge_mm, u);

                // 层层披叠：起笔沿山坡纵向错落分布，而非齐平排在一条横线上
                let tier_drop = base_len * (0.04 + 0.48 * xorshift64(&mut rng));
                let start = [
                    ridge_pt[0] + (xorshift64(&mut rng) - 0.5) * brush_width_mm * 1.4,
                    ridge_pt[1] + tier_drop,
                ];

                // 顺山势斜披：峰左向左下斜披（~115°-140°），峰右向右下斜披（~42°-68°）
                let side_sign = if u < u_peak { 1.0f32 } else { -1.0f32 };
                let flank_dist = ((u - u_peak).abs() / 0.5).clamp(0.25, 1.0);
                let slope_fan = std::f32::consts::FRAC_PI_2 + side_sign * (0.36 + 0.34 * flank_dist);
                // 融合调用方 slope_angle_rad 与山势自然斜披角
                let ang = 0.72 * slope_fan
                    + 0.28 * slope_angle_rad
                    + (xorshift64(&mut rng) - 0.5) * 0.22;
                let dir_x = ang.cos();
                let dir_y = ang.sin();
                let perp_x = -dir_y;
                let perp_y = dir_x;

                // 长短参差：主干长麻丝 + 中长辅笔 + 短枯擦笔
                let len_mul = match member_rank {
                    0 => 0.95 + 0.45 * xorshift64(&mut rng),
                    1 => 0.58 + 0.32 * xorshift64(&mut rng),
                    _ => 0.32 + 0.26 * xorshift64(&mut rng),
                };
                let len = (base_len * len_mul).max(2.5);
                let bow1 = (xorshift64(&mut rng) - 0.5) * len * 0.28;
                let bow2 = (xorshift64(&mut rng) - 0.5) * len * 0.10;
                let steps = 10usize;
                let mut samples = Vec::with_capacity(steps + 1);
                for s in 0..=steps {
                    let t = (s as f32) / (steps as f32);
                    // 披麻婉转 S 形弧线
                    let curve = (t * std::f32::consts::PI).sin() * bow1
                        + (t * std::f32::consts::TAU).sin() * bow2;
                    let x = start[0] + dir_x * len * t + perp_x * curve;
                    let y = start[1] + dir_y * len * t + perp_y * curve;
                    // 轻入 -> 腹微按 -> 枯笔拖尖
                    let p = (0.14 + 0.48 * libm::powf((t * std::f32::consts::PI).sin().max(0.0), 0.75))
                        .clamp(0.08, 0.70);
                    samples.push(LeashStrokeSample {
                        x_mm: x,
                        y_mm: y,
                        pressure: p,
                        altitude_rad: 0.62 + 0.14 * xorshift64(&mut rng), // 侧锋枯笔
                        azimuth: [-dir_x, -dir_y],
                        dt_s: 0.009, // 疾行拉开干笔飞白
                    });
                }
                let cfg = LeashBrushConfig {
                    max_width_mm: (brush_width_mm.max(0.8) * (0.78 + 0.44 * xorshift64(&mut rng))),
                    softness: 0.36,
                    paper_friction: 0.70,
                    paper_grain: 0.78,
                    initial_load: 0.22 + 0.22 * xorshift64(&mut rng),
                    capacity: 0.48,
                    pigment_strength: 0.88,
                    seed: xorshift64(&mut rng),
                };
                out.push(InkIdiomStroke {
                    cfg,
                    pigment_name: pigment.clone(),
                    samples,
                });
            }
            out
        }

        InkIdiomSpec::MossDots {
            centers_mm,
            radius_mm,
            pigment,
            seed,
        } => {
            if centers_mm.is_empty() {
                return Vec::new();
            }
            let mut rng = *seed ^ 0xD075_3003;
            let r_base = radius_mm.max(0.5);
            let mut out = Vec::with_capacity(centers_mm.len());
            for &c in centers_mm {
                let scale = 0.7 + 0.65 * xorshift64(&mut rng);
                let ang = xorshift64(&mut rng) * std::f32::consts::TAU;
                let jitter = r_base * 0.35 * scale;
                let samples = vec![
                    LeashStrokeSample {
                        x_mm: c[0] - ang.cos() * jitter * 0.5,
                        y_mm: c[1] - ang.sin() * jitter * 0.5,
                        pressure: 0.55,
                        altitude_rad: 1.25,
                        azimuth: [ang.cos(), ang.sin()],
                        dt_s: 0.016,
                    },
                    LeashStrokeSample {
                        x_mm: c[0],
                        y_mm: c[1],
                        pressure: 0.92,
                        altitude_rad: 1.15,
                        azimuth: [ang.cos(), ang.sin()],
                        dt_s: 0.032, // 原位短停顿笔
                    },
                    LeashStrokeSample {
                        x_mm: c[0] + ang.cos() * jitter,
                        y_mm: c[1] + ang.sin() * jitter,
                        pressure: 0.35,
                        altitude_rad: 1.30,
                        azimuth: [ang.cos(), ang.sin()],
                        dt_s: 0.016,
                    },
                ];
                let cfg = LeashBrushConfig {
                    max_width_mm: (r_base * 2.0 * scale).max(1.0),
                    softness: 0.45,
                    paper_friction: 0.60,
                    paper_grain: 0.55,
                    initial_load: 0.65 + 0.30 * xorshift64(&mut rng),
                    capacity: 0.9,
                    pigment_strength: 1.15,
                    seed: xorshift64(&mut rng),
                };
                out.push(InkIdiomStroke {
                    cfg,
                    pigment_name: pigment.clone(),
                    samples,
                });
            }
            out
        }

        InkIdiomSpec::BambooLeaf {
            base_mm,
            angle_rad,
            length_mm,
            max_width_mm,
            droop,
            pigment,
            seed,
        } => {
            let mut rng = *seed ^ 0xBA4B_4004;
            let len = length_mm.max(3.0);
            let dir_x = angle_rad.cos();
            let dir_y = angle_rad.sin();
            let perp_x = -dir_y;
            let perp_y = dir_x;
            let droop_amp = droop.clamp(-1.0, 1.0) * len * 0.22;

            let steps = 14usize;
            let mut samples = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let t = (i as f32) / (steps as f32);
                let bend = t * t * droop_amp;
                let x = base_mm[0] + dir_x * len * t + perp_x * bend;
                let y = base_mm[1] + dir_y * len * t + perp_y * bend;
                // 轻入(0.18) -> 前中段急按(0.95 at t≈0.28) -> 后段疾挑收尖(0.06)
                let p = if t < 0.28 {
                    let u = t / 0.28;
                    0.18 + 0.77 * u * (2.0 - u)
                } else {
                    let u = (t - 0.28) / 0.72;
                    (0.95 * libm::powf(1.0 - u, 1.45)).max(0.06)
                };
                let dt = if t < 0.28 { 0.018 } else { 0.010 };
                samples.push(LeashStrokeSample {
                    x_mm: x,
                    y_mm: y,
                    pressure: p,
                    altitude_rad: 1.38,
                    azimuth: [-dir_x, -dir_y],
                    dt_s: dt,
                });
            }

            let cfg = LeashBrushConfig {
                max_width_mm: max_width_mm.max(1.2),
                softness: 0.50,
                paper_friction: 0.45,
                paper_grain: 0.38,
                initial_load: 0.85,
                capacity: 1.0,
                pigment_strength: 1.0,
                seed: xorshift64(&mut rng),
            };
            vec![InkIdiomStroke {
                cfg,
                pigment_name: pigment.clone(),
                samples,
            }]
        }

        InkIdiomSpec::PlumBlossom {
            center_mm,
            radius_mm,
            rotation_rad,
            petal_pigment,
            stamen_pigment,
            seed,
        } => {
            let mut rng = *seed ^ 0x9104_5005;
            let rad = radius_mm.max(1.5);
            let mut out = Vec::with_capacity(9);

            // 1. 五瓣绕心水滴足迹
            for k in 0..5 {
                let ang = rotation_rad
                    + (k as f32) * (std::f32::consts::TAU / 5.0)
                    + (xorshift64(&mut rng) - 0.5) * 0.14;
                let dx = ang.cos();
                let dy = ang.sin();
                let r_in = rad * 0.22;
                let r_out = rad * (0.85 + 0.18 * xorshift64(&mut rng));
                let samples = vec![
                    LeashStrokeSample {
                        x_mm: center_mm[0] + dx * r_in,
                        y_mm: center_mm[1] + dy * r_in,
                        pressure: 0.28,
                        altitude_rad: 1.15,
                        azimuth: [-dx, -dy],
                        dt_s: 0.016,
                    },
                    LeashStrokeSample {
                        x_mm: center_mm[0] + dx * (r_in + (r_out - r_in) * 0.65),
                        y_mm: center_mm[1] + dy * (r_in + (r_out - r_in) * 0.65),
                        pressure: 0.88,
                        altitude_rad: 1.05,
                        azimuth: [-dx, -dy],
                        dt_s: 0.022,
                    },
                    LeashStrokeSample {
                        x_mm: center_mm[0] + dx * r_out,
                        y_mm: center_mm[1] + dy * r_out,
                        pressure: 0.42,
                        altitude_rad: 1.25,
                        azimuth: [-dx, -dy],
                        dt_s: 0.014,
                    },
                ];
                let cfg = LeashBrushConfig {
                    max_width_mm: (rad * 0.85).max(1.2),
                    softness: 0.62,
                    paper_friction: 0.40,
                    paper_grain: 0.35,
                    initial_load: 0.72 + 0.16 * xorshift64(&mut rng),
                    capacity: 0.95,
                    pigment_strength: 0.82,
                    seed: xorshift64(&mut rng),
                };
                out.push(InkIdiomStroke {
                    cfg,
                    pigment_name: petal_pigment.clone(),
                    samples,
                });
            }

            // 2. 延后细焦墨花丝与花药（4 根）
            for k in 0..4 {
                let ang = rotation_rad
                    + 0.32
                    + (k as f32) * (std::f32::consts::TAU / 4.0)
                    + (xorshift64(&mut rng) - 0.5) * 0.25;
                let dx = ang.cos();
                let dy = ang.sin();
                let r_tip = rad * (0.45 + 0.18 * xorshift64(&mut rng));
                let samples = vec![
                    LeashStrokeSample {
                        x_mm: center_mm[0],
                        y_mm: center_mm[1],
                        pressure: 0.20,
                        altitude_rad: 1.48,
                        azimuth: [-dx, -dy],
                        dt_s: 0.012,
                    },
                    LeashStrokeSample {
                        x_mm: center_mm[0] + dx * r_tip * 0.75,
                        y_mm: center_mm[1] + dy * r_tip * 0.75,
                        pressure: 0.24,
                        altitude_rad: 1.48,
                        azimuth: [-dx, -dy],
                        dt_s: 0.012,
                    },
                    LeashStrokeSample {
                        x_mm: center_mm[0] + dx * r_tip,
                        y_mm: center_mm[1] + dy * r_tip,
                        pressure: 0.78, // 花药点按
                        altitude_rad: 1.40,
                        azimuth: [-dx, -dy],
                        dt_s: 0.020,
                    },
                ];
                let cfg = LeashBrushConfig {
                    max_width_mm: (rad * 0.18).max(0.55),
                    softness: 0.30,
                    paper_friction: 0.50,
                    paper_grain: 0.30,
                    initial_load: 0.90,
                    capacity: 1.0,
                    pigment_strength: 1.15,
                    seed: xorshift64(&mut rng),
                };
                out.push(InkIdiomStroke {
                    cfg,
                    pigment_name: stamen_pigment.clone(),
                    samples,
                });
            }

            out
        }
    }
}

impl SpectralInkWorld {
    /// 直接将写意水墨形状原语沉积到光谱水墨世界并返回沉积统计。
    pub fn apply_ink_idiom(
        &mut self,
        spec: &InkIdiomSpec,
        evolve_steps: usize,
        fluid_dt_s: f32,
        evaporation_enabled: bool,
    ) -> InkIdiomReport {
        let strokes = synthesize_ink_idiom(spec);
        let mut total_stamps = 0usize;
        for st in &strokes {
            let pigment = TileSlotSpec::from_pigment_name(&st.pigment_name);
            total_stamps += self.apply_leash_teardrop_stroke(
                &st.samples,
                st.cfg,
                pigment,
                0,
                fluid_dt_s,
                evaporation_enabled,
            );
        }
        if evolve_steps > 0 {
            self.step_fluid(evolve_steps, fluid_dt_s, evaporation_enabled);
        }

        let mut total_pinned_mass = 0.0f32;
        let mut total_mobile_mass = 0.0f32;
        for tile in self.fluids.values() {
            for s in 0..crate::spectral_engine::MAX_TILE_SLOTS {
                if tile.slots[s].is_active() {
                    total_pinned_mass += tile.c_pinned[s].iter().sum::<f32>();
                    total_mobile_mass += tile.c_mobile[s].iter().sum::<f32>();
                }
            }
        }
        InkIdiomReport {
            stroke_count: strokes.len(),
            total_stamps,
            total_pinned_mass,
            total_mobile_mass,
        }
    }
}
