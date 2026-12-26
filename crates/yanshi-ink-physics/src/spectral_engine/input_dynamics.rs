//! 非对称伪压感状态机（无压感鼠标/触控专用）与蓄墨/舔笔刮墨（`wipe_ink`）状态机。
//!
//! 设计原则：
//! - **硬件压感零干扰**：`PseudoPressureMode::HardwarePassthrough` 直接透传数位笔真实压感，不做速度改写；
//! - **确定性 & 跨平台一致**：全部使用 `libm` 与纯标量状态转移，native 与 `wasm32` 逐位一致；
//! - **默认 `Infinite` 隔离**：`InkLoadStateMachine` 默认无限墨模式，确保 MCP 自动绘制与回放测试 100% 可复现。

use serde::{Deserialize, Serialize};

use crate::spectral_engine::leash_stamp::{LeashStrokeReport, LeashStrokeSample};

#[inline(always)]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 伪压感输入模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PseudoPressureMode {
    /// 真实压感笔（Apple Pencil / Wacom 等）：严格透传硬件压感，绝不叠加伪压感。
    #[default]
    HardwarePassthrough,
    /// 无压感鼠标 / 触控板：启用速度—加减速—折笔—停顿—非对称提按伪压感。
    Mouse,
    /// 无压感普通手指触屏：略柔和的动态范围与滞留曲线。
    Touch,
}

/// 非对称伪压感状态机（单笔生命周期内按指针采样点逐步推进，零堆分配）。
#[derive(Clone, Copy, Debug)]
pub struct PseudoPressureStateMachine {
    pub mode: PseudoPressureMode,
    last_x: f32,
    last_y: f32,
    last_t_s: f32,
    start_t_s: f32,
    smooth_p: f32,
    pressure: f32,
    smooth_speed: f32,
    prev_speed: f32,
    prev_ux: f32,
    prev_uy: f32,
    has_dir: bool,
    turn_boost: f32,
    stroke_len: f32,
    initialized: bool,
}

impl PseudoPressureStateMachine {
    /// 以落笔首点初始化伪压感状态机。
    pub fn new(x_px: f32, y_px: f32, t_s: f32, mode: PseudoPressureMode) -> Self {
        let init_p = match mode {
            PseudoPressureMode::Mouse => 0.34,
            PseudoPressureMode::Touch => 0.26,
            PseudoPressureMode::HardwarePassthrough => 0.50,
        };
        Self {
            mode,
            last_x: x_px,
            last_y: y_px,
            last_t_s: t_s,
            start_t_s: t_s,
            smooth_p: init_p,
            pressure: init_p,
            smooth_speed: 0.0,
            prev_speed: 0.0,
            prev_ux: 0.0,
            prev_uy: 0.0,
            has_dir: false,
            turn_boost: 0.0,
            stroke_len: 0.0,
            initialized: true,
        }
    }

    /// 推进一步采样并返回当前压感 `0..=1`。
    /// - 当 `mode == HardwarePassthrough` 且 `hardware_pressure` 有效时，直接原样返回硬件压感；
    /// - 当为 `Mouse` / `Touch` 时，按速度、加减速、折笔夹角（`dot < 0.82`）、停顿时间（`> 45 ms`）、
    ///   起笔缓入（`< 110 ms` / `< 12 px`）以及非对称提按时间常数（提笔 `28 ms` / 下按 `72 ms`）输出平滑压感。
    #[inline]
    pub fn step(
        &mut self,
        x_px: f32,
        y_px: f32,
        t_s: f32,
        view_scale: f32,
        hardware_pressure: Option<f32>,
    ) -> f32 {
        if self.mode == PseudoPressureMode::HardwarePassthrough {
            if let Some(p) = hardware_pressure {
                let clamped = if p.is_finite() {
                    p.clamp(0.0, 1.0)
                } else {
                    0.5
                };
                self.pressure = clamped;
                self.smooth_p = clamped;
                self.last_x = x_px;
                self.last_y = y_px;
                self.last_t_s = t_s;
                return clamped;
            }
        }

        if !self.initialized {
            *self = Self::new(x_px, y_px, t_s, self.mode);
            return self.pressure;
        }

        let is_mouse = self.mode != PseudoPressureMode::Touch;
        let raw_dt = (t_s - self.last_t_s).max(0.0);
        // 极小 dt（< 5ms）不推进状态，避免瞬时速度尖峰抖动
        if raw_dt < 0.005 {
            return self.pressure;
        }

        let dx = x_px - self.last_x;
        let dy = y_px - self.last_y;
        let dist = (dx * dx + dy * dy).sqrt();
        let scale = view_scale.max(0.05);
        let scaled_dist = dist * scale;
        self.stroke_len += scaled_dist;

        let inst_speed = scaled_dist / raw_dt.max(0.008);
        // 加速（出锋/撇捺）响应更快，减速（顿笔/收势）平滑抑制
        let speed_tau = if inst_speed > self.smooth_speed {
            0.048
        } else {
            0.082
        };
        let speed_alpha = 1.0 - libm::expf(-raw_dt / speed_tau);
        self.prev_speed = self.smooth_speed;
        self.smooth_speed = lerp(self.smooth_speed, inst_speed, speed_alpha);

        // 折笔转角检测：低中速折笔（横折等）触发顿笔增压；高速挑钩/出锋自动门控抑制防钩底墨团
        let fast_flick = inst_speed > 480.0 && inst_speed > self.smooth_speed * 1.15;
        let turn_decay_tau = if fast_flick { 0.022 } else { 0.12 };
        self.turn_boost *= libm::expf(-raw_dt / turn_decay_tau);
        if scaled_dist >= 2.2 && dist > 1e-6 {
            let ux = dx / dist;
            let uy = dy / dist;
            if self.has_dir {
                let dot = (ux * self.prev_ux + uy * self.prev_uy).clamp(-1.0, 1.0);
                if dot < 0.82 {
                    let turn_mag = ((0.82 - dot) / 1.02).clamp(0.0, 1.0);
                    // 速度门控：<=260 px/s 全额保留折笔顿感，>=560 px/s（挑钩出锋）平滑衰减至 0
                    let turn_speed_gate = ((560.0 - inst_speed) / (560.0 - 260.0)).clamp(0.0, 1.0);
                    let boost = libm::powf(turn_mag, 1.5) * 0.10 * turn_speed_gate;
                    if boost > self.turn_boost {
                        self.turn_boost = boost;
                    }
                }
            }
            self.prev_ux = ux;
            self.prev_uy = uy;
            self.has_dir = true;
        }

        // 速度-压感主曲线（高速出锋时纳入瞬时速度下界，缩短滞后）
        let speed_floor = if is_mouse { 75.0 } else { 95.0 };
        let speed_ceil = if is_mouse { 1200.0 } else { 1250.0 };
        let p_high = if is_mouse { 0.78 } else { 0.74 };
        let p_low = if is_mouse { 0.16 } else { 0.18 };
        let eff_speed = if fast_flick {
            lerp(self.smooth_speed, inst_speed, 0.88)
        } else if inst_speed > self.smooth_speed {
            lerp(self.smooth_speed, inst_speed, 0.50)
        } else {
            self.smooth_speed
        };
        let s_lin = ((eff_speed - speed_floor) / (speed_ceil - speed_floor)).clamp(0.0, 1.0);
        let s_curve = s_lin * s_lin * (3.0 - 2.0 * s_lin);
        let s_pow = libm::powf(s_curve, if is_mouse { 0.86 } else { 0.94 });
        let mut target_p = lerp(p_high, p_low, s_pow);

        // 加减速偏置（减速=下按，加速=提笔）
        let accel = (self.smooth_speed - self.prev_speed) / raw_dt.max(0.012);
        let accel_bias = (-accel / 9500.0).clamp(-0.12, 0.08);
        target_p = (target_p + accel_bias + self.turn_boost).clamp(p_low, p_high);

        // 停顿顿笔增益：结合瞬时速度即时解除，避免顿笔转挑钩瞬间继续向上推高压感
        let held_s = (t_s - self.start_t_s).max(0.0);
        let eff_dwell_speed = self.smooth_speed.max(inst_speed * 0.85);
        let dw_t = ((220.0 - eff_dwell_speed) / (220.0 - 65.0)).clamp(0.0, 1.0);
        let dwell_gate = dw_t * dw_t * (3.0 - 2.0 * dw_t);
        if dwell_gate > 0.0 && held_s > 0.045 {
            let dwell_boost = ((held_s - 0.045) / 0.28).clamp(0.0, 1.0);
            let dwell_target = lerp(0.50, p_high * 0.82, dwell_boost);
            target_p = lerp(target_p, target_p.max(dwell_target), dwell_gate);
        }

        // 起笔缓入（防落笔结团）
        let entry_p = if is_mouse { 0.34 } else { 0.28 };
        if held_s < 0.11 || self.stroke_len < 12.0 {
            let time_ease = (held_s / 0.11).clamp(0.0, 1.0);
            let len_ease = (self.stroke_len / 12.0).clamp(0.0, 1.0);
            let entry_ease = (time_ease * time_ease).max(len_ease * 0.85);
            let e_smooth = entry_ease * entry_ease * (3.0 - 2.0 * entry_ease);
            target_p = lerp(entry_p, target_p, e_smooth);
        }

        // 双级非对称平滑 + 高速挑钩提笔加速泄压（常态提笔 28ms/3.2s^-1，高速出锋可放宽至 14ms/7.5s^-1）
        let is_releasing = target_p < self.smooth_p;
        let flick_release_t = if is_releasing {
            ((inst_speed - 480.0) / 520.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p_tau = if is_releasing {
            let base_tau = if is_mouse { 0.028 } else { 0.042 };
            lerp(base_tau, 0.013, flick_release_t)
        } else if is_mouse {
            0.072
        } else {
            0.076
        };
        let alpha = 1.0 - libm::expf(-raw_dt / p_tau);
        self.smooth_p = lerp(self.smooth_p, target_p, alpha);

        let out_tau = if is_releasing {
            lerp(0.020, 0.010, flick_release_t)
        } else {
            0.030
        };
        let alpha2 = 1.0 - libm::expf(-raw_dt / out_tau);
        let mut out = lerp(self.pressure, self.smooth_p, alpha2);
        let dt_safe = raw_dt.max(0.008);
        let max_up = 2.0 * dt_safe;
        let max_down = lerp(3.2, 7.8, flick_release_t) * dt_safe;
        out = self.pressure + (out - self.pressure).clamp(-max_down, max_up);
        self.pressure = out.clamp(p_low, p_high);

        self.last_x = x_px;
        self.last_y = y_px;
        self.last_t_s = t_s;
        self.pressure
    }

    #[inline]
    pub fn current_pressure(&self) -> f32 {
        self.pressure
    }
}

/// 将无压感 `LeashStrokeSample` 轨迹批量通过非对称伪压感状态机重算压感；
/// 若 `mode == HardwarePassthrough`，原样返回不改动任何采样点。
pub fn synthesize_pseudo_pressure_for_leash(
    samples: &[LeashStrokeSample],
    px_per_mm: f32,
    mode: PseudoPressureMode,
) -> Vec<LeashStrokeSample> {
    if samples.is_empty() || mode == PseudoPressureMode::HardwarePassthrough {
        return samples.to_vec();
    }
    let scale = px_per_mm.max(0.5);
    let mut t_s = 0.0f32;
    let s0 = samples[0];
    let mut sm = PseudoPressureStateMachine::new(s0.x_mm * scale, s0.y_mm * scale, 0.0, mode);
    let mut out = Vec::with_capacity(samples.len());
    let mut first = s0;
    first.pressure = sm.current_pressure();
    out.push(first);

    for &s in samples.iter().skip(1) {
        t_s += s.dt_s.max(0.005);
        let p = sm.step(s.x_mm * scale, s.y_mm * scale, t_s, 1.0, None);
        let mut ns = s;
        ns.pressure = p;
        out.push(ns);
    }
    out
}

/// 墨量离散状态（单一事实来源，与前端 HUD / 刮墨按钮同步）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InkLoadPhase {
    /// 无限墨模式（默认，供常规绘画与 MCP 确定性回放）。
    Infinite,
    /// 饱墨湿润（`load >= 0.35`）。
    Wet,
    /// 半干出飞白（`0.20 < load < 0.35`）。
    Dry,
    /// 枯墨微余（`0.03 < load <= 0.20`）。
    Low,
    /// 墨尽需蘸墨（`load <= 0.03`）。
    Empty,
}

/// 墨量状态阈值常量。
pub const INK_STOP_DRAW_THRESHOLD: f32 = 0.018;
pub const INK_EMPTY_THRESHOLD: f32 = 0.03;
pub const INK_LOW_THRESHOLD: f32 = 0.20;
pub const INK_DRY_START_THRESHOLD: f32 = 0.35;
pub const INK_WIPE_DEFAULT_FLOOR: f32 = 0.12;

/// 墨量状态机状态转移事件。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InkLoadEvent {
    /// 蘸墨回满（默认回满至 `1.0`）。
    Refill { target: f32 },
    /// 舔笔刮墨：湿墨态每次刮掉 22%，半干/枯墨态每次刮掉 10%，保底 `min_floor`（默认 `0.12`）不归零。
    Wipe { min_floor: f32 },
    /// 行笔正常消耗。
    Drain { amount: f32 },
    /// 停顿洇墨消耗（保留最小下限）。
    Dwell { amount: f32, min_floor: f32 },
}

/// 墨量状态转移结果回执。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkLoadTransition {
    pub belly_ink: f32,
    pub phase: InkLoadPhase,
    pub changed: bool,
}

/// 跨笔画蓄墨与舔笔刮墨状态机（默认 `infinite = true` 保证向后兼容）。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct InkLoadStateMachine {
    pub belly_ink: f32,
    pub infinite: bool,
}

impl Default for InkLoadStateMachine {
    fn default() -> Self {
        Self::infinite()
    }
}

impl InkLoadStateMachine {
    /// 构造默认无限墨状态机（MCP / 回归测试零影响）。
    pub const fn infinite() -> Self {
        Self {
            belly_ink: 1.0,
            infinite: true,
        }
    }

    /// 构造真实有限蓄墨状态机（蘸墨起步）。
    pub const fn finite(initial_load: f32) -> Self {
        let clamped = if initial_load < 0.0 {
            0.0
        } else if initial_load > 1.0 {
            1.0
        } else {
            initial_load
        };
        Self {
            belly_ink: clamped,
            infinite: false,
        }
    }

    #[inline]
    pub fn phase(&self) -> InkLoadPhase {
        if self.infinite {
            return InkLoadPhase::Infinite;
        }
        let ink = self.belly_ink.clamp(0.0, 1.0);
        if ink <= INK_EMPTY_THRESHOLD {
            InkLoadPhase::Empty
        } else if ink <= INK_LOW_THRESHOLD {
            InkLoadPhase::Low
        } else if ink < INK_DRY_START_THRESHOLD {
            InkLoadPhase::Dry
        } else {
            InkLoadPhase::Wet
        }
    }

    #[inline]
    pub fn can_draw(&self) -> bool {
        self.infinite || self.belly_ink > INK_STOP_DRAW_THRESHOLD
    }

    /// 执行一次确定性状态转移。
    pub fn apply(&mut self, event: InkLoadEvent) -> InkLoadTransition {
        let prev = self.belly_ink.clamp(0.0, 1.0);
        if let InkLoadEvent::Refill { target } = event {
            let next = if target.is_finite() {
                target.clamp(0.0, 1.0)
            } else {
                1.0
            };
            self.belly_ink = next;
            return InkLoadTransition {
                belly_ink: next,
                phase: self.phase(),
                changed: (next - prev).abs() > 1e-6,
            };
        }

        if self.infinite {
            self.belly_ink = 1.0;
            return InkLoadTransition {
                belly_ink: 1.0,
                phase: InkLoadPhase::Infinite,
                changed: (1.0 - prev).abs() > 1e-6,
            };
        }

        let next = match event {
            InkLoadEvent::Wipe { min_floor } => {
                let floor = if min_floor.is_finite() {
                    min_floor.clamp(0.02, 0.50)
                } else {
                    INK_WIPE_DEFAULT_FLOOR
                };
                if prev <= floor + 0.005 {
                    prev
                } else {
                    let drop = if prev > INK_DRY_START_THRESHOLD {
                        0.22
                    } else {
                        0.10
                    };
                    (prev - drop).max(floor)
                }
            }
            InkLoadEvent::Drain { amount } => {
                let amt = if amount.is_finite() && amount > 0.0 {
                    amount
                } else {
                    0.0
                };
                (prev - amt).clamp(0.0, 1.0)
            }
            InkLoadEvent::Dwell { amount, min_floor } => {
                let amt = if amount.is_finite() && amount > 0.0 {
                    amount
                } else {
                    0.0
                };
                let floor = if min_floor.is_finite() {
                    min_floor.clamp(0.0, 1.0)
                } else {
                    0.02
                };
                (prev - amt).clamp(0.0, 1.0).max(floor)
            }
            InkLoadEvent::Refill { .. } => unreachable!(),
        };

        self.belly_ink = next;
        InkLoadTransition {
            belly_ink: next,
            phase: self.phase(),
            changed: (next - prev).abs() > 1e-6,
        }
    }

    /// 快捷蘸墨回满至 `1.0`。
    #[inline]
    pub fn dip_ink(&mut self) -> InkLoadTransition {
        self.apply(InkLoadEvent::Refill { target: 1.0 })
    }

    /// 快捷舔笔刮墨（默认保底 `0.12`，方便一键切入枯笔飞白）。
    #[inline]
    pub fn wipe_ink(&mut self) -> InkLoadTransition {
        self.apply(InkLoadEvent::Wipe {
            min_floor: INK_WIPE_DEFAULT_FLOOR,
        })
    }

    /// 根据 `leash_stamp` 真实消耗回执更新跨笔画余墨。
    #[inline]
    pub fn sync_after_leash_stroke(&mut self, report: &LeashStrokeReport) -> InkLoadTransition {
        if self.infinite {
            return InkLoadTransition {
                belly_ink: 1.0,
                phase: InkLoadPhase::Infinite,
                changed: false,
            };
        }
        let consumed = (report.initial_load - report.final_load).max(0.0);
        self.apply(InkLoadEvent::Drain { amount: consumed })
    }
}
