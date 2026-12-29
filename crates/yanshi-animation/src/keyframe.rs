//! 关键帧轨道、缓动曲线与 2D 仿射变换。

use serde::{Deserialize, Serialize};

/// 关键帧插值缓动函数。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Easing {
    /// 阶跃保持（适合赛璐璐切帧、表情切换、瞬移）。
    Step,
    /// 线性插值。
    #[default]
    Linear,
    /// 二次缓入。
    EaseInQuad,
    /// 二次缓出。
    EaseOutQuad,
    /// 二次缓入缓出。
    EaseInOutQuad,
    /// 三次缓入。
    EaseInCubic,
    /// 三次缓出。
    EaseOutCubic,
    /// 三次缓入缓出。
    EaseInOutCubic,
    /// 正弦缓入。
    EaseInSine,
    /// 正弦缓出。
    EaseOutSine,
    /// 正弦缓入缓出。
    EaseInOutSine,
    /// 四次缓入。
    EaseInQuart,
    /// 四次缓出。
    EaseOutQuart,
    /// 四次缓入缓出。
    EaseInOutQuart,
    /// 五次缓入。
    EaseInQuint,
    /// 五次缓出。
    EaseOutQuint,
    /// 五次缓入缓出。
    EaseInOutQuint,
    /// 圆形缓入。
    EaseInCirc,
    /// 圆形缓出。
    EaseOutCirc,
    /// 圆形缓入缓出。
    EaseInOutCirc,
    /// 指数缓入。
    EaseInExpo,
    /// 指数缓出。
    EaseOutExpo,
    /// 指数缓入缓出。
    EaseInOutExpo,
    /// 回拉缓入（Anticipation）。
    EaseInBack,
    /// 过冲缓出（Overshoot）。
    EaseOutBack,
    /// 双向过冲缓入缓出。
    EaseInOutBack,
    /// 弹性振荡缓出。
    EaseOutElastic,
    /// 标准 CSS/AE 三次贝塞尔缓动曲线 `(x1, y1, x2, y2)`，`x1, x2 ∈ [0, 1]`。
    CubicBezier { x1: f32, y1: f32, x2: f32, y2: f32 },
    /// 阻尼弹簧过冲曲线（适合卡通弹性动画）。
    Spring { stiffness: f32, damping: f32 },
    /// 感知型弹簧（借鉴 SwiftUI / Motion AI Kit：以 `bounce ∈ [0, 0.85]` 直观控制回弹，0=苹果级临界阻尼）。
    PerceptualSpring { bounce: f32 },
    /// 重力弹跳落地曲线（模拟物体落地的衰减反弹）。
    Bounce,
    /// 对称弹跳缓入缓出曲线。
    EaseInOutBounce,
    /// 阶梯分段缓动（类似 CSS `steps(count, start|end)`，适合机械跳字/定格动画）。
    Steps {
        count: u32,
        #[serde(default)]
        jump_start: bool,
    },
}

impl Easing {
    /// 计算归一化时间 `t ∈ [0, 1]` 对应的缓动进度（弹簧/贝塞尔允许轻微过冲）。
    #[must_use]
    pub fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        match self {
            Self::Step => 0.0,
            Self::Linear => t,
            Self::EaseInQuad => t * t,
            Self::EaseOutQuad => 1.0 - (1.0 - t) * (1.0 - t),
            Self::EaseInOutQuad => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - 2.0 * (1.0 - t) * (1.0 - t)
                }
            }
            Self::EaseInCubic => t * t * t,
            Self::EaseOutCubic => {
                let u = 1.0 - t;
                1.0 - u * u * u
            }
            Self::EaseInOutCubic => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    let u = -2.0 * t + 2.0;
                    1.0 - (u * u * u) * 0.5
                }
            }
            Self::EaseInSine => 1.0 - libm::cosf(t * std::f32::consts::FRAC_PI_2),
            Self::EaseOutSine => libm::sinf(t * std::f32::consts::FRAC_PI_2),
            Self::EaseInOutSine => 0.5 * (1.0 - libm::cosf(std::f32::consts::PI * t)),
            Self::EaseInQuart => t * t * t * t,
            Self::EaseOutQuart => {
                let u = 1.0 - t;
                1.0 - u * u * u * u
            }
            Self::EaseInOutQuart => {
                if t < 0.5 {
                    8.0 * t * t * t * t
                } else {
                    let u = -2.0 * t + 2.0;
                    1.0 - (u * u * u * u) * 0.5
                }
            }
            Self::EaseInQuint => t * t * t * t * t,
            Self::EaseOutQuint => {
                let u = 1.0 - t;
                1.0 - u * u * u * u * u
            }
            Self::EaseInOutQuint => {
                if t < 0.5 {
                    16.0 * t * t * t * t * t
                } else {
                    let u = -2.0 * t + 2.0;
                    1.0 - (u * u * u * u * u) * 0.5
                }
            }
            Self::EaseInCirc => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
            Self::EaseOutCirc => (1.0 - (t - 1.0) * (t - 1.0)).max(0.0).sqrt(),
            Self::EaseInOutCirc => {
                if t < 0.5 {
                    (1.0 - (1.0 - (2.0 * t) * (2.0 * t)).max(0.0).sqrt()) * 0.5
                } else {
                    let u = -2.0 * t + 2.0;
                    ((1.0 - u * u).max(0.0).sqrt() + 1.0) * 0.5
                }
            }
            Self::EaseInExpo => libm::powf(2.0, 10.0 * (t - 1.0)),
            Self::EaseOutExpo => 1.0 - libm::powf(2.0, -10.0 * t),
            Self::EaseInOutExpo => {
                if t < 0.5 {
                    0.5 * libm::powf(2.0, 20.0 * t - 10.0)
                } else {
                    1.0 - 0.5 * libm::powf(2.0, -20.0 * t + 10.0)
                }
            }
            Self::EaseInBack => {
                const C1: f32 = 1.70158;
                const C3: f32 = C1 + 1.0;
                C3 * t * t * t - C1 * t * t
            }
            Self::EaseOutBack => {
                const C1: f32 = 1.70158;
                const C3: f32 = C1 + 1.0;
                let u = t - 1.0;
                1.0 + C3 * u * u * u + C1 * u * u
            }
            Self::EaseInOutBack => {
                const C1: f32 = 1.70158;
                const C2: f32 = C1 * 1.525;
                if t < 0.5 {
                    let u = 2.0 * t;
                    (u * u * ((C2 + 1.0) * u - C2)) * 0.5
                } else {
                    let u = 2.0 * t - 2.0;
                    (u * u * ((C2 + 1.0) * u + C2) + 2.0) * 0.5
                }
            }
            Self::EaseOutElastic => {
                const C4: f32 = (2.0 * std::f32::consts::PI) / 3.0;
                libm::powf(2.0, -10.0 * t) * libm::sinf((t * 10.0 - 0.75) * C4) + 1.0
            }
            Self::CubicBezier { x1, y1, x2, y2 } => eval_cubic_bezier(t, x1, y1, x2, y2),
            Self::Spring { stiffness, damping } => {
                let k = stiffness.clamp(1.0, 400.0);
                let c = damping.clamp(0.5, 40.0);
                let omega = k.sqrt();
                let zeta = c / (2.0 * omega);
                if zeta < 1.0 {
                    let wd = omega * (1.0 - zeta * zeta).sqrt();
                    let decay = libm::expf(-zeta * omega * t);
                    1.0 - decay * (libm::cosf(wd * t) + (zeta * omega / wd) * libm::sinf(wd * t))
                } else {
                    let decay = libm::expf(-omega * t);
                    1.0 - decay * (1.0 + omega * t)
                }
            }
            Self::PerceptualSpring { bounce } => eval_perceptual_spring(t, bounce),
            Self::Bounce => eval_gravity_bounce(t),
            Self::EaseInOutBounce => {
                if t < 0.5 {
                    (1.0 - eval_gravity_bounce(1.0 - 2.0 * t)) * 0.5
                } else {
                    (1.0 + eval_gravity_bounce(2.0 * t - 1.0)) * 0.5
                }
            }
            Self::Steps { count, jump_start } => {
                let n = count.max(1) as f32;
                if jump_start {
                    ((t * n).ceil() / n).clamp(0.0, 1.0)
                } else {
                    ((t * n).floor() / n).clamp(0.0, 1.0)
                }
            }
        }
    }
}

fn eval_perceptual_spring(t: f32, bounce: f32) -> f32 {
    let b = bounce.clamp(0.0, 0.85);
    // 将感知时长归一化到 t∈[0,1]：临界阻尼 ω0≈7.5 保证 t=1 时残差 <0.5%
    let omega = 7.5 + b * 4.5;
    let zeta = (1.0 - b).clamp(0.15, 1.0);
    let raw = |u: f32| -> f32 {
        if zeta < 0.999 {
            let wd = omega * (1.0 - zeta * zeta).sqrt();
            let decay = libm::expf(-zeta * omega * u);
            1.0 - decay * (libm::cosf(wd * u) + (zeta * omega / wd) * libm::sinf(wd * u))
        } else {
            let decay = libm::expf(-omega * u);
            1.0 - decay * (1.0 + omega * u)
        }
    };
    let end_val = raw(1.0);
    if end_val.abs() > 1e-4 {
        raw(t) / end_val
    } else {
        t
    }
}

fn eval_gravity_bounce(t: f32) -> f32 {
    let n1 = 7.5625_f32;
    let d1 = 2.75_f32;
    if t < 1.0 / d1 {
        n1 * t * t
    } else if t < 2.0 / d1 {
        let u = t - 1.5 / d1;
        n1 * u * u + 0.75
    } else if t < 2.5 / d1 {
        let u = t - 2.25 / d1;
        n1 * u * u + 0.9375
    } else {
        let u = t - 2.625 / d1;
        n1 * u * u + 0.984375
    }
}

fn eval_cubic_bezier(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let x1 = x1.clamp(0.0, 1.0);
    let x2 = x2.clamp(0.0, 1.0);
    // 牛顿迭代求 B_x(u) = x 的参数 u
    let mut u = x;
    for _ in 0..8 {
        let inv = 1.0 - u;
        let bx = 3.0 * inv * inv * u * x1 + 3.0 * inv * u * u * x2 + u * u * u;
        let dx = 3.0 * inv * inv * x1 + 6.0 * inv * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2);
        let err = bx - x;
        if err.abs() < 1e-5 {
            break;
        }
        if dx.abs() < 1e-6 {
            break;
        }
        u = (u - err / dx).clamp(0.0, 1.0);
    }
    let inv = 1.0 - u;
    3.0 * inv * inv * u * y1 + 3.0 * inv * u * u * y2 + u * u * u
}

/// 可线性插值的属性接口。
pub trait Interpolate: Clone {
    fn lerp(&self, other: &Self, t: f32) -> Self;
}

impl Interpolate for f32 {
    fn lerp(&self, other: &Self, t: f32) -> Self {
        *self + (*other - *self) * t
    }
}

impl Interpolate for [f32; 2] {
    fn lerp(&self, other: &Self, t: f32) -> Self {
        [
            self[0] + (other[0] - self[0]) * t,
            self[1] + (other[1] - self[1]) * t,
        ]
    }
}

impl Interpolate for [f32; 4] {
    fn lerp(&self, other: &Self, t: f32) -> Self {
        [
            self[0] + (other[0] - self[0]) * t,
            self[1] + (other[1] - self[1]) * t,
            self[2] + (other[2] - self[2]) * t,
            self[3] + (other[3] - self[3]) * t,
        ]
    }
}

/// 单个关键帧。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Keyframe<T> {
    /// 帧号（允许小数用于子帧运动模糊采样）。
    pub frame: f32,
    pub value: T,
    /// 从当前关键帧过渡到下一关键帧所用的缓动曲线。
    #[serde(default)]
    pub easing: Easing,
}

impl<T> Keyframe<T> {
    /// 快捷构造关键帧，减少样板结构体书写。
    pub fn new(frame: f32, value: T, easing: Easing) -> Self {
        Self { frame, value, easing }
    }
}

/// 关键帧区间外的时间外推模式（首尾帧之外如何继续采样）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtrapolationMode {
    /// 保持首尾关键帧定格（默认）。
    #[default]
    Clamp,
    /// 在 `[first, last]` 区间内无限循环重复。
    Loop,
    /// 在 `[first, last]` 区间内往返乒乓循环（平滑回弹）。
    PingPong,
}

/// 关键帧轨道（支持常量默认值、多关键帧插值、循环/乒乓外推与时间重映射）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimTrack<T> {
    pub default_value: T,
    #[serde(default)]
    pub keyframes: Vec<Keyframe<T>>,
    #[serde(default)]
    pub extrapolation: ExtrapolationMode,
}

impl<T: Interpolate> AnimTrack<T> {
    /// 构造常量轨道（无关键帧）。
    #[must_use]
    pub fn constant(value: T) -> Self {
        Self {
            default_value: value,
            keyframes: Vec::new(),
            extrapolation: ExtrapolationMode::Clamp,
        }
    }

    /// 构造带关键帧列表的轨道（自动按帧号排序）。
    #[must_use]
    pub fn from_keyframes(default_value: T, mut keyframes: Vec<Keyframe<T>>) -> Self {
        keyframes.sort_by(|a, b| a.frame.total_cmp(&b.frame));
        Self {
            default_value,
            keyframes,
            extrapolation: ExtrapolationMode::Clamp,
        }
    }

    /// 对轨道内全部关键帧执行时间重映射（变速倍率 `scale`、帧偏移 `offset` 与可选倒放 `reverse`）。
    pub fn time_remap(&mut self, scale: f32, offset: f32, reverse: bool) {
        if self.keyframes.is_empty() {
            return;
        }
        let s = scale.clamp(0.05, 20.0);
        let first = self.keyframes.first().map(|k| k.frame).unwrap_or(0.0);
        let last = self.keyframes.last().map(|k| k.frame).unwrap_or(first);
        if reverse && self.keyframes.len() >= 2 {
            for kf in &mut self.keyframes {
                kf.frame = first + (last - kf.frame);
            }
        }
        for kf in &mut self.keyframes {
            kf.frame = (first + (kf.frame - first) * s + offset).max(0.0);
        }
        self.keyframes.sort_by(|a, b| a.frame.total_cmp(&b.frame));
    }

    /// 插入或更新关键帧并保持有序。
    pub fn set_keyframe(&mut self, frame: f32, value: T, easing: Easing) {
        if let Some(existing) = self
            .keyframes
            .iter_mut()
            .find(|k| (k.frame - frame).abs() < 1e-4)
        {
            existing.value = value;
            existing.easing = easing;
        } else {
            self.keyframes.push(Keyframe {
                frame,
                value,
                easing,
            });
            self.keyframes.sort_by(|a, b| a.frame.total_cmp(&b.frame));
        }
    }

    /// 在指定帧 `frame` 采样插值结果（自动支持 Clamp / Loop / PingPong 外推）。
    #[must_use]
    pub fn sample(&self, frame: f32) -> T {
        if self.keyframes.is_empty() {
            return self.default_value.clone();
        }
        if self.keyframes.len() == 1 {
            return self.keyframes[0].value.clone();
        }
        let first_f = self.keyframes[0].frame;
        let last = &self.keyframes[self.keyframes.len() - 1];
        let total_span = last.frame - first_f;
        let eff_frame = if total_span <= 1e-6 {
            first_f
        } else {
            match self.extrapolation {
                ExtrapolationMode::Clamp => {
                    if frame <= first_f {
                        return self.keyframes[0].value.clone();
                    }
                    if frame >= last.frame {
                        return last.value.clone();
                    }
                    frame
                }
                ExtrapolationMode::Loop => {
                    first_f + (frame - first_f).rem_euclid(total_span)
                }
                ExtrapolationMode::PingPong => {
                    let period = total_span * 2.0;
                    let phase = (frame - first_f).rem_euclid(period);
                    if phase <= total_span {
                        first_f + phase
                    } else {
                        last.frame - (phase - total_span)
                    }
                }
            }
        };
        let idx = self
            .keyframes
            .partition_point(|k| k.frame <= eff_frame)
            .saturating_sub(1);
        if idx + 1 >= self.keyframes.len() {
            return last.value.clone();
        }
        let a = &self.keyframes[idx];
        let b = &self.keyframes[idx + 1];
        let span = (b.frame - a.frame).max(1e-6);
        let raw_t = ((eff_frame - a.frame) / span).clamp(0.0, 1.0);
        let eased = a.easing.eval(raw_t);
        a.value.lerp(&b.value, eased)
    }

    /// 复制 `[src_start, src_end]` 区间内的所有关键帧并粘贴到 `dst_start`（实现关键帧一键复用）。
    pub fn copy_range_to(&mut self, src_start: f32, src_end: f32, dst_start: f32) {
        let (lo, hi) = if src_start <= src_end {
            (src_start, src_end)
        } else {
            (src_end, src_start)
        };
        let copied: Vec<Keyframe<T>> = self
            .keyframes
            .iter()
            .filter(|k| k.frame >= lo - 1e-4 && k.frame <= hi + 1e-4)
            .map(|k| Keyframe {
                frame: dst_start + (k.frame - lo),
                value: k.value.clone(),
                easing: k.easing,
            })
            .collect();
        for k in copied {
            self.set_keyframe(k.frame, k.value, k.easing);
        }
    }

    /// 将 `[src_start, src_end]` 区间内的关键帧时间倒序镜像复制到 `dst_start`（适合对称回弹与动作还原）。
    pub fn mirror_range(&mut self, src_start: f32, src_end: f32, dst_start: f32) {
        let (lo, hi) = if src_start <= src_end {
            (src_start, src_end)
        } else {
            (src_end, src_start)
        };
        let span = hi - lo;
        let mirrored: Vec<Keyframe<T>> = self
            .keyframes
            .iter()
            .filter(|k| k.frame >= lo - 1e-4 && k.frame <= hi + 1e-4)
            .map(|k| Keyframe {
                frame: dst_start + (span - (k.frame - lo)),
                value: k.value.clone(),
                easing: k.easing,
            })
            .collect();
        for k in mirrored {
            self.set_keyframe(k.frame, k.value, k.easing);
        }
    }

    /// 将 `[src_start, src_end]` 区间内的动作循环复用 `repeats` 次（`ping_pong = true` 时自动往返镜像）。
    pub fn repeat_cycle(&mut self, src_start: f32, src_end: f32, repeats: usize, ping_pong: bool) {
        let (lo, hi) = if src_start <= src_end {
            (src_start, src_end)
        } else {
            (src_end, src_start)
        };
        let span = hi - lo;
        if span <= 1e-4 || repeats == 0 {
            return;
        }
        let base: Vec<Keyframe<T>> = self
            .keyframes
            .iter()
            .filter(|k| k.frame >= lo - 1e-4 && k.frame <= hi + 1e-4)
            .cloned()
            .collect();
        if base.is_empty() {
            return;
        }
        for r in 1..=repeats {
            let dst = lo + span * r as f32;
            let reverse = ping_pong && (r % 2 == 1);
            for k in &base {
                let rel = if reverse {
                    span - (k.frame - lo)
                } else {
                    k.frame - lo
                };
                self.set_keyframe(dst + rel, k.value.clone(), k.easing);
            }
        }
    }

    /// 将 `[src_start, src_end]` 区间内的关键帧等比变速缩放为 `new_duration` 帧（后续关键帧自动顺延）。
    pub fn remap_time_range(&mut self, src_start: f32, src_end: f32, new_duration: f32) {
        let (lo, hi) = if src_start <= src_end {
            (src_start, src_end)
        } else {
            (src_end, src_start)
        };
        let old_span = hi - lo;
        if old_span <= 1e-4 || new_duration <= 1e-4 {
            return;
        }
        let scale = new_duration / old_span;
        let delta_after = new_duration - old_span;
        for k in &mut self.keyframes {
            if k.frame > hi + 1e-4 {
                k.frame += delta_after;
            } else if k.frame >= lo - 1e-4 {
                k.frame = lo + (k.frame - lo) * scale;
            }
        }
        self.keyframes.sort_by(|a, b| a.frame.total_cmp(&b.frame));
    }

    /// 整体偏移轨道所有关键帧的时间（用于动作错拍 Stagger / 延迟跟随）。
    pub fn shift_frames(&mut self, delta_frames: f32) {
        for k in &mut self.keyframes {
            k.frame += delta_frames;
        }
    }

    /// 围绕锚点帧 `pivot_frame` 按倍率 `factor` 等比拉伸或压缩所有关键帧时间（`factor > 1` 变慢，`0 < factor < 1` 加速）。
    pub fn time_stretch(&mut self, factor: f32, pivot_frame: f32) {
        let f = factor.max(1e-4);
        for k in &mut self.keyframes {
            k.frame = (pivot_frame + (k.frame - pivot_frame) * f).max(0.0);
        }
        self.keyframes.sort_by(|a, b| a.frame.total_cmp(&b.frame));
    }

    /// 按固定步长烘焙采样曲线为离散帧值表（适合导出预览、诊断或转其他引擎）。
    #[must_use]
    pub fn bake_frames(&self, start_frame: u32, end_frame: u32, step: u32) -> Vec<(u32, T)> {
        let s = step.max(1);
        let mut out = Vec::new();
        let mut f = start_frame;
        while f <= end_frame {
            out.push((f, self.sample(f as f32)));
            if let Some(next) = f.checked_add(s) {
                f = next;
            } else {
                break;
            }
        }
        out
    }

    /// 将所有关键帧时间吸附到指定节拍网格（`snap_fn` 返回对齐后的帧号），并重新排序。
    pub fn quantize_frames_with<F: Fn(f32) -> f32>(&mut self, snap_fn: F) -> usize {
        let mut snapped = 0usize;
        for kf in &mut self.keyframes {
            let new_f = snap_fn(kf.frame).max(0.0);
            if (new_f - kf.frame).abs() > 1e-4 {
                snapped += 1;
            }
            kf.frame = new_f;
        }
        self.keyframes.sort_by(|a, b| a.frame.total_cmp(&b.frame));
        snapped
    }
}

impl AnimTrack<f32> {
    /// 对内部关键帧值做保端点三点平滑滤波（`factor ∈ [0, 1]`），消除手工/捕捉关键帧高频抖动。
    pub fn smooth_values(&mut self, factor: f32) {
        let n = self.keyframes.len();
        if n < 3 {
            return;
        }
        let a = factor.clamp(0.0, 1.0);
        let orig: Vec<f32> = self.keyframes.iter().map(|k| k.value).collect();
        for i in 1..(n - 1) {
            let avg = 0.25 * orig[i - 1] + 0.5 * orig[i] + 0.25 * orig[i + 1];
            self.keyframes[i].value = orig[i] * (1.0 - a) + avg * a;
        }
    }
}

/// 2D 变换参数（位置、缩放、旋转、轴心与不透明度）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform2D {
    pub tx: f32,
    pub ty: f32,
    pub sx: f32,
    pub sy: f32,
    pub rot_deg: f32,
    #[serde(default)]
    pub skew_x_deg: f32,
    #[serde(default)]
    pub skew_y_deg: f32,
    pub pivot_x: f32,
    pub pivot_y: f32,
    pub opacity: f32,
}

impl Default for Transform2D {
    fn default() -> Self {
        Self {
            tx: 0.0,
            ty: 0.0,
            sx: 1.0,
            sy: 1.0,
            rot_deg: 0.0,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: 0.0,
            pivot_y: 0.0,
            opacity: 1.0,
        }
    }
}

fn lerp_perceptual_scale_scalar(a: f32, b: f32, t: f32) -> f32 {
    // Remotion perceptual-scale: interpolate signed visual area (scale * |scale|) linearly
    // so optical zoom velocity feels constant instead of slow-then-rushing.
    let area_a = a * a.abs();
    let area_b = b * b.abs();
    let area = area_a + (area_b - area_a) * t;
    area.signum() * area.abs().sqrt()
}

impl Transform2D {
    /// 感知面积线性缩放插值（借鉴 Remotion `output: 'perceptual-scale'`）。
    #[must_use]
    pub fn lerp_perceptual_scale(&self, other: &Self, t: f32) -> Self {
        Self {
            tx: self.tx.lerp(&other.tx, t),
            ty: self.ty.lerp(&other.ty, t),
            sx: lerp_perceptual_scale_scalar(self.sx, other.sx, t),
            sy: lerp_perceptual_scale_scalar(self.sy, other.sy, t),
            rot_deg: self.rot_deg.lerp(&other.rot_deg, t),
            skew_x_deg: self.skew_x_deg.lerp(&other.skew_x_deg, t),
            skew_y_deg: self.skew_y_deg.lerp(&other.skew_y_deg, t),
            pivot_x: self.pivot_x.lerp(&other.pivot_x, t),
            pivot_y: self.pivot_y.lerp(&other.pivot_y, t),
            opacity: self.opacity.lerp(&other.opacity, t).clamp(0.0, 1.0),
        }
    }
}

impl AnimTrack<Transform2D> {
    /// 按感知缩放（面积线性）求值 2D 变换轨道。
    #[must_use]
    pub fn eval_perceptual_scale(&self, frame: f32) -> Transform2D {
        if self.keyframes.is_empty() {
            return self.default_value;
        }
        if self.keyframes.len() == 1 {
            return self.keyframes[0].value;
        }
        let first_f = self.keyframes[0].frame;
        let last = &self.keyframes[self.keyframes.len() - 1];
        let total_span = last.frame - first_f;
        let eff_frame = if total_span <= 1e-6 {
            first_f
        } else {
            match self.extrapolation {
                ExtrapolationMode::Clamp => {
                    if frame <= first_f {
                        return self.keyframes[0].value;
                    }
                    if frame >= last.frame {
                        return last.value;
                    }
                    frame
                }
                ExtrapolationMode::Loop => first_f + (frame - first_f).rem_euclid(total_span),
                ExtrapolationMode::PingPong => {
                    let period = total_span * 2.0;
                    let phase = (frame - first_f).rem_euclid(period);
                    if phase <= total_span {
                        first_f + phase
                    } else {
                        last.frame - (phase - total_span)
                    }
                }
            }
        };
        let idx = self
            .keyframes
            .partition_point(|k| k.frame <= eff_frame)
            .saturating_sub(1);
        if idx + 1 >= self.keyframes.len() {
            return last.value;
        }
        let a = &self.keyframes[idx];
        let b = &self.keyframes[idx + 1];
        let span = (b.frame - a.frame).max(1e-6);
        let raw_t = ((eff_frame - a.frame) / span).clamp(0.0, 1.0);
        let eased = a.easing.eval(raw_t);
        a.value.lerp_perceptual_scale(&b.value, eased)
    }
}

/// OKLCH 感知均匀色彩空间插值（避免高饱和度补色在 sRGB 中间发灰脏色）。
#[must_use]
#[allow(clippy::excessive_precision)]
pub fn oklch_lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let to_lin = |c: u8| -> f32 {
        let s = c as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let to_srgb = |l: f32| -> u8 {
        let l = l.clamp(0.0, 1.0);
        let s = if l <= 0.0031308 {
            12.92 * l
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        (s.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let rgb_to_oklab = |c: [u8; 4]| -> (f32, f32, f32) {
        let r = to_lin(c[0]);
        let g = to_lin(c[1]);
        let bl = to_lin(c[2]);
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * bl).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * bl).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * bl).cbrt();
        (
            0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
        )
    };
    let (l1, a1, b1) = rgb_to_oklab(a);
    let (l2, a2, b2) = rgb_to_oklab(b);
    let c1 = a1.hypot(b1);
    let c2 = a2.hypot(b2);
    let l = l1 + (l2 - l1) * t;
    let c = c1 + (c2 - c1) * t;
    let (oa, ob) = if c1 < 1e-4 || c2 < 1e-4 {
        (a1 + (a2 - a1) * t, b1 + (b2 - b1) * t)
    } else {
        let h1 = b1.atan2(a1);
        let h2 = b2.atan2(a2);
        let mut dh = h2 - h1;
        if dh > std::f32::consts::PI {
            dh -= std::f32::consts::TAU;
        } else if dh < -std::f32::consts::PI {
            dh += std::f32::consts::TAU;
        }
        let h = h1 + dh * t;
        (c * h.cos(), c * h.sin())
    };
    let l_ = l + 0.3963377774 * oa + 0.2158037573 * ob;
    let m_ = l - 0.1055613458 * oa - 0.0638541728 * ob;
    let s_ = l - 0.0894841775 * oa - 1.2914855480 * ob;
    let ll = l_ * l_ * l_;
    let mm = m_ * m_ * m_;
    let ss = s_ * s_ * s_;
    let r = 4.0767416621 * ll - 3.3077115913 * mm + 0.2309699292 * ss;
    let g = -1.2684380046 * ll + 2.6097574011 * mm - 0.3413193965 * ss;
    let bl = -0.0041960863 * ll - 0.7034186147 * mm + 1.7076147010 * ss;
    let alpha = (a[3] as f32 + (b[3] as f32 - a[3] as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    [to_srgb(r), to_srgb(g), to_srgb(bl), alpha]
}

impl Interpolate for Transform2D {
    fn lerp(&self, other: &Self, t: f32) -> Self {
        Self {
            tx: self.tx.lerp(&other.tx, t),
            ty: self.ty.lerp(&other.ty, t),
            sx: self.sx.lerp(&other.sx, t),
            sy: self.sy.lerp(&other.sy, t),
            rot_deg: self.rot_deg.lerp(&other.rot_deg, t),
            skew_x_deg: self.skew_x_deg.lerp(&other.skew_x_deg, t),
            skew_y_deg: self.skew_y_deg.lerp(&other.skew_y_deg, t),
            pivot_x: self.pivot_x.lerp(&other.pivot_x, t),
            pivot_y: self.pivot_y.lerp(&other.pivot_y, t),
            opacity: self.opacity.lerp(&other.opacity, t).clamp(0.0, 1.0),
        }
    }
}

/// 2D 仿射变换矩阵 `[a, b, c, d, tx, ty]`，对应：
/// `x' = a*x + b*y + tx`，`y' = c*x + d*y + ty`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine2D {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Default for Affine2D {
    fn default() -> Self {
        Self::identity()
    }
}

impl Affine2D {
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        }
    }

    #[must_use]
    pub fn translation(tx: f32, ty: f32) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            tx,
            ty,
        }
    }

    #[must_use]
    pub fn rotation_deg(deg: f32) -> Self {
        let rad = deg.to_radians();
        let cos = libm::cosf(rad);
        let sin = libm::sinf(rad);
        Self {
            a: cos,
            b: -sin,
            c: sin,
            d: cos,
            tx: 0.0,
            ty: 0.0,
        }
    }

    #[must_use]
    pub fn scale(sx: f32, sy: f32) -> Self {
        Self {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// 2D 错切/倾斜矩阵（角度限制在 ±75° 内防止奇异）。
    #[must_use]
    pub fn skew_deg(skew_x_deg: f32, skew_y_deg: f32) -> Self {
        let kx = if skew_x_deg.abs() < 1e-5 {
            0.0
        } else {
            libm::tanf(skew_x_deg.clamp(-75.0, 75.0).to_radians())
        };
        let ky = if skew_y_deg.abs() < 1e-5 {
            0.0
        } else {
            libm::tanf(skew_y_deg.clamp(-75.0, 75.0).to_radians())
        };
        Self {
            a: 1.0,
            b: kx,
            c: ky,
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// 矩阵乘法 `self * rhs`（先应用 `rhs`，再应用 `self`）。
    #[must_use]
    pub fn then_after(self, rhs: Self) -> Self {
        Self {
            a: self.a * rhs.a + self.b * rhs.c,
            b: self.a * rhs.b + self.b * rhs.d,
            c: self.c * rhs.a + self.d * rhs.c,
            d: self.c * rhs.b + self.d * rhs.d,
            tx: self.a * rhs.tx + self.b * rhs.ty + self.tx,
            ty: self.c * rhs.tx + self.d * rhs.ty + self.ty,
        }
    }

    #[must_use]
    pub fn transform_point(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.b * y + self.tx,
            self.c * x + self.d * y + self.ty,
        )
    }

    /// 求逆矩阵（奇异矩阵返回 `None`）。
    #[must_use]
    pub fn invert(self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-8 || !det.is_finite() {
            return None;
        }
        let inv_det = 1.0 / det;
        let a = self.d * inv_det;
        let b = -self.b * inv_det;
        let c = -self.c * inv_det;
        let d = self.a * inv_det;
        let tx = -(a * self.tx + b * self.ty);
        let ty = -(c * self.tx + d * self.ty);
        Some(Self { a, b, c, d, tx, ty })
    }
}

impl Transform2D {
    /// 转换为 2D 仿射矩阵：`T(tx + pivot) * R(rot) * S(sx, sy) * T(-pivot)`。
    #[must_use]
    pub fn to_affine(self) -> Affine2D {
        let t_out = Affine2D::translation(self.tx + self.pivot_x, self.ty + self.pivot_y);
        let r = Affine2D::rotation_deg(self.rot_deg);
        let sk = Affine2D::skew_deg(self.skew_x_deg, self.skew_y_deg);
        let s = Affine2D::scale(self.sx, self.sy);
        let t_in = Affine2D::translation(-self.pivot_x, -self.pivot_y);
        t_out
            .then_after(r)
            .then_after(sk)
            .then_after(s)
            .then_after(t_in)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframe_interpolation_and_easing_work() {
        let mut track = AnimTrack::constant(0.0f32);
        track.set_keyframe(0.0, 0.0, Easing::EaseInOutCubic);
        track.set_keyframe(10.0, 100.0, Easing::Linear);
        assert!((track.sample(-5.0) - 0.0).abs() < 1e-4);
        assert!((track.sample(5.0) - 50.0).abs() < 1e-3);
        assert!((track.sample(15.0) - 100.0).abs() < 1e-4);
    }

    #[test]
    fn cubic_bezier_and_spring_boundaries() {
        let cb = Easing::CubicBezier {
            x1: 0.42,
            y1: 0.0,
            x2: 0.58,
            y2: 1.0,
        };
        assert!((cb.eval(0.0) - 0.0).abs() < 1e-5);
        assert!((cb.eval(0.5) - 0.5).abs() < 1e-2);
        assert!((cb.eval(1.0) - 1.0).abs() < 1e-5);

        let sp = Easing::Spring {
            stiffness: 180.0,
            damping: 12.0,
        };
        assert!(sp.eval(0.35) > 0.5);
        assert!((sp.eval(1.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn extended_standard_easings_hit_endpoints_and_characteristics() {
        let all = [
            Easing::EaseInSine,
            Easing::EaseOutSine,
            Easing::EaseInOutSine,
            Easing::EaseInQuart,
            Easing::EaseOutQuart,
            Easing::EaseInOutQuart,
            Easing::EaseInExpo,
            Easing::EaseOutExpo,
            Easing::EaseInOutExpo,
            Easing::EaseInBack,
            Easing::EaseOutBack,
            Easing::EaseInOutBack,
            Easing::EaseOutElastic,
        ];
        for e in all {
            assert!((e.eval(0.0) - 0.0).abs() < 1e-5, "{e:?} at 0");
            assert!((e.eval(1.0) - 1.0).abs() < 1e-5, "{e:?} at 1");
            assert!(e.eval(0.5).is_finite(), "{e:?} at 0.5 finite");
        }
        assert!(Easing::EaseInBack.eval(0.25) < 0.0);
        assert!(Easing::EaseOutBack.eval(0.75) > 1.0);
        assert!(Easing::EaseOutElastic.eval(0.15) > 1.0);
        assert!((Easing::EaseInOutSine.eval(0.5) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn extrapolation_loop_pingpong_and_time_remap_work() {
        let mut tr = AnimTrack::from_keyframes(
            0.0_f32,
            vec![
                Keyframe::new(0.0, 0.0, Easing::Linear),
                Keyframe::new(10.0, 100.0, Easing::Linear),
            ],
        );
        tr.extrapolation = ExtrapolationMode::Loop;
        assert!((tr.sample(15.0) - 50.0).abs() < 1e-3);
        assert!((tr.sample(22.0) - 20.0).abs() < 1e-3);

        tr.extrapolation = ExtrapolationMode::PingPong;
        assert!((tr.sample(15.0) - 50.0).abs() < 1e-3);
        assert!((tr.sample(18.0) - 20.0).abs() < 1e-3);
        assert!((tr.sample(20.0) - 0.0).abs() < 1e-3);

        tr.extrapolation = ExtrapolationMode::Clamp;
        tr.time_remap(2.0, 5.0, true);
        assert!((tr.sample(5.0) - 100.0).abs() < 1e-3);
        assert!((tr.sample(25.0) - 0.0).abs() < 1e-3);
    }

    #[test]
    fn affine_invert_roundtrips() {
        let tf = Transform2D {
            tx: 32.0,
            ty: -18.0,
            sx: 1.5,
            sy: 0.75,
            rot_deg: 37.0,
            skew_x_deg: 12.0,
            skew_y_deg: -6.0,
            pivot_x: 100.0,
            pivot_y: 80.0,
            opacity: 0.9,
        };
        let m = tf.to_affine();
        let inv = m.invert().expect("invertible");
        let (x, y) = m.transform_point(123.0, 45.0);
        let (rx, ry) = inv.transform_point(x, y);
        assert!((rx - 123.0).abs() < 1e-3);
        assert!((ry - 45.0).abs() < 1e-3);
    }
}

/// 通用 RGBA8 颜色反序列化器：同时兼容 `[r,g,b,a]`、`[r,g,b]` 以及 `"#RGB"` / `"#RRGGBB"` / `"#RRGGBBAA"` 十六进制字符串。
pub fn deserialize_rgba4_flexible<'de, D>(deserializer: D) -> Result<[u8; 4], D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ColorInput {
        Rgba([u8; 4]),
        Rgb([u8; 3]),
        Hex(String),
    }

    match ColorInput::deserialize(deserializer)? {
        ColorInput::Rgba(c) => Ok(c),
        ColorInput::Rgb([r, g, b]) => Ok([r, g, b, 255]),
        ColorInput::Hex(s) => {
            let h = s.trim().trim_start_matches('#');
            match h.len() {
                3 => {
                    let r = u8::from_str_radix(&h[0..1], 16).map_err(serde::de::Error::custom)?;
                    let g = u8::from_str_radix(&h[1..2], 16).map_err(serde::de::Error::custom)?;
                    let b = u8::from_str_radix(&h[2..3], 16).map_err(serde::de::Error::custom)?;
                    Ok([r * 17, g * 17, b * 17, 255])
                }
                6 => {
                    let r = u8::from_str_radix(&h[0..2], 16).map_err(serde::de::Error::custom)?;
                    let g = u8::from_str_radix(&h[2..4], 16).map_err(serde::de::Error::custom)?;
                    let b = u8::from_str_radix(&h[4..6], 16).map_err(serde::de::Error::custom)?;
                    Ok([r, g, b, 255])
                }
                8 => {
                    let r = u8::from_str_radix(&h[0..2], 16).map_err(serde::de::Error::custom)?;
                    let g = u8::from_str_radix(&h[2..4], 16).map_err(serde::de::Error::custom)?;
                    let b = u8::from_str_radix(&h[4..6], 16).map_err(serde::de::Error::custom)?;
                    let a = u8::from_str_radix(&h[6..8], 16).map_err(serde::de::Error::custom)?;
                    Ok([r, g, b, a])
                }
                _ => Err(serde::de::Error::custom(format!(
                    "无效颜色值 `{s}`（支持 #RGB / #RRGGBB / #RRGGBBAA 或 [r,g,b,a]）"
                ))),
            }
        }
    }
}


#[cfg(test)]
mod curve_utility_tests {
    use super::*;

    #[test]
    fn quint_circ_easings_bake_and_smooth_work() {
        for e in [
            Easing::EaseInQuint,
            Easing::EaseOutQuint,
            Easing::EaseInOutQuint,
            Easing::EaseInCirc,
            Easing::EaseOutCirc,
            Easing::EaseInOutCirc,
        ] {
            assert!((e.eval(0.0) - 0.0).abs() < 1e-5, "{e:?} at 0");
            assert!((e.eval(1.0) - 1.0).abs() < 1e-5, "{e:?} at 1");
            let mid = e.eval(0.5);
            assert!(mid.is_finite() && mid > 0.0 && mid < 1.0, "{e:?} at 0.5 = {mid}");
        }
        let mut tr = AnimTrack::from_keyframes(0.0f32, vec![
            Keyframe::new(0.0, 0.0, Easing::Linear),
            Keyframe::new(5.0, 100.0, Easing::Linear),
            Keyframe::new(10.0, 10.0, Easing::Linear),
        ]);
        let baked = tr.bake_frames(0, 10, 5);
        assert_eq!(baked.len(), 3);
        assert!((baked[1].1 - 100.0).abs() < 1e-4);
        tr.smooth_values(1.0);
        assert!((tr.keyframes[0].value - 0.0).abs() < 1e-5);
        assert!((tr.keyframes[2].value - 10.0).abs() < 1e-5);
        assert!(tr.keyframes[1].value < 60.0);
    }
}

#[cfg(test)]
mod steps_and_stretch_tests {
    use super::*;

    #[test]
    fn steps_and_ease_in_out_bounce_evaluate_cleanly() {
        let s_end = Easing::Steps { count: 4, jump_start: false };
        assert!((s_end.eval(0.1) - 0.0).abs() < 1e-5);
        assert!((s_end.eval(0.26) - 0.25).abs() < 1e-5);
        assert!((s_end.eval(0.99) - 0.75).abs() < 1e-5);
        assert!((s_end.eval(1.0) - 1.0).abs() < 1e-5);

        let s_start = Easing::Steps { count: 4, jump_start: true };
        assert!((s_start.eval(0.05) - 0.25).abs() < 1e-5);
        assert!((s_start.eval(0.51) - 0.75).abs() < 1e-5);

        assert!((Easing::EaseInOutBounce.eval(0.0) - 0.0).abs() < 1e-4);
        assert!((Easing::EaseInOutBounce.eval(0.5) - 0.5).abs() < 1e-3);
        assert!((Easing::EaseInOutBounce.eval(1.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn anim_track_time_stretch_scales_around_pivot() {
        let mut tr = AnimTrack::constant(0.0f32);
        tr.keyframes.clear();
        tr.set_keyframe(10.0, 0.0, Easing::Linear);
        tr.set_keyframe(20.0, 100.0, Easing::Linear);
        tr.time_stretch(2.0, 10.0);
        assert!((tr.keyframes[0].frame - 10.0).abs() < 1e-4);
        assert!((tr.keyframes[1].frame - 30.0).abs() < 1e-4);
        assert!((tr.sample(20.0) - 50.0).abs() < 1e-3);
    }
}
