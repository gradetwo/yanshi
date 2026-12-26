//! 笔根牵引笔尖（Root–Tip Leash）+ 变径泪滴足迹（Inigo Quilez Teardrop SDF）光栅沉积器。
//!
//! 面向 Agent 驱动的写意水墨线条与形状绘制：
//! - 输入仅需 `(x_mm, y_mm, pressure, tilt_rad, azimuth_x, azimuth_y, dt_s)` 轨迹曲线，无需逐点手调线宽；
//! - 单一牵引机制统一产生：入笔藏锋圆钝/露锋尖入 (`entry_bluntness`)、收笔动量出锋 (`flick_off`)、
//!   直立中锋圆润、倾斜侧锋偏斜（一面齐一面毛）、折笔顿挫墨团（转角顿笔）以及长线墨量渐耗；
//! - 间距默认取笔宽 `9%`（`0.09 * w`），配合单笔 `MAX` 增量提交、像素级连续飞白与纸纹边缘涩感；
//! - 默认不能静默：越界输入钳位逐项记入 [`LeashStrokeReport::clamped_inputs`] 并回显生效配置，
//!   墨尽停笔记入 [`LeashStrokeReport::ink_exhausted`] 与耗尽弧长，调用方必须能看见。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::spectral_engine::km8::TileSlotSpec;
use crate::spectral_engine::{continuous_feibai_mask_ex, SpectralInkWorld, StrokeMaxLayer};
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
    /// 入笔藏锋圆钝度 `0=露锋尖入 .. 1=逆锋藏锋圆钝起笔`（默认 1）。
    /// 藏锋时入笔足迹以近圆的钝头落纸再展开到行笔宽度，不出细尖。
    pub entry_bluntness: f32,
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
            entry_bluntness: 1.0,
        }
    }
}

/// 单笔牵引沉积回执：墨量终态、墨尽信号与全部钳位记录（默认不能静默）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LeashStrokeReport {
    /// 实际生成的足迹印章数。
    pub stamp_count: usize,
    /// 生效的初始蓄墨量（钳位后）。
    pub initial_load: f32,
    /// 行笔结束时剩余蓄墨量 `0..=1`。
    pub final_load: f32,
    /// 墨量在行笔中途耗尽、后续足迹被迫停止生成。
    pub ink_exhausted: bool,
    /// 墨尽发生时的行笔弧长（mm），未耗尽为 `None`。
    pub exhausted_at_arc_mm: Option<f32>,
    /// 越界输入钳位记录（字段、首个越界值、生效值与次数），空表示无钳位。
    pub clamped_inputs: Vec<String>,
    /// 实际生效的配置（全部字段钳位后回显）。
    pub effective_cfg: LeashBrushConfig,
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
    /// 侧锋偏斜 `0=中锋对称 .. 1=卧笔`：尖侧毛糙干涩、根侧齐整（一面齐一面毛）。
    pub side_bias: f32,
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

/// 越界钳位记录器：同一字段只记首个越界值与总次数，避免回执被逐点刷屏。
#[derive(Default)]
struct ClampLog {
    entries: BTreeMap<&'static str, (f32, f32, usize)>,
}

impl ClampLog {
    fn clamp(&mut self, field: &'static str, value: f32, lo: f32, hi: f32) -> f32 {
        if !value.is_finite() {
            let eff = if value.is_nan() {
                lo
            } else if value > 0.0 {
                hi
            } else {
                lo
            };
            self.record(field, value, eff);
            return eff;
        }
        let eff = value.clamp(lo, hi);
        if eff != value {
            self.record(field, value, eff);
        }
        eff
    }

    fn record(&mut self, field: &'static str, value: f32, eff: f32) {
        let e = self.entries.entry(field).or_insert((value, eff, 0));
        e.2 += 1;
    }

    fn into_strings(self) -> Vec<String> {
        self.entries
            .into_iter()
            .map(|(field, (value, eff, count))| {
                format!("{field}={value} out of range, clamped to {eff} ({count} occurrence(s))")
            })
            .collect()
    }
}

/// 笔根牵引笔尖（Root–Tip Leash）足迹序列生成器（带回执版）。
pub fn generate_leash_teardrop_stamps_reported(
    samples: &[LeashStrokeSample],
    cfg: LeashBrushConfig,
) -> (Vec<TeardropStamp>, LeashStrokeReport) {
    generate_leash_teardrop_stamps_reported_ex(samples, cfg, false)
}

/// 带可选速度/驻留注水调制的笔根牵引泪滴足迹序列生成器（含回执）。
pub fn generate_leash_teardrop_stamps_reported_ex(
    samples: &[LeashStrokeSample],
    cfg: LeashBrushConfig,
    dwell_water_modulation: bool,
) -> (Vec<TeardropStamp>, LeashStrokeReport) {
    let mut log = ClampLog::default();
    let eff = LeashBrushConfig {
        max_width_mm: log.clamp("max_width_mm", cfg.max_width_mm, 0.4, 80.0),
        softness: log.clamp("softness", cfg.softness, 0.0, 1.0),
        paper_friction: log.clamp("paper_friction", cfg.paper_friction, 0.0, 1.0),
        paper_grain: log.clamp("paper_grain", cfg.paper_grain, 0.0, 1.0),
        initial_load: log.clamp("initial_load", cfg.initial_load, 0.0, 1.0),
        capacity: log.clamp("capacity", cfg.capacity, 0.05, 20.0),
        pigment_strength: log.clamp("pigment_strength", cfg.pigment_strength, 0.0, 3.0),
        seed: if cfg.seed.is_finite() {
            cfg.seed
        } else {
            log.record("seed", cfg.seed, 0.37);
            0.37
        },
        entry_bluntness: log.clamp("entry_bluntness", cfg.entry_bluntness, 0.0, 1.0),
    };
    let mut report = LeashStrokeReport {
        initial_load: eff.initial_load,
        final_load: eff.initial_load,
        effective_cfg: eff,
        ..Default::default()
    };
    if samples.is_empty() {
        report.clamped_inputs = log.into_strings();
        return (Vec::new(), report);
    }

    let max_w = eff.max_width_mm;
    let soft = eff.softness;
    let friction = eff.paper_friction;
    let grain = eff.paper_grain;
    let blunt = eff.entry_bluntness;

    let mut load = eff.initial_load;
    // 蓄墨池校准：满墨（0.85）中锋匀压行 260 mm 不中段枯（终墨约 0.45，干度仍低）。
    let reservoir = 55.0 * max_w * max_w * eff.capacity;

    // 逐点钳位并记录（pressure / dt / altitude / 坐标有限性）。
    let clean: Vec<LeashStrokeSample> = samples
        .iter()
        .map(|s| LeashStrokeSample {
            x_mm: if s.x_mm.is_finite() {
                s.x_mm
            } else {
                log.record("x_mm", s.x_mm, 0.0);
                0.0
            },
            y_mm: if s.y_mm.is_finite() {
                s.y_mm
            } else {
                log.record("y_mm", s.y_mm, 0.0);
                0.0
            },
            pressure: log.clamp("pressure", s.pressure, 0.0, 1.0),
            altitude_rad: log.clamp("altitude_rad", s.altitude_rad, 0.05, 1.65),
            azimuth: s.azimuth,
            dt_s: log.clamp("dt_s", s.dt_s, 1.0 / 480.0, 0.05),
        })
        .collect();
    let samples = &clean[..];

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
    let mut dwell_ms = 0.0f32;
    let mut momentum = 0.0f32;
    let mut heading = [1.0f32, 0.0f32];
    // 转折顿挫：以锚点朝向累计转角，超阈值在折角处顿笔成墨团。
    let mut anchor_heading: Option<[f32; 2]> = None;
    let mut anchor_dist = 0.0f32;
    let mut exhausted_at: Option<f32> = None;

    let tilt_of = |alt: f32| -> f32 { ((alt.cos() - 0.55) / 0.40).clamp(0.0, 1.0) };
    let entry_at = |t_s: f32, dist_mm: f32| -> f32 {
        // 藏锋逆锋折锋需要更长展开行程，钝头才折入行笔线宽而不成孤点
        let e = (t_s / (0.12 + 0.28 * blunt))
            .max(dist_mm / ((0.30 + 1.10 * blunt) * max_w))
            .clamp(0.0, 1.0);
        e * (2.0 - e)
    };
    // 藏锋：入笔期压力下限与宽度下限随圆钝度抬升，钝头落纸再展开；露锋（blunt=0）保持尖入。
    let width_of = |press: f32, tilt: f32, entry: f32| -> f32 {
        let press_eff = press.max(0.85 * blunt * (1.0 - entry * entry));
        let entry_floor = 0.08 + 0.67 * blunt;
        let entry_factor = entry_floor + (1.0 - entry_floor) * entry;
        max_w * (0.045 + 0.955 * press_eff) * (1.0 + 0.38 * tilt) * entry_factor
    };

    let mut press = s0.pressure * 0.5;
    let mut width = width_of(press, tilt_of(s0.altitude_rad), entry_at(0.0, 0.0));
    let mut out = Vec::with_capacity(samples.len() * 6);

    #[allow(clippy::too_many_arguments)]
    let push_stamp = |out: &mut Vec<TeardropStamp>,
                      r: [f32; 2],
                      tp: [f32; 2],
                      w: f32,
                      step_len: f32,
                      dist_acc: f32,
                      spd: f32,
                      dwell_cur_ms: f32,
                      entry: f32,
                      tilt: f32,
                      pigment_boost: f32,
                      axis: &mut [f32; 2],
                      load: &mut f32,
                      exhausted_at: &mut Option<f32>| {
        if *load <= 0.003 {
            // 墨尽响亮信号：记录首次耗尽弧长，不静默停笔。
            if exhausted_at.is_none() {
                *exhausted_at = Some(dist_acc);
            }
            return;
        }
        let speed_n = (spd / 600.0).min(1.5);
        let empty = ((0.5 - *load) / 0.5).clamp(0.0, 1.0);
        let base_dry = 0.78 * libm::powf(empty, 1.4);
        let hurry = speed_n * (0.10 + 0.30 * empty);
        let last = 0.35 * (1.0 - (*load / 0.04).min(1.0));
        let dryness = (base_dry + hurry + (grain - 0.5) * 0.45 + last).clamp(0.0, 1.35);

        let dx = r[0] - tp[0];
        let dy = r[1] - tp[1];
        let dl = (dx * dx + dy * dy).sqrt();
        if dl > 0.12 {
            *axis = [dx / dl, dy / dl];
        }
        let root_r = (w * 0.5).max(0.15);
        // 藏锋入笔：尖半径逼近根半径，足迹近圆钝头；行笔后恢复泪滴尖。
        let tip_ratio = 0.11 + 0.36 * blunt * (1.0 - entry);
        let tip_r = (w * tip_ratio).clamp(0.08, root_r * 0.92);
        let rough = (grain * (0.12 + 1.7 * dryness)).min(1.2);
        // 墨量决定沉积浓度：满墨浓黑，退墨渐淡入雾（下限不再压成死黑）。
        let load_frac = (*load / 0.55).min(1.0);
        let pigment_mass =
            eff.pigment_strength * pigment_boost * (0.22 + 0.78 * libm::powf(load_frac, 0.8));
        let mut water_mm = ((0.006 + 0.045 * (*load) * (*load) + 0.08 * (*load - 0.75).max(0.0))
            * (0.35 + 0.65 * entry))
            / (1.0 + 0.5 * speed_n);
        if dwell_water_modulation {
            let slow_t = (spd / 240.0).clamp(0.0, 1.0);
            let slow_s = slow_t * slow_t * (3.0 - 2.0 * slow_t);
            let vel_scale = 1.48 - 0.98 * slow_s;
            let dwell_boost = 1.0 + 0.60 * (dwell_cur_ms.max(0.0) / 140.0).sqrt().min(1.5);
            water_mm *= (vel_scale * dwell_boost).clamp(0.45, 2.35);
        }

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
            seed: eff.seed,
            side_bias: tilt,
        });

        let touching = (1.0 - 0.8 * dryness).max(0.2);
        *load = (*load - (step_len * w * (0.30 + 0.70 * *load) * touching) / reservoir).max(0.0);
    };

    // 起笔落锋
    push_stamp(
        &mut out,
        root,
        tip,
        width,
        0.0,
        0.0,
        0.0,
        0.0,
        entry_at(0.0, 0.0),
        tilt_of(s0.altitude_rad),
        1.0,
        &mut axis,
        &mut load,
        &mut exhausted_at,
    );

    for &s in samples.iter().skip(1) {
        let dt = s.dt_s;
        elapsed += dt;

        // 纸面拖滞（涩感）：粗糙纸面与软毫使笔根略滞后于手部轨迹
        let tau = 0.004 + 0.030 * friction * (0.5 + soft);
        let kr = 1.0 - (-dt / tau).exp();
        let new_root = [
            root[0] + (s.x_mm - root[0]) * kr,
            root[1] + (s.y_mm - root[1]) * kr,
        ];

        let entry = entry_at(elapsed, distance);
        let target_p = s.pressure;
        // 非对称阻尼：下按稍慢、提笔更快
        let lag = if target_p > press {
            0.028 + 0.05 * (1.0 - entry)
        } else {
            0.018
        };
        press += (target_p - press) * (1.0 - (-dt / lag).exp());
        let tilt = tilt_of(s.altitude_rad);
        let new_width = width_of(press, tilt, entry);
        // 牵引长度校准：侧锋总宽约中锋 2 倍（旧值卧笔达 4 倍成平直色带）。
        let leash = new_width * (0.55 + 0.55 * tilt) * (0.8 + 0.4 * soft);

        // 笔尖被笔根以牵引绳拖行
        let mut new_tip = tip;
        let bx = new_tip[0] - new_root[0];
        let by = new_tip[1] - new_root[1];
        let bl = (bx * bx + by * by).sqrt();
        if bl > leash && bl > 1e-6 {
            new_tip = [
                new_root[0] + (bx / bl) * leash,
                new_root[1] + (by / bl) * leash,
            ];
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
            if speed < 50.0 {
                dwell_ms = (dwell_ms + dt * 1000.0 * (1.0 - speed / 50.0)).min(450.0);
            } else {
                dwell_ms *= (-dt / 0.08).exp();
            }
            // 转折顿挫：累计转角超 ~40° 且离锚点够远时，在折角处顿笔成团
            // （宽度与沉积同步抬升，MAX 提交下仍读作顿笔墨团而非圆角）。
            match anchor_heading {
                None => {
                    anchor_heading = Some(heading);
                    anchor_dist = distance;
                }
                Some(ah) => {
                    let cosang = (ah[0] * heading[0] + ah[1] * heading[1]).clamp(-1.0, 1.0);
                    let turn = cosang.acos();
                    let inst_spd = seg_len / dt.max(1e-4);
                    // 仅在中低速常规折笔（~40°..110°）生成方折顿肩；锐角挑钩（>110°）或高速甩锋不堆圆球
                    if turn > 0.70
                        && turn < 1.92
                        && distance - anchor_dist > width * 0.5
                        && speed < 320.0
                        && inst_spd < 240.0
                    {
                        let dun = ((turn - 0.70) / 0.87).clamp(0.0, 1.0);
                        // 上限钳制在 max_w * 1.06，杜绝与高按压/伪压感二次叠加成圆球
                        let dun_w = (width * (1.14 + 0.14 * dun)).min(max_w * 1.06);
                        let dun_tip = [
                            root[0] - ah[0] * dun_w * 0.52,
                            root[1] - ah[1] * dun_w * 0.52,
                        ];
                        for _ in 0..2 {
                            push_stamp(
                                &mut out,
                                root,
                                dun_tip,
                                dun_w,
                                0.0,
                                distance,
                                speed * 0.35,
                                dwell_ms + 55.0 * dun,
                                1.0,
                                tilt * 0.4,
                                1.0 + 0.30 * dun,
                                &mut axis,
                                &mut load,
                                &mut exhausted_at,
                            );
                        }
                        anchor_heading = Some(heading);
                        anchor_dist = distance;
                    } else if turn < 0.12 {
                        anchor_heading = Some(heading);
                        anchor_dist = distance;
                    }
                }
            }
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
                push_stamp(
                    &mut out,
                    r,
                    tp,
                    w,
                    step_len,
                    distance,
                    speed,
                    dwell_ms,
                    entry,
                    tilt,
                    1.0,
                    &mut axis,
                    &mut load,
                    &mut exhausted_at,
                );
            }
            root = new_root;
            tip = new_tip;
            width = new_width;
        } else {
            tip = [
                new_tip[0] + (root[0] - new_root[0]),
                new_tip[1] + (root[1] - new_root[1]),
            ];
            width = new_width;
            speed *= 0.9;
            dwell_ms = (dwell_ms + dt * 1000.0).min(450.0);
            push_stamp(
                &mut out,
                root,
                tip,
                width,
                0.0,
                distance,
                speed,
                dwell_ms,
                entry,
                tilt,
                1.0,
                &mut axis,
                &mut load,
                &mut exhausted_at,
            );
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
    let end_w_ratio = (last_s.pressure / press.max(0.05)).clamp(0.0, 1.0);
    let carry =
        (momentum * 0.035 * (1.0 + 1.8 * flick) * 0.6 * (1.0 - end_w_ratio)).min(1.6 * width);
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
            let leash = wi * 0.55;
            if bl > leash && bl > 1e-6 {
                tp = [r[0] + (bx / bl) * leash, r[1] + (by / bl) * leash];
            }
            distance += step_len;
            push_stamp(
                &mut out,
                r,
                tp,
                wi,
                step_len,
                distance,
                momentum,
                0.0,
                1.0,
                0.0,
                1.0,
                &mut axis,
                &mut load,
                &mut exhausted_at,
            );
        }
    }

    report.stamp_count = out.len();
    report.final_load = load;
    report.ink_exhausted = exhausted_at.is_some();
    report.exhausted_at_arc_mm = exhausted_at;
    report.clamped_inputs = log.into_strings();
    (out, report)
}

/// 笔根牵引笔尖（Root–Tip Leash）足迹序列生成器。
pub fn generate_leash_teardrop_stamps(
    samples: &[LeashStrokeSample],
    cfg: LeashBrushConfig,
) -> Vec<TeardropStamp> {
    generate_leash_teardrop_stamps_reported(samples, cfg).0
}

impl SpectralInkWorld {
    /// 使用「笔根牵引泪滴足迹」模型将 Agent 曲线直接沉积到光谱水墨世界
    /// （单笔 `MAX` 增量提交 + 双层固着），返回墨量/钳位回执。
    pub fn apply_leash_teardrop_stroke_reported(
        &mut self,
        samples: &[LeashStrokeSample],
        cfg: LeashBrushConfig,
        pigment: TileSlotSpec,
        evolve_steps: usize,
        fluid_dt_s: f32,
        evaporation_enabled: bool,
    ) -> LeashStrokeReport {
        let (stamps, report) = generate_leash_teardrop_stamps_reported_ex(
            samples,
            cfg,
            self.physics_tuning.dwell_pinning_and_laid_anisotropy,
        );
        self.deposit_leash_teardrop_stamps(
            &stamps,
            report.effective_cfg.softness,
            pigment,
            evolve_steps,
            fluid_dt_s,
            evaporation_enabled,
        );
        report
    }

    /// 将已生成（或经双区调墨调制）的 `TeardropStamp` 序列直接沉积到光谱水墨世界。
    pub fn deposit_leash_teardrop_stamps(
        &mut self,
        stamps: &[TeardropStamp],
        softness: f32,
        pigment: TileSlotSpec,
        evolve_steps: usize,
        fluid_dt_s: f32,
        evaporation_enabled: bool,
    ) {
        let curved_slits = self.physics_tuning.curved_feibai_slits;
        if stamps.is_empty() {
            return;
        }
        let dx = self.canvas.dx_mm();
        let inv_dx = 1.0 / dx;
        // 软毫边缘晕开：softness 越高 SDF 过渡带越宽（花瓣/淡墨/苔点涨墨微晕）
        let edge_mm = dx * (0.7 + 1.5 * softness.clamp(0.0, 1.0));
        let fixed_share = self.fixed_deposition_share.clamp(0.0, 0.95);
        let mut max_layer = StrokeMaxLayer::new();
        let mut slot_cache: BTreeMap<TileCoord, usize> = BTreeMap::new();

        for st in stamps {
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
                    // 侧锋偏斜：尖侧（-axis 方向）毛糙干涩，根侧齐整湿润。
                    let tip_side = if st.side_bias > 0.01 {
                        let along_root = (px_mm - st.root_mm[0]) * st.axis[0]
                            + (py_mm - st.root_mm[1]) * st.axis[1];
                        (-along_root / st.root_radius_mm.max(0.25)).clamp(0.0, 1.5)
                    } else {
                        0.0
                    };
                    let rough = st.edge_roughness * (1.0 + 2.4 * st.side_bias * tip_side);
                    let d = teardrop_sdf(
                        [px_mm, py_mm],
                        st.tip_mm,
                        st.root_mm,
                        st.tip_radius_mm,
                        st.root_radius_mm,
                    ) + rough * (grain_h - 0.5) * dx * 2.5;
                    if d >= edge_mm {
                        continue;
                    }
                    let u = ((d + edge_mm) / (2.0 * edge_mm)).clamp(0.0, 1.0);
                    let cov = 1.0 - u * u * (3.0 - 2.0 * u);
                    if cov <= 1e-4 || cov <= max_layer.peek(coord, ti) + 1e-4 {
                        continue;
                    }
                    let dry_eff = st.dryness + 0.80 * st.side_bias * tip_side;
                    let feibai = continuous_feibai_mask_ex(
                        px_mm,
                        py_mm,
                        st.root_mm[0],
                        st.root_mm[1],
                        st.axis[0],
                        st.axis[1],
                        st.root_radius_mm,
                        st.arc_mm,
                        dry_eff,
                        grain_h,
                        st.seed,
                        curved_slits,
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
    }

    /// 使用「笔根牵引泪滴足迹」模型沉积单笔，返回足迹印章数。
    pub fn apply_leash_teardrop_stroke(
        &mut self,
        samples: &[LeashStrokeSample],
        cfg: LeashBrushConfig,
        pigment: TileSlotSpec,
        evolve_steps: usize,
        fluid_dt_s: f32,
        evaporation_enabled: bool,
    ) -> usize {
        self.apply_leash_teardrop_stroke_reported(
            samples,
            cfg,
            pigment,
            evolve_steps,
            fluid_dt_s,
            evaporation_enabled,
        )
        .stamp_count
    }
}
