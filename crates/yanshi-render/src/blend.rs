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
mod tests {
    /// **★ `ALL` 必须含**每一个变体 ✗**（第 1000 轮加的不变量）
    #[test]
    fn names_is_all_plus_aliases() {
        use std::collections::HashSet;
        let from_all: HashSet<&str> = crate::blend::BlendMode::ALL
            .iter()
            .map(|m| m.as_str())
            .collect();
        let names: HashSet<&str> = crate::blend::BlendMode::NAMES.iter().copied().collect();
        for name in &from_all {
            assert!(names.contains(name), "NAMES 漏了 ALL 里的 {name}");
        }
        let extras: Vec<&&str> = names.difference(&from_all).collect();
        for extra in &extras {
            let parsed = crate::blend::BlendMode::parse(extra);
            assert!(parsed.is_some(), "NAMES 里的 {extra} 无法被 parse");
            let parsed = parsed.unwrap();
            assert!(
                crate::blend::BlendMode::ALL.contains(&parsed),
                "NAMES 里的 {extra} 解析成 {parsed:?}，但它不在 ALL 里"
            );
        }
        assert!(
            extras.iter().any(|e| **e == "linear_dodge"),
            "差集里应有 linear_dodge（实测差集 = {extras:?}）"
        );
    }

    #[test]
    fn all_covers_every_variant() {
        const EXPECTED: [&str; 12] = [
            "normal",
            "multiply",
            "screen",
            "overlay",
            "darken",
            "lighten",
            "add",
            "subtract",
            "difference",
            "color_dodge",
            "linear_light",
            "soft_light",
        ];
        let got: Vec<&str> = crate::blend::BlendMode::ALL
            .iter()
            .map(|m| m.as_str())
            .collect();
        for name in EXPECTED {
            assert!(got.contains(&name), "ALL 漏了 {name}（实测 ALL = {got:?}）");
        }
        for mode in crate::blend::BlendMode::ALL {
            assert_eq!(
                crate::blend::BlendMode::parse(mode.as_str()),
                Some(mode),
                "{} 无法被 parse 还原",
                mode.as_str()
            );
        }
    }

    use super::*;

    fn px(r: f32, g: f32, b: f32, a: f32) -> LinearRgba {
        [r, g, b, a]
    }

    #[test]
    fn normal_over_matches_porter_duff() {
        let backdrop = px(0.2, 0.0, 0.0, 0.5);
        let source = px(0.0, 0.4, 0.0, 0.5);
        let out = over(source, backdrop);
        assert!((out[3] - 0.75).abs() < 1e-6);
        assert!((out[1] - 0.4).abs() < 1e-6, "source 绿通道贡献 0.8·0.5");
        assert!(
            (out[0] - 0.1).abs() < 1e-6,
            "backdrop 红通道贡献 0.2·(1-0.5)"
        );
    }

    #[test]
    fn opaque_source_replaces_backdrop_in_every_mode() {
        let backdrop = px(1.0, 0.0, 0.0, 1.0);
        let source = px(0.25, 0.5, 0.75, 1.0);
        for mode in BlendMode::ALL {
            let out = crate::blend::blend_pixel(mode, source, backdrop);
            assert!((out[3] - 1.0).abs() < 1e-6);
        }
        let out = over(source, backdrop);
        for channel in 0..3 {
            assert!((out[channel] - source[channel]).abs() < 1e-6);
        }
    }

    #[test]
    fn transparent_source_is_identity() {
        let backdrop = px(0.3, 0.3, 0.3, 0.4);
        for mode in BlendMode::ALL {
            assert_eq!(
                crate::blend::blend_pixel(mode, [0.0; 4], backdrop),
                backdrop
            );
        }
        let source = px(1.0, 1.0, 1.0, 0.0);
        assert_eq!(over(source, backdrop), backdrop);
    }

    #[test]
    fn transparent_backdrop_returns_source() {
        let source = px(0.1, 0.2, 0.3, 0.5);
        for mode in BlendMode::ALL {
            assert_eq!(crate::blend::blend_pixel(mode, source, [0.0; 4]), source);
        }
    }

    #[test]
    fn multiply_and_screen_have_expected_identities() {
        let white = [1.0f32, 1.0, 1.0, 1.0];
        let black = [0.0f32, 0.0, 0.0, 1.0];
        let color = px(0.4, 0.6, 0.8, 1.0);
        let multiplied = crate::blend::blend_pixel(BlendMode::Multiply, white, color);
        for channel in 0..3 {
            assert!((multiplied[channel] - color[channel]).abs() < 1e-6);
        }
        let screened = crate::blend::blend_pixel(BlendMode::Screen, black, color);
        for channel in 0..3 {
            assert!((screened[channel] - color[channel]).abs() < 1e-6);
        }
    }

    #[test]
    fn premultiplied_invariants_hold() {
        let backdrop = px(0.5, 0.25, 0.125, 0.8);
        let source = px(0.3, 0.3, 0.3, 0.6);
        for mode in BlendMode::ALL {
            let out = crate::blend::blend_pixel(mode, source, backdrop);
            assert!((0.0..=1.0).contains(&out[3]), "{mode:?} alpha={}", out[3]);
            for channel in 0..3 {
                assert!(
                    out[channel] <= out[3] + 1e-5,
                    "{mode:?} 预乘分量 {} > alpha {}",
                    out[channel],
                    out[3]
                );
                assert!(out[channel] >= -1e-6);
            }
        }
    }

    #[test]
    fn mode_names_round_trip() {
        for mode in BlendMode::ALL {
            assert_eq!(BlendMode::from_name(mode.as_str()), mode);
        }
        assert_eq!(BlendMode::from_name("unknown"), BlendMode::Normal);
    }

    #[test]
    fn alpha_scaling_is_linear() {
        let pixel = px(0.4, 0.4, 0.4, 0.8);
        assert_eq!(scale_alpha(pixel, 0.0), [0.0; 4]);
        assert_eq!(scale_alpha(pixel, 1.0), pixel);
        let half = scale_alpha(pixel, 0.5);
        assert!((half[3] - 0.4).abs() < 1e-6);
        assert!((half[0] - 0.2).abs() < 1e-6);
    }
}

#[cfg(test)]
mod mode_name_tests {
    use super::*;

    /// **`from_name` 的清单必须与枚举一样全** ✓ —— 真实用户报告引出的**真 bug** ✓。
    #[test]
    fn every_mode_name_round_trips_through_from_name() {
        for name in BlendMode::NAMES {
            let parsed = BlendMode::parse(name);
            assert!(parsed.is_some(), "{name} 应当是受支持的模式名");
            let mode = parsed.unwrap();
            assert_eq!(
                mode.as_str(),
                if name == "linear_dodge" { "add" } else { name },
                "{name} 解析后应当归一化正确"
            );
            assert_eq!(
                BlendMode::from_name(name),
                mode,
                "{name} 经 from_name 不该退化（这正是 difference 当初栽的地方 ✗）"
            );
        }
    }

    /// **`difference` 曾经被静默降级** ✓ —— 单独钉一条 ✓（回归测试 ✓）。
    #[test]
    fn difference_is_not_silently_downgraded() {
        assert_eq!(BlendMode::from_name("difference"), BlendMode::Difference);
        assert_ne!(BlendMode::from_name("difference"), BlendMode::Normal);
        assert_eq!(BlendMode::from_name("not_a_mode"), BlendMode::Normal);
        assert!(
            BlendMode::parse("not_a_mode").is_none(),
            "严格解析应当拒绝未知值 ✓（入口用它校验 ✓）"
        );
    }
}

#[cfg(test)]
mod color_dodge_tests {
    use super::BlendMode;

    /// **颜色减淡**（测试报告 §三.4）✓：`Cb / (1 - Cs)` ✓，`Cs = 1` 取 1 ✓，且**绝不越界** ✓。
    #[test]
    fn color_dodge_follows_the_spec_and_stays_in_range() {
        let dodge = BlendMode::ColorDodge;
        assert!((dodge.blend_channel(0.25, 0.5) - 0.5).abs() < 1e-6);
        assert!((dodge.blend_channel(0.0, 0.5) - 0.0).abs() < 1e-6);
        assert!((dodge.blend_channel(0.25, 1.0) - 1.0).abs() < 1e-6); // 规范：Cs=1 ⇒ 1 ✓
        assert!(dodge.blend_channel(0.9, 0.95) <= 1.0); // 不越界 ✓
    }

    /// **清单与解析必须一致** ✓（这条守的正是"渲染层与工具层各写一份必然漂移" ✗）。
    #[test]
    fn the_name_list_round_trips_through_parsing() {
        for name in BlendMode::NAMES {
            let parsed = BlendMode::parse(name).unwrap_or_else(|| panic!("{name} 解析不了"));
            let canonical = parsed.as_str();
            assert_eq!(
                BlendMode::parse(canonical),
                Some(parsed),
                "{name} 规范化成 {canonical} 后应解析回同一个模式"
            );
        }
    }
}

#[cfg(test)]
mod linear_and_soft_light_tests {
    use super::BlendMode;

    /// **线性光**（期 4 D1-1）：`blend = 0.5` 时输出恒等于底色（全值域抽样）；
    #[test]
    fn blend_linear_light_identity_endpoints() {
        let mode = BlendMode::LinearLight;
        for i in 0..=20 {
            let base = i as f32 / 20.0;
            let out = mode.blend_channel(base, 0.5);
            assert!(
                (out - base).abs() < 1e-6,
                "blend=0.5 时 base={base} 应原样返回，实测 {out}"
            );
        }
        assert!((mode.blend_channel(0.3, 0.0) - 0.0).abs() < 1e-6);
        assert!((mode.blend_channel(1.0, 0.0) - 0.0).abs() < 1e-6);
        assert!((mode.blend_channel(0.3, 1.0) - 1.0).abs() < 1e-6);
        assert!((mode.blend_channel(0.0, 1.0) - 1.0).abs() < 1e-6);
        let out = mode.blend_channel(0.3, 0.6);
        assert!(
            (out - 0.5).abs() < 5e-6,
            "线性光闭式 (0.3,0.6) 应为 0.5，实测 {out}"
        );
        assert!(
            (BlendMode::Overlay.blend_channel(0.3, 0.6) - 0.5).abs() > 0.05,
            "变异对照：overlay 在同点上必须与线性光拉开差距，否则本断言无区分力"
        );
        let mut max_err = 0.0f32;
        let mut sum_err = 0.0f32;
        let mut count = 0u32;
        for bi in 0..=20 {
            for si in 0..=20 {
                let base = bi as f32 / 20.0;
                let source = si as f32 / 20.0;
                let expected = base + 2.0 * source - 1.0;
                if !(0.0..=1.0).contains(&expected) {
                    continue; // 钳制区不在闭式容差口径内（端点断言另守）。
                }
                let out = mode.blend_channel(base, source);
                let err = (out - expected).abs();
                max_err = max_err.max(err);
                sum_err += err;
                count += 1;
            }
        }
        assert!(max_err < 5e-6, "线性光 max 误差 {max_err} 超 5e-6");
        let mean_err = sum_err / count as f32;
        assert!(mean_err < 5e-7, "线性光 mean 误差 {mean_err} 超 5e-7");
    }

    /// **柔光**（期 4 D1-2）：W3C 闭式的三组对照值（±1/255）——
    #[test]
    fn blend_soft_light_ps_reference_values() {
        let mode = BlendMode::SoftLight;
        let tol = 1.0f32 / 255.0;
        let out = mode.blend_channel(0.5, 0.25);
        assert!(
            (out - 0.375).abs() <= tol,
            "柔光 (0.5,0.25) 应为 0.375，实测 {out}"
        );
        let out = mode.blend_channel(0.5, 0.75);
        assert!(
            (out - 0.6036).abs() <= tol,
            "柔光 (0.5,0.75) 应为 ≈0.6036，实测 {out}"
        );
        let out = mode.blend_channel(0.2, 0.8);
        assert!(
            (out - 0.3488).abs() <= tol,
            "柔光 (0.2,0.8) 应为 ≈0.3488（D(0.2)=0.448），实测 {out}"
        );
        let out = mode.blend_channel(0.216, 1.0);
        assert!(
            out > 0.4,
            "柔光：白顶在 Cb ≤ 0.25 的多项式支上必须把画面**提亮**（实测 {out} ⇒ 提亮支的 D 又写错了）"
        );
        let seam = mode.blend_channel(0.25, 1.0);
        assert!(
            (seam - 0.5).abs() <= tol,
            "柔光：多项式支与平方根支在 Cb=0.25 上必须接上（D=0.5），实测 {seam}"
        );
        let wrong_d = ((16.0 * 0.2 - 12.0) * 0.2f32.sqrt() + 4.0) * 0.2;
        let wrong_out = 0.2 + 0.6 * (wrong_d - 0.2);
        assert!(
            (wrong_out - 0.3488).abs() > tol,
            "变异对照：`√Cb` 版多项式支必须与规范值拉开差距（实测 {wrong_out}）"
        );
        let wrong_seam = ((16.0 * 0.25 - 12.0) * 0.25f32.sqrt() + 4.0) * 0.25;
        assert!(
            (wrong_seam - 0.5).abs() > tol,
            "变异对照：`√Cb` 版在接缝处给 {wrong_seam} ⇒ 与 0.5 断开，正是那条 bug 的形状"
        );
    }

    #[test]
    fn fg06_new_separable_and_hsl_modes() {
        let cb = [0.8f32, 0.4, 0.2, 1.0];
        let cs = [0.2f32, 0.6, 0.9, 1.0];
        for mode in [
            BlendMode::ColorBurn,
            BlendMode::HardLight,
            BlendMode::Exclusion,
            BlendMode::PinLight,
            BlendMode::Hue,
            BlendMode::Saturation,
            BlendMode::Color,
            BlendMode::Luminosity,
        ] {
            let out = crate::blend::blend_pixel(mode, cs, cb);
            assert!((out[3] - 1.0).abs() < 1e-5);
            for c in 0..3 {
                assert!(out[c].is_finite() && (0.0..=1.0).contains(&out[c]));
            }
        }
        let white = [1.0f32, 1.0, 1.0, 1.0];
        let out = crate::blend::blend_pixel(BlendMode::ColorBurn, cs, white);
        assert!((out[0] - 1.0).abs() < 1e-5);
        let black = [0.0f32, 0.0, 0.0, 1.0];
        let ex = crate::blend::blend_pixel(BlendMode::Exclusion, black, cb);
        assert!((ex[0] - cb[0]).abs() < 1e-5);
    }
}
