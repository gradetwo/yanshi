//! 混合模式与合成（设计文档 6.1）。

use crate::color::{unpremultiply, LinearRgba};

/// 混合模式。MVP 提供通用光栅合成所需的子集（设计文档 4.1 `blend_mode`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BlendMode {
    /// 正常（source-over）。
    Normal,
    /// 正片叠底。
    Multiply,
    /// 滤色。
    Screen,
    /// 叠加。
    Overlay,
    /// 变暗。
    Darken,
    /// 变亮。
    Lighten,
    /// 线性减淡（相加）。
    Add,
    /// 相减。
    Subtract,
    /// 差值。
    Difference,
    /// **颜色减淡**（测试报告 §三.4 ✓）：提亮高光刀痕用 ✓，规范公式 `Cb / (1 - Cs)` ✓。
    ColorDodge,
    /// **线性光**（期 4 D1-1 频率分离 ✓）：`Cb + 2·Cs − 1` ✓ ——
    LinearLight,
    /// **柔光**（期 4 D1-2 D&B 灰层法 ✓）：W3C Compositing and Blending Level 1
    SoftLight,
    /// **颜色加深**（FG-06）：与 ColorDodge 对偶，`1 - (1 - Cb) / Cs`。
    ColorBurn,
    /// **强光**（FG-06）：源色主导的 Overlay。
    HardLight,
    /// **排除**（FG-06）：`Cb + Cs - 2·Cb·Cs`。
    Exclusion,
    /// **点光**（FG-06）：按源色亮度切换 Darken/Lighten。
    PinLight,
    /// **色相**（FG-06，W3C 非可分离）：保留底色饱和度与明度，取源色色相。
    Hue,
    /// **饱和度**（FG-06，W3C 非可分离）：保留底色色相与明度，取源色饱和度。
    Saturation,
    /// **颜色**（FG-06，W3C 非可分离）：保留底色明度，取源色色相与饱和度。
    Color,
    /// **明度**（FG-06，W3C 非可分离）：保留底色色相与饱和度，取源色明度。
    Luminosity,
}

impl BlendMode {
    /// 全部模式。
    pub const ALL: [BlendMode; 20] = [
        Self::Normal,
        Self::Multiply,
        Self::Screen,
        Self::Overlay,
        Self::Darken,
        Self::Lighten,
        Self::Add,
        Self::Subtract,
        Self::Difference,
        Self::ColorDodge,
        Self::LinearLight,
        Self::SoftLight,
        Self::ColorBurn,
        Self::HardLight,
        Self::Exclusion,
        Self::PinLight,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];

    /// **受支持的全部混合模式名** ✓（真实用户报告里"非法值被静默写入" ✓ ⇒ 校验需要一份权威清单 ✓）。
    pub const NAMES: [&'static str; 21] = [
        "normal",
        "multiply",
        "screen",
        "overlay",
        "darken",
        "lighten",
        "add",
        "linear_dodge",
        "subtract",
        "color_dodge",
        "color_burn",
        "difference",
        "exclusion",
        "hard_light",
        "linear_light",
        "soft_light",
        "pin_light",
        "hue",
        "saturation",
        "color",
        "luminosity",
    ];

    /// **严格解析** ✓：不认识就返回 `None` ✓（供**入口**做校验 ✓）。
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "normal" => Some(Self::Normal),
            "multiply" => Some(Self::Multiply),
            "screen" => Some(Self::Screen),
            "overlay" => Some(Self::Overlay),
            "darken" => Some(Self::Darken),
            "lighten" => Some(Self::Lighten),
            "add" | "linear_dodge" => Some(Self::Add),
            "subtract" => Some(Self::Subtract),
            "difference" => Some(Self::Difference),
            "color_dodge" => Some(Self::ColorDodge),
            "linear_light" => Some(Self::LinearLight),
            "soft_light" => Some(Self::SoftLight),
            "color_burn" => Some(Self::ColorBurn),
            "hard_light" => Some(Self::HardLight),
            "exclusion" => Some(Self::Exclusion),
            "pin_light" => Some(Self::PinLight),
            "hue" => Some(Self::Hue),
            "saturation" => Some(Self::Saturation),
            "color" => Some(Self::Color),
            "luminosity" => Some(Self::Luminosity),
            _ => None,
        }
    }

    /// 由文档中的 `blend_mode` 字符串解析（未知值退化为 [`BlendMode::Normal`] ✓ —— **渲染层的宽容** ✓）。
    pub fn from_name(name: &str) -> Self {
        Self::parse(name).unwrap_or(Self::Normal)
    }

    /// 文档中使用的字符串。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Multiply => "multiply",
            Self::Screen => "screen",
            Self::Overlay => "overlay",
            Self::Darken => "darken",
            Self::Lighten => "lighten",
            Self::Add => "add",
            Self::Subtract => "subtract",
            Self::Difference => "difference",
            Self::ColorDodge => "color_dodge",
            Self::LinearLight => "linear_light",
            Self::SoftLight => "soft_light",
            Self::ColorBurn => "color_burn",
            Self::HardLight => "hard_light",
            Self::Exclusion => "exclusion",
            Self::PinLight => "pin_light",
            Self::Hue => "hue",
            Self::Saturation => "saturation",
            Self::Color => "color",
            Self::Luminosity => "luminosity",
        }
    }

    /// 单通道混合函数 `B(Cb, Cs)`（直通分量，输入输出均在 `[0, 1]`）。
    pub fn blend_channel(self, base: f32, source: f32) -> f32 {
        let cb = base.clamp(0.0, 1.0);
        let cs = source.clamp(0.0, 1.0);
        let out = match self {
            Self::Normal => cs,
            Self::Multiply => cb * cs,
            Self::Screen => cb + cs - cb * cs,
            Self::ColorDodge => {
                if cs >= 1.0 {
                    1.0
                } else {
                    (cb / (1.0 - cs)).clamp(0.0, 1.0)
                }
            }
            Self::Overlay => {
                if cb <= 0.5 {
                    2.0 * cb * cs
                } else {
                    1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
                }
            }
            Self::Darken => cb.min(cs),
            Self::Lighten => cb.max(cs),
            Self::Add => (cb + cs).min(1.0),
            Self::Subtract => (cb - cs).max(0.0),
            Self::Difference => (cb - cs).abs(),
            Self::LinearLight => cb + 2.0 * cs - 1.0,
            Self::SoftLight => {
                if cs <= 0.5 {
                    cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
                } else {
                    let d = if cb <= 0.25 {
                        ((16.0 * cb - 12.0) * cb + 4.0) * cb
                    } else {
                        cb.sqrt()
                    };
                    cb + (2.0 * cs - 1.0) * (d - cb)
                }
            }
            Self::ColorBurn => {
                if cb >= 1.0 {
                    1.0
                } else if cs <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - cb) / cs).min(1.0)
                }
            }
            Self::HardLight => {
                if cs <= 0.5 {
                    2.0 * cb * cs
                } else {
                    1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
                }
            }
            Self::Exclusion => cb + cs - 2.0 * cb * cs,
            Self::PinLight => {
                if cs <= 0.5 {
                    cb.min(2.0 * cs)
                } else {
                    cb.max(2.0 * cs - 1.0)
                }
            }
            // 非可分离模式由 blend_rgb 整三通道联合求解。
            Self::Hue | Self::Saturation | Self::Color | Self::Luminosity => cs,
        };
        out.clamp(0.0, 1.0)
    }

    /// 三通道混合 `B(Cb, Cs)`（对非可分离 HSL 模式使用 W3C Compositing Level 1 规范公式）。
    pub fn blend_rgb(self, cb: [f32; 3], cs: [f32; 3]) -> [f32; 3] {
        let cb = [
            cb[0].clamp(0.0, 1.0),
            cb[1].clamp(0.0, 1.0),
            cb[2].clamp(0.0, 1.0),
        ];
        let cs = [
            cs[0].clamp(0.0, 1.0),
            cs[1].clamp(0.0, 1.0),
            cs[2].clamp(0.0, 1.0),
        ];
        match self {
            Self::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
            Self::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
            Self::Color => set_lum(cs, lum(cb)),
            Self::Luminosity => set_lum(cb, lum(cs)),
            _ => [
                self.blend_channel(cb[0], cs[0]),
                self.blend_channel(cb[1], cs[1]),
                self.blend_channel(cb[2], cs[2]),
            ],
        }
    }
}

#[inline]
fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

#[inline]
fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

#[inline]
fn clip_color(mut c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    if n < 0.0 && (l - n).abs() > 1e-6 {
        let scale = l / (l - n);
        for v in &mut c {
            *v = l + (*v - l) * scale;
        }
    }
    if x > 1.0 && (x - l).abs() > 1e-6 {
        let scale = (1.0 - l) / (x - l);
        for v in &mut c {
            *v = l + (*v - l) * scale;
        }
    }
    [
        c[0].clamp(0.0, 1.0),
        c[1].clamp(0.0, 1.0),
        c[2].clamp(0.0, 1.0),
    ]
}

#[inline]
fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

#[inline]
fn set_sat(mut c: [f32; 3], s: f32) -> [f32; 3] {
    let mut idx = [0usize, 1, 2];
    if c[idx[0]] > c[idx[1]] {
        idx.swap(0, 1);
    }
    if c[idx[1]] > c[idx[2]] {
        idx.swap(1, 2);
    }
    if c[idx[0]] > c[idx[1]] {
        idx.swap(0, 1);
    }
    let (i_min, i_mid, i_max) = (idx[0], idx[1], idx[2]);
    let span = c[i_max] - c[i_min];
    if span > 1e-6 {
        c[i_mid] = ((c[i_mid] - c[i_min]) * s) / span;
        c[i_max] = s;
    } else {
        c[i_mid] = 0.0;
        c[i_max] = 0.0;
    }
    c[i_min] = 0.0;
    c
}

/// 按混合模式把 `source` 合成到 `backdrop` 上（两者均为线性光预乘像素）。
pub fn blend_pixel(mode: BlendMode, source: LinearRgba, backdrop: LinearRgba) -> LinearRgba {
    if mode == BlendMode::Normal {
        return over(source, backdrop);
    }
    let alpha_s = source[3].clamp(0.0, 1.0);
    let alpha_b = backdrop[3].clamp(0.0, 1.0);
    if alpha_s <= 0.0 {
        return backdrop;
    }
    if alpha_b <= 0.0 {
        return source;
    }
    let cs = unpremultiply(source);
    let cb = unpremultiply(backdrop);
    let blended = mode.blend_rgb([cb[0], cb[1], cb[2]], [cs[0], cs[1], cs[2]]);
    let mut out = [0.0f32; 4];
    for channel in 0..3 {
        out[channel] = (1.0 - alpha_b) * alpha_s * cs[channel]
            + (1.0 - alpha_s) * alpha_b * cb[channel]
            + alpha_s * alpha_b * blended[channel];
    }
    out[3] = alpha_s + alpha_b * (1.0 - alpha_s);
    out
}

/// source-over 合成（等价于 [`BlendMode::Normal`]）。
pub fn over(source: LinearRgba, backdrop: LinearRgba) -> LinearRgba {
    let alpha_s = source[3];
    if alpha_s <= 0.0 {
        return backdrop;
    }
    if alpha_s >= 1.0 {
        return source;
    }
    let inverse = 1.0 - alpha_s;
    [
        source[0] + backdrop[0] * inverse,
        source[1] + backdrop[1] * inverse,
        source[2] + backdrop[2] * inverse,
        alpha_s + backdrop[3] * inverse,
    ]
}

/// 按不透明度缩放预乘像素（alpha 与颜色同时缩放）。
pub fn scale_alpha(pixel: LinearRgba, opacity: f32) -> LinearRgba {
    let factor = opacity.clamp(0.0, 1.0);
    [
        pixel[0] * factor,
        pixel[1] * factor,
        pixel[2] * factor,
        pixel[3] * factor,
    ]
}

#[cfg(test)]
#[path = "blend_tests.rs"]
mod blend_tests;
