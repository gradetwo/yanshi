//! 笔根牵引笔尖（Root–Tip Leash）+ 变径泪滴足迹（Inigo Quilez Teardrop SDF）光栅沉积器。
//!
//! 面向 Agent 驱动的写意水墨线条与形状绘制：
//! - 输入仅需 `(x_mm, y_mm, pressure, tilt_rad, azimuth_x, azimuth_y, dt_s)` 轨迹曲线，无需逐点手调线宽；
//! - 单一牵引机制统一产生：入笔藏锋/露锋 (`entry`)、收笔动量出锋 (`flick_off`)、
//!   直立中锋圆润、倾斜侧锋偏斜（一面齐一面毛）以及折笔处笔尖滞后的顿挫毛边；
//! - 间距默认取笔宽 `9%`（`0.09 * w`），配合单笔 `MAX` 增量提交、像素级连续飞白与纸纹边缘涩感。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::spectral_engine::km8::TileSlotSpec;
use crate::spectral_engine::{continuous_feibai_mask, SpectralInkWorld, StrokeMaxLayer};
use crate::tile_field::TileCoord;

/// 单采样点 Agent 轨迹控制输入（毫米-秒制）。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct LeashStrokeSample {
    pub x_mm: f32,
    pub y_mm: f32,
    /// 按压力 `0..=1`。
    pub pressure: f32,
    /// 笔杆与纸面夹角（弧度，`PI/2` 为直立中锋，越小越侧锋）。
    pub altitude_rad: f32,
    /// 笔杆倾斜朝向单位向量（纸面坐标系）。
    pub azimuth: [f32; 2],
    /// 距上一采样点的时间间隔（秒）。
    pub dt_s: f32,
}

/// 笔根牵引引擎物理配置。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LeashBrushConfig {
    /// 满压最大笔宽（mm）。
    pub max_width_mm: f32,
    /// 笔毫软度 `0=硬狼毫 .. 1=软羊毫`。
    pub softness: f32,
    /// 纸面行笔涩感 `0=滑熟宣 .. 1=涩毛边/生宣`。
    pub paper_friction: f32,
    /// 纸面粗糙度 `0..=1`（驱动边缘毛糙与干笔飞白）。
    pub paper_grain: f32,
    /// 初始蓄墨量 `0..=1`（随行笔面积实时消耗）。
    pub initial_load: f32,
    /// 蓄墨容量倍率。
    pub capacity: f32,
    /// 颜料浓度倍率。
    pub pigment_strength: f32,
    /// 笔毫随机种子（用于飞白噪声相位）。
    pub seed: f32,
}

impl Default for LeashBrushConfig {
    fn default() -> Self {
        Self {
            max_width_mm: 6.0,
            softness: 0.5,
            paper_friction: 0.55,
            paper_grain: 0.50,
            initial_load: 0.85,
            capacity: 1.0,
            pigment_strength: 1.0,
            seed: 0.37,
        }
    }
}

/// 单个泪滴足迹印章（由牵引运动学沿程以 ~9% 笔宽间距生成）。
#[derive(Clone, Copy, Debug)]
pub struct TeardropStamp {
    pub tip_mm: [f32; 2],
    pub root_mm: [f32; 2],
    pub tip_radius_mm: f32,
    pub root_radius_mm: f32,
    pub axis: [f32; 2],
    pub arc_mm: f32,
    pub dryness: f32,
    pub edge_roughness: f32,
    pub pigment_mass: f32,
    pub water_mm: f32,
    pub seed: f32,
}

/// Inigo Quilez 变径胶囊（泪滴）有向距离场：负值在足迹内部，正值在外部。
#[inline]
pub fn teardrop_sdf(p: [f32; 2], a: [f32; 2], b: [f32; 2], ra: f32, rb: f32) -> f32 {
    let ba_x = b[0] - a[0];
    let ba_y = b[1] - a[1];
    let h = (ba_x * ba_x + ba_y * ba_y).sqrt();
    if h <= (rb - ra).abs() + 1e-4 {
        return if rb >= ra {
            ((p[0] - b[0]).powi(2) + (p[1] - b[1]).powi(2)).sqrt() - rb
        } else {
            ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt() - ra
        };
    }
    let ax_x = ba_x / h;
    let ax_y = ba_y / h;
    let pa_x = p[0] - a[0];
    let pa_y = p[1] - a[1];
    let qx = (pa_x * (-ax_y) + pa_y * ax_x).abs();
    let qy = pa_x * ax_x + pa_y * ax_y;
    let bb = (ra - rb) / h;
    let aa = (1.0 - bb * bb).max(0.0).sqrt();
    let k = qx * (-bb) + qy * aa;
    if k < 0.0 {
        (qx * qx + qy * qy).sqrt() - ra
    } else if k > aa * h {
        (qx * qx + (qy - h) * (qy - h)).sqrt() - rb
    } else {
        qx * aa + qy * bb - ra
    }
}

/// 笔根牵引笔尖（Root–Tip Leash）足迹序列生成器。
pub fn generate_leash_teardrop_stamps(
    samples: &[LeashStrokeSample],
    cfg: LeashBrushConfig,
) -> Vec<TeardropStamp> {
    if samples.is_empty() {
        return Vec::new();
    }
    let max_w = cfg.max_width_mm.max(0.4);
    let soft = cfg.softness.clamp(0.0, 1.0);
    let friction = cfg.paper_friction.clamp(0.0, 1.0);
    let grain = cfg.paper_grain.clamp(0.0, 1.0);

    let mut load = cfg.initial_load.clamp(0.0, 1.0);
    let reservoir = 22.0 * max_w * max_w * cfg.capacity.max(0.1);

    let s0 = samples[0];
    let mut root = [s0.x_mm, s0.y_mm];
    let mut tip = [s0.x_mm, s0.y_mm];
    let mut axis = {
        let al = (s0.azimuth[0] * s0.azimuth[0] + s0.azimuth[1] * s0.azimuth[1]).sqrt();
        if al > 0.1 {
            [s0.azimuth[0] / al, s0.azimuth[1] / al]
        } else {
            [0.5, 0.86]
        }
    };
    let mut elapsed = 0.0f32;
    let mut distance = 0.0f32;
    let mut speed = 0.0f32;
    let mut momentum = 0.0f32;
    let mut heading = [1.0f32, 0.0f32];

    let tilt_of = |alt: f32| -> f32 { ((alt.cos() - 0.55) / 0.40).clamp(0.0, 1.0) };
    let entry_at = |t_s: f32, dist_mm: f32| -> f32 {
        let e = (t_s / 0.12).max(dist_mm / (0.30 * max_w)).clamp(0.0, 1.0);
        e * (2.0 - e)
    };
    let width_of = |press: f32, tilt: f32, entry: f32| -> f32 {
        max_w * (0.045 + 0.955 * press.clamp(0.0, 1.0)) * (1.0 + 0.6 * tilt) * entry.max(0.08)
    };

    let mut press = s0.pressure.clamp(0.0, 1.0) * 0.5;
    let mut width = width_of(press, tilt_of(s0.altitude_rad), entry_at(0.0, 0.0));
    let mut out = Vec::with_capacity(samples.len() * 6);

    let push_stamp = |out: &mut Vec<TeardropStamp>,
                      r: [f32; 2],
                      tp: [f32; 2],
                      w: f32,
                      step_len: f32,
                      dist_acc: f32,
                      spd: f32,
                      entry: f32,
                      axis: &mut [f32; 2],
                      load: &mut f32| {
        if *load <= 0.003 {
            return;
        }
        let speed_n = (spd / 600.0).min(1.5);
        let empty = ((0.5 - *load) / 0.5).clamp(0.0, 1.0);
        let base_dry = 0.78 * libm::powf(empty, 1.4);
        let hurry = speed_n * (0.10 + 0.30 * empty);
        let last = 0.35 * (1.0 - (*load / 0.04).min(1.0));
        let dryness = (base_dry + hurry + (grain - 0.5) * 0.2 + last).clamp(0.0, 1.35);

        let dx = r[0] - tp[0];
        let dy = r[1] - tp[1];
        let dl = (dx * dx + dy * dy).sqrt();
        if dl > 0.12 {
            *axis = [dx / dl, dy / dl];
        }
        let root_r = (w * 0.5).max(0.15);
        let tip_r = (w * 0.11).max(0.08);
        let rough = (grain * (0.12 + 1.7 * dryness)).min(1.2);
        let pigment_mass = cfg.pigment_strength * (0.55 + 0.45 * (*load / 0.30).min(1.0));
        let water_mm = ((0.006 + 0.045 * (*load) * (*load) + 0.08 * (*load - 0.75).max(0.0))
            * (0.35 + 0.65 * entry))
            / (1.0 + 0.5 * speed_n);

        out.push(TeardropStamp {
            tip_mm: tp,
            root_mm: r,
            tip_radius_mm: tip_r,
            root_radius_mm: root_r,
            axis: *axis,
            arc_mm: dist_acc,
            dryness,
            edge_roughness: rough,
            pigment_mass,
            water_mm,
            seed: cfg.seed,
        });

        let touching = (1.0 - 0.8 * dryness).max(0.2);
        *load = (*load - (step_len * w * (0.45 + 1.1 * *load) * touching) / reservoir).max(0.0);
    };

    // 起笔落锋
    push_stamp(&mut out, root, tip, width, 0.0, 0.0, 0.0, entry_at(0.0, 0.0), &mut axis, &mut load);

    for &s in samples.iter().skip(1) {
        let dt = s.dt_s.clamp(1.0 / 480.0, 0.05);
        elapsed += dt;

        // 纸面拖滞（涩感）：粗糙纸面与软毫使笔根略滞后于手部轨迹
        let tau = 0.004 + 0.030 * friction * (0.5 + soft);
        let kr = 1.0 - (-dt / tau).exp();
        let new_root = [
            root[0] + (s.x_mm - root[0]) * kr,
            root[1] + (s.y_mm - root[1]) * kr,
        ];

        let entry = entry_at(elapsed, distance);
        let target_p = s.pressure.clamp(0.0, 1.0);
        // 非对称阻尼：下按稍慢、提笔更快
        let lag = if target_p > press {
            0.028 + 0.05 * (1.0 - entry)
        } else {
            0.018
        };
        press += (target_p - press) * (1.0 - (-dt / lag).exp());
        let tilt = tilt_of(s.altitude_rad);
        let new_width = width_of(press, tilt, entry);
        let leash = new_width * (0.85 + 1.3 * tilt) * (0.8 + 0.4 * soft);

        // 笔尖被笔根以牵引绳拖行
        let mut new_tip = tip;
        let bx = new_tip[0] - new_root[0];
        let by = new_tip[1] - new_root[1];
        let bl = (bx * bx + by * by).sqrt();
        if bl > leash && bl > 1e-6 {
            new_tip = [new_root[0] + (bx / bl) * leash, new_root[1] + (by / bl) * leash];
        }
        // 侧锋倾倒：笔尖向笔杆反方向铺展
        let al = (s.azimuth[0] * s.azimuth[0] + s.azimuth[1] * s.azimuth[1]).sqrt();
        if tilt > 0.01 && al > 0.1 {
            let rest = [
                new_root[0] - (s.azimuth[0] / al) * leash,
                new_root[1] - (s.azimuth[1] / al) * leash,
            ];
            let k = tilt * (1.0 - (-dt / 0.05).exp());
            new_tip = [
                new_tip[0] + (rest[0] - new_tip[0]) * k,
                new_tip[1] + (rest[1] - new_tip[1]) * k,
            ];
        }

        let sx = new_root[0] - root[0];
        let sy = new_root[1] - root[1];
        let seg_len = (sx * sx + sy * sy).sqrt();
        if seg_len > 0.03 {
            heading = [sx / seg_len, sy / seg_len];
            speed += (seg_len / dt - speed) * 0.35;
            // 间距取笔宽 9%，保证连续无串珠
            let spacing = (width.min(new_width) * 0.09).max(0.12);
            let count = ((seg_len / spacing).ceil() as usize).max(1);
            let step_len = seg_len / (count as f32);
            for i in 1..=count {
                let t = (i as f32) / (count as f32);
                let r = [root[0] + sx * t, root[1] + sy * t];
                let tp = [
                    tip[0] + (new_tip[0] - tip[0]) * t,
                    tip[1] + (new_tip[1] - tip[1]) * t,
                ];
                let w = width + (new_width - width) * t;
                distance += step_len;
                push_stamp(&mut out, r, tp, w, step_len, distance, speed, entry, &mut axis, &mut load);
            }
            root = new_root;
            tip = new_tip;
            width = new_width;
        } else {
            tip = [new_tip[0] + (root[0] - new_root[0]), new_tip[1] + (root[1] - new_root[1])];
            width = new_width;
            speed *= 0.9;
            push_stamp(&mut out, root, tip, width, 0.0, distance, speed, entry, &mut axis, &mut load);
        }

        let f_raw = (((-heading[0]).max(-heading[1]) - 0.2) / 0.4).clamp(0.0, 1.0);
        let flick = f_raw * f_raw * (3.0 - 2.0 * f_raw);
        let hold = 0.12 + 0.16 * flick;
        momentum = speed.max(momentum * (-dt / hold).exp());
    }

    // 收笔动量出锋（flickOff）：若行笔带着速度抬笔，顺势沿 heading 延展收尖
    let last_s = samples[samples.len() - 1];
    let f_raw = (((-heading[0]).max(-heading[1]) - 0.2) / 0.4).clamp(0.0, 1.0);
    let flick = f_raw * f_raw * (3.0 - 2.0 * f_raw);
    let end_w_ratio = (last_s.pressure.clamp(0.0, 1.0) / press.max(0.05)).clamp(0.0, 1.0);
    let carry = (momentum * 0.035 * (1.0 + 1.8 * flick) * 0.6 * (1.0 - end_w_ratio)).min(1.6 * width);
    if carry > 0.2 {
        let count = ((carry / (width * 0.07).max(0.12)).ceil() as usize).max(2);
        let step_len = carry / (count as f32);
        let mut r = root;
        let mut tp = tip;
        for i in 1..=count {
            let u = (i as f32) / (count as f32);
            let f = 1.0 - (1.0 - end_w_ratio) * (1.0 - libm::powf(1.0 - u, 1.15).max(0.07));
            let wi = width * f;
            r[0] += heading[0] * step_len;
            r[1] += heading[1] * step_len;
            let bx = tp[0] - r[0];
            let by = tp[1] - r[1];
            let bl = (bx * bx + by * by).sqrt();
            let leash = wi * 0.85;
            if bl > leash && bl > 1e-6 {
                tp = [r[0] + (bx / bl) * leash, r[1] + (by / bl) * leash];
            }
            distance += step_len;
            push_stamp(&mut out, r, tp, wi, step_len, distance, momentum, 1.0, &mut axis, &mut load);
        }
    }

    out
}

impl SpectralInkWorld {
    /// 使用「笔根牵引泪滴足迹」模型将 Agent 曲线直接沉积到光谱水墨世界（单笔 `MAX` 增量提交 + 双层固着）。
    pub fn apply_leash_teardrop_stroke(
        &mut self,
        samples: &[LeashStrokeSample],
        cfg: LeashBrushConfig,
        pigment: TileSlotSpec,
        evolve_steps: usize,
        fluid_dt_s: f32,
        evaporation_enabled: bool,
    ) -> usize {
        let stamps = generate_leash_teardrop_stamps(samples, cfg);
        if stamps.is_empty() {
            return 0;
        }
        let dx = self.canvas.dx_mm();
        let inv_dx = 1.0 / dx;
        let edge_mm = 0.8 * dx;
        let fixed_share = self.fixed_deposition_share.clamp(0.0, 0.95);
        let mut max_layer = StrokeMaxLayer::new();
        let mut slot_cache: BTreeMap<TileCoord, usize> = BTreeMap::new();

        for st in &stamps {
            let pad = st.root_radius_mm.max(st.tip_radius_mm) + 2.0 * dx;
            let min_x = (((st.tip_mm[0].min(st.root_mm[0]) - pad) * inv_dx).floor() as i32)
                .clamp(0, self.width_px as i32 - 1);
            let max_x = (((st.tip_mm[0].max(st.root_mm[0]) + pad) * inv_dx).ceil() as i32)
                .clamp(0, self.width_px as i32 - 1);
            let min_y = (((st.tip_mm[1].min(st.root_mm[1]) - pad) * inv_dx).floor() as i32)
                .clamp(0, self.height_px as i32 - 1);
            let max_y = (((st.tip_mm[1].max(st.root_mm[1]) + pad) * inv_dx).ceil() as i32)
                .clamp(0, self.height_px as i32 - 1);

            for py in min_y..=max_y {
                let py_mm = (py as f32 + 0.5) * dx;
                for px in min_x..=max_x {
                    let px_mm = (px as f32 + 0.5) * dx;
                    let coord = TileCoord {
                        tx: px >> 6,
                        ty: py >> 6,
                    };
                    let lx = (px & 63) as usize;
                    let ly = (py & 63) as usize;
                    let ti = (ly << 6) | lx;

                    let grain_h = self.ensure_substrate_tile(coord).height(ti);
                    let d = teardrop_sdf(
                        [px_mm, py_mm],
                        st.tip_mm,
                        st.root_mm,
                        st.tip_radius_mm,
                        st.root_radius_mm,
                    ) + st.edge_roughness * (grain_h - 0.5) * dx * 2.5;
                    if d >= edge_mm {
                        continue;
                    }
                    let u = ((d + edge_mm) / (2.0 * edge_mm)).clamp(0.0, 1.0);
                    let cov = 1.0 - u * u * (3.0 - 2.0 * u);
                    if cov <= 1e-4 {
                        continue;
                    }
                    let feibai = continuous_feibai_mask(
                        px_mm,
                        py_mm,
                        st.root_mm[0],
                        st.root_mm[1],
                        st.axis[0],
                        st.axis[1],
                        st.root_radius_mm,
                        st.arc_mm,
                        st.dryness,
                        grain_h,
                        st.seed,
                    );
                    let target_cov = (cov * feibai).clamp(0.0, 1.0);
                    let delta_cov = max_layer.take_delta(coord, ti, target_cov);
                    if delta_cov <= 1e-4 {
                        continue;
                    }

                    let ts = *slot_cache
                        .entry(coord)
                        .or_insert_with(|| self.ensure_pigment_slot_in_tile(coord, pigment, 0.05));
                    let tile = self.ensure_fluid_tile(coord);
                    tile.sleeping = false;
                    tile.active_mask[ti] = 1;
                    tile.h_surf[ti] = (tile.h_surf[ti] + st.water_mm * delta_cov).max(0.0);
                    if ts < crate::spectral_engine::MAX_TILE_SLOTS {
                        let dm = st.pigment_mass * delta_cov;
                        if fixed_share > 0.0 {
                            tile.c_pinned[ts][ti] += dm * fixed_share;
                            tile.c_mobile[ts][ti] += dm * (1.0 - fixed_share);
                        } else {
                            tile.c_mobile[ts][ti] += dm;
                        }
                    }
                }
            }
        }

        if evolve_steps > 0 {
            self.step_fluid(evolve_steps, fluid_dt_s, evaporation_enabled);
        }
        stamps.len()
    }
}
