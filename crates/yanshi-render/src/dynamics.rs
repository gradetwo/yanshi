//! 笔刷动力学与程序化纹理（设计文档 10.3 / 11.1）。

use crate::prng::Prng;
use serde_json::Value;

/// 一个印章（stamp）的动力学输出。
#[derive(Debug, Clone, PartialEq)]
pub struct StampParams {
    /// 抖动后的中心 x（像素，文档坐标）。
    pub x: f64,
    /// 抖动后的中心 y（像素，文档坐标）。
    pub y: f64,
    /// 抖动后的半径（像素，恒 `>= 0`）。
    pub radius: f64,
    /// 抖动后的 alpha（恒落在 `0..=1`）。
    pub alpha: f32,
    /// 随机旋转角（弧度，恒落在 `[0, 2π)`；未开启旋转时为 `0`）。
    pub rotation: f32,
}

/// 笔刷动力学参数（`advanced.appearance` 的 `dynamics` / `seed` 子集）。
#[derive(Debug, Clone)]
pub struct Dynamics {
    /// 位置抖动像素半径（`>= 0`）。
    pub jitter: f32,
    /// 随机半径偏移比例（`0..=1`）。
    pub scatter: f32,
    /// 尺寸随机比例（`0..=1`）。
    pub size_variance: f32,
    /// 是否随机旋转印章。
    pub rotation: bool,
    /// 随机角度幅度（弧度，`0..=π`）。
    pub angle_variance: f32,
    /// 间距随机比例（`0..=1`）。
    pub spacing_variance: f32,
    /// 每处印章个数（`1..=4`）。
    pub count: u32,
    /// 不透明度抖动比例（`0..=1`，见 [`Dynamics::from_appearance`] 的 `opacity_jitter`）。
    pub opacity_jitter: f32,
    /// **颜色抖动**（`0..=1` ✓）—— 真实用户提的"**破色**" ✓。
    pub color_jitter: f32,
    /// 原子种子；所有随机量由它与印章序号派生。
    pub seed: u64,
    /// 程序化纹理。
    pub texture: Texture,
}

impl Default for Dynamics {
    fn default() -> Self {
        Self {
            jitter: 0.0,
            scatter: 0.0,
            size_variance: 0.0,
            rotation: false,
            angle_variance: 0.0,
            spacing_variance: 0.0,
            count: 1,
            opacity_jitter: 0.0,
            color_jitter: 0.0,
            seed: 0,
            texture: Texture::none(),
        }
    }
}

impl Dynamics {
    /// 从 `advanced.appearance` 对象解析动力学参数。
    pub fn from_appearance(appearance: &Value) -> Self {
        let dynamics = appearance.get("dynamics");
        let seed = appearance
            .get("seed")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let texture = Texture::from_value(appearance.get("texture"));
        Self {
            jitter: clamp_min(read_f32(dynamics, "jitter"), 0.0),
            scatter: clamp_unit(read_f32(dynamics, "scatter")),
            size_variance: clamp_unit(read_f32(dynamics, "size_variance")),
            rotation: read_bool(dynamics, "rotation"),
            angle_variance: clamp_range(
                read_f32(dynamics, "angle_variance"),
                0.0,
                std::f32::consts::PI,
            ),
            spacing_variance: clamp_unit(read_f32(dynamics, "spacing_variance")),
            count: read_count(dynamics),
            opacity_jitter: clamp_unit(read_f32(dynamics, "opacity_jitter")),
            color_jitter: clamp_unit(read_f32(dynamics, "color_jitter")),
            seed,
            texture,
        }
    }

    /// 每处印章个数（`1..=4`），供调用方决定循环次数。
    pub fn count(&self) -> u32 {
        self.count.clamp(1, 4)
    }

    /// 是否为“全关闭”动力学：此时 [`Dynamics::stamp_params`] 必须恒等。
    pub fn is_noop(&self) -> bool {
        self.jitter == 0.0
            && self.scatter == 0.0
            && self.size_variance == 0.0
            && !self.rotation
            && self.angle_variance == 0.0
            && self.opacity_jitter == 0.0
            && self.color_jitter == 0.0
    }

    /// 计算第 `index` 个印章的抖动参数。
    pub fn stamp_params(&self, index: u64, x: f64, y: f64, radius: f64, alpha: f32) -> StampParams {
        let mut rng = Prng::derive(self.seed, index);

        let (dx, dy) = if self.jitter > 0.0 {
            let angle = unit_to(rng.unit(), 0.0, std::f32::consts::TAU);
            let distance = self.jitter * rng.unit().sqrt();
            (
                f64::from(distance * libm::cosf(angle)),
                f64::from(distance * libm::sinf(angle)),
            )
        } else {
            (0.0, 0.0)
        };

        let mut out_radius = radius;
        if self.scatter > 0.0 {
            out_radius *= f64::from(1.0 + self.scatter * rng.signed());
        }
        if self.size_variance > 0.0 {
            out_radius *= f64::from(1.0 + self.size_variance * rng.signed());
        }

        let mut out_alpha = alpha;
        if self.opacity_jitter > 0.0 {
            out_alpha *= 1.0 - self.opacity_jitter * rng.unit();
        }

        let rotation = if self.rotation {
            unit_to(rng.unit(), 0.0, std::f32::consts::TAU)
        } else if self.angle_variance > 0.0 {
            rng.signed() * self.angle_variance
        } else {
            0.0
        };

        StampParams {
            x: x + dx,
            y: y + dy,
            radius: if radius > 0.0 {
                out_radius.max(0.0)
            } else {
                0.0
            },
            alpha: out_alpha.clamp(0.0, 1.0),
            rotation,
        }
    }

    /// 第 `index` 个印章的间距缩放系数。
    pub fn spacing_scale(&self, index: u64) -> f64 {
        if self.spacing_variance <= 0.0 {
            return 1.0;
        }
        let s = Prng::derive(self.seed, index).signed() * self.spacing_variance;
        f64::from(1.0 + s).max(0.0)
    }
}

/// 程序化纹理的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureKind {
    /// 无纹理：对 alpha 无影响。
    None,
    /// 低频取值噪声（柔和的大块明暗）。
    Noise,
    /// 高频颗粒噪声（细密砂粒感）。
    Grain,
}

/// 与坐标绑定的程序化 alpha 纹理（`appearance.texture`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Texture {
    /// 纹理种类。
    pub kind: TextureKind,
    /// 特征尺度（像素）：相邻格点间距，越小纹理越密。
    pub scale: f32,
    /// 强度（`0..=1`）：`0` 无影响，`1` 时纹理可把 alpha 压到 0。
    pub strength: f32,
    /// 纹理自身的种子。
    pub seed: u64,
}

impl Default for Texture {
    fn default() -> Self {
        Self::none()
    }
}

impl Texture {
    /// 无纹理（对 alpha 无影响）。
    pub fn none() -> Self {
        Self {
            kind: TextureKind::None,
            scale: DEFAULT_NOISE_SCALE,
            strength: 0.0,
            seed: 0,
        }
    }

    /// 从 `appearance.texture` 解析纹理。
    pub fn from_value(value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return Self::none();
        };
        match value {
            Value::String(name) => parse_texture_kind(name)
                .map(|kind| Self::with_defaults(kind, 0))
                .unwrap_or_else(Self::none),
            Value::Object(_) => {
                let Some(kind) = value
                    .get("kind")
                    .and_then(Value::as_str)
                    .and_then(parse_texture_kind)
                else {
                    return Self::none();
                };
                let scale = clamp_min(
                    value
                        .get("scale")
                        .and_then(as_f32)
                        .unwrap_or(default_scale(kind)),
                    0.5,
                );
                let strength = clamp_unit(
                    value
                        .get("strength")
                        .and_then(as_f32)
                        .unwrap_or(DEFAULT_STRENGTH),
                );
                let seed = value
                    .get("seed")
                    .and_then(Value::as_u64)
                    .unwrap_or_default();
                if strength == 0.0 {
                    return Self::none();
                }
                Self {
                    kind,
                    scale,
                    strength,
                    seed,
                }
            }
            _ => Self::none(),
        }
    }

    /// 该种类的缺省 `scale` / `strength`。
    fn with_defaults(kind: TextureKind, seed: u64) -> Self {
        Self {
            kind,
            scale: default_scale(kind),
            strength: DEFAULT_STRENGTH,
            seed,
        }
    }

    /// 是否对 alpha 无影响。
    pub fn is_identity(&self) -> bool {
        self.kind == TextureKind::None || self.strength <= 0.0
    }

    /// 纹理在 `(x, y)` 处对 `alpha` 的影响。
    pub fn modulate(&self, x: f64, y: f64, alpha: f32) -> f32 {
        let alpha = alpha.clamp(0.0, 1.0);
        if self.is_identity() {
            return alpha;
        }
        let n = self.sample(x, y);
        if !n.is_finite() {
            return alpha;
        }
        (alpha * (1.0 - self.strength + self.strength * n)).clamp(0.0, 1.0)
    }

    /// 归一化噪声值（`0..=1`）；无纹理时返回 `1.0`（即不削弱）。
    pub fn sample(&self, x: f64, y: f64) -> f32 {
        if self.kind == TextureKind::None {
            return 1.0;
        }
        let frequency = match self.kind {
            TextureKind::Grain => self.scale * GRAIN_FREQUENCY,
            _ => self.scale,
        };
        value_noise(x, y, frequency, self.seed)
    }
}

const DEFAULT_NOISE_SCALE: f32 = 16.0;
const DEFAULT_STRENGTH: f32 = 1.0;
const GRAIN_FREQUENCY: f32 = 4.0;
const HASH_A: u64 = 0xBF58_476D_1CE4_E5B9;
const HASH_B: u64 = 0x94D0_49BB_1331_11EB;

fn default_scale(kind: TextureKind) -> f32 {
    match kind {
        TextureKind::Grain => DEFAULT_NOISE_SCALE / GRAIN_FREQUENCY,
        _ => DEFAULT_NOISE_SCALE,
    }
}

fn parse_texture_kind(name: &str) -> Option<TextureKind> {
    match name.trim().to_ascii_lowercase().as_str() {
        "noise" => Some(TextureKind::Noise),
        "grain" => Some(TextureKind::Grain),
        _ => None,
    }
}

fn as_f32(value: &Value) -> Option<f32> {
    value.as_f64().and_then(|raw| {
        if raw.is_finite() {
            Some(raw as f32)
        } else {
            None
        }
    })
}

fn read_f32(object: Option<&Value>, key: &str) -> f32 {
    object
        .and_then(|object| object.get(key))
        .and_then(as_f32)
        .unwrap_or_default()
}

fn read_bool(object: Option<&Value>, key: &str) -> bool {
    object
        .and_then(|object| object.get(key))
        .and_then(Value::as_bool)
        .unwrap_or_default()
}

fn read_count(object: Option<&Value>) -> u32 {
    object
        .and_then(|object| object.get("count"))
        .and_then(Value::as_u64)
        .map(|raw| u32::try_from(raw).unwrap_or(u32::MAX).clamp(1, 4))
        .unwrap_or(1)
}

fn unit_to(unit: f32, low: f32, high: f32) -> f32 {
    low + (high - low) * unit
}

fn clamp_unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn clamp_min(value: f32, min: f32) -> f32 {
    if value.is_nan() {
        min
    } else {
        value.max(min)
    }
}

fn clamp_range(value: f32, low: f32, high: f32) -> f32 {
    if value.is_nan() {
        low
    } else {
        value.clamp(low, high)
    }
}

fn lattice_hash(ix: i64, iy: i64, seed: u64) -> u32 {
    let mut z = (ix as u64)
        .wrapping_mul(HASH_A)
        .wrapping_add((iy as u64).wrapping_mul(HASH_B))
        .wrapping_add(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(HASH_A);
    z = (z ^ (z >> 27)).wrapping_mul(HASH_B);
    z ^= z >> 31;
    (z >> 32) as u32
}

fn lattice_value(ix: i64, iy: i64, seed: u64) -> f32 {
    (f64::from(lattice_hash(ix, iy, seed)) / 4_294_967_296.0) as f32
}

fn value_noise(x: f64, y: f64, frequency: f32, seed: u64) -> f32 {
    if frequency <= 0.0 || !x.is_finite() || !y.is_finite() {
        return 1.0;
    }
    let fx = x / f64::from(frequency);
    let fy = y / f64::from(frequency);
    if !fx.is_finite() || !fy.is_finite() {
        return 1.0;
    }
    if fx.abs() >= 1.0e15 || fy.abs() >= 1.0e15 {
        return 1.0;
    }
    let x0 = fx.floor();
    let y0 = fy.floor();
    let tx = smoothstep(fx - x0);
    let ty = smoothstep(fy - y0);
    let x0 = x0 as i64;
    let y0 = y0 as i64;
    let top = lerp(
        lattice_value(x0, y0, seed),
        lattice_value(x0.wrapping_add(1), y0, seed),
        tx,
    );
    let bottom = lerp(
        lattice_value(x0, y0.wrapping_add(1), seed),
        lattice_value(x0.wrapping_add(1), y0.wrapping_add(1), seed),
        tx,
    );
    lerp(top, bottom, ty).clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(t: f64) -> f32 {
    let t = t.clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

#[cfg(test)]
#[path = "dynamics_tests.rs"]
mod dynamics_tests;
