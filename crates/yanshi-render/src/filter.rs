//! 调整与滤镜内核（设计文档 4.2 / 6.1）。

use crate::buffer::Buffer;
#[cfg(test)]
use crate::color::srgb_decode_extended_fast;
use crate::color::{
    linear_to_srgb, srgb_decode_extended_fast_with_table, srgb_decode_f32_table,
    srgb_encode_extended_fast_with_table, srgb_encode_table, srgb_to_linear, SRGB_ENCODE_LUT_SIZE,
};

#[inline(always)]
fn eval_lut_4097(lut: &[f32; SRGB_ENCODE_LUT_SIZE], v: f32) -> f32 {
    let scaled = v * (SRGB_ENCODE_LUT_SIZE - 1) as f32;
    let idx = (scaled as usize).min(SRGB_ENCODE_LUT_SIZE - 2);
    let frac = scaled - idx as f32;
    lut[idx] + (lut[idx + 1] - lut[idx]) * frac
}
use crate::prng::Prng;
use serde_json::Value;

/// 调整类型（`adjustment_type` 字段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdjustmentKind {
    /// 亮度/对比度。
    BrightnessContrast,
    /// 饱和度。
    Saturation,
    /// 反相。
    Invert,
    /// 色阶（简化：输入黑白点 + gamma）。
    Levels,
    /// 曝光（EV）。
    Exposure,
    /// 白平衡（色温 + 色调）。
    WhiteBalance,
    /// 曲线（单调三次插值）。
    Curves,
    /// 色相/饱和度/明度。
    Hsl,
    /// 色调分离。
    Posterize,
    /// 色彩平衡（阴影/中间调/高光）。
    ColorBalance,
    /// 分离色调。
    SplitToning,
    /// 自然饱和度。
    Vibrance,
    /// 黑白转换（加权灰阶 + 可选着色）。
    BlackAndWhite,
    /// 通道混合器（3×3 矩阵 + 常数）。
    ChannelMixer,
    /// 校准原色（LR 校准面板式：红/绿/蓝原色色相 ± / 饱和度；矩阵见
    CalibratePrimaries,
    /// 渐变映射（按明度在色带间插值）。
    GradientMap,
    /// 阴影/高光恢复。
    ShadowsHighlights,
    /// 可选颜色（PS 相对模式简化版）。
    SelectiveColor,
    /// LUT（.cube 三线性插值）。
    ColorLut,
    /// 红眼消除。
    RedEye,
    /// 降噪（自引导滤波 + √Linear + 亮色分离；照片修图）。
    Denoise,
    /// 镜头校正（径向畸变 + TCA + 暗角；照片修图）。
    Lens,
    /// 透视校正（四角拉正 + 可选镜头畸变合并；照片修图）。
    Perspective,
    /// 去雾（Presence 三件套之一；暗通道先验调整版，大气光在调整层内估计）。
    Dehaze,
    /// 局部对比（Presence 三件套之一；大半径引导滤波细节，负值柔化）。
    Clarity,
    /// 纹理（Presence 三件套之一；小尺度高频细节，负值平滑细纹理）。
    Texture,
}

impl AdjustmentKind {
    /// 由字符串解析。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "brightness_contrast" | "brightness" => Some(Self::BrightnessContrast),
            "saturation" => Some(Self::Saturation),
            "invert" => Some(Self::Invert),
            "levels" => Some(Self::Levels),
            "exposure" => Some(Self::Exposure),
            "white_balance" => Some(Self::WhiteBalance),
            "curves" => Some(Self::Curves),
            "hsl" | "hue_saturation" => Some(Self::Hsl),
            "posterize" => Some(Self::Posterize),
            "color_balance" => Some(Self::ColorBalance),
            "split_toning" => Some(Self::SplitToning),
            "vibrance" | "vibrance_natural" => Some(Self::Vibrance),
            "black_and_white" => Some(Self::BlackAndWhite),
            "channel_mixer" => Some(Self::ChannelMixer),
            "calibrate_primaries" => Some(Self::CalibratePrimaries),
            "gradient_map" => Some(Self::GradientMap),
            "shadows_highlights" => Some(Self::ShadowsHighlights),
            "selective_color" => Some(Self::SelectiveColor),
            "color_lut" => Some(Self::ColorLut),
            "red_eye" => Some(Self::RedEye),
            "denoise" => Some(Self::Denoise),
            "lens" => Some(Self::Lens),
            "perspective" => Some(Self::Perspective),
            "dehaze" => Some(Self::Dehaze),
            "clarity" => Some(Self::Clarity),
            "texture" => Some(Self::Texture),
            _ => None,
        }
    }

    /// 字符串名。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BrightnessContrast => "brightness_contrast",
            Self::Saturation => "saturation",
            Self::Invert => "invert",
            Self::Levels => "levels",
            Self::Exposure => "exposure",
            Self::WhiteBalance => "white_balance",
            Self::Curves => "curves",
            Self::Hsl => "hsl",
            Self::Posterize => "posterize",
            Self::ColorBalance => "color_balance",
            Self::SplitToning => "split_toning",
            Self::Vibrance => "vibrance",
            Self::BlackAndWhite => "black_and_white",
            Self::ChannelMixer => "channel_mixer",
            Self::CalibratePrimaries => "calibrate_primaries",
            Self::GradientMap => "gradient_map",
            Self::ShadowsHighlights => "shadows_highlights",
            Self::SelectiveColor => "selective_color",
            Self::ColorLut => "color_lut",
            Self::RedEye => "red_eye",
            Self::Denoise => "denoise",
            Self::Lens => "lens",
            Self::Perspective => "perspective",
            Self::Dehaze => "dehaze",
            Self::Clarity => "clarity",
            Self::Texture => "texture",
        }
    }

    /// 全部类型。
    pub const ALL: [AdjustmentKind; 26] = [
        Self::BrightnessContrast,
        Self::Saturation,
        Self::Invert,
        Self::Levels,
        Self::Exposure,
        Self::WhiteBalance,
        Self::Curves,
        Self::Hsl,
        Self::Posterize,
        Self::ColorBalance,
        Self::SplitToning,
        Self::Vibrance,
        Self::BlackAndWhite,
        Self::ChannelMixer,
        Self::CalibratePrimaries,
        Self::GradientMap,
        Self::ShadowsHighlights,
        Self::SelectiveColor,
        Self::ColorLut,
        Self::RedEye,
        Self::Denoise,
        Self::Lens,
        Self::Perspective,
        Self::Dehaze,
        Self::Clarity,
        Self::Texture,
    ];

    /// 该调整在子缓冲（分带/区域）渲染时需要的窗口外扩（像素）。
    pub fn padding(&self, params: &Value, canvas: (f64, f64)) -> u32 {
        let frame = (canvas.0 as f32, canvas.1 as f32);
        match self {
            Self::Lens => {
                let lens = LensParams {
                    k1: params.get("k1").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    k2: params.get("k2").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    tca_r: params.get("tca_r").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                    tca_b: params.get("tca_b").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                    vignette_strength: params
                        .get("vignette_strength")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0) as f32,
                    auto_crop: params
                        .get("auto_crop")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                };
                let scale = geo_auto_crop_scale(None, &lens, frame);
                geo_displacement_bound(None, &lens, scale, frame).saturating_add(2)
            }
            Self::Perspective => {
                let Some(quad) = quad_param(params) else {
                    return 0;
                };
                let Some(hom) = unit_square_to_quad(quad) else {
                    return 0;
                };
                let lens = LensParams {
                    k1: params.get("k1").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    k2: params.get("k2").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    auto_crop: params
                        .get("auto_crop")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    ..LensParams::default()
                };
                let scale = geo_auto_crop_scale(Some(quad), &lens, frame);
                geo_displacement_bound(Some(&hom), &lens, scale, frame).saturating_add(2)
            }
            Self::Denoise => {
                let luminance = params
                    .get("luminance")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.5)
                    .clamp(0.0, 1.0) as f32;
                let detail = params
                    .get("detail")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.5)
                    .clamp(0.0, 1.0) as f32;
                let color = params
                    .get("color")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.5)
                    .clamp(0.0, 1.0) as f32;
                let y_reach = if luminance > 0.0 {
                    2 * (1.0 + detail * 8.0).round() as u32
                } else {
                    0
                };
                let c_reach = if color > 0.0 {
                    (color * 12.0).round() as u32
                } else {
                    0
                };
                y_reach.max(c_reach)
            }
            Self::Dehaze => {
                let amount = params.get("amount").and_then(Value::as_f64).unwrap_or(0.0);
                if amount == 0.0 {
                    0
                } else {
                    8
                }
            }
            Self::Clarity => {
                let amount = params.get("amount").and_then(Value::as_f64).unwrap_or(0.0);
                if amount == 0.0 {
                    0
                } else {
                    32
                }
            }
            Self::Texture => {
                let amount = params.get("amount").and_then(Value::as_f64).unwrap_or(0.0);
                if amount == 0.0 {
                    0
                } else {
                    6
                }
            }
            _ => 0,
        }
    }
}

/// **方框模糊半径的硬上限** ✓（2026-10-28，审计 Batch 2）：4096 px ✓。
pub const MAX_BLUR_RADIUS: u32 = 4096;

/// 方框模糊趟数上限 ✓（超过 4 趟在视觉上已无可分辨差别 ✓）。
pub const MAX_BLUR_PASSES: u32 = 4;

/// 高斯模糊 `sigma` 的硬上限 ✓：核半径 = `ceil(3σ)` ⇒ 768 px ✓（常量窗口，不是无界 ✓）。
pub const MAX_BLUR_SIGMA: f32 = 256.0;

/// 动感模糊的 `distance` 上限 ✓（与 `motion_blur` 内部原先的 `clamp(0.0, 512.0)` 同值 ✓）。
pub const MAX_MOTION_DISTANCE: f32 = 512.0;

/// 滤镜类型（`filter_name` 字段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    /// 方框模糊（可多趟近似高斯）。
    BoxBlur,
    /// 高斯模糊（按 sigma 采样，确定性）。
    GaussianBlur,
    /// 亮度/对比度（滤镜形式）。
    BrightnessContrast,
    /// 饱和度。
    Saturation,
    /// 反相。
    Invert,
    /// 动感模糊（方向 + 距离）。
    MotionBlur,
    /// 锐化（非锐化掩模）。
    Sharpen,
    /// 噪点（确定性）。
    Noise,
    /// 暗角。
    Vignette,
    /// 辉光（bloom）。
    Glow,
    /// 局部对比度（clarity）。
    Clarity,
    /// 去雾（暗通道先验，大气光由参数给出）。
    Dehaze,
    /// 胶片颗粒。
    FilmGrain,
    /// **厚涂浮雕（P2 #15）**：alpha 当高度场，法向 + 光源的明度偏置。
    Relief,
    /// **像素化 / 马赛克（FG-07）**：按块求均值填充。
    Pixelate,
    /// **阈值二值化（FG-07）**：按亮度阈值切分黑白。
    Threshold,
    /// **高通滤镜（FG-07）**：`0.5 + (src - blur)`，保留高频纹理。
    HighPass,
    /// **边缘检测（FG-07）**：Sobel 梯度幅值。
    EdgeDetect,
    /// **径向模糊（FG-07）**：沿画布中心方向多点采样缩放模糊。
    RadialBlur,
}

impl FilterKind {
    /// 由字符串解析。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "box_blur" | "blur" => Some(Self::BoxBlur),
            "gaussian_blur" => Some(Self::GaussianBlur),
            "motion_blur" => Some(Self::MotionBlur),
            "sharpen" => Some(Self::Sharpen),
            "noise" => Some(Self::Noise),
            "vignette" => Some(Self::Vignette),
            "glow" => Some(Self::Glow),
            "clarity" => Some(Self::Clarity),
            "dehaze" => Some(Self::Dehaze),
            "film_grain" => Some(Self::FilmGrain),
            "relief" | "emboss" | "impasto" => Some(Self::Relief),
            "brightness_contrast" => Some(Self::BrightnessContrast),
            "saturation" => Some(Self::Saturation),
            "invert" => Some(Self::Invert),
            "pixelate" => Some(Self::Pixelate),
            "threshold" => Some(Self::Threshold),
            "high_pass" => Some(Self::HighPass),
            "edge_detect" => Some(Self::EdgeDetect),
            "radial_blur" => Some(Self::RadialBlur),
            _ => None,
        }
    }

    /// 字符串名。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BoxBlur => "box_blur",
            Self::GaussianBlur => "gaussian_blur",
            Self::MotionBlur => "motion_blur",
            Self::Sharpen => "sharpen",
            Self::Noise => "noise",
            Self::Vignette => "vignette",
            Self::Glow => "glow",
            Self::Clarity => "clarity",
            Self::Dehaze => "dehaze",
            Self::FilmGrain => "film_grain",
            Self::Relief => "relief",
            Self::BrightnessContrast => "brightness_contrast",
            Self::Saturation => "saturation",
            Self::Invert => "invert",
            Self::Pixelate => "pixelate",
            Self::Threshold => "threshold",
            Self::HighPass => "high_pass",
            Self::EdgeDetect => "edge_detect",
            Self::RadialBlur => "radial_blur",
        }
    }

    /// 该滤镜需要的邻域半径（像素）。
    pub fn padding(&self, params: &Value) -> u32 {
        let radius = params
            .get("radius")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .max(0.0)
            .min(MAX_BLUR_RADIUS as f64);
        let sigma = params
            .get("sigma")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .max(0.0)
            .min(f64::from(MAX_BLUR_SIGMA));
        let passes = params
            .get("passes")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, MAX_BLUR_PASSES as u64) as u32;
        let distance = params
            .get("distance")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .max(0.0)
            .min(f64::from(MAX_MOTION_DISTANCE));
        match self {
            Self::BoxBlur => (radius.ceil() as u32).saturating_mul(passes),
            Self::GaussianBlur => (sigma * 3.0).ceil() as u32,
            Self::MotionBlur => (distance / 2.0).ceil() as u32,
            Self::Sharpen => radius.ceil() as u32,
            Self::Glow | Self::Clarity => (radius.ceil() as u32).saturating_mul(2),
            Self::Dehaze => 8,
            Self::FilmGrain => 0,
            Self::Relief | Self::EdgeDetect => 1,
            Self::HighPass => radius.ceil() as u32,
            Self::Pixelate => params
                .get("block_size")
                .and_then(Value::as_u64)
                .unwrap_or(8)
                .clamp(2, 128) as u32,
            Self::RadialBlur => 16,
            _ => 0,
        }
    }
}

fn bw_output(input: [f32; 3], gray: f32, tint: Option<[f32; 3]>, amount: f32) -> [f32; 3] {
    let bw = match tint {
        Some(tint) => [
            (gray * tint[0]).clamp(0.0, 1.0),
            (gray * tint[1]).clamp(0.0, 1.0),
            (gray * tint[2]).clamp(0.0, 1.0),
        ],
        None => {
            let gray = gray.clamp(0.0, 1.0);
            [gray, gray, gray]
        }
    };
    let mut out = input;
    for i in 0..3 {
        out[i] = input[i] * (1.0 - amount) + bw[i] * amount;
    }
    out
}

/// **8 色档黑白混合**（D2-2b）：在现行 RGB 三权灰度上，再按色相档权重缩放。
pub fn black_and_white_with_ranges(
    buffer: &mut Buffer,
    weights: [f32; 3],
    tint: Option<[f32; 3]>,
    amount: f32,
    ranges: &[f32; 8],
) {
    let amount = amount.clamp(0.0, 1.0);
    if amount <= 0.0 {
        return;
    }
    let clamped: [f32; 8] = std::array::from_fn(|i| ranges[i].clamp(0.0, 2.0));
    for_each_straight_color(buffer, |color| {
        let input = *color;
        let mut gray = weights[0] * input[0] + weights[1] * input[1] + weights[2] * input[2];
        if input[0] != input[1] || input[1] != input[2] {
            let enc = crate::simd::srgb_encode_rgb_fast(input);
            let (h, s, _) = hsl_decompose(&enc);
            if s > 0.0 {
                let (lo, hi, w1) = hsl_range_pair_bounded((h * 360.0).clamp(0.0, 359.99997));
                let band_mix = (1.0 - w1) * clamped[lo] + w1 * clamped[hi];
                gray *= 1.0 + s * (band_mix - 1.0);
            }
        }
        *color = bw_output(input, gray, tint, amount);
    });
}

/// **黑白转换**：`gray = Σ w·c`（权重由参数给、缺省 Rec709），可选 `tint` 着色
pub fn black_and_white(
    buffer: &mut Buffer,
    weights: [f32; 3],
    tint: Option<[f32; 3]>,
    amount: f32,
) {
    let amount = amount.clamp(0.0, 1.0);
    if amount <= 0.0 {
        return;
    }
    for_each_straight_color(buffer, |color| {
        let input = *color;
        let gray = weights[0] * color[0] + weights[1] * color[1] + weights[2] * color[2];
        *color = bw_output(input, gray, tint, amount);
    });
}

/// **通道混合器**：`out_i = Σ_j M[i][j]·in_j + K[i]`，输出钳制 [0,1]。
pub fn channel_mixer(buffer: &mut Buffer, matrix: [[f32; 3]; 3], constants: [f32; 3]) {
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::channel_mixer_row(band, matrix, constants);
    });
}

/// **渐变映射**：以线性 Rec709 明度为横坐标，在 `stops`（[位置, 颜色]，位置 0..1）
pub fn gradient_map(buffer: &mut Buffer, stops: &[(f32, [f32; 3])]) {
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    const LUT_N: usize = 1025;
    let fallback = [(0.0, [0.0, 0.0, 0.0]), (1.0, [1.0, 1.0, 1.0])];
    let stops: &[(f32, [f32; 3])] = if stops.len() >= 2 { stops } else { &fallback };
    let lut: [[f32; 3]; LUT_N] =
        std::array::from_fn(|i| gradient_sample(stops, i as f32 * (1.0 / (LUT_N - 1) as f32)));
    for_each_straight_color(buffer, |color| {
        let luma = (LUMA[0] * color[0] + LUMA[1] * color[1] + LUMA[2] * color[2]).clamp(0.0, 1.0);
        let scaled = luma * (LUT_N - 1) as f32;
        let idx = (scaled as usize).min(LUT_N - 2);
        let frac = scaled - idx as f32;
        let c0 = lut[idx];
        let c1 = lut[idx + 1];
        *color = [
            c0[0] + (c1[0] - c0[0]) * frac,
            c0[1] + (c1[1] - c0[1]) * frac,
            c0[2] + (c1[2] - c0[2]) * frac,
        ];
    });
}

fn gradient_sample(stops: &[(f32, [f32; 3])], x: f32) -> [f32; 3] {
    let first = stops[0];
    if x <= first.0 {
        return first.1;
    }
    for window in stops.windows(2) {
        let (p0, c0) = window[0];
        let (p1, c1) = window[1];
        if x <= p1 {
            let span = (p1 - p0).max(f32::EPSILON);
            let t = ((x - p0) / span).clamp(0.0, 1.0);
            return [
                c0[0] + (c1[0] - c0[0]) * t,
                c0[1] + (c1[1] - c0[1]) * t,
                c0[2] + (c1[2] - c0[2]) * t,
            ];
        }
    }
    stops[stops.len() - 1].1
}

#[cfg(test)]
const SHADOWS_HIGHLIGHTS_KNEE_R0: f32 = 1.5;
#[cfg(test)]
const SHADOWS_HIGHLIGHTS_KNEE_GMAX: f32 = 2.2;

#[cfg(test)]
fn soft_knee_gap(ratio: f32) -> f32 {
    if ratio <= SHADOWS_HIGHLIGHTS_KNEE_R0 {
        ratio
    } else {
        let excess = ratio - SHADOWS_HIGHLIGHTS_KNEE_R0;
        let span = SHADOWS_HIGHLIGHTS_KNEE_GMAX - SHADOWS_HIGHLIGHTS_KNEE_R0;
        SHADOWS_HIGHLIGHTS_KNEE_R0 + (excess * span) / (excess + span)
    }
}

#[cfg(test)]
const SHADOWS_HIGHLIGHTS_MAGENTA_M0: f32 = 0.005;

#[cfg(test)]
#[inline(always)]
fn magenta_gap_factor(m: f32) -> f32 {
    if m <= 0.0 {
        1.0
    } else {
        let x = m * (1.0 / SHADOWS_HIGHLIGHTS_MAGENTA_M0);
        1.0 / (1.0 + x * x)
    }
}

/// **阴影/高光恢复**：`shadows`／`highlights` 各 -1..1，0 = 不动（恒等 ✓）。
pub fn shadows_highlights(buffer: &mut Buffer, shadows: f32, highlights: f32) {
    let shadows = shadows.clamp(-1.0, 1.0);
    let highlights = highlights.clamp(-1.0, 1.0);
    if shadows == 0.0 && highlights == 0.0 {
        return;
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::shadows_highlights_row(band, shadows, highlights);
    });
}

#[cfg(test)]
fn toward(amount: f32, weight: f32, value: f32) -> f32 {
    let room = if amount >= 0.0 { 1.0 - value } else { value };
    amount * weight * room * 0.5
}

/// **可选颜色**的 9 个色类名（参数 `adjust` 的键；工具层校验与渲染层共用 ⇒ 只此一处 ✓）。
pub const SELECTIVE_COLOR_RANGES: [&str; 9] = [
    "reds", "yellows", "greens", "cyans", "blues", "magentas", "whites", "neutrals", "blacks",
];

const SRGB_TO_PROPHOTO: [[f32; 3]; 3] = [
    [0.529_201, 0.330_110, 0.140_653],
    [0.098_394, 0.873_509, 0.028_148],
    [0.016_861, 0.117_561, 0.864_617],
];

#[cfg(test)]
fn mat3_apply(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn mat3_inverse(m: &[[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let (a, b, c) = (m[0][0], m[0][1], m[0][2]);
    let (d, e, f) = (m[1][0], m[1][1], m[1][2]);
    let (g, h, i) = (m[2][0], m[2][1], m[2][2]);
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-12 {
        return None;
    }
    let s = 1.0 / det;
    Some([
        [
            (e * i - f * h) * s,
            (c * h - b * i) * s,
            (b * f - c * e) * s,
        ],
        [
            (f * g - d * i) * s,
            (a * i - c * g) * s,
            (c * d - a * f) * s,
        ],
        [
            (d * h - e * g) * s,
            (b * g - a * h) * s,
            (a * e - b * d) * s,
        ],
    ])
}

#[cfg(test)]
fn melissa_encode(color: [f32; 3]) -> [f32; 3] {
    let pp = mat3_apply(&SRGB_TO_PROPHOTO, color);
    [
        crate::color::srgb_encode_extended_fast(pp[0]),
        crate::color::srgb_encode_extended_fast(pp[1]),
        crate::color::srgb_encode_extended_fast(pp[2]),
    ]
}

#[cfg(test)]
fn melissa_decode(d: [f32; 3], inverse: &[[f32; 3]; 3]) -> [f32; 3] {
    let pp = [
        srgb_decode_extended_fast(d[0]),
        srgb_decode_extended_fast(d[1]),
        srgb_decode_extended_fast(d[2]),
    ];
    mat3_apply(inverse, pp)
}

#[cfg(test)]
const SELECTIVE_COLOR_WHITES_FLOOR: f32 = 0.20;

#[cfg(test)]
fn selective_weights(d: [f32; 3]) -> [f32; 9] {
    let max = d[0].max(d[1]).max(d[2]);
    let min = d[0].min(d[1]).min(d[2]);
    let span = max - min;
    let mut hue = [0.0f32; 9];
    if span > 1e-6 {
        let med = d[0] + d[1] + d[2] - max - min;
        let primary = if d[0] == max {
            0
        } else if d[1] == max {
            2
        } else {
            4
        };
        let dual = if d[2] == min {
            1
        } else if d[0] == min {
            3
        } else {
            5
        };
        hue[primary] = (max - med) / span;
        hue[dual] = (med - min) / span;
    }
    let lightness = (max + min) / 2.0;
    let blacks = ((0.375 - lightness) / 0.125).clamp(0.0, 1.0);
    let whites = ((lightness - 0.625) / 0.125).clamp(0.0, 1.0);
    let neutrals = 1.0 - blacks - whites;
    let q = (span / 0.08).clamp(0.0, 1.0);
    let w6 = whites * (1.0 - q).max(SELECTIVE_COLOR_WHITES_FLOOR);
    let w7 = neutrals * (1.0 - q);
    let w8 = blacks * (1.0 - q);
    let hue_share = (1.0 - w6 - w7 - w8).max(0.0);
    let mut w = [0.0f32; 9];
    for (i, h) in hue.iter().enumerate() {
        w[i] = h * hue_share;
    }
    w[6] = w6;
    w[7] = w7;
    w[8] = w8;
    w
}

#[cfg(test)]
#[inline(always)]
fn selective_apply_display_masked(
    d: [f32; 3],
    ranges: &[[f32; 4]; 9],
    active_mask: u16,
) -> [f32; 3] {
    let max = d[0].max(d[1]).max(d[2]);
    let min = d[0].min(d[1]).min(d[2]);
    let span = max - min;
    let lightness = (max + min) * 0.5;
    let blacks = ((0.375 - lightness) * 8.0).clamp(0.0, 1.0);
    let whites = ((lightness - 0.625) * 8.0).clamp(0.0, 1.0);
    let neutrals = 1.0 - blacks - whites;
    let q = (span * 12.5).clamp(0.0, 1.0);
    let w6 = whites * (1.0 - q).max(SELECTIVE_COLOR_WHITES_FLOOR);
    let w7 = neutrals * (1.0 - q);
    let w8 = blacks * (1.0 - q);
    let hue_share = (1.0 - w6 - w7 - w8).max(0.0);

    let mut o0 = 0.0f32;
    let mut o1 = 0.0f32;
    let mut o2 = 0.0f32;
    let mut o3 = 0.0f32;

    if (active_mask & 0x3f) != 0 && span > 1e-6 && hue_share > 0.0 {
        let med = d[0] + d[1] + d[2] - max - min;
        let primary = if d[0] == max {
            0
        } else if d[1] == max {
            2
        } else {
            4
        };
        let dual = if d[2] == min {
            1
        } else if d[0] == min {
            3
        } else {
            5
        };
        let inv_span = hue_share / span;
        if (active_mask & (1 << primary)) != 0 {
            let wp = (max - med) * inv_span;
            let r = &ranges[primary];
            o0 += r[0] * wp;
            o1 += r[1] * wp;
            o2 += r[2] * wp;
            o3 += r[3] * wp;
        }
        if (active_mask & (1 << dual)) != 0 {
            let wd = (med - min) * inv_span;
            let r = &ranges[dual];
            o0 += r[0] * wd;
            o1 += r[1] * wd;
            o2 += r[2] * wd;
            o3 += r[3] * wd;
        }
    }
    if (active_mask & (1 << 6)) != 0 && w6 != 0.0 {
        let r = &ranges[6];
        o0 += r[0] * w6;
        o1 += r[1] * w6;
        o2 += r[2] * w6;
        o3 += r[3] * w6;
    }
    if (active_mask & (1 << 7)) != 0 && w7 != 0.0 {
        let r = &ranges[7];
        o0 += r[0] * w7;
        o1 += r[1] * w7;
        o2 += r[2] * w7;
        o3 += r[3] * w7;
    }
    if (active_mask & (1 << 8)) != 0 && w8 != 0.0 {
        let r = &ranges[8];
        o0 += r[0] * w8;
        o1 += r[1] * w8;
        o2 += r[2] * w8;
        o3 += r[3] * w8;
    }
    if o0 == 0.0 && o1 == 0.0 && o2 == 0.0 && o3 == 0.0 {
        return d;
    }
    let mut cmyk = rgb_to_cmyk_with_max(d, max);
    if o0 != 0.0 {
        let v = cmyk[0];
        let room = if o0 >= 0.0 { 1.0 - v } else { v };
        cmyk[0] = (v + o0 * room).clamp(0.0, 1.0);
    }
    if o1 != 0.0 {
        let v = cmyk[1];
        let room = if o1 >= 0.0 { 1.0 - v } else { v };
        cmyk[1] = (v + o1 * room).clamp(0.0, 1.0);
    }
    if o2 != 0.0 {
        let v = cmyk[2];
        let room = if o2 >= 0.0 { 1.0 - v } else { v };
        cmyk[2] = (v + o2 * room).clamp(0.0, 1.0);
    }
    if o3 != 0.0 {
        let v = cmyk[3];
        let room = if o3 >= 0.0 { 1.0 - v } else { v };
        cmyk[3] = (v + o3 * room).clamp(0.0, 1.0);
    }
    cmyk_to_rgb_display(cmyk)
}

#[cfg(test)]
fn selective_apply_display(d: [f32; 3], ranges: &[[f32; 4]; 9]) -> [f32; 3] {
    let mut mask = 0u16;
    for (i, r) in ranges.iter().enumerate() {
        if *r != [0.0; 4] {
            mask |= 1 << i;
        }
    }
    selective_apply_display_masked(d, ranges, mask)
}

/// **可选颜色**（**期 3 A3：全面显示空间重写，原地替换旧线性硬分类版**）。
pub fn selective_color(buffer: &mut Buffer, ranges: &[[f32; 4]; 9]) {
    let mut active_mask = 0u16;
    for (i, range) in ranges.iter().enumerate() {
        if *range != [0.0; 4] {
            active_mask |= 1 << i;
        }
    }
    if active_mask == 0 {
        return;
    }
    let inverse = mat3_inverse(&SRGB_TO_PROPHOTO)
        .expect("SRGB_TO_PROPHOTO 是常量矩阵且可逆（由 melissa 往返测试钉死）");
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::selective_color_row(band, ranges, active_mask, &SRGB_TO_PROPHOTO, &inverse);
    });
}

#[cfg(test)]
fn rgb_to_cmyk(color: [f32; 3]) -> [f32; 4] {
    rgb_to_cmyk_with_max(color, color[0].max(color[1]).max(color[2]))
}

#[cfg(test)]
#[inline(always)]
fn rgb_to_cmyk_with_max(color: [f32; 3], max: f32) -> [f32; 4] {
    let k = 1.0 - max;
    if k >= 1.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let inv_denom = 1.0 / (1.0 - k);
    [
        (max - color[0]) * inv_denom,
        (max - color[1]) * inv_denom,
        (max - color[2]) * inv_denom,
        k,
    ]
}

#[cfg(test)]
fn cmyk_to_rgb_display(cmyk: [f32; 4]) -> [f32; 3] {
    let keep = 1.0 - cmyk[3];
    [
        (1.0 - cmyk[0]) * keep,
        (1.0 - cmyk[1]) * keep,
        (1.0 - cmyk[2]) * keep,
    ]
}

/// **颜色 LUT**（纯函数 ✓，不碰文件系统）：`table` 为 `size³ × 3` 扁平表、
pub fn color_lut(buffer: &mut Buffer, size: u32, table: &[f32]) {
    let size = size as usize;
    if size < 2 || table.len() != size * size * size * 3 {
        return;
    }
    let scale = (size - 1) as f32;
    let max_lo = size - 2;
    let y_stride = size * 3;
    let z_stride = size * size * 3;
    for_each_straight_color(buffer, |color| {
        *color = lut_sample_fast(table, scale, max_lo, y_stride, z_stride, *color);
    });
}

#[inline(always)]
fn lut_sample_fast(
    table: &[f32],
    scale: f32,
    max_lo: usize,
    y_stride: usize,
    z_stride: usize,
    color: [f32; 3],
) -> [f32; 3] {
    let pr = color[0].clamp(0.0, 1.0) * scale;
    let pg = color[1].clamp(0.0, 1.0) * scale;
    let pb = color[2].clamp(0.0, 1.0) * scale;
    let r0 = (pr as usize).min(max_lo);
    let g0 = (pg as usize).min(max_lo);
    let b0 = (pb as usize).min(max_lo);
    let fr = pr - r0 as f32;
    let fg = pg - g0 as f32;
    let fb = pb - b0 as f32;

    let i000 = b0 * z_stride + g0 * y_stride + r0 * 3;
    crate::simd::lut_trilinear_sample(table, i000, y_stride, z_stride, fr, fg, fb)
}

/// 亮度/对比度（**期 3 A1：显示空间枢轴口径，原地替换旧线性口径**）。
pub fn brightness_contrast(buffer: &mut Buffer, brightness: f32, contrast: f32) {
    if brightness == 0.0 && contrast == 1.0 {
        return;
    }
    let b_shift = brightness * 0.5 - 0.5;
    let map_exact = |v: f32| -> f32 {
        let d = crate::color::srgb_encode_extended(v);
        let shifted = (d + b_shift) * contrast + 0.5;
        crate::color::srgb_decode_extended(shifted)
    };
    let lut: [f32; SRGB_ENCODE_LUT_SIZE] =
        std::array::from_fn(|i| map_exact(i as f32 * (1.0 / (SRGB_ENCODE_LUT_SIZE - 1) as f32)));
    let map_ch = |v: f32| -> f32 {
        if (0.0..=1.0).contains(&v) {
            eval_lut_4097(&lut, v)
        } else {
            map_exact(v)
        }
    };
    for_each_straight_color(buffer, |c| {
        let lum_in = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let [r_out, g_out, b_out] = if (0.0..=1.0).contains(&c[0])
            && (0.0..=1.0).contains(&c[1])
            && (0.0..=1.0).contains(&c[2])
        {
            crate::simd::eval_lut_4097_rgb(&lut, *c)
        } else {
            [map_ch(c[0]), map_ch(c[1]), map_ch(c[2])]
        };
        if lum_in > 0.0 {
            let lum_out = 0.2126 * r_out + 0.7152 * g_out + 0.0722 * b_out;
            let ratio = (lum_out / lum_in).max(0.0);
            *c = [c[0] * ratio, c[1] * ratio, c[2] * ratio];
        } else {
            *c = [r_out, g_out, b_out];
        }
    });
}

/// 饱和度（`amount`：0 = 灰度，1 = 不变，>1 增强）。
pub fn saturation(buffer: &mut Buffer, amount: f32) {
    let amount = amount.max(0.0);
    if amount == 1.0 {
        return;
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::saturation_row(band, amount);
    });
}

/// 反相（在线性光空间取补）。
pub fn invert(buffer: &mut Buffer) {
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::invert_rgb_row(band);
    });
}

/// 色阶：`black`/`white` 为输入黑白点（`0..1`），`gamma` 为中间调。
pub fn levels_channel(buffer: &mut Buffer, black: f32, white: f32, gamma: f32, channel: &str) {
    let black = black.clamp(0.0, 0.999);
    let white = white.clamp(black + 1e-3, 1.0);
    let inv_span = 1.0 / (white - black);
    let inverse_gamma = 1.0 / gamma.max(1e-3);
    let map_exact = |value: f32| {
        let display = linear_to_srgb(value);
        let normalized = ((display - black) * inv_span).clamp(0.0, 1.0);
        srgb_to_linear(libm::powf(normalized, inverse_gamma))
    };
    let black_linear = srgb_to_linear(black);
    let white_linear = srgb_to_linear(white);
    let lut: [f32; SRGB_ENCODE_LUT_SIZE] =
        std::array::from_fn(|i| map_exact(i as f32 * (1.0 / (SRGB_ENCODE_LUT_SIZE - 1) as f32)));
    let map = |value: f32| {
        if value <= black_linear {
            0.0
        } else if value >= white_linear {
            1.0
        } else {
            eval_lut_4097(&lut, value)
        }
    };
    match channel {
        "r" => for_each_straight_color(buffer, |color| color[0] = map(color[0])),
        "g" => for_each_straight_color(buffer, |color| color[1] = map(color[1])),
        "b" => for_each_straight_color(buffer, |color| color[2] = map(color[2])),
        _ => for_each_straight_color(buffer, |color| {
            color[0] = map(color[0]);
            color[1] = map(color[1]);
            color[2] = map(color[2]);
        }),
    }
}

/// 色阶（三通道同时）。
pub fn levels(buffer: &mut Buffer, black: f32, white: f32, gamma: f32) {
    levels_channel(buffer, black, white, gamma, "rgb");
}

/// 自然饱和度：**低饱和**像素提升更强，高饱和像素几乎不动（避免过饱和与色偏）。
pub fn vibrance(buffer: &mut Buffer, amount: f32) {
    let amount = amount.clamp(0.0, 2.0);
    if amount <= 0.0 {
        return;
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::vibrance_row(band, amount);
    });
}

/// 胶片颗粒：按文档坐标 + `seed` 生成的确定性颗粒，颗粒尺寸可分块（`size` 像素见方）。
pub fn film_grain(buffer: &mut Buffer, amount: f32, size: u32, seed: u64) {
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    let amount = amount.clamp(0.0, 1.0);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if amount <= 0.0 || w == 0 || h == 0 {
        return;
    }
    let size = size.clamp(1, 8) as i64;
    let origin = buffer.bbox();
    let ox = origin.x as i64;
    let oy = origin.y as i64;
    let scale = amount * 0.25;
    let row_len = w * 4;
    let first_rem = (size - ox.rem_euclid(size)) as usize;
    let start_bx = ox.div_euclid(size) as u64;
    let block_w = size as usize;
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let block_y = (oy + (y0 + ry) as i64).div_euclid(size) as u64;
            let row_hash = block_y.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut cur_bx = start_bx;
            let mut x = 0usize;
            let mut seg_len = first_rem.min(w);
            while x < w {
                let grain_scale =
                    Prng::derive(seed, row_hash.wrapping_add(cur_bx)).signed() * scale;
                let seg = &mut row[x * 4..(x + seg_len) * 4];
                for p in seg.chunks_exact_mut(4) {
                    let alpha = p[3];
                    if alpha == 0.0 {
                        continue;
                    }
                    let delta = if alpha == 1.0 {
                        let luma =
                            (LUMA[0] * p[0] + LUMA[1] * p[1] + LUMA[2] * p[2]).clamp(0.0, 1.0);
                        let centered = 2.0 * luma - 1.0;
                        grain_scale * (1.0 - centered * centered)
                    } else {
                        let inv_a = 1.0 / alpha.max(1e-3);
                        let luma = ((LUMA[0] * p[0] + LUMA[1] * p[1] + LUMA[2] * p[2]) * inv_a)
                            .clamp(0.0, 1.0);
                        let centered = 2.0 * luma - 1.0;
                        grain_scale * (1.0 - centered * centered) * alpha
                    };
                    p[0] += delta;
                    p[1] += delta;
                    p[2] += delta;
                }
                x += seg_len;
                cur_bx = cur_bx.wrapping_add(1);
                seg_len = block_w.min(w - x);
            }
        }
    });
}

/// 色彩平衡（**期 3 A2：显示空间施加 + Y' 分档 + amount，原地替换**）。
pub fn color_balance(
    buffer: &mut Buffer,
    shadows: [f32; 3],
    midtones: [f32; 3],
    highlights: [f32; 3],
    amount: f32,
) {
    if amount <= 0.0 || (shadows == [0.0; 3] && midtones == [0.0; 3] && highlights == [0.0; 3]) {
        return;
    }
    let scale = 0.25 * amount;
    let prep = |value: f32| value.clamp(-1.0, 1.0) * scale;
    let shadows = shadows.map(prep);
    let midtones = midtones.map(prep);
    let highlights = highlights.map(prep);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::color_balance_row(band, shadows, midtones, highlights);
    });
}

/// 分离色调：阴影与高光分别着色，`balance` 移动分界点，`amount` 控制总强度。
pub fn split_toning(
    buffer: &mut Buffer,
    shadows: [f32; 3],
    highlights: [f32; 3],
    balance: f32,
    amount: f32,
) {
    let amount = amount.clamp(0.0, 1.0);
    if amount <= 0.0 {
        return;
    }
    let shadows = shadows.map(|value| value.clamp(-1.0, 1.0) * amount);
    let highlights = highlights.map(|value| value.clamp(-1.0, 1.0) * amount);
    let lo = 0.25 + balance.clamp(-1.0, 1.0) * 0.25;
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::split_toning_row(band, shadows, highlights, lo);
    });
}

/// **红眼消除** ✓：只动「红眼型」像素 ⇒ 把 R 压向 max(G,B) ✓。
pub fn red_eye(buffer: &mut Buffer, strength: f32, threshold: f32) {
    let strength = strength.clamp(0.0, 1.0);
    let threshold = threshold.clamp(0.5, 10.0);
    if strength <= 0.0 {
        return;
    }
    let inv_threshold = 1.0 / threshold;
    for_each_straight_color(buffer, |color| {
        let (r, g, b) = (color[0], color[1], color[2]);
        let denom = g + b + 1e-4;
        if r > threshold * denom {
            let redness = r / denom;
            let weight = ((redness - threshold) * inv_threshold).min(1.0);
            color[0] = r + strength * weight * (g.max(b) - r);
        }
    });
}

/// 色调分离：把每个直通通道量化到 `levels` 个台阶。
pub fn posterize(buffer: &mut Buffer, levels: u32) {
    let levels = levels.clamp(2, 64);
    let steps = (levels - 1) as f32;
    let inv_steps = 1.0 / steps;
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::posterize_row(band, steps, inv_steps);
    });
}

#[inline(always)]
fn hsl_decompose(color: &[f32; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (color[0], color[1], color[2]);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let chroma = max - min;
    let l = (max + min) * 0.5;
    let h = if chroma <= 0.0 {
        0.0
    } else {
        let inv_c = 1.0 / chroma;
        let seg = if max == r {
            let s = (g - b) * inv_c;
            if s < 0.0 {
                s + 6.0
            } else {
                s
            }
        } else if max == g {
            (b - r) * inv_c + 2.0
        } else {
            (r - g) * inv_c + 4.0
        };
        seg * (1.0 / 6.0)
    };
    let s = if l <= 0.0 || l >= 1.0 {
        0.0
    } else {
        chroma / (1.0 - (2.0 * l - 1.0).abs())
    };
    (h, s, l)
}

#[inline(always)]
fn hsl_compose(h: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h6 = h * 6.0;
    let sector = h6 as u32;
    let f = h6 - sector as f32;
    let x = if (sector & 1) == 0 {
        c * f
    } else {
        c * (1.0 - f)
    };
    let m = l - c * 0.5;
    let (r1, g1, b1) = match sector {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    ]
}

/// HSL 调整：色相旋转（度）+ 饱和度倍率 + 明度偏移。
pub fn hsl(buffer: &mut Buffer, hue_degrees: f32, saturation: f32, lightness: f32) {
    let hue_shift = hue_degrees.clamp(-360.0, 360.0) / 360.0;
    let saturation = saturation.clamp(0.0, 8.0);
    let lightness = lightness.clamp(-1.0, 1.0);
    if hue_shift == 0.0 && saturation == 1.0 && lightness == 0.0 {
        return;
    }
    for_each_straight_color(buffer, |color| {
        let (h, s, l) = hsl_decompose(color);
        let l_out = (l + lightness).clamp(0.0, 1.0);
        if s == 0.0 || saturation == 0.0 {
            *color = [l_out, l_out, l_out];
            return;
        }
        let mut h = h + hue_shift;
        h -= h.floor();
        let s_out = (s * saturation).clamp(0.0, 1.0);
        *color = hsl_compose(h, s_out, l_out);
    });
}

/// **逐通道 HSL 的 8 个色档名**（固定白名单；工具层校验与渲染层共用 ⇒ 只此一处）。
pub const HSL_RANGE_NAMES: [&str; 8] = [
    "reds", "oranges", "yellows", "greens", "aquas", "blues", "purples", "magentas",
];

/// 单档偏移（期 4 D2-3）：`hue` 为度（加性）；`saturation` / `lightness` 为
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HslRangeOffset {
    /// 色相偏移（度，加性）。
    pub hue: f32,
    /// 饱和度偏移（百分比，以因子 `(1 + saturation/100)` 乘）。
    pub saturation: f32,
    /// 明度偏移（百分比，以 `lightness/100` 加性偏移）。
    pub lightness: f32,
}

#[inline(always)]
fn hsl_range_pair_bounded(h: f32) -> (usize, usize, f32) {
    if h < 180.0 {
        if h < 60.0 {
            if h < 30.0 {
                (0, 1, h * (1.0 / 30.0))
            } else {
                (1, 2, (h - 30.0) * (1.0 / 30.0))
            }
        } else if h < 120.0 {
            (2, 3, (h - 60.0) * (1.0 / 60.0))
        } else {
            (3, 4, (h - 120.0) * (1.0 / 60.0))
        }
    } else if h < 280.0 {
        if h < 240.0 {
            (4, 5, (h - 180.0) * (1.0 / 60.0))
        } else {
            (5, 6, (h - 240.0) * (1.0 / 40.0))
        }
    } else if h < 315.0 {
        (6, 7, (h - 280.0) * (1.0 / 35.0))
    } else {
        (7, 0, (h - 315.0) * (1.0 / 45.0))
    }
}

/// **逐通道 HSL**（期 4 D2-3）：在**显示编码空间**分类与运算（照
pub fn hsl_with_ranges(
    buffer: &mut Buffer,
    hue_degrees: f32,
    saturation: f32,
    lightness: f32,
    ranges: &[HslRangeOffset; 8],
) {
    let hue_shift = hue_degrees.clamp(-360.0, 360.0) / 360.0;
    let saturation = saturation.clamp(0.0, 8.0);
    let lightness = lightness.clamp(-1.0, 1.0);
    let clamped: [(f32, f32, f32); 8] = std::array::from_fn(|i| {
        (
            ranges[i].hue.clamp(-180.0, 180.0) * (1.0 / 360.0),
            ranges[i].saturation.clamp(-100.0, 100.0) * 0.01,
            ranges[i].lightness.clamp(-100.0, 100.0) * 0.01,
        )
    });
    if hue_shift == 0.0
        && saturation == 1.0
        && lightness == 0.0
        && clamped
            .iter()
            .all(|&(dh, ds, dl)| dh == 0.0 && ds == 0.0 && dl == 0.0)
    {
        return;
    }
    for_each_straight_color(buffer, |color| {
        let enc = crate::simd::srgb_encode_rgb_fast(*color);
        let (h, s, l) = hsl_decompose(&enc);
        let (lo, hi, w1) = hsl_range_pair_bounded((h * 360.0).clamp(0.0, 359.99997));
        let w0 = 1.0 - w1;
        let c0 = clamped[lo];
        let c1 = clamped[hi];
        let range_hue_turn = w0 * c0.0 + w1 * c1.0;
        let range_sat_delta = w0 * c0.1 + w1 * c1.1;
        let range_light = w0 * c0.2 + w1 * c1.2;
        if hue_shift == 0.0
            && saturation == 1.0
            && lightness == 0.0
            && range_hue_turn == 0.0
            && range_sat_delta == 0.0
            && range_light == 0.0
        {
            return;
        }
        let mut h_new = h + hue_shift + range_hue_turn;
        h_new -= h_new.floor();
        let s_new = (s * saturation * (1.0 + range_sat_delta)).clamp(0.0, 1.0);
        let l_new = (l + lightness + range_light).clamp(0.0, 1.0);
        let composed = hsl_compose(h_new, s_new, l_new);
        *color = crate::simd::srgb_decode_rgb_fast(composed);
    });
}

/// 曝光：线性光下按 EV 整体缩放（`2^ev`）。
pub fn exposure(buffer: &mut Buffer, ev: f32) {
    let ev = ev.clamp(-10.0, 10.0);
    if ev == 0.0 {
        return;
    }
    let factor = libm::powf(2.0, ev);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::scale_rgb_clamp_row(band, [factor, factor, factor]);
    });
}

/// 白平衡：`temperature` 正=暖（红升蓝降），`tint` 正=品红（绿降）。
pub fn white_balance(buffer: &mut Buffer, temperature: f32, tint: f32) {
    let temperature = temperature.clamp(-1.0, 1.0);
    let tint = tint.clamp(-1.0, 1.0);
    if temperature == 0.0 && tint == 0.0 {
        return;
    }
    let warm = 0.35 * temperature;
    let magenta = 0.15 * tint;
    let r_mul = 1.0 + warm + magenta;
    let g_mul = 1.0 - magenta;
    let b_mul = 1.0 - warm + magenta;
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::scale_rgb_clamp_row(band, [r_mul, g_mul, b_mul]);
    });
}

struct MonotoneCurve {
    points: Vec<(f32, f32)>,
    tangents: Vec<f32>,
}

impl MonotoneCurve {
    fn new(points: &[(f32, f32)]) -> Self {
        let mut sorted: Vec<(f32, f32)> = points.to_vec();
        sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let n = sorted.len();
        let mut slopes = vec![0.0f32; n.saturating_sub(1)];
        let mut tangents = vec![0.0f32; n];
        if n >= 2 {
            for i in 0..n - 1 {
                let dx = (sorted[i + 1].0 - sorted[i].0).max(1e-6);
                slopes[i] = (sorted[i + 1].1 - sorted[i].1) / dx;
            }
            tangents[0] = slopes[0];
            tangents[n - 1] = slopes[n - 2];
            for i in 1..n - 1 {
                if slopes[i - 1] * slopes[i] <= 0.0 {
                    tangents[i] = 0.0;
                } else {
                    tangents[i] = (slopes[i - 1] + slopes[i]) / 2.0;
                }
            }
            for i in 0..n - 1 {
                if slopes[i].abs() < 1e-9 {
                    tangents[i] = 0.0;
                    tangents[i + 1] = 0.0;
                    continue;
                }
                let a = tangents[i] / slopes[i];
                let b = tangents[i + 1] / slopes[i];
                if a < 0.0 {
                    tangents[i] = 0.0;
                }
                if b < 0.0 {
                    tangents[i + 1] = 0.0;
                }
                let (a, b) = (tangents[i] / slopes[i], tangents[i + 1] / slopes[i]);
                let s = a * a + b * b;
                if s > 9.0 {
                    let t = 3.0 / s.sqrt();
                    tangents[i] = t * a * slopes[i];
                    tangents[i + 1] = t * b * slopes[i];
                }
            }
        }
        Self {
            points: sorted,
            tangents,
        }
    }

    #[inline]
    fn eval(&self, x: f32) -> f32 {
        let n = self.points.len();
        if n == 0 {
            return x;
        }
        if n == 1 || x <= self.points[0].0 {
            return self.points[0].1;
        }
        if x >= self.points[n - 1].0 {
            return self.points[n - 1].1;
        }
        let mut segment = 0usize;
        for i in 0..n - 1 {
            if x >= self.points[i].0 && x <= self.points[i + 1].0 {
                segment = i;
                break;
            }
        }
        let (x0, y0) = self.points[segment];
        let (x1, y1) = self.points[segment + 1];
        let h = (x1 - x0).max(1e-6);
        let t = (x - x0) / h;
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        (h00 * y0
            + h10 * h * self.tangents[segment]
            + h01 * y1
            + h11 * h * self.tangents[segment + 1])
            .clamp(0.0, 1.0)
    }
}

/// 曲线：控制点在 0..1 归一化空间，可按通道分别作用。
pub fn curves(buffer: &mut Buffer, points: &[(f32, f32)], channel: &str) {
    if points.len() < 2 {
        return;
    }
    let curve = MonotoneCurve::new(points);
    let lut: [f32; SRGB_ENCODE_LUT_SIZE] =
        std::array::from_fn(|i| curve.eval(i as f32 * (1.0 / (SRGB_ENCODE_LUT_SIZE - 1) as f32)));
    match channel {
        "r" => {
            for_each_straight_color(buffer, |c| c[0] = eval_lut_4097(&lut, c[0].clamp(0.0, 1.0)))
        }
        "g" => {
            for_each_straight_color(buffer, |c| c[1] = eval_lut_4097(&lut, c[1].clamp(0.0, 1.0)))
        }
        "b" => {
            for_each_straight_color(buffer, |c| c[2] = eval_lut_4097(&lut, c[2].clamp(0.0, 1.0)))
        }
        "l" => for_each_straight_color(buffer, |c| {
            let lab = crate::color::linear_to_lab(*c);
            let new_l = eval_lut_4097(&lut, (lab[0] * 0.01).clamp(0.0, 1.0)) * 100.0;
            let back = crate::color::lab_to_linear([new_l, lab[1], lab[2]]);
            c[0] = back[0].clamp(0.0, 1.0);
            c[1] = back[1].clamp(0.0, 1.0);
            c[2] = back[2].clamp(0.0, 1.0);
        }),
        "h" => for_each_straight_color(buffer, |c| {
            let (h, s, l) = hsl_decompose(c);
            let mut h_new = eval_lut_4097(&lut, h.clamp(0.0, 1.0));
            h_new -= h_new.floor();
            *c = hsl_compose(h_new, s, l);
        }),
        "s" => for_each_straight_color(buffer, |c| {
            let (h, s, l) = hsl_decompose(c);
            *c = hsl_compose(h, eval_lut_4097(&lut, s.clamp(0.0, 1.0)), l);
        }),
        _ => for_each_straight_color(buffer, |c| {
            *c = crate::simd::eval_lut_4097_rgb(&lut, *c);
        }),
    }
}

/// 动感模糊：沿给定角度按 `samples` 个采样点平均（预乘空间平均，边界按 clamp 复制）。
pub fn motion_blur(buffer: &mut Buffer, angle_degrees: f32, distance: f32, samples: u32) {
    let distance = distance.clamp(0.0, MAX_MOTION_DISTANCE);
    let samples = samples.clamp(2, 64);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if distance <= 0.0 || w == 0 || h == 0 {
        return;
    }
    if nonzero_row_span(buffer.pixels(), w * 4, h).is_none() {
        return;
    }
    thread_local! {
        static MOTION_BLUR_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut source_buf = MOTION_BLUR_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    source_buf.clear();
    source_buf.extend_from_slice(buffer.pixels());
    struct MotionBlurScratchGuard(Vec<f32>);
    impl Drop for MotionBlurScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                MOTION_BLUR_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let source_guard = MotionBlurScratchGuard(source_buf);
    let source: &[f32] = &source_guard.0;
    let radians = angle_degrees.to_radians();
    let (dx, dy) = (libm::cosf(radians), libm::sinf(radians));
    let offsets: Vec<(f32, f32, i64, usize, usize)> = (0..samples)
        .map(|i| {
            let t = (i as f32 / (samples - 1) as f32 - 0.5) * distance;
            let offset_x = dx * t;
            let offset_y = dy * t;
            let ox_pos = (offset_x + 0.5).floor() as i64;
            let neg_border = if offset_x < 0.0 {
                ((-offset_x).ceil() as usize).min(w)
            } else {
                0
            };
            let x0 = neg_border.max((-ox_pos).clamp(0, w as i64) as usize);
            let x1 = ((w as i64 - ox_pos).clamp(0, w as i64) as usize).max(x0);
            (offset_x, offset_y, ox_pos, x0, x1)
        })
        .collect();
    let scale = 1.0 / samples as f32;
    let max_x = (w - 1) as f32;
    let max_y = (h - 1) as f32;
    let row_len = w * 4;
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        for (ry, dst_row) in band.chunks_exact_mut(row_len).enumerate() {
            let y_f = (y0 + ry) as f32;
            dst_row.fill(0.0);
            for &(offset_x, offset_y, ox_pos, x0, x1) in &offsets {
                let sy = (y_f + offset_y).round().clamp(0.0, max_y) as usize;
                let src_row = &source[sy * row_len..(sy + 1) * row_len];
                for x in 0..x0 {
                    let sx = (x as f32 + offset_x).round().clamp(0.0, max_x) as usize * 4;
                    let dp = &mut dst_row[x * 4..x * 4 + 4];
                    dp[0] += src_row[sx];
                    dp[1] += src_row[sx + 1];
                    dp[2] += src_row[sx + 2];
                    dp[3] += src_row[sx + 3];
                }
                if x1 > x0 {
                    let sx0 = (x0 as i64 + ox_pos) as usize * 4;
                    let len = (x1 - x0) * 4;
                    crate::simd::add_row(&mut dst_row[x0 * 4..x1 * 4], &src_row[sx0..sx0 + len]);
                }
                for x in x1..w {
                    let sx = (x as f32 + offset_x).round().clamp(0.0, max_x) as usize * 4;
                    let dp = &mut dst_row[x * 4..x * 4 + 4];
                    dp[0] += src_row[sx];
                    dp[1] += src_row[sx + 1];
                    dp[2] += src_row[sx + 2];
                    dp[3] += src_row[sx + 3];
                }
            }
            crate::simd::scale_in_place(dst_row, scale);
        }
    });
}

/// 锐化：非锐化掩模（`src + amount * (src - blur)`），预乘空间并保持 rgb ≤ alpha。
pub fn sharpen(buffer: &mut Buffer, amount: f32, radius: u32) {
    let amount = amount.clamp(0.0, 5.0);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if amount <= 0.0 || w == 0 || h == 0 {
        return;
    }
    if nonzero_row_span(buffer.pixels(), w * 4, h).is_none() {
        return;
    }
    thread_local! {
        static SHARPEN_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let len = buffer.pixels().len();
    let mut scratch = SHARPEN_SCRATCH.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    scratch.clear();
    scratch.extend_from_slice(buffer.pixels());
    let mut blurred = Buffer::from_f32_vec(
        buffer.origin().0,
        buffer.origin().1,
        buffer.width(),
        buffer.height(),
        scratch,
    )
    .expect("scratch len matches buffer");
    debug_assert_eq!(blurred.pixels().len(), len);
    box_blur(&mut blurred, radius.clamp(1, 8), 1);
    let dst_pixels = buffer.pixels_mut();
    let low_pixels = blurred.pixels();
    let mut parallel_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && w * h >= crate::rows::PARALLEL_MIN_PIXELS {
            let bands = crate::rows::split_bands(h as u32, workers);
            if bands.len() > 1 {
                let row_len = w * 4;
                let mut rest_dst = &mut *dst_pixels;
                let mut rest_low = low_pixels;
                let mut jobs = Vec::with_capacity(bands.len());
                for (_, rows) in &bands {
                    let seg_len = *rows as usize * row_len;
                    let (dh, dt) = rest_dst.split_at_mut(seg_len);
                    let (lh, lt) = rest_low.split_at(seg_len);
                    jobs.push((dh, lh));
                    rest_dst = dt;
                    rest_low = lt;
                }
                std::thread::scope(|scope| {
                    for (d, l) in jobs {
                        scope.spawn(move || crate::simd::sharpen_mix_row(d, l, amount));
                    }
                });
                parallel_done = true;
            }
        }
    }
    if !parallel_done {
        crate::simd::sharpen_mix_row(dst_pixels, low_pixels, amount);
    }
    SHARPEN_SCRATCH.with(|cell| *cell.borrow_mut() = blurred.into_pixels());
}

/// 噪点：按 `seed` 逐像素确定性生成（随机量只来自原子 seed，保证可复现）。
pub fn noise(buffer: &mut Buffer, amount: f32, seed: u64) {
    let amount = amount.clamp(0.0, 1.0);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if amount <= 0.0 || w == 0 || h == 0 {
        return;
    }
    let origin = buffer.bbox();
    let row_len = w * 4;
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let row_hash =
                ((origin.y as i64 + (y0 + ry) as i64) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            for (x, p) in row.chunks_exact_mut(4).enumerate() {
                let alpha = p[3];
                let max_c = alpha.max(0.0);
                if max_c == 0.0 {
                    p[0] = 0.0;
                    p[1] = 0.0;
                    p[2] = 0.0;
                    continue;
                }
                let doc_x = (origin.x as i64 + x as i64) as u64;
                let factor =
                    1.0 + amount * Prng::derive(seed, row_hash.wrapping_add(doc_x)).signed();
                p[0] = (p[0] * factor).clamp(0.0, max_c);
                p[1] = (p[1] * factor).clamp(0.0, max_c);
                p[2] = (p[2] * factor).clamp(0.0, max_c);
            }
        }
    });
}

/// 辉光：提取高光区域模糊后**加性**合成（bloom）。
pub fn glow(buffer: &mut Buffer, threshold: f32, radius: u32, intensity: f32) {
    let threshold = threshold.clamp(0.0, 1.0);
    let intensity = intensity.clamp(0.0, 4.0);
    if intensity <= 0.0 {
        return;
    }
    thread_local! {
        static GLOW_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    let len = buffer.pixels().len();
    let mut scratch = GLOW_SCRATCH.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    if scratch.len() != len {
        scratch.resize(len, 0.0);
    }
    let mut highlights = Buffer::from_f32_vec(
        buffer.origin().0,
        buffer.origin().1,
        buffer.width(),
        buffer.height(),
        scratch,
    )
    .expect("glow scratch len matches buffer");
    let src_all = buffer.pixels();
    let row_len = w * 4;
    let any_flag = std::sync::atomic::AtomicBool::new(false);
    parallel_row_bands(highlights.pixels_mut(), w, h, |y0, band| {
        let src_band = &src_all[y0 * row_len..y0 * row_len + band.len()];
        if crate::simd::glow_extract_row(src_band, band, threshold) {
            any_flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    if !any_flag.load(std::sync::atomic::Ordering::Relaxed) {
        GLOW_SCRATCH.with(|cell| *cell.borrow_mut() = highlights.into_pixels());
        return;
    }
    box_blur(&mut highlights, radius.clamp(1, 64), 2);
    let row_len = w * 4;
    let bloom_pixels = highlights.pixels();
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        let bloom_band = &bloom_pixels[y0 * row_len..y0 * row_len + band.len()];
        crate::simd::glow_add_bloom_row(band, bloom_band, intensity);
    });
    GLOW_SCRATCH.with(|cell| *cell.borrow_mut() = highlights.into_pixels());
}

fn pixelate_band(band: &mut [f32], w: usize, band_rows: usize, block: usize) {
    let row_len = w * 4;
    let mut by = 0;
    while by < band_rows {
        let y_end = (by + block).min(band_rows);
        let rows_in_block = y_end - by;
        let mut bx = 0;
        while bx < w {
            let x_end = (bx + block).min(w);
            let cols_in_block = x_end - bx;
            let mut s0 = 0.0f32;
            let mut s1 = 0.0f32;
            let mut s2 = 0.0f32;
            let mut s3 = 0.0f32;
            for y in by..y_end {
                let row = &band[y * row_len + bx * 4..y * row_len + x_end * 4];
                for p in row.chunks_exact(4) {
                    s0 += p[0];
                    s1 += p[1];
                    s2 += p[2];
                    s3 += p[3];
                }
            }
            let inv = 1.0 / (rows_in_block * cols_in_block) as f32;
            let avg = [s0 * inv, s1 * inv, s2 * inv, s3 * inv];
            for y in by..y_end {
                let row = &mut band[y * row_len + bx * 4..y * row_len + x_end * 4];
                crate::simd::fill_rgba_f32(row, avg);
            }
            bx = x_end;
        }
        by = y_end;
    }
}

/// 像素化 / 马赛克（FG-07）：按 `block_size × block_size` 块均值填充。
pub fn pixelate(buffer: &mut Buffer, block_size: u32) {
    let block = block_size.clamp(2, 128) as usize;
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w == 0 || h == 0 {
        return;
    }
    let pixels = buffer.pixels_mut();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        let block_rows = h.div_ceil(block);
        if workers > 1 && block_rows > 1 && w * h >= crate::rows::PARALLEL_MIN_PIXELS {
            let row_len = w * 4;
            let bands = crate::rows::split_bands(block_rows as u32, workers);
            if bands.len() > 1 {
                let mut jobs: Vec<(usize, &mut [f32])> = Vec::with_capacity(bands.len());
                let mut rest = pixels;
                let mut y_cursor = 0usize;
                for &(_, b_rows) in &bands {
                    let y_next = (y_cursor + b_rows as usize * block).min(h);
                    let rows_here = y_next - y_cursor;
                    let (head, tail) = rest.split_at_mut(rows_here * row_len);
                    jobs.push((rows_here, head));
                    rest = tail;
                    y_cursor = y_next;
                }
                std::thread::scope(|scope| {
                    for (rows_here, band) in jobs {
                        scope.spawn(move || pixelate_band(band, w, rows_here, block));
                    }
                });
                return;
            }
        }
    }
    pixelate_band(pixels, w, h, block);
}

/// 阈值二值化（FG-07）：按 Rec.709 亮度阈值输出黑白，保留原 alpha。
pub fn threshold_filter(buffer: &mut Buffer, level: f32) {
    let level = level.clamp(0.0, 1.0);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        for p in band.chunks_exact_mut(4) {
            let a = p[3];
            if a <= 0.0 {
                continue;
            }
            let luma_premul = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
            let v = if luma_premul >= level * a { a } else { 0.0 };
            p[0] = v;
            p[1] = v;
            p[2] = v;
        }
    });
}

/// 高通滤镜（FG-07）：`0.5 + (src - blur)`，复用于频率分离与细节增强。
pub fn high_pass(buffer: &mut Buffer, radius: u32) {
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w == 0 || h == 0 {
        return;
    }
    thread_local! {
        static HIGH_PASS_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut scratch = HIGH_PASS_SCRATCH.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    scratch.clear();
    scratch.extend_from_slice(buffer.pixels());
    let mut blurred = Buffer::from_f32_vec(
        buffer.origin().0,
        buffer.origin().1,
        buffer.width(),
        buffer.height(),
        scratch,
    )
    .expect("high_pass scratch len");
    box_blur(&mut blurred, radius.clamp(1, 32), 2);
    let row_len = w * 4;
    let low_pixels = blurred.pixels();
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        let low_band = &low_pixels[y0 * row_len..y0 * row_len + band.len()];
        for (dst, low) in band.chunks_exact_mut(4).zip(low_band.chunks_exact(4)) {
            let a = dst[3];
            if a <= 0.0 {
                continue;
            }
            let low_a = low[3];
            if a == 1.0 && low_a == 1.0 {
                dst[0] = (0.5 + (dst[0] - low[0])).clamp(0.0, 1.0);
                dst[1] = (0.5 + (dst[1] - low[1])).clamp(0.0, 1.0);
                dst[2] = (0.5 + (dst[2] - low[2])).clamp(0.0, 1.0);
            } else {
                let inv_a = 1.0 / a;
                let inv_la = 1.0 / low_a.max(1e-6);
                dst[0] = (0.5 + (dst[0] * inv_a - low[0] * inv_la)).clamp(0.0, 1.0) * a;
                dst[1] = (0.5 + (dst[1] * inv_a - low[1] * inv_la)).clamp(0.0, 1.0) * a;
                dst[2] = (0.5 + (dst[2] * inv_a - low[2] * inv_la)).clamp(0.0, 1.0) * a;
            }
        }
    });
    HIGH_PASS_SCRATCH.with(|cell| *cell.borrow_mut() = blurred.into_pixels());
}

/// 边缘检测（FG-07）：3×3 Sobel 亮度梯度幅值。
pub fn edge_detect(buffer: &mut Buffer, strength: f32) {
    let strength = strength.clamp(0.0, 8.0);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w < 2 || h < 2 || strength <= 0.0 {
        return;
    }
    thread_local! {
        static EDGE_LUMA_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut luma = EDGE_LUMA_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    luma.resize(w * h, 0.0);
    let src_px = buffer.pixels();
    let extract_luma = |px_band: &[f32], out_band: &mut [f32]| {
        for (p, dst) in px_band.chunks_exact(4).zip(out_band.iter_mut()) {
            let a = p[3];
            *dst = if a == 1.0 {
                0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
            } else if a > 0.0 {
                (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]) / a
            } else {
                0.0
            };
        }
    };
    #[allow(unused_mut, unused_assignments)]
    let mut did_par = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        did_par = {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && w * h >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(h as u32, workers);
                if bands.len() > 1 {
                    let mut jobs: Vec<(&[f32], &mut [f32])> = Vec::with_capacity(bands.len());
                    let mut rest = luma.as_mut_slice();
                    for &(y_off, rows) in &bands {
                        let count = rows as usize * w;
                        let (head, tail) = rest.split_at_mut(count);
                        let src_start = y_off as usize * w * 4;
                        jobs.push((&src_px[src_start..src_start + count * 4], head));
                        rest = tail;
                    }
                    std::thread::scope(|scope| {
                        for (s, d) in jobs {
                            scope.spawn(move || extract_luma(s, d));
                        }
                    });
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
    }
    if !did_par {
        extract_luma(src_px, &mut luma);
    }
    struct EdgeLumaGuard(Vec<f32>);
    impl Drop for EdgeLumaGuard {
        fn drop(&mut self) {
            let v = std::mem::take(&mut self.0);
            if v.capacity() <= 8 * 1024 * 1024 {
                EDGE_LUMA_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let luma_guard = EdgeLumaGuard(luma);
    let luma: &[f32] = &luma_guard.0;
    let row_len = w * 4;
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let y = y0 + ry;
            let ym = y.saturating_sub(1);
            let yp = (y + 1).min(h - 1);
            let row_m = &luma[ym * w..(ym + 1) * w];
            let row_c = &luma[y * w..(y + 1) * w];
            let row_p = &luma[yp * w..(yp + 1) * w];
            // Left border x = 0
            {
                let tl = row_m[0];
                let tc = row_m[0];
                let tr = row_m[1];
                let ml = row_c[0];
                let mr = row_c[1];
                let bl = row_p[0];
                let bc = row_p[0];
                let br = row_p[1];
                let gx = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
                let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
                let v = ((gx * gx + gy * gy).sqrt() * strength).clamp(0.0, 1.0) * row[3];
                row[0] = v;
                row[1] = v;
                row[2] = v;
            }
            // Interior 1..w-1 (no clamping, bounds-check-free windows)
            if w > 2 {
                let rm = &row_m[..w];
                let rc = &row_c[..w];
                let rp = &row_p[..w];
                let mid_dst = &mut row[4..(w - 1) * 4];
                for (((wm, wc), wp), px) in rm
                    .windows(3)
                    .zip(rc.windows(3))
                    .zip(rp.windows(3))
                    .zip(mid_dst.chunks_exact_mut(4))
                {
                    let gx = -wm[0] + wm[2] - 2.0 * wc[0] + 2.0 * wc[2] - wp[0] + wp[2];
                    let gy = -wm[0] - 2.0 * wm[1] - wm[2] + wp[0] + 2.0 * wp[1] + wp[2];
                    let v = ((gx * gx + gy * gy).sqrt() * strength).clamp(0.0, 1.0) * px[3];
                    px[0] = v;
                    px[1] = v;
                    px[2] = v;
                }
            }
            // Right border x = w - 1
            {
                let xm = w - 2;
                let x = w - 1;
                let tl = row_m[xm];
                let tc = row_m[x];
                let tr = row_m[x];
                let ml = row_c[xm];
                let mr = row_c[x];
                let bl = row_p[xm];
                let bc = row_p[x];
                let br = row_p[x];
                let gx = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
                let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
                let base = x * 4;
                let v = ((gx * gx + gy * gy).sqrt() * strength).clamp(0.0, 1.0) * row[base + 3];
                row[base] = v;
                row[base + 1] = v;
                row[base + 2] = v;
            }
        }
    });
}

/// 径向缩放模糊（FG-07）：沿画布中心射线方向均匀采样平均。
pub fn radial_blur(buffer: &mut Buffer, strength: f32, samples: u32, canvas: (f64, f64)) {
    let strength = strength.clamp(0.0, 1.0);
    let samples = samples.clamp(2, 32) as usize;
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w == 0 || h == 0 || strength <= 0.0 {
        return;
    }
    thread_local! {
        static RADIAL_BLUR_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut src_buf = RADIAL_BLUR_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    src_buf.clear();
    src_buf.extend_from_slice(buffer.pixels());
    struct RadialBlurScratchGuard(Vec<f32>);
    impl Drop for RadialBlurScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                RADIAL_BLUR_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let src_guard = RadialBlurScratchGuard(src_buf);
    let src: &[f32] = &src_guard.0;
    let origin = buffer.bbox();
    let cx = (canvas.0 * 0.5 - origin.x) as f32;
    let cy = (canvas.1 * 0.5 - origin.y) as f32;
    let max_x = (w - 1) as f32;
    let max_y = (h - 1) as f32;
    let inv_n = 1.0 / samples as f32;
    let step_t = inv_n * strength;
    let max_t = ((samples - 1) as f32) * step_t;
    let row_len = w * 4;
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let fy = (y0 + ry) as f32;
            let dy = fy - cy;
            let dy_step = dy * step_t;
            let end_y = fy - dy * max_t;
            let y_safe = end_y >= 0.0 && end_y <= max_y;
            for (x, p) in row.chunks_exact_mut(4).enumerate() {
                let fx = x as f32;
                let dx = fx - cx;
                let dx_step = dx * step_t;
                let end_x = fx - dx * max_t;
                let out = crate::simd::radial_blur_pixel(
                    src,
                    row_len,
                    fx + 0.5,
                    fy + 0.5,
                    dx_step,
                    dy_step,
                    samples,
                    inv_n,
                    y_safe && end_x >= 0.0 && end_x <= max_x,
                    max_x + 0.5,
                    max_y + 0.5,
                );
                p.copy_from_slice(&out);
            }
        }
    });
}

/// 局部对比度（clarity）：大半径非锐化掩模，并按亮度做中间调加权。
pub fn clarity(buffer: &mut Buffer, amount: f32, radius: u32) {
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    let amount = amount.clamp(0.0, 2.0);
    if amount <= 0.0 {
        return;
    }
    thread_local! {
        static CLARITY_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut scratch = CLARITY_SCRATCH.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    scratch.clear();
    scratch.extend_from_slice(buffer.pixels());
    let mut blurred = Buffer::from_f32_vec(
        buffer.origin().0,
        buffer.origin().1,
        buffer.width(),
        buffer.height(),
        scratch,
    )
    .expect("clarity scratch len");
    box_blur(&mut blurred, radius.clamp(2, 64), 2);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    let row_len = w * 4;
    let low_pixels = blurred.pixels();
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        let low_band = &low_pixels[y0 * row_len..y0 * row_len + band.len()];
        for (dst, low) in band.chunks_exact_mut(4).zip(low_band.chunks_exact(4)) {
            let alpha = dst[3];
            let max_c = alpha.max(0.0);
            let luma = (LUMA[0] * dst[0] + LUMA[1] * dst[1] + LUMA[2] * dst[2]).clamp(0.0, 1.0);
            let centered = 2.0 * luma - 1.0;
            let weight = amount * (1.0 - centered * centered).clamp(0.0, 1.0);
            dst[0] = (dst[0] + weight * (dst[0] - low[0])).clamp(0.0, max_c);
            dst[1] = (dst[1] + weight * (dst[1] - low[1])).clamp(0.0, max_c);
            dst[2] = (dst[2] + weight * (dst[2] - low[2])).clamp(0.0, max_c);
        }
    });
    CLARITY_SCRATCH.with(|cell| *cell.borrow_mut() = blurred.into_pixels());
}

fn damp_air_chromaticity(air: [f32; 3]) -> [f32; 3] {
    let luma = (0.2126 * air[0] + 0.7152 * air[1] + 0.0722 * air[2]).max(1e-3);
    air.map(|value| luma * (value / luma).clamp(0.95, 1.05))
}

/// 去雾（暗通道先验）：`air` 为**调用方给定**的大气光，`omega` 控制去雾强度，
pub fn dehaze(buffer: &mut Buffer, air: [f32; 3], omega: f32, floor: f32) {
    let omega = omega.clamp(0.0, 1.0);
    let floor = floor.clamp(0.02, 0.8);
    let air = damp_air_chromaticity(air.map(|value| value.clamp(0.05, 1.0)));
    let air_luma = (0.2126 * air[0] + 0.7152 * air[1] + 0.0722 * air[2]).max(1e-3);
    let omega_over_air = omega / air_luma;
    let t_floor = floor.max(0.25 - 0.05 * omega);
    let width = buffer.width();
    let height = buffer.height();
    let (wu, hu) = (width as usize, height as usize);
    let n = wu * hu;
    if n == 0 {
        return;
    }

    // 1-channel scalar transmission map (4x less memory & blur work than RGBA Buffer).
    thread_local! {
        static DEHAZE_TRANS_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut trans_vec = DEHAZE_TRANS_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    trans_vec.clear();
    trans_vec.resize(n, 0.0);
    struct DehazeTransGuard(Vec<f32>);
    impl Drop for DehazeTransGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 8 * 1024 * 1024 {
                v.clear();
                DEHAZE_TRANS_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut trans_guard = DehazeTransGuard(trans_vec);
    let transmission = trans_guard.0.as_mut_slice();
    let extract_chunk = |src: &[f32], dst: &mut [f32]| {
        for (px, slot) in src.chunks_exact(4).zip(dst.iter_mut()) {
            let dark = px[0].min(px[1]).min(px[2]);
            *slot = (1.0 - dark * omega_over_air).clamp(0.0, 1.0);
        }
    };
    #[allow(unused_mut, unused_assignments)]
    let mut did_parallel_extract = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        did_parallel_extract = {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && n >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(height, workers);
                if bands.len() > 1 {
                    let src_all = buffer.pixels();
                    let mut rest = &mut *transmission;
                    let mut jobs = Vec::with_capacity(bands.len());
                    for &(y0, band_rows) in &bands {
                        let count = band_rows as usize * wu;
                        let src_slice =
                            &src_all[y0 as usize * wu * 4..(y0 as usize * wu + count) * 4];
                        let (head, tail) = rest.split_at_mut(count);
                        jobs.push((src_slice, head));
                        rest = tail;
                    }
                    let ext_ref = &extract_chunk;
                    std::thread::scope(|scope| {
                        for (src_slice, dst_slice) in jobs {
                            scope.spawn(move || ext_ref(src_slice, dst_slice));
                        }
                    });
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
    }
    if !did_parallel_extract {
        extract_chunk(buffer.pixels(), transmission);
    }

    box_blur_scalar(transmission, width, height, 4);

    let trans_ref: &[f32] = &*transmission;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        let start = y0 * wu;
        for (i, px) in band.chunks_exact_mut(4).enumerate() {
            let alpha = px[3];
            if alpha <= 0.0 {
                continue;
            }
            let t = trans_ref[start + i]
                .clamp(0.0, 1.0)
                .sqrt()
                .clamp(t_floor, 1.0);
            let inv_t = 1.0 / t;
            let (s0, s1, s2) = if alpha == 1.0 {
                (px[0], px[1], px[2])
            } else {
                let inv_a = 1.0 / alpha;
                (px[0] * inv_a, px[1] * inv_a, px[2] * inv_a)
            };
            let lum_in = 0.2126 * s0 + 0.7152 * s1 + 0.0722 * s2;
            let lum_recovered = (lum_in - air_luma) * inv_t + air_luma;
            let mut recovered = [
                0.65 * ((s0 - air[0]) * inv_t + air[0]) + 0.35 * lum_recovered,
                0.65 * ((s1 - air[1]) * inv_t + air[1]) + 0.35 * lum_recovered,
                0.65 * ((s2 - air[2]) * inv_t + air[2]) + 0.35 * lum_recovered,
            ];
            let chroma_in = s0.max(s1).max(s2) - s0.min(s1).min(s2);
            if chroma_in <= 0.03 && t >= 0.5 {
                let lum_out = 0.2126 * recovered[0] + 0.7152 * recovered[1] + 0.0722 * recovered[2];
                if lum_out > 1e-6 {
                    for value in recovered.iter_mut() {
                        if *value > 1e-6 {
                            let gain = (lum_out / *value).clamp(0.90, 1.10);
                            *value *= gain;
                        }
                    }
                }
            }
            if alpha == 1.0 {
                px[0] = recovered[0].clamp(0.0, 1.0);
                px[1] = recovered[1].clamp(0.0, 1.0);
                px[2] = recovered[2].clamp(0.0, 1.0);
            } else {
                px[0] = recovered[0].clamp(0.0, 1.0) * alpha;
                px[1] = recovered[1].clamp(0.0, 1.0) * alpha;
                px[2] = recovered[2].clamp(0.0, 1.0) * alpha;
            }
        }
    });
}

/// 暗通道均值与「大气光」估计（供只读工具 `estimate_dehaze` 使用）。
struct AtmBuckets {
    counts: [u32; 256],
    sum_r: [u64; 256],
    sum_g: [u64; 256],
    sum_b: [u64; 256],
    dark_sum: u64,
}

fn accumulate_atm_buckets(slice: &[u8]) -> AtmBuckets {
    let mut b = AtmBuckets {
        counts: [0u32; 256],
        sum_r: [0u64; 256],
        sum_g: [0u64; 256],
        sum_b: [0u64; 256],
        dark_sum: 0,
    };
    for p in slice.chunks_exact(4) {
        let r = p[0];
        let g = p[1];
        let bl = p[2];
        let d = r.min(g).min(bl);
        let di = usize::from(d);
        b.counts[di] += 1;
        b.sum_r[di] += u64::from(r);
        b.sum_g[di] += u64::from(g);
        b.sum_b[di] += u64::from(bl);
        b.dark_sum += u64::from(d);
    }
    b
}

/// 估计图像的大气光颜色与暗通道最亮 0.1% 均值，供去雾滤镜与测试复用。
pub fn estimate_atmospheric_light(
    width: u32,
    height: u32,
    rgba8: &[u8],
) -> Option<([f32; 3], f32)> {
    let count = (width as usize).checked_mul(height as usize)?;
    let expected = count.checked_mul(4)?;
    if rgba8.len() < expected || width == 0 || height == 0 {
        return None;
    }
    let active = &rgba8[..expected];
    let buckets = {
        #[allow(unused_mut, unused_assignments)]
        let mut par_result: Option<AtmBuckets> = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            par_result = {
                let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
                if workers > 1 && count >= crate::rows::PARALLEL_MIN_PIXELS {
                    let chunk_bytes = count.div_ceil(workers) * 4;
                    let partials: Vec<AtmBuckets> = std::thread::scope(|scope| {
                        let handles: Vec<_> = active
                            .chunks(chunk_bytes)
                            .map(|c| scope.spawn(move || accumulate_atm_buckets(c)))
                            .collect();
                        handles
                            .into_iter()
                            .map(|h| h.join().expect("atm worker panicked"))
                            .collect()
                    });
                    let mut merged = AtmBuckets {
                        counts: [0u32; 256],
                        sum_r: [0u64; 256],
                        sum_g: [0u64; 256],
                        sum_b: [0u64; 256],
                        dark_sum: 0,
                    };
                    for part in &partials {
                        merged.dark_sum += part.dark_sum;
                        for i in 0..256 {
                            merged.counts[i] += part.counts[i];
                            merged.sum_r[i] += part.sum_r[i];
                            merged.sum_g[i] += part.sum_g[i];
                            merged.sum_b[i] += part.sum_b[i];
                        }
                    }
                    Some(merged)
                } else {
                    None
                }
            };
        }
        par_result.unwrap_or_else(|| accumulate_atm_buckets(active))
    };

    let take = ((count as f32 * 0.001).ceil() as usize).max(1);
    let mut remaining = take;
    let mut air_r: u64 = 0;
    let mut air_g: u64 = 0;
    let mut air_b: u64 = 0;
    for d in (0..256usize).rev() {
        let c = buckets.counts[d] as usize;
        if c == 0 {
            continue;
        }
        if c <= remaining {
            air_r += buckets.sum_r[d];
            air_g += buckets.sum_g[d];
            air_b += buckets.sum_b[d];
            remaining -= c;
            if remaining == 0 {
                break;
            }
        } else {
            let target_d = d as u8;
            for p in active.chunks_exact(4) {
                if p[0].min(p[1]).min(p[2]) == target_d {
                    air_r += u64::from(p[0]);
                    air_g += u64::from(p[1]);
                    air_b += u64::from(p[2]);
                    remaining -= 1;
                    if remaining == 0 {
                        break;
                    }
                }
            }
            break;
        }
    }
    let scale = 1.0 / (take as f32 * 255.0);
    let air = [
        (air_r as f32 * scale).clamp(0.05, 1.0),
        (air_g as f32 * scale).clamp(0.05, 1.0),
        (air_b as f32 * scale).clamp(0.05, 1.0),
    ];
    let dark_mean = buckets.dark_sum as f32 / (count as f32 * 255.0);
    Some((damp_air_chromaticity(air), dark_mean))
}

/// 暗角：按到画布中心的归一化距离做平滑衰减。
pub fn vignette(
    buffer: &mut Buffer,
    strength: f32,
    radius: f32,
    softness: f32,
    canvas: (f64, f64),
) {
    let strength = strength.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return;
    }
    let radius = radius.clamp(0.0, 2.0);
    let softness = softness.clamp(0.02, 2.0);
    let (canvas_w, canvas_h) = canvas;
    let (cx, cy) = (canvas_w / 2.0, canvas_h / 2.0);
    let max_distance = ((cx * cx + cy * cy).sqrt()).max(1e-3);
    let inv_max = 1.0 / max_distance;
    let inv_soft = 1.0 / softness;
    let radius_sq = radius * radius;
    let origin = buffer.bbox();
    let width = buffer.width() as usize;
    let height = buffer.height() as usize;
    let row_len = width * 4;
    let enc_lut = srgb_encode_table();
    let dec_lut = srgb_decode_f32_table();
    let nx2_row: Vec<f32> = (0..width)
        .map(|x| {
            let nx = ((origin.x + x as f64 - cx) * inv_max) as f32;
            nx * nx
        })
        .collect();
    let nx2_slice = nx2_row.as_slice();
    let apply_vig_px = |p: &mut [f32], falloff: f32| {
        let alpha = p[3];
        if alpha <= 0.0 {
            return;
        }
        if alpha == 1.0 {
            if p[0] == p[1] && p[1] == p[2] {
                if p[0] != 0.0 {
                    let v = srgb_decode_extended_fast_with_table(
                        dec_lut,
                        srgb_encode_extended_fast_with_table(enc_lut, p[0]) * falloff,
                    );
                    p[0] = v;
                    p[1] = v;
                    p[2] = v;
                }
            } else {
                let d = crate::simd::srgb_encode_rgb_fast([p[0], p[1], p[2]]);
                let out = crate::simd::srgb_decode_rgb_fast([
                    d[0] * falloff,
                    d[1] * falloff,
                    d[2] * falloff,
                ]);
                p[0] = out[0];
                p[1] = out[1];
                p[2] = out[2];
            }
        } else {
            let inv_a = 1.0 / alpha;
            if p[0] == p[1] && p[1] == p[2] {
                if p[0] != 0.0 {
                    let v = srgb_decode_extended_fast_with_table(
                        dec_lut,
                        srgb_encode_extended_fast_with_table(enc_lut, p[0] * inv_a) * falloff,
                    ) * alpha;
                    p[0] = v;
                    p[1] = v;
                    p[2] = v;
                }
            } else {
                let d =
                    crate::simd::srgb_encode_rgb_fast([p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]);
                let out = crate::simd::srgb_decode_rgb_fast([
                    d[0] * falloff,
                    d[1] * falloff,
                    d[2] * falloff,
                ]);
                p[0] = out[0] * alpha;
                p[1] = out[1] * alpha;
                p[2] = out[2] * alpha;
            }
        }
    };
    parallel_row_bands(buffer.pixels_mut(), width, height, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let y = y0 + ry;
            let ny = ((origin.y + y as f64 - cy) * inv_max) as f32;
            let ny2 = ny * ny;
            let rem_r2 = radius_sq - ny2;
            // Compute conservative inner skip span where `d2 <= radius_sq`.
            let (skip_lo, skip_hi) = if rem_r2 > 0.0 {
                let dx_px = (rem_r2 as f64).sqrt() * max_distance;
                let local_cx = cx - origin.x;
                let lo = ((local_cx - dx_px).ceil() as isize).clamp(0, width as isize) as usize;
                let hi =
                    ((local_cx + dx_px).floor() as isize + 1).clamp(0, width as isize) as usize;
                // Shrink by 1 on each side so f32 boundary matches exact `d2 <= radius_sq`.
                let lo = lo.saturating_add(1).min(width);
                let hi = hi.saturating_sub(1).max(lo);
                (lo, hi)
            } else {
                (0, 0)
            };
            let process_span = |row_slice: &mut [f32], x_start: usize| {
                for (i, p) in row_slice.chunks_exact_mut(4).enumerate() {
                    if p[3] <= 0.0 {
                        continue;
                    }
                    let d2 = nx2_slice[x_start + i] + ny2;
                    if d2 <= radius_sq {
                        continue;
                    }
                    let t = ((d2.sqrt() - radius) * inv_soft).clamp(0.0, 1.0);
                    let falloff = 1.0 - strength * (t * t * (3.0 - 2.0 * t));
                    if falloff == 1.0 {
                        continue;
                    }
                    apply_vig_px(p, falloff);
                }
            };
            if skip_lo < skip_hi {
                process_span(&mut row[..skip_lo * 4], 0);
                process_span(&mut row[skip_hi * 4..], skip_hi);
            } else {
                process_span(row, 0);
            }
        }
    });
}

#[allow(dead_code)]
fn sample_edge_clamped(buffer: &Buffer, sx: i64, sy: i64) -> [f32; 4] {
    let (w, h) = (buffer.width() as i64, buffer.height() as i64);
    buffer.pixel(
        sx.clamp(0, w - 1).max(0) as u32,
        sy.clamp(0, h - 1).max(0) as u32,
    )
}

fn catmull_weights(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

#[inline]
fn sample_catmull_rom_slice(pixels: &[f32], w: usize, h: usize, x: f32, y: f32) -> [f32; 4] {
    let xi = x.floor() as i64;
    let yi = y.floor() as i64;
    let (wx, wy) = (
        catmull_weights(x - xi as f32),
        catmull_weights(y - yi as f32),
    );
    let row_len = w * 4;
    if xi >= 1 && xi + 2 < w as i64 && yi >= 1 && yi + 2 < h as i64 {
        let base_x = (xi as usize - 1) * 4;
        let y0 = (yi as usize - 1) * row_len + base_x;
        return crate::simd::sample_catmull_rom_interior(pixels, y0, row_len, wx, wy);
    }
    let w_max = (w - 1) as i64;
    let h_max = (h - 1) as i64;
    let xs = [
        (xi - 1).clamp(0, w_max) as usize * 4,
        xi.clamp(0, w_max) as usize * 4,
        (xi + 1).clamp(0, w_max) as usize * 4,
        (xi + 2).clamp(0, w_max) as usize * 4,
    ];
    let ys = [
        (yi - 1).clamp(0, h_max) as usize * row_len,
        yi.clamp(0, h_max) as usize * row_len,
        (yi + 1).clamp(0, h_max) as usize * row_len,
        (yi + 2).clamp(0, h_max) as usize * row_len,
    ];
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let mut row_vals = [0.0f32; 4];
        for j in 0..4 {
            let r = &pixels[ys[j]..ys[j] + row_len];
            row_vals[j] = wx[0] * r[xs[0] + c]
                + wx[1] * r[xs[1] + c]
                + wx[2] * r[xs[2] + c]
                + wx[3] * r[xs[3] + c];
        }
        let v =
            wy[0] * row_vals[0] + wy[1] * row_vals[1] + wy[2] * row_vals[2] + wy[3] * row_vals[3];
        let p11 = pixels[ys[1] + xs[1] + c];
        let p12 = pixels[ys[1] + xs[2] + c];
        let p21 = pixels[ys[2] + xs[1] + c];
        let p22 = pixels[ys[2] + xs[2] + c];
        let lo = p11.min(p12).min(p21).min(p22);
        let hi = p11.max(p12).max(p21).max(p22);
        out[c] = v.clamp(lo, hi);
    }
    out[3] = out[3].clamp(0.0, 1.0);
    out[0] = out[0].max(0.0);
    out[1] = out[1].max(0.0);
    out[2] = out[2].max(0.0);
    out
}

#[inline]
fn sample_catmull_rom_channel(
    pixels: &[f32],
    w: usize,
    h: usize,
    x: f32,
    y: f32,
    ch: usize,
) -> f32 {
    let xi = x.floor() as i64;
    let yi = y.floor() as i64;
    let (wx, wy) = (
        catmull_weights(x - xi as f32),
        catmull_weights(y - yi as f32),
    );
    let row_len = w * 4;
    if xi >= 1 && xi + 2 < w as i64 && yi >= 1 && yi + 2 < h as i64 {
        let base_x = (xi as usize - 1) * 4 + ch;
        let y0 = (yi as usize - 1) * row_len + base_x;
        return crate::simd::sample_catmull_rom_channel_interior(pixels, y0, row_len, wx, wy);
    }
    let w_max = (w - 1) as i64;
    let h_max = (h - 1) as i64;
    let xs = [
        (xi - 1).clamp(0, w_max) as usize * 4 + ch,
        xi.clamp(0, w_max) as usize * 4 + ch,
        (xi + 1).clamp(0, w_max) as usize * 4 + ch,
        (xi + 2).clamp(0, w_max) as usize * 4 + ch,
    ];
    let ys = [
        (yi - 1).clamp(0, h_max) as usize * row_len,
        yi.clamp(0, h_max) as usize * row_len,
        (yi + 1).clamp(0, h_max) as usize * row_len,
        (yi + 2).clamp(0, h_max) as usize * row_len,
    ];
    let mut row_vals = [0.0f32; 4];
    for j in 0..4 {
        let r = &pixels[ys[j]..ys[j] + row_len];
        row_vals[j] = wx[0] * r[xs[0]] + wx[1] * r[xs[1]] + wx[2] * r[xs[2]] + wx[3] * r[xs[3]];
    }
    let v = wy[0] * row_vals[0] + wy[1] * row_vals[1] + wy[2] * row_vals[2] + wy[3] * row_vals[3];
    let p11 = pixels[ys[1] + xs[1]];
    let p12 = pixels[ys[1] + xs[2]];
    let p21 = pixels[ys[2] + xs[1]];
    let p22 = pixels[ys[2] + xs[2]];
    let lo = p11.min(p12).min(p21).min(p22);
    let hi = p11.max(p12).max(p21).max(p22);
    v.clamp(lo, hi).max(0.0)
}

/// **双三次采样**（预乘 RGBA 直接插值 + 2×2 内圈钳制）。
pub fn sample_catmull_rom(buffer: &Buffer, x: f32, y: f32) -> [f32; 4] {
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w == 0 || h == 0 {
        return [0.0; 4];
    }
    sample_catmull_rom_slice(buffer.pixels(), w, h, x, y)
}

/// **逆映射遍历器**：对输出画布每个像素用 `map` 求源坐标并采样写回。
pub fn warp_buffer(buffer: &mut Buffer, map: impl Fn(f32, f32) -> (f32, f32) + Sync) {
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 {
        return;
    }
    thread_local! {
        static WARP_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut snapshot = WARP_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    snapshot.clear();
    snapshot.extend_from_slice(buffer.pixels());
    struct WarpScratchGuard(Vec<f32>);
    impl Drop for WarpScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                WARP_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let guard = WarpScratchGuard(snapshot);
    let src_pixels: &[f32] = &guard.0;
    let (wu, hu) = (w as usize, h as usize);
    let max_x = (w - 1) as f32;
    let max_y = (h - 1) as f32;
    let row_len = wu * 4;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let fy = (y0 + ry) as f32;
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let (sx, sy) = map(x as f32, fy);
                let pixel = if sx < 0.0 || sy < 0.0 || sx > max_x || sy > max_y {
                    [0.0; 4]
                } else {
                    sample_catmull_rom_slice(src_pixels, wu, hu, sx, sy)
                };
                px.copy_from_slice(&pixel);
            }
        }
    });
}

#[derive(Debug, Clone, Copy)]
struct UnitSquareToQuad {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
    g: f32,
    h: f32,
}

impl UnitSquareToQuad {
    fn map(&self, u: f32, v: f32) -> (f32, f32) {
        let den = self.g * u + self.h * v + 1.0;
        if den.abs() < 1e-9 {
            return (u, v);
        }
        (
            (self.a * u + self.b * v + self.c) / den,
            (self.d * u + self.e * v + self.f) / den,
        )
    }
}

fn unit_square_to_quad(q: [[f32; 2]; 4]) -> Option<UnitSquareToQuad> {
    let (p0, p1, p2, p3) = (q[0], q[1], q[2], q[3]);
    let (d1x, d1y) = (p1[0] - p2[0], p1[1] - p2[1]);
    let (d2x, d2y) = (p3[0] - p2[0], p3[1] - p2[1]);
    let (sx, sy) = (
        (p0[0] - p1[0]) + (p2[0] - p3[0]),
        (p0[1] - p1[1]) + (p2[1] - p3[1]),
    );
    let den = d1x * d2y - d1y * d2x;
    if den.abs() < 1e-12 {
        return None;
    }
    let g = (sx * d2y - sy * d2x) / den;
    let h = (d1x * sy - d1y * sx) / den;
    Some(UnitSquareToQuad {
        a: p1[0] - p0[0] + g * p1[0],
        b: p3[0] - p0[0] + h * p3[0],
        c: p0[0],
        d: p1[1] - p0[1] + g * p1[1],
        e: p3[1] - p0[1] + h * p3[1],
        f: p0[1],
        g,
        h,
    })
}

/// 四边形凸校验（四顶点叉积同号；共线也拒 ✓）——透视四角拖拽的防呆（专家：约 5 行 ✓）。
pub fn quad_is_convex(q: [[f32; 2]; 4]) -> bool {
    let mut sign = 0.0f32;
    for i in 0..4 {
        let (a, b, c) = (q[i], q[(i + 1) % 4], q[(i + 2) % 4]);
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross.abs() < 1e-9 {
            return false;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

/// 镜头参数（**手动滑杆**；数据库预留接口，首期不做 ✓）。
#[derive(Debug, Clone, Copy)]
pub struct LensParams {
    /// 径向畸变 k1（`r_src = r_dst·(1+k1·r²+k2·r⁴)`）。
    pub k1: f32,
    /// 径向畸变 k2。
    pub k2: f32,
    /// TCA：R 通道缩放系数（G 恒为 1）。
    pub tca_r: f32,
    /// TCA：B 通道缩放系数。
    pub tca_b: f32,
    /// 暗角强度（0..1；`gain = 1/(1+v1·r²+v2·r⁴)`，v1=2·s、v2=0.5·s）。
    pub vignette_strength: f32,
    /// 自动裁剪（默认开；越界填透明时按内接缩放）。
    pub auto_crop: bool,
}

impl Default for LensParams {
    fn default() -> Self {
        Self {
            k1: 0.0,
            k2: 0.0,
            tca_r: 1.0,
            tca_b: 1.0,
            vignette_strength: 0.0,
            auto_crop: true,
        }
    }
}

fn lens_normalized(x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let rmax = (cx * cx + cy * cy).sqrt().max(1e-9);
    let (nx, ny) = ((x - cx) / rmax, (y - cy) / rmax);
    (nx, ny, nx * nx + ny * ny)
}

fn radial_distort(nx: f32, ny: f32, k1: f32, k2: f32) -> (f32, f32) {
    let r2 = nx * nx + ny * ny;
    let f = 1.0 + k1 * r2 + k2 * r2 * r2;
    (nx * f, ny * f)
}

fn geo_source_for(
    hom: Option<&UnitSquareToQuad>,
    lens: &LensParams,
    scale: f32,
    frame: (f32, f32),
    dx: f32,
    dy: f32,
) -> (f32, f32, f32) {
    let (wf, hf) = frame;
    let (u, v) = (0.5 + (dx / wf - 0.5) / scale, 0.5 + (dy / hf - 0.5) / scale);
    let (px, py) = match hom {
        Some(hom) => hom.map(u, v),
        None => (u * wf, v * hf),
    };
    let (_, _, r2) = lens_normalized(px, py, wf, hf);
    let (gx, gy) = if lens.k1 != 0.0 || lens.k2 != 0.0 {
        let (cx, cy) = (wf / 2.0, hf / 2.0);
        let (nx, ny, _) = lens_normalized(px, py, wf, hf);
        let (dnx, dny) = radial_distort(nx, ny, lens.k1, lens.k2);
        let rmax = (cx * cx + cy * cy).sqrt().max(1e-9);
        (cx + dnx * rmax, cy + dny * rmax)
    } else {
        (px, py)
    };
    (gx, gy, r2)
}

fn geo_auto_crop_scale(quad: Option<[[f32; 2]; 4]>, lens: &LensParams, frame: (f32, f32)) -> f32 {
    let (wf, hf) = frame;
    let mut scale = 1.0f32;
    if lens.auto_crop {
        if let Some(q) = quad {
            let edge = |i: usize, j: usize| {
                let (dx, dy) = (q[i][0] - q[j][0], q[i][1] - q[j][1]);
                (dx * dx + dy * dy).sqrt().max(1e-9)
            };
            let sx = (wf / edge(0, 1)).min(wf / edge(3, 2));
            let sy = (hf / edge(1, 2)).min(hf / edge(0, 3));
            scale = scale.max(sx.min(sy));
        }
        for (px, py) in [(0.0, 0.0), (wf, 0.0), (wf, hf), (0.0, hf)] {
            let (_, _, r2) = lens_normalized(px, py, wf, hf);
            scale = scale.max(1.0 + lens.k1 * r2 + lens.k2 * r2 * r2);
        }
        scale = scale.max(1.0);
    }
    scale
}

fn merged_geo_warp(
    buffer: &mut Buffer,
    hom: Option<UnitSquareToQuad>,
    quad: Option<[[f32; 2]; 4]>,
    lens: &LensParams,
    canvas: (f64, f64),
) {
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 {
        return;
    }
    let frame = (canvas.0 as f32, canvas.1 as f32);
    let scale = geo_auto_crop_scale(quad, lens, frame);
    let (cx, cy) = (frame.0 / 2.0, frame.1 / 2.0);
    let (v1, v2) = (2.0 * lens.vignette_strength, 0.5 * lens.vignette_strength);
    thread_local! {
        static GEO_WARP_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut snapshot = GEO_WARP_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    snapshot.clear();
    snapshot.extend_from_slice(buffer.pixels());
    struct GeoScratchGuard(Vec<f32>);
    impl Drop for GeoScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                GEO_WARP_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let guard = GeoScratchGuard(snapshot);
    let src_pixels: &[f32] = &guard.0;
    let bbox = buffer.bbox();
    let (fox, foy) = (bbox.x as f32, bbox.y as f32);
    let (wu, hu) = (w as usize, h as usize);
    let max_x = (w - 1) as f32;
    let max_y = (h - 1) as f32;
    let in_window = |sx: f32, sy: f32| sx >= 0.0 && sy >= 0.0 && sx <= max_x && sy <= max_y;
    let row_len = wu * 4;
    let tca_r_active = lens.tca_r != 1.0;
    let tca_b_active = lens.tca_b != 1.0;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let dy = foy + (y0 + ry) as f32;
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let dx = fox + x as f32;
                let (gx, gy, r2) = geo_source_for(hom.as_ref(), lens, scale, frame, dx, dy);
                let (lx, ly) = (gx - fox, gy - foy);
                if !in_window(lx, ly) {
                    px.copy_from_slice(&[0.0; 4]);
                    continue;
                }
                let base = sample_catmull_rom_slice(src_pixels, wu, hu, lx, ly);
                let gain = 1.0 / (1.0 + v1 * r2 + v2 * r2 * r2);
                let r_val = if !tca_r_active {
                    base[0]
                } else {
                    let (sx, sy) = (
                        cx + (gx - cx) * lens.tca_r - fox,
                        cy + (gy - cy) * lens.tca_r - foy,
                    );
                    if in_window(sx, sy) {
                        sample_catmull_rom_channel(src_pixels, wu, hu, sx, sy, 0)
                    } else {
                        0.0
                    }
                };
                let b_val = if !tca_b_active {
                    base[2]
                } else {
                    let (sx, sy) = (
                        cx + (gx - cx) * lens.tca_b - fox,
                        cy + (gy - cy) * lens.tca_b - foy,
                    );
                    if in_window(sx, sy) {
                        sample_catmull_rom_channel(src_pixels, wu, hu, sx, sy, 2)
                    } else {
                        0.0
                    }
                };
                px[0] = (r_val * gain).max(0.0);
                px[1] = (base[1] * gain).max(0.0);
                px[2] = (b_val * gain).max(0.0);
                px[3] = base[3];
            }
        }
    });
}

/// **镜头校正**（手动参数；单次逆映射 ✓）。`k1/k2` 畸变、`tca_r/tca_b` 色差、
#[allow(clippy::too_many_arguments)]
pub fn lens_correction(
    buffer: &mut Buffer,
    k1: f32,
    k2: f32,
    tca_r: f32,
    tca_b: f32,
    vignette_strength: f32,
    auto_crop: bool,
    canvas: (f64, f64),
) {
    merged_geo_warp(
        buffer,
        None,
        None,
        &LensParams {
            k1,
            k2,
            tca_r,
            tca_b,
            vignette_strength,
            auto_crop,
        },
        canvas,
    );
}

/// **透视校正**（四角拖拽 MVP）。`quad` 为源四边形（顺序 q0..q3 对应矩形四角，
pub fn perspective_warp(
    buffer: &mut Buffer,
    quad: [[f32; 2]; 4],
    k1: f32,
    k2: f32,
    auto_crop: bool,
    canvas: (f64, f64),
) -> bool {
    if !quad_is_convex(quad) {
        return false;
    }
    let Some(hom) = unit_square_to_quad(quad) else {
        return false;
    };
    merged_geo_warp(
        buffer,
        Some(hom),
        Some(quad),
        &LensParams {
            k1,
            k2,
            auto_crop,
            ..LensParams::default()
        },
        canvas,
    );
    true
}

fn geo_displacement_bound(
    hom: Option<&UnitSquareToQuad>,
    lens: &LensParams,
    scale: f32,
    frame: (f32, f32),
) -> u32 {
    let (wf, hf) = frame;
    if wf <= 0.0 || hf <= 0.0 {
        return 0;
    }
    let (cx, cy) = (wf / 2.0, hf / 2.0);
    let mut bound = 0.0f32;
    const GRID: u32 = 32;
    for iy in 0..=GRID {
        for ix in 0..=GRID {
            let (dx, dy) = (wf * ix as f32 / GRID as f32, hf * iy as f32 / GRID as f32);
            let (gx, gy, _) = geo_source_for(hom, lens, scale, frame, dx, dy);
            for (sx, sy) in [
                (gx, gy),
                (cx + (gx - cx) * lens.tca_r, cy + (gy - cy) * lens.tca_r),
                (cx + (gx - cx) * lens.tca_b, cy + (gy - cy) * lens.tca_b),
            ] {
                bound = bound.max((sx - dx).abs()).max((sy - dy).abs());
            }
        }
    }
    let cell = {
        let ca = wf / GRID as f32;
        let cb = hf / GRID as f32;
        (ca * ca + cb * cb).sqrt()
    };
    (bound + cell + 1.0).ceil() as u32
}

fn box_blur_scalar_horiz_band(band: &mut [f32], w: usize, r: i64, inv_window: f32) {
    let w_max = w as i64 - 1;
    let ru = r as usize;
    let mid_end = w.saturating_sub(ru + 1);
    let rows = band.len() / w;
    let mut row_buf = vec![0.0f32; w * 4];
    let mut y = 0usize;
    if ru < mid_end {
        while y + 4 <= rows {
            let b0 = y * w;
            row_buf.copy_from_slice(&band[b0..b0 + w * 4]);
            let (r0, rest) = row_buf.split_at(w);
            let (r1, rest) = rest.split_at(w);
            let (r2, r3) = rest.split_at(w);
            let (d0, rest) = band[b0..b0 + w * 4].split_at_mut(w);
            let (d1, rest) = rest.split_at_mut(w);
            let (d2, d3) = rest.split_at_mut(w);
            let mut a0 = r0[0] * (ru + 1) as f32;
            let mut a1 = r1[0] * (ru + 1) as f32;
            let mut a2 = r2[0] * (ru + 1) as f32;
            let mut a3 = r3[0] * (ru + 1) as f32;
            for x in 1..=ru {
                a0 += r0[x];
                a1 += r1[x];
                a2 += r2[x];
                a3 += r3[x];
            }
            for x in 0..ru {
                d0[x] = a0 * inv_window;
                d1[x] = a1 * inv_window;
                d2[x] = a2 * inv_window;
                d3[x] = a3 * inv_window;
                let enter = x + ru + 1;
                a0 = a0 - r0[0] + r0[enter];
                a1 = a1 - r1[0] + r1[enter];
                a2 = a2 - r2[0] + r2[enter];
                a3 = a3 - r3[0] + r3[enter];
            }
            for x in ru..mid_end {
                d0[x] = a0 * inv_window;
                d1[x] = a1 * inv_window;
                d2[x] = a2 * inv_window;
                d3[x] = a3 * inv_window;
                let leave = x - ru;
                let enter = x + ru + 1;
                a0 = a0 - r0[leave] + r0[enter];
                a1 = a1 - r1[leave] + r1[enter];
                a2 = a2 - r2[leave] + r2[enter];
                a3 = a3 - r3[leave] + r3[enter];
            }
            let last = w - 1;
            for x in mid_end..w {
                d0[x] = a0 * inv_window;
                d1[x] = a1 * inv_window;
                d2[x] = a2 * inv_window;
                d3[x] = a3 * inv_window;
                if x < last {
                    let leave = x - ru;
                    a0 = a0 - r0[leave] + r0[last];
                    a1 = a1 - r1[leave] + r1[last];
                    a2 = a2 - r2[leave] + r2[last];
                    a3 = a3 - r3[leave] + r3[last];
                }
            }
            y += 4;
        }
    }
    let row = &mut row_buf[..w];
    for dst_row in band[y * w..].chunks_exact_mut(w) {
        row.copy_from_slice(dst_row);
        let mut acc = 0.0f32;
        for offset in -r..=r {
            acc += row[offset.clamp(0, w_max) as usize];
        }
        if ru < mid_end {
            for x in 0..ru {
                dst_row[x] = acc * inv_window;
                acc -= row[0];
                acc += row[(x + ru + 1).min(w - 1)];
            }
            for x in ru..mid_end {
                dst_row[x] = acc * inv_window;
                acc -= row[x - ru];
                acc += row[x + ru + 1];
            }
            for x in mid_end..w {
                dst_row[x] = acc * inv_window;
                if (x as i64) < w_max {
                    acc -= row[(x as i64 - r).clamp(0, w_max) as usize];
                    acc += row[w - 1];
                }
            }
        } else {
            for x in 0..w {
                dst_row[x] = acc * inv_window;
                if (x as i64) < w_max {
                    acc -= row[(x as i64 - r).clamp(0, w_max) as usize];
                    acc += row[(x as i64 + r + 1).clamp(0, w_max) as usize];
                }
            }
        }
    }
}

fn box_blur_scalar_vert_band(
    out_band: &mut [f32],
    snapshot: &[f32],
    w: usize,
    h: usize,
    y0: usize,
    r: i64,
    inv_window: f32,
) {
    let h_max = h as i64 - 1;
    let band_rows = out_band.len() / w;
    let mut acc = vec![0.0f32; w];
    for offset in -r..=r {
        let sy = (y0 as i64 + offset).clamp(0, h_max) as usize;
        crate::simd::add_row(&mut acc, &snapshot[sy * w..(sy + 1) * w]);
    }
    for rel in 0..band_rows {
        let y = y0 + rel;
        let dst_row = &mut out_band[rel * w..(rel + 1) * w];
        if rel + 1 < band_rows {
            let leave = (y as i64 - r).clamp(0, h_max) as usize;
            let enter = (y as i64 + r + 1).clamp(0, h_max) as usize;
            crate::simd::blur_vert_step(
                dst_row,
                &mut acc,
                &snapshot[enter * w..(enter + 1) * w],
                &snapshot[leave * w..(leave + 1) * w],
                inv_window,
            );
        } else {
            crate::simd::scale_row(dst_row, &acc, inv_window);
        }
    }
}

fn box_blur_scalar_inner(data: &mut [f32], w: u32, h: u32, radius: u32, allow_parallel: bool) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let (w, h) = (w as usize, h as usize);
    let inv_window = 1.0 / (radius as usize * 2 + 1) as f32;
    let r = radius as i64;

    #[allow(unused_mut, unused_assignments)]
    let mut par_workers = 1usize;
    #[cfg(not(target_arch = "wasm32"))]
    if allow_parallel && w * h >= crate::rows::PARALLEL_MIN_PIXELS {
        par_workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
    }

    // Horizontal pass: parallel row bands when allowed and large enough.
    let mut horiz_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    if par_workers > 1 {
        let bands = crate::rows::split_bands(h as u32, par_workers);
        if bands.len() > 1 {
            let mut jobs: Vec<&mut [f32]> = Vec::with_capacity(bands.len());
            let mut rest = &mut data[..w * h];
            for &(_, band_rows) in &bands {
                let (head, tail) = rest.split_at_mut(band_rows as usize * w);
                jobs.push(head);
                rest = tail;
            }
            std::thread::scope(|scope| {
                for band in jobs {
                    scope.spawn(move || box_blur_scalar_horiz_band(band, w, r, inv_window));
                }
            });
            horiz_done = true;
        }
    }
    if !horiz_done {
        box_blur_scalar_horiz_band(&mut data[..w * h], w, r, inv_window);
    }

    // Vertical pass: row-major sliding accumulator driven by AVX2 row kernels (sequential cache access).
    thread_local! {
        static SCALAR_VERT_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut snapshot_vec = SCALAR_VERT_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    snapshot_vec.clear();
    snapshot_vec.extend_from_slice(&data[..w * h]);
    struct ScalarVertGuard(Vec<f32>);
    impl Drop for ScalarVertGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 8 * 1024 * 1024 {
                v.clear();
                SCALAR_VERT_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let snapshot_guard = ScalarVertGuard(snapshot_vec);
    let snapshot: &[f32] = &snapshot_guard.0;

    let mut vert_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    if par_workers > 1 {
        let bands = crate::rows::split_bands(h as u32, par_workers);
        if bands.len() > 1 {
            let mut jobs: Vec<(usize, &mut [f32])> = Vec::with_capacity(bands.len());
            let mut rest = &mut data[..w * h];
            for &(y0, band_rows) in &bands {
                let (head, tail) = rest.split_at_mut(band_rows as usize * w);
                jobs.push((y0 as usize, head));
                rest = tail;
            }
            std::thread::scope(|scope| {
                for (y0, out_band) in jobs {
                    scope.spawn(move || {
                        box_blur_scalar_vert_band(out_band, snapshot, w, h, y0, r, inv_window)
                    });
                }
            });
            vert_done = true;
        }
    }
    if !vert_done {
        box_blur_scalar_vert_band(&mut data[..w * h], snapshot, w, h, 0, r, inv_window);
    }
}

fn box_blur_scalar(data: &mut [f32], w: u32, h: u32, radius: u32) {
    box_blur_scalar_inner(data, w, h, radius, true);
}

fn guided_filter_self(y: &mut [f32], w: u32, h: u32, radius: u32, epsilon: f32) {
    guided_filter_self_blend(y, w, h, radius, epsilon, 1.0);
}

fn guided_filter_self_blend(y: &mut [f32], w: u32, h: u32, radius: u32, epsilon: f32, blend: f32) {
    let n = (w * h) as usize;
    thread_local! {
        static GUIDED_FILTER_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut scratch = GUIDED_FILTER_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    scratch.clear();
    scratch.resize(n * 2, 0.0);
    struct GuidedScratchGuard(Vec<f32>);
    impl Drop for GuidedScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                GUIDED_FILTER_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut scratch_guard = GuidedScratchGuard(scratch);
    let (mean_i, mean_ii) = scratch_guard.0.split_at_mut(n);

    #[allow(unused_mut, unused_assignments)]
    let mut gf_workers = 1usize;
    #[cfg(not(target_arch = "wasm32"))]
    if n >= crate::rows::PARALLEL_MIN_PIXELS {
        gf_workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
    }

    if gf_workers > 1 {
        let chunk = n.div_ceil(gf_workers);
        std::thread::scope(|scope| {
            for ((yc, mi_c), mii_c) in y
                .chunks(chunk)
                .zip(mean_i.chunks_mut(chunk))
                .zip(mean_ii.chunks_mut(chunk))
            {
                scope.spawn(move || crate::simd::guided_init_sq_slice(yc, mi_c, mii_c));
            }
        });
    } else {
        crate::simd::guided_init_sq_slice(y, mean_i, mean_ii);
    }

    #[allow(unused_mut, unused_assignments)]
    let mut did_par_mean = false;
    #[cfg(not(target_arch = "wasm32"))]
    if gf_workers > 1 {
        std::thread::scope(|scope| {
            let h1 = scope.spawn(|| box_blur_scalar_inner(mean_i, w, h, radius, false));
            box_blur_scalar_inner(mean_ii, w, h, radius, false);
            let _ = h1.join();
        });
        did_par_mean = true;
    }
    if !did_par_mean {
        box_blur_scalar_inner(mean_i, w, h, radius, false);
        box_blur_scalar_inner(mean_ii, w, h, radius, false);
    }

    if gf_workers > 1 {
        let chunk = n.div_ceil(gf_workers);
        std::thread::scope(|scope| {
            for (mi_c, mii_c) in mean_i.chunks_mut(chunk).zip(mean_ii.chunks_mut(chunk)) {
                scope.spawn(move || crate::simd::guided_ab_slice(mi_c, mii_c, epsilon));
            }
        });
    } else {
        crate::simd::guided_ab_slice(mean_i, mean_ii, epsilon);
    }
    let a = mean_ii;
    let b = mean_i;

    #[allow(unused_mut, unused_assignments)]
    let mut did_par_ab = false;
    #[cfg(not(target_arch = "wasm32"))]
    if gf_workers > 1 {
        std::thread::scope(|scope| {
            let h1 = scope.spawn(|| box_blur_scalar_inner(a, w, h, radius, false));
            box_blur_scalar_inner(b, w, h, radius, false);
            let _ = h1.join();
        });
        did_par_ab = true;
    }
    if !did_par_ab {
        box_blur_scalar_inner(a, w, h, radius, false);
        box_blur_scalar_inner(b, w, h, radius, false);
    }

    if gf_workers > 1 {
        let chunk = n.div_ceil(gf_workers);
        std::thread::scope(|scope| {
            for ((yc, ac), bc) in y
                .chunks_mut(chunk)
                .zip(a.chunks(chunk))
                .zip(b.chunks(chunk))
            {
                scope.spawn(move || crate::simd::guided_apply_slice(yc, ac, bc, blend));
            }
        });
    } else {
        crate::simd::guided_apply_slice(y, a, b, blend);
    }
}

/// **降噪**（专家路线：自引导滤波 + √Linear 感知映射 + 亮色分离）。
pub fn denoise(buffer: &mut Buffer, luminance: f32, detail: f32, color: f32) {
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 {
        return;
    }
    let luminance = luminance.clamp(0.0, 1.0);
    let detail = detail.clamp(0.0, 1.0);
    let color = color.clamp(0.0, 1.0);
    if luminance == 0.0 && color == 0.0 {
        return;
    }
    let (wu, hu) = (w as usize, h as usize);
    let n = wu * hu;
    thread_local! {
        static DENOISE_YCBCR_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut ycbcr_vec = DENOISE_YCBCR_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    ycbcr_vec.clear();
    ycbcr_vec.resize(n * 3, 0.0);
    struct DenoiseYcbcrGuard(Vec<f32>);
    impl Drop for DenoiseYcbcrGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 24 * 1024 * 1024 {
                v.clear();
                DENOISE_YCBCR_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut ycbcr_guard = DenoiseYcbcrGuard(ycbcr_vec);
    let (y, cb_cr) = ycbcr_guard.0.split_at_mut(n);
    let (cb, cr) = cb_cr.split_at_mut(n);

    // Fused RGBA -> √Linear -> YCbCr encode (eliminates r, g, b, alpha intermediate buffers).
    const INV_0886: f32 = 0.5 / 0.886;
    const INV_0701: f32 = 0.5 / 0.701;
    let encode_chunk = |src: &[f32], y_dst: &mut [f32], cb_dst: &mut [f32], cr_dst: &mut [f32]| {
        for (((pix, yo), cbo), cro) in src
            .chunks_exact(4)
            .zip(y_dst.iter_mut())
            .zip(cb_dst.iter_mut())
            .zip(cr_dst.iter_mut())
        {
            let a = pix[3];
            if a > 0.0 {
                let (r, g, b) = if a == 1.0 {
                    (
                        pix[0].max(0.0).sqrt(),
                        pix[1].max(0.0).sqrt(),
                        pix[2].max(0.0).sqrt(),
                    )
                } else {
                    let inv_a = 1.0 / a;
                    (
                        (pix[0] * inv_a).max(0.0).sqrt(),
                        (pix[1] * inv_a).max(0.0).sqrt(),
                        (pix[2] * inv_a).max(0.0).sqrt(),
                    )
                };
                let yy = 0.299 * r + 0.587 * g + 0.114 * b;
                *yo = yy;
                *cbo = (b - yy) * INV_0886 + 0.5;
                *cro = (r - yy) * INV_0701 + 0.5;
            } else {
                *yo = 0.0;
                *cbo = 0.5;
                *cro = 0.5;
            }
        }
    };

    #[allow(unused_mut, unused_assignments)]
    let mut did_parallel_encode = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        did_parallel_encode = {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && n >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(h, workers);
                if bands.len() > 1 {
                    let src_all = buffer.pixels();
                    let mut rest_y = &mut *y;
                    let mut rest_cb = &mut *cb;
                    let mut rest_cr = &mut *cr;
                    let mut jobs = Vec::with_capacity(bands.len());
                    for &(y0, band_rows) in &bands {
                        let count = band_rows as usize * wu;
                        let src_slice =
                            &src_all[y0 as usize * wu * 4..(y0 as usize * wu + count) * 4];
                        let (yh, yt) = rest_y.split_at_mut(count);
                        let (cbh, cbt) = rest_cb.split_at_mut(count);
                        let (crh, crt) = rest_cr.split_at_mut(count);
                        jobs.push((src_slice, yh, cbh, crh));
                        rest_y = yt;
                        rest_cb = cbt;
                        rest_cr = crt;
                    }
                    let enc_ref = &encode_chunk;
                    std::thread::scope(|scope| {
                        for (s, ys, cbs, crs) in jobs {
                            scope.spawn(move || enc_ref(s, ys, cbs, crs));
                        }
                    });
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
    }

    if !did_parallel_encode {
        encode_chunk(buffer.pixels(), y, cb, cr);
    }

    let chroma_r = (color * 12.0).round() as u32;
    let luma_r = (1.0 + detail * 8.0).round() as u32;
    let epsilon = 1e-4 + luminance * 5e-3;

    // Run Y guided filter, Cb blur, and Cr blur concurrently (3 independent planes).
    #[allow(unused_mut, unused_assignments)]
    let mut did_par_ycbcr = false;
    #[cfg(not(target_arch = "wasm32"))]
    if n >= crate::rows::PARALLEL_MIN_PIXELS && crate::render::workers(None) > 1 {
        std::thread::scope(|scope| {
            let h_cb = if chroma_r > 0 {
                Some(scope.spawn(|| box_blur_scalar(cb, w, h, chroma_r)))
            } else {
                None
            };
            let h_cr = if chroma_r > 0 {
                Some(scope.spawn(|| box_blur_scalar(cr, w, h, chroma_r)))
            } else {
                None
            };
            if luminance > 0.0 {
                guided_filter_self_blend(y, w, h, luma_r, epsilon, luminance);
            }
            if let Some(handle) = h_cb {
                let _ = handle.join();
            }
            if let Some(handle) = h_cr {
                let _ = handle.join();
            }
        });
        did_par_ycbcr = true;
    }
    if !did_par_ycbcr {
        if luminance > 0.0 {
            guided_filter_self_blend(y, w, h, luma_r, epsilon, luminance);
        }
        if chroma_r > 0 {
            box_blur_scalar(cb, w, h, chroma_r);
            box_blur_scalar(cr, w, h, chroma_r);
        }
    }

    // Parallel YCbCr -> Linear RGBA decode (alpha preserved in-place from buffer.pixels()).
    let y_ref: &[f32] = &*y;
    let cb_ref: &[f32] = &*cb;
    let cr_ref: &[f32] = &*cr;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        let start = y0 * wu;
        for (i, px) in band.chunks_exact_mut(4).enumerate() {
            let idx = start + i;
            let yy = y_ref[idx];
            let cbd = cb_ref[idx] - 0.5;
            let crd = cr_ref[idx] - 0.5;
            let rr = (yy + 1.402 * crd).max(0.0);
            let gg = (yy - 0.344136 * cbd - 0.714136 * crd).max(0.0);
            let bb = (yy + 1.772 * cbd).max(0.0);
            let a = px[3];
            if a == 1.0 {
                px[0] = (rr * rr).min(1.0);
                px[1] = (gg * gg).min(1.0);
                px[2] = (bb * bb).min(1.0);
            } else {
                px[0] = (rr * rr * a).clamp(0.0, a);
                px[1] = (gg * gg * a).clamp(0.0, a);
                px[2] = (bb * bb * a).clamp(0.0, a);
            }
        }
    });
}

fn estimate_air_from_buffer(buffer: &Buffer) -> [f32; 3] {
    const BINS: usize = 512;
    const SCALE: f32 = (BINS - 1) as f32;
    let accumulate_slice =
        |pixels: &[f32]| -> ([u64; BINS], [f64; BINS], [f64; BINS], [f64; BINS], u64) {
            let mut hist = [0u64; BINS];
            let mut sum_r = [0.0f64; BINS];
            let mut sum_g = [0.0f64; BINS];
            let mut sum_b = [0.0f64; BINS];
            let mut total = 0u64;
            for pixel in pixels.chunks_exact(4) {
                let alpha = pixel[3];
                if alpha <= 0.0 {
                    continue;
                }
                let (r, g, b) = if alpha == 1.0 {
                    (pixel[0], pixel[1], pixel[2])
                } else {
                    let inv_a = 1.0 / alpha;
                    (pixel[0] * inv_a, pixel[1] * inv_a, pixel[2] * inv_a)
                };
                let dark = r.min(g).min(b).clamp(0.0, 1.0);
                let bin = ((dark * SCALE) as usize).min(BINS - 1);
                hist[bin] += 1;
                sum_r[bin] += f64::from(r);
                sum_g[bin] += f64::from(g);
                sum_b[bin] += f64::from(b);
                total += 1;
            }
            (hist, sum_r, sum_g, sum_b, total)
        };
    let pixels = buffer.pixels();
    let n_px = pixels.len() / 4;
    let (mut hist, mut sum_r, mut sum_g, mut sum_b, mut total) = (
        [0u64; BINS],
        [0.0f64; BINS],
        [0.0f64; BINS],
        [0.0f64; BINS],
        0u64,
    );
    #[allow(unused_mut, unused_assignments)]
    let mut did_par = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && n_px >= crate::rows::PARALLEL_MIN_PIXELS {
            let chunk_floats = n_px.div_ceil(workers) * 4;
            let partials: Vec<_> = std::thread::scope(|scope| {
                let handles: Vec<_> = pixels
                    .chunks(chunk_floats)
                    .map(|slice| scope.spawn(move || accumulate_slice(slice)))
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            for (ph, pr, pg, pb, pt) in partials {
                total += pt;
                for i in 0..BINS {
                    hist[i] += ph[i];
                    sum_r[i] += pr[i];
                    sum_g[i] += pg[i];
                    sum_b[i] += pb[i];
                }
            }
            did_par = true;
        }
    }
    if !did_par {
        let res = accumulate_slice(pixels);
        hist = res.0;
        sum_r = res.1;
        sum_g = res.2;
        sum_b = res.3;
        total = res.4;
    }
    if total == 0 {
        return [0.95, 0.95, 0.95];
    }
    let need = ((total as f64 * 0.001).ceil() as u64).max(1);
    let mut acc = 0u64;
    let mut ar = 0.0f64;
    let mut ag = 0.0f64;
    let mut ab = 0.0f64;
    for bin in (0..BINS).rev() {
        let c = hist[bin];
        if c > 0 {
            acc += c;
            ar += sum_r[bin];
            ag += sum_g[bin];
            ab += sum_b[bin];
            if acc >= need {
                break;
            }
        }
    }
    if acc == 0 {
        return [0.95, 0.95, 0.95];
    }
    let scale = 1.0 / acc as f64;
    let air = [
        (ar * scale) as f32,
        (ag * scale) as f32,
        (ab * scale) as f32,
    ]
    .map(|v| v.clamp(0.05, 1.0));
    damp_air_chromaticity(air)
}

/// **去雾调整（Presence）**：`amount` −1..1，0 = 逐位恒等 ✓。
pub fn dehaze_adjustment(buffer: &mut Buffer, amount: f32) {
    let amount = amount.clamp(-1.0, 1.0);
    if amount == 0.0 {
        return;
    }
    let air = estimate_air_from_buffer(buffer);
    if amount > 0.0 {
        dehaze(buffer, air, amount * 0.95, 0.1);
    } else {
        let haze = -amount * 0.6;
        for_each_straight_color(buffer, |color| {
            for (channel, slot) in color.iter_mut().enumerate() {
                *slot = (*slot * (1.0 - haze) + air[channel] * haze).clamp(0.0, 1.0);
            }
        });
    }
}

fn guided_detail_adjust(
    buffer: &mut Buffer,
    amount: f32,
    radius: u32,
    epsilon: f32,
    midtone_weighted: bool,
) {
    let amount = amount.clamp(-1.0, 1.0);
    if amount == 0.0 {
        return;
    }
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 {
        return;
    }
    let (wu, hu) = (w as usize, h as usize);
    let n = wu * hu;
    let mut luma = vec![0.0f32; n];
    let extract_luma = |src: &[f32], dst: &mut [f32]| {
        crate::simd::extract_srgb_luma_row(src, dst);
    };
    #[allow(unused_mut, unused_assignments)]
    let mut did_parallel_luma = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        did_parallel_luma = {
            let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
            if workers > 1 && n >= crate::rows::PARALLEL_MIN_PIXELS {
                let bands = crate::rows::split_bands(h, workers);
                if bands.len() > 1 {
                    let src_all = buffer.pixels();
                    let mut rest = luma.as_mut_slice();
                    let mut jobs = Vec::with_capacity(bands.len());
                    for &(y0, band_rows) in &bands {
                        let count = band_rows as usize * wu;
                        let src_slice =
                            &src_all[y0 as usize * wu * 4..(y0 as usize * wu + count) * 4];
                        let (head, tail) = rest.split_at_mut(count);
                        jobs.push((src_slice, head));
                        rest = tail;
                    }
                    let ext_ref = &extract_luma;
                    std::thread::scope(|scope| {
                        for (src_slice, dst_slice) in jobs {
                            scope.spawn(move || ext_ref(src_slice, dst_slice));
                        }
                    });
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
    }
    if !did_parallel_luma {
        extract_luma(buffer.pixels(), &mut luma);
    }

    let mut base = luma.clone();
    guided_filter_self(&mut base, w, h, radius, epsilon);

    let luma_ref = luma.as_slice();
    let base_ref = base.as_slice();
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        let start = y0 * wu;
        for (i, px) in band.chunks_exact_mut(4).enumerate() {
            let alpha = px[3];
            if alpha <= 0.0 {
                continue;
            }
            let idx = start + i;
            let l = luma_ref[idx];
            if l <= 0.0 {
                continue;
            }
            let weight = if midtone_weighted {
                let centered = 2.0 * l.clamp(0.0, 1.0) - 1.0;
                (1.0 - centered * centered).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let new_luma = l + amount * (l - base_ref[idx]) * weight;
            let scale = (new_luma / l).max(0.0);
            if (scale - 1.0).abs() <= 1e-6 {
                continue;
            }
            px[0] *= scale;
            px[1] *= scale;
            px[2] *= scale;
        }
    });
}

/// **局部对比调整（Presence Clarity）**：`amount` −1..1，0 = 逐位恒等 ✓。
pub fn clarity_adjustment(buffer: &mut Buffer, amount: f32) {
    guided_detail_adjust(buffer, amount, 16, 0.005, true);
}

/// **纹理调整（Presence Texture）**：`amount` −1..1，0 = 逐位恒等 ✓。
pub fn texture_adjustment(buffer: &mut Buffer, amount: f32) {
    guided_detail_adjust(buffer, amount, 3, 0.001, false);
}

/// 可分离方框模糊（`passes` 趟近似高斯；边缘按 clamp 复制）。
pub fn box_blur(buffer: &mut Buffer, radius: u32, passes: u32) {
    let radius = clamp_blur_radius(radius);
    let passes = clamp_blur_passes(passes);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let Some((mut cur_y0, mut cur_y1)) = nonzero_row_span(buffer.pixels(), w * 4, h) else {
        return;
    };
    thread_local! {
        static BOX_BLUR_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let r = radius as usize;
    let snapshot = BOX_BLUR_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    struct BoxBlurScratchGuard(Vec<f32>);
    impl Drop for BoxBlurScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                BOX_BLUR_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut snapshot_guard = BoxBlurScratchGuard(snapshot);
    for _ in 0..passes {
        blur_horizontal_range(buffer, radius, cur_y0, cur_y1 + 1);
        let next_y0 = cur_y0.saturating_sub(r);
        let next_y1 = (cur_y1 + r).min(h - 1);
        blur_vertical_with_scratch_range(
            buffer,
            radius,
            &mut snapshot_guard.0,
            next_y0,
            next_y1 + 1,
        );
        cur_y0 = next_y0;
        cur_y1 = next_y1;
    }
}

fn clamp_blur_radius(radius: u32) -> u32 {
    radius.min(MAX_BLUR_RADIUS)
}

fn clamp_blur_passes(passes: u32) -> u32 {
    passes.clamp(1, MAX_BLUR_PASSES)
}

/// 高斯模糊（按 `sigma` 生成一维核，可分离；核为确定性浮点权重）。
pub fn gaussian_blur(buffer: &mut Buffer, sigma: f32) {
    if sigma <= 0.0 {
        return;
    }
    let sigma = sigma.min(MAX_BLUR_SIGMA);
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    {
        let count = (buffer.width() as usize).saturating_mul(buffer.height() as usize);
        let min_pixels = match crate::buffer::quantizer_device_class() {
            Some(class) => gpu_blur_min_pixels(class),
            None => GPU_BLUR_MIN_PIXELS,
        };
        if count >= min_pixels {
            if let Some(out) = try_gpu_gaussian_blur(buffer, sigma) {
                buffer.pixels_mut().copy_from_slice(&out);
                return;
            }
        }
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w == 0 || h == 0 {
        return;
    }
    let Some((nz_y0, nz_y1)) = nonzero_row_span(buffer.pixels(), w * 4, h) else {
        return;
    };
    let radius = (sigma * 3.0).ceil().max(1.0) as i32;
    let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
    let mut sum = 0.0f32;
    for offset in -radius..=radius {
        let value = libm::expf(-((offset * offset) as f32) / (2.0 * sigma * sigma));
        kernel.push(value);
        sum += value;
    }
    for weight in kernel.iter_mut() {
        *weight /= sum;
    }
    convolve_horizontal_range(buffer, &kernel, radius, nz_y0, nz_y1 + 1);
    let v_y0 = nz_y0.saturating_sub(radius as usize);
    let v_y1 = (nz_y1 + 1 + radius as usize).min(h);
    convolve_vertical_range(buffer, &kernel, radius, v_y0, v_y1);
}

/// 对显示编码 RGBA8 缓冲施加高斯模糊（期 4 D1，频率分离的低频层用）。
pub fn gaussian_blur_rgba8(pixels: &[u8], width: u32, height: u32, sigma: f32) -> Vec<u8> {
    let count = (width as usize).saturating_mul(height as usize);
    assert_eq!(
        pixels.len(),
        count * 4,
        "gaussian_blur_rgba8 输入长度必须是 width × height × 4"
    );
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let (w, h) = (width as usize, height as usize);
    let row_len = w * 4;
    thread_local! {
        static GAUSS_RGBA8_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut scratch = GAUSS_RGBA8_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if scratch.len() != count * 4 {
        scratch.resize(count * 4, 0.0);
    }
    let mut buffer = Buffer::from_f32_vec(0, 0, width, height, scratch)
        .expect("gaussian_blur_rgba8 scratch len");
    const INV255: f32 = 1.0 / 255.0;
    parallel_row_bands(buffer.pixels_mut(), w, h, |rel_y, dst_band| {
        let src_band = &pixels[rel_y * row_len..rel_y * row_len + dst_band.len()];
        for (s, d) in src_band.chunks_exact(4).zip(dst_band.chunks_exact_mut(4)) {
            let a_u8 = s[3];
            if a_u8 == 255 {
                d[0] = f32::from(s[0]) * INV255;
                d[1] = f32::from(s[1]) * INV255;
                d[2] = f32::from(s[2]) * INV255;
                d[3] = 1.0;
            } else {
                let a = f32::from(a_u8) * INV255;
                let k = a * INV255;
                d[0] = f32::from(s[0]) * k;
                d[1] = f32::from(s[1]) * k;
                d[2] = f32::from(s[2]) * k;
                d[3] = a;
            }
        }
    });
    gaussian_blur(&mut buffer, sigma);
    let mut out = vec![0u8; count * 4];
    let src_f32 = buffer.pixels();
    let convert_out = |row_start: usize, rows: usize, dst_band: &mut [u8]| {
        let src_band = &src_f32[row_start * row_len..(row_start + rows) * row_len];
        for (s, d) in src_band.chunks_exact(4).zip(dst_band.chunks_exact_mut(4)) {
            let a = s[3];
            if a >= 1.0 {
                d[0] = (s[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                d[1] = (s[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                d[2] = (s[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                d[3] = 255;
            } else if a > 0.0 {
                let inv_a = 1.0 / a;
                d[0] = ((s[0] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                d[1] = ((s[1] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                d[2] = ((s[2] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                d[3] = (a * 255.0 + 0.5) as u8;
            } else {
                d[0] = 0;
                d[1] = 0;
                d[2] = 0;
                d[3] = 0;
            }
        }
    };
    let mut par_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && count >= crate::rows::PARALLEL_MIN_PIXELS {
            crate::rows::for_each_band_mut(h, row_len, workers, &mut out, convert_out);
            par_done = true;
        }
    }
    if !par_done {
        convert_out(0, h, &mut out);
    }
    let recycled = buffer.into_pixels();
    if recycled.capacity() <= 16 * 1024 * 1024 {
        GAUSS_RGBA8_SCRATCH.with(|c| *c.borrow_mut() = recycled);
    }
    out
}

fn blur_horizontal_band(pixels: &mut [f32], width: usize, radius: u32) {
    let row_len = width * 4;
    let rows = pixels.len() / row_len;
    let inv_window = 1.0f32 / (radius * 2 + 1) as f32;
    let r = radius as usize;
    let r_i64 = radius as i64;
    let last = width as i64 - 1;
    let mut row = vec![0.0f32; row_len];
    let inner_start = r.min(width);
    let inner_end = width.saturating_sub(r + 1).max(inner_start);
    for ry in 0..rows {
        let out_row = &mut pixels[ry * row_len..(ry + 1) * row_len];
        row.copy_from_slice(out_row);
        let mut acc = [0.0f32; 4];
        for offset in -r_i64..=r_i64 {
            let base = (offset.clamp(0, last) as usize) * 4;
            acc[0] += row[base];
            acc[1] += row[base + 1];
            acc[2] += row[base + 2];
            acc[3] += row[base + 3];
        }
        // Left border (clamped)
        for x in 0..inner_start {
            let dst = x * 4;
            out_row[dst] = acc[0] * inv_window;
            out_row[dst + 1] = acc[1] * inv_window;
            out_row[dst + 2] = acc[2] * inv_window;
            out_row[dst + 3] = acc[3] * inv_window;
            if x + 1 < width {
                let leave = ((x as i64 - r_i64).clamp(0, last) as usize) * 4;
                let enter = ((x as i64 + r_i64 + 1).clamp(0, last) as usize) * 4;
                acc[0] += row[enter] - row[leave];
                acc[1] += row[enter + 1] - row[leave + 1];
                acc[2] += row[enter + 2] - row[leave + 2];
                acc[3] += row[enter + 3] - row[leave + 3];
            }
        }
        // Unclamped hot interior (SSE2 4-lane accumulator in XMM)
        crate::simd::blur_horizontal_interior(
            &row,
            out_row,
            &mut acc,
            inner_start,
            inner_end,
            r,
            inv_window,
        );
        // Right border (clamped)
        for x in inner_end..width {
            let dst = x * 4;
            out_row[dst] = acc[0] * inv_window;
            out_row[dst + 1] = acc[1] * inv_window;
            out_row[dst + 2] = acc[2] * inv_window;
            out_row[dst + 3] = acc[3] * inv_window;
            if x + 1 < width {
                let leave = ((x as i64 - r_i64).clamp(0, last) as usize) * 4;
                let enter = ((x as i64 + r_i64 + 1).clamp(0, last) as usize) * 4;
                acc[0] += row[enter] - row[leave];
                acc[1] += row[enter + 1] - row[leave + 1];
                acc[2] += row[enter + 2] - row[leave + 2];
                acc[3] += row[enter + 3] - row[leave + 3];
            }
        }
    }
}

#[inline]
pub(crate) fn for_each_f32_band_mut(
    height: usize,
    row_len: usize,
    pixels: usize,
    out: &mut [f32],
    work: impl Fn(usize, usize, &mut [f32]) + Sync,
) {
    debug_assert_eq!(out.len(), height.saturating_mul(row_len));
    if height == 0 || row_len == 0 {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && pixels >= crate::rows::PARALLEL_MIN_PIXELS {
            let bands = crate::rows::split_bands(height as u32, workers);
            if bands.len() > 1 {
                let mut jobs: Vec<(usize, usize, &mut [f32])> = Vec::with_capacity(bands.len());
                let mut rest = out;
                for &(rel_y, band_rows) in &bands {
                    let (head, tail) = rest.split_at_mut(band_rows as usize * row_len);
                    jobs.push((rel_y as usize, band_rows as usize, head));
                    rest = tail;
                }
                let work_ref = &work;
                std::thread::scope(|scope| {
                    for (rel_y, band_rows, band) in jobs {
                        scope.spawn(move || work_ref(rel_y, band_rows, band));
                    }
                });
                return;
            }
        }
    }
    let _ = pixels;
    work(0, height, out);
}

fn parallel_row_bands(
    pixels: &mut [f32],
    width: usize,
    rows: usize,
    work: impl Fn(usize, &mut [f32]) + Sync,
) {
    let row_len = width * 4;
    if width == 0 || rows == 0 {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && width * rows >= crate::rows::PARALLEL_MIN_PIXELS {
            let bands = crate::rows::split_bands(rows as u32, workers);
            if bands.len() > 1 {
                let mut jobs: Vec<(usize, &mut [f32])> = Vec::with_capacity(bands.len());
                let mut rest = pixels;
                for (rel_y, band_rows) in &bands {
                    let (head, tail) = rest.split_at_mut(*band_rows as usize * row_len);
                    jobs.push((*rel_y as usize, head));
                    rest = tail;
                }
                let work_ref = &work;
                std::thread::scope(|scope| {
                    for (rel_y, band) in jobs {
                        scope.spawn(move || work_ref(rel_y, band));
                    }
                });
                return;
            }
        }
    }
    work(0, pixels);
}

fn blur_horizontal_range(buffer: &mut Buffer, radius: u32, y_start: usize, y_end: usize) {
    let width = buffer.width() as usize;
    let rows = y_end.saturating_sub(y_start);
    let row_len = width * 4;
    parallel_row_bands(
        &mut buffer.pixels_mut()[y_start * row_len..y_end * row_len],
        width,
        rows,
        |_, band| {
            blur_horizontal_band(band, width, radius);
        },
    );
}

#[inline]
fn nonzero_row_span(pixels: &[f32], row_len: usize, height: usize) -> Option<(usize, usize)> {
    let first = (0..height).find(|&y| {
        pixels[y * row_len..(y + 1) * row_len]
            .iter()
            .any(|&v| v != 0.0)
    })?;
    let last = (first..height)
        .rev()
        .find(|&y| {
            pixels[y * row_len..(y + 1) * row_len]
                .iter()
                .any(|&v| v != 0.0)
        })
        .unwrap_or(first);
    Some((first, last))
}

fn blur_vertical_with_scratch_range(
    buffer: &mut Buffer,
    radius: u32,
    snapshot: &mut Vec<f32>,
    y_start: usize,
    y_end: usize,
) {
    let width = buffer.width() as usize;
    let height = buffer.height() as usize;
    if width == 0 || height == 0 || y_start >= y_end {
        return;
    }
    let inv_window = 1.0f32 / (radius * 2 + 1) as f32;
    let radius = radius as i64;
    let row_len = width * 4;
    snapshot.clear();
    snapshot.extend_from_slice(buffer.pixels());
    #[allow(unused_mut, unused_assignments)]
    let mut workers = 1usize;
    #[cfg(not(target_arch = "wasm32"))]
    if width * (y_end - y_start) >= crate::rows::PARALLEL_MIN_PIXELS {
        workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
    }
    crate::simd::blur_vertical_strips(
        buffer.pixels_mut(),
        snapshot,
        row_len,
        height,
        y_start,
        y_end,
        radius,
        inv_window,
        workers,
    );
}

#[cfg(test)]
fn convolve_horizontal_serial(buffer: &mut Buffer, kernel: &[f32], radius: i32) {
    let width = buffer.width() as usize;
    if width == 0 || buffer.height() == 0 {
        return;
    }
    convolve_horizontal_band(buffer.pixels_mut(), width, kernel, radius);
}

fn convolve_horizontal_band(pixels: &mut [f32], width: usize, kernel: &[f32], radius: i32) {
    const STRIP: usize = 1024;
    let row_len = width * 4;
    let rows = pixels.len() / row_len;
    let r_usize = radius.max(0) as usize;
    let mut snapshot = vec![0.0f32; row_len];
    let inner_start = r_usize.min(width);
    let inner_end = width.saturating_sub(r_usize).max(inner_start);
    let inner_floats = (inner_end - inner_start) * 4;
    let center_w = kernel[r_usize];
    for r in 0..rows {
        snapshot.copy_from_slice(&pixels[r * row_len..(r + 1) * row_len]);
        let out_row = &mut pixels[r * row_len..(r + 1) * row_len];
        // Left & right borders: same symmetric accumulation order as the
        // interior (center first, then clamped pairs), so every pixel of
        // the CPU path -- and the sentinel reference / GPU shader that
        // mirror it -- agrees bit for bit.
        for x in (0..inner_start).chain(inner_end..width) {
            let center = &snapshot[x * 4..x * 4 + 4];
            let mut acc = [
                center[0] * center_w,
                center[1] * center_w,
                center[2] * center_w,
                center[3] * center_w,
            ];
            for k in 1..=r_usize {
                let weight = kernel[r_usize - k];
                let left = (x as i64 - k as i64).clamp(0, width as i64 - 1) as usize;
                let right = (x as i64 + k as i64).clamp(0, width as i64 - 1) as usize;
                for c in 0..4 {
                    acc[c] += (snapshot[left * 4 + c] + snapshot[right * 4 + c]) * weight;
                }
            }
            out_row[x * 4..x * 4 + 4].copy_from_slice(&acc);
        }
        // Symmetric L1-tiled AVX2 interior
        let base_off = inner_start * 4;
        let mut s_off = 0usize;
        while s_off < inner_floats {
            let len = (inner_floats - s_off).min(STRIP);
            let dst = &mut out_row[base_off + s_off..base_off + s_off + len];
            crate::simd::scale_row(
                dst,
                &snapshot[base_off + s_off..base_off + s_off + len],
                center_w,
            );
            for k in 1..=r_usize {
                let w = kernel[r_usize - k];
                let shift = k * 4;
                let left = &snapshot[base_off + s_off - shift..base_off + s_off - shift + len];
                let right = &snapshot[base_off + s_off + shift..base_off + s_off + shift + len];
                crate::simd::add_scaled_pair_row(dst, left, right, w);
            }
            s_off += len;
        }
    }
}

fn convolve_horizontal_range(
    buffer: &mut Buffer,
    kernel: &[f32],
    radius: i32,
    y_start: usize,
    y_end: usize,
) {
    let width = buffer.width() as usize;
    let rows = y_end.saturating_sub(y_start);
    let row_len = width * 4;
    parallel_row_bands(
        &mut buffer.pixels_mut()[y_start * row_len..y_end * row_len],
        width,
        rows,
        |_, band| {
            convolve_horizontal_band(band, width, kernel, radius);
        },
    );
}

fn convolve_vertical_range(
    buffer: &mut Buffer,
    kernel: &[f32],
    radius: i32,
    y_start: usize,
    y_end: usize,
) {
    let width = buffer.width() as usize;
    let height = buffer.height() as usize;
    let rows = y_end.saturating_sub(y_start);
    if width == 0 || height == 0 || rows == 0 {
        return;
    }
    thread_local! {
        static CONVOLVE_V_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let row_len = width * 4;
    let mut snap_buf = CONVOLVE_V_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    snap_buf.clear();
    snap_buf.extend_from_slice(buffer.pixels());
    struct ConvolveVScratchGuard(Vec<f32>);
    impl Drop for ConvolveVScratchGuard {
        fn drop(&mut self) {
            let mut v = std::mem::take(&mut self.0);
            if v.capacity() <= 16 * 1024 * 1024 {
                v.clear();
                CONVOLVE_V_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let snap_guard = ConvolveVScratchGuard(snap_buf);
    let snapshot: &[f32] = &snap_guard.0;
    parallel_row_bands(
        &mut buffer.pixels_mut()[y_start * row_len..y_end * row_len],
        width,
        rows,
        |rel_y, band| {
            convolve_vertical_band(
                band,
                snapshot,
                width,
                height,
                y_start + rel_y,
                kernel,
                radius,
            );
        },
    );
}

#[cfg(test)]
fn convolve_vertical_serial(buffer: &mut Buffer, kernel: &[f32], radius: i32) {
    let width = buffer.width() as usize;
    let height = buffer.height() as usize;
    if width == 0 || height == 0 {
        return;
    }
    let snapshot = buffer.pixels().to_vec();
    convolve_vertical_band(
        buffer.pixels_mut(),
        &snapshot,
        width,
        height,
        0,
        kernel,
        radius,
    );
}

fn convolve_vertical_band(
    out_pixels: &mut [f32],
    snapshot: &[f32],
    width: usize,
    height: usize,
    row_start: usize,
    kernel: &[f32],
    radius: i32,
) {
    const STRIP: usize = 1024;
    let row_len = width * 4;
    let rows = out_pixels.len() / row_len;
    let r_usize = radius.max(0) as usize;
    let last_y = height as i64 - 1;
    let center_w = kernel[r_usize];
    for r in 0..rows {
        let y = row_start + r;
        let out_row = &mut out_pixels[r * row_len..(r + 1) * row_len];
        let mut s_off = 0usize;
        while s_off < row_len {
            let len = (row_len - s_off).min(STRIP);
            let dst = &mut out_row[s_off..s_off + len];
            let center_base = y * row_len + s_off;
            crate::simd::scale_row(dst, &snapshot[center_base..center_base + len], center_w);
            for k in 1..=r_usize {
                let w = kernel[r_usize - k];
                let top_y = (y as i64 - k as i64).clamp(0, last_y) as usize;
                let bot_y = (y as i64 + k as i64).clamp(0, last_y) as usize;
                let top_base = top_y * row_len + s_off;
                let bot_base = bot_y * row_len + s_off;
                crate::simd::add_scaled_pair_row(
                    dst,
                    &snapshot[top_base..top_base + len],
                    &snapshot[bot_base..bot_base + len],
                    w,
                );
            }
            s_off += len;
        }
    }
}

#[inline(always)]
fn for_each_straight_color_slice(pixels: &mut [f32], transform: &(impl Fn(&mut [f32; 3]) + Sync)) {
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        if alpha == 1.0 {
            let mut color = [p[0], p[1], p[2]];
            transform(&mut color);
            p[0] = color[0];
            p[1] = color[1];
            p[2] = color[2];
        } else {
            let inv_a = 1.0 / alpha;
            let mut color = [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a];
            transform(&mut color);
            p[0] = color[0] * alpha;
            p[1] = color[1] * alpha;
            p[2] = color[2] * alpha;
        }
    }
}

#[inline]
fn for_each_straight_color(buffer: &mut Buffer, transform: impl Fn(&mut [f32; 3]) + Sync) {
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        for_each_straight_color_slice(band, &transform);
    });
}

/// 内核支持的调整类型名（工具层据此校验参数，避免造出无法渲染的对象）。
pub const ADJUSTMENT_NAMES: [&str; 26] = [
    "brightness_contrast",
    "saturation",
    "invert",
    "levels",
    "exposure",
    "white_balance",
    "curves",
    "hsl",
    "posterize",
    "color_balance",
    "split_toning",
    "vibrance",
    "black_and_white",
    "channel_mixer",
    "calibrate_primaries",
    "gradient_map",
    "shadows_highlights",
    "selective_color",
    "color_lut",
    "red_eye",
    "denoise",
    "lens",
    "perspective",
    "dehaze",
    "clarity",
    "texture",
];

/// 内核支持的滤镜名。
pub const FILTER_NAMES: [&str; 20] = [
    "box_blur",
    "blur",
    "gaussian_blur",
    "motion_blur",
    "sharpen",
    "noise",
    "vignette",
    "glow",
    "clarity",
    "dehaze",
    "film_grain",
    "brightness_contrast",
    "saturation",
    "invert",
    "relief",
    "pixelate",
    "threshold",
    "high_pass",
    "edge_detect",
    "radial_blur",
];

#[cfg(test)]
mod name_whitelist_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};

    #[test]
    fn from_name_and_filter_names_agree() {
        for name in FILTER_NAMES {
            assert!(
                FilterKind::from_name(name).is_some(),
                "白名单里的 `{name}` 在 from_name 里认不出来 ⇒ 用户会拿到「内核未实现」✗"
            );
        }
        let aliases = [
            "box_blur",
            "blur",
            "gaussian_blur",
            "motion_blur",
            "sharpen",
            "noise",
            "vignette",
            "glow",
            "clarity",
            "dehaze",
            "film_grain",
            "brightness_contrast",
            "saturation",
            "invert",
            "relief",
            "pixelate",
            "threshold",
            "high_pass",
            "edge_detect",
            "radial_blur",
        ];
        for name in aliases {
            let known = FilterKind::from_name(name).is_some();
            let listed = FILTER_NAMES.contains(&name);
            assert_eq!(
                known, listed,
                "`{name}` 的两种归属不一致：from_name 认={known}、白名单有={listed} \
                 ⇒ 这种不一致会让用户看到「内核未实现」而实际上有实现 ✗"
            );
        }
    }
}

fn triple(value: Option<&Value>) -> [f32; 3] {
    let Some(array) = value.and_then(Value::as_array) else {
        return [0.0, 0.0, 0.0];
    };
    let mut out = [0.0f32; 3];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = array.get(index).and_then(Value::as_f64).unwrap_or(0.0) as f32;
    }
    out
}

fn fixed_floats(value: Option<&Value>, len: usize) -> Option<Vec<f32>> {
    let array = value?.as_array()?;
    if array.len() != len {
        return None;
    }
    array
        .iter()
        .map(|item| item.as_f64().map(|number| number as f32))
        .collect()
}

fn bw_ranges(params: &Value) -> Option<[f32; 8]> {
    let ranges_obj = params.get("ranges")?.as_object()?;
    let mut ranges = [1.0f32; 8];
    for (index, name) in HSL_RANGE_NAMES.iter().enumerate() {
        if let Some(value) = ranges_obj.get(*name).and_then(Value::as_f64) {
            ranges[index] = value as f32;
        }
    }
    Some(ranges)
}

fn bw_weights(params: &Value) -> [f32; 3] {
    match fixed_floats(params.get("weights"), 3) {
        Some(values) => [values[0], values[1], values[2]],
        None => [0.2126, 0.7152, 0.0722],
    }
}

fn mixer_matrix(params: &Value) -> [[f32; 3]; 3] {
    let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let Some(rows) = params.get("matrix").and_then(Value::as_array) else {
        return identity;
    };
    let mut matrix = identity;
    for (index, row) in rows.iter().take(3).enumerate() {
        if let Some(values) = fixed_floats(Some(row), 3) {
            matrix[index] = [values[0], values[1], values[2]];
        }
    }
    matrix
}

fn srgb_encode_signed(value: f64) -> f64 {
    if value < 0.0 {
        -srgb_encode_signed(-value)
    } else if value <= 0.0031308 {
        12.92 * value
    } else {
        1.055 * libm::pow(value, 1.0 / 2.4) - 0.055
    }
}

fn solve_3x3_cols(cols: &[[f64; 3]; 3], rhs: [f64; 3]) -> Option<[f64; 3]> {
    let det_of = |m: &[[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[1][0] * (m[0][1] * m[2][2] - m[0][2] * m[2][1])
            + m[2][0] * (m[0][1] * m[1][2] - m[0][2] * m[1][1])
    };
    let determinant = det_of(cols);
    if determinant.abs() < 1e-9 {
        return None;
    }
    let mut out = [0.0; 3];
    for index in 0..3 {
        let mut replaced = *cols;
        replaced[index] = rhs;
        out[index] = det_of(&replaced) / determinant;
    }
    Some(out)
}

/// **校准原色**（LR 校准面板式薄封装）：红/绿/蓝原色色相 ± / 饱和度 → 3×3 矩阵，
pub fn calibrate_primaries_matrix(params: &Value) -> [[f32; 3]; 3] {
    const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    const IDENTITY_64: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    const PRIMARIES: [(f64, f64); 3] = [(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)];
    const WHITE: (f64, f64) = (0.3127, 0.3290);
    const WHITE_XYZ: [f64; 3] = [0.95047, 1.0, 1.08883];
    const LUMINANCE: [f64; 3] = [0.2126, 0.7152, 0.0722];
    const XYZ_TO_RGB: [[f64; 3]; 3] = [
        [3.2406, -1.5372, -0.4986],
        [-0.9689, 1.8758, 0.0415],
        [0.0557, -0.2040, 1.0570],
    ];
    let num = |key: &str| params.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let (red_hue, red_sat, green_hue, green_sat, blue_hue, blue_sat) = (
        num("red_hue"),
        num("red_sat"),
        num("green_hue"),
        num("green_sat"),
        num("blue_hue"),
        num("blue_sat"),
    );
    if red_hue == 0.0
        && red_sat == 0.0
        && green_hue == 0.0
        && green_sat == 0.0
        && blue_hue == 0.0
        && blue_sat == 0.0
    {
        return IDENTITY;
    }
    let hue_matrix = if red_hue == 0.0 && green_hue == 0.0 && blue_hue == 0.0 {
        IDENTITY_64
    } else {
        let mut xyz_cols = [[0.0f64; 3]; 3];
        for (index, &(px, py)) in PRIMARIES.iter().enumerate() {
            let theta = [red_hue, green_hue, blue_hue][index] * 0.5 * std::f64::consts::PI / 180.0;
            let (dx, dy) = (px - WHITE.0, py - WHITE.1);
            let (sin, cos) = (libm::sin(theta), libm::cos(theta));
            let (rx, ry) = (dx * cos - dy * sin, dx * sin + dy * cos);
            let (nx, ny) = (WHITE.0 + rx, WHITE.1 + ry);
            let (nx, ny) = if ny.abs() < 1e-9 { (px, py) } else { (nx, ny) };
            xyz_cols[index] = [nx / ny, 1.0, (1.0 - nx - ny) / ny];
        }
        let luminance = solve_3x3_cols(&xyz_cols, WHITE_XYZ).unwrap_or(LUMINANCE);
        let mut hue = [[0.0f64; 3]; 3];
        for col in 0..3 {
            let b = [
                luminance[col] * xyz_cols[col][0],
                luminance[col] * xyz_cols[col][1],
                luminance[col] * xyz_cols[col][2],
            ];
            for row in 0..3 {
                hue[row][col] = XYZ_TO_RGB[row][0] * b[0]
                    + XYZ_TO_RGB[row][1] * b[1]
                    + XYZ_TO_RGB[row][2] * b[2];
            }
        }
        hue
    };
    let sat_cols = if red_sat == 0.0 && green_sat == 0.0 && blue_sat == 0.0 {
        IDENTITY_64
    } else {
        let mut cols = [[0.0f64; 3]; 3];
        for (index, &(px, py)) in PRIMARIES.iter().enumerate() {
            let factor = 1.0 + [red_sat, green_sat, blue_sat][index] / 100.0;
            let (dx, dy) = (px - WHITE.0, py - WHITE.1);
            let (nx, ny) = (WHITE.0 + factor * dx, WHITE.1 + factor * dy);
            let (nx, ny) = if ny.abs() < 1e-9 { (px, py) } else { (nx, ny) };
            let xyz = [nx / ny, 1.0, (1.0 - nx - ny) / ny];
            for row in 0..3 {
                let linear = LUMINANCE[index]
                    * (XYZ_TO_RGB[row][0] * xyz[0]
                        + XYZ_TO_RGB[row][1] * xyz[1]
                        + XYZ_TO_RGB[row][2] * xyz[2]);
                cols[index][row] = srgb_encode_signed(linear);
            }
        }
        cols
    };
    let mut matrix = [[0.0f32; 3]; 3];
    for row in 0..3 {
        for col in 0..3 {
            matrix[row][col] = (sat_cols[0][row] * hue_matrix[0][col]
                + sat_cols[1][row] * hue_matrix[1][col]
                + sat_cols[2][row] * hue_matrix[2][col]) as f32;
        }
    }
    matrix
}

fn gradient_stops(params: &Value) -> Vec<(f32, [f32; 3])> {
    let Some(array) = params.get("stops").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut stops: Vec<(f32, [f32; 3])> = array
        .iter()
        .filter_map(|entry| {
            let pair = entry.as_array()?;
            let pos = pair.first()?.as_f64()? as f32;
            let color = fixed_floats(pair.get(1), 3)?;
            Some((pos, [color[0], color[1], color[2]]))
        })
        .collect();
    stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    stops
}

fn selective_ranges(params: &Value) -> [[f32; 4]; 9] {
    let mut ranges = [[0.0f32; 4]; 9];
    let Some(adjust) = params.get("adjust") else {
        return ranges;
    };
    for (index, name) in SELECTIVE_COLOR_RANGES.iter().enumerate() {
        if let Some(values) = fixed_floats(adjust.get(name), 4) {
            ranges[index] = [values[0], values[1], values[2], values[3]];
        }
    }
    ranges
}

fn curve_points(params: &Value) -> Vec<(f32, f32)> {
    let Some(values) = params.get("points").and_then(Value::as_array) else {
        return vec![(0.0, 0.0), (1.0, 1.0)];
    };
    let mut points: Vec<(f32, f32)> = values
        .iter()
        .filter_map(|value| {
            let pair = value.as_array()?;
            Some((
                pair.first()?.as_f64()? as f32,
                pair.get(1)?.as_f64()? as f32,
            ))
        })
        .map(|(x, y)| (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
        .collect();
    if points.len() < 2 {
        return vec![(0.0, 0.0), (1.0, 1.0)];
    }
    points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    points
}

fn quad_param(params: &Value) -> Option<[[f32; 2]; 4]> {
    let quad = params.get("quad")?.as_array()?;
    if quad.len() != 4 {
        return None;
    }
    let mut out = [[0.0f32; 2]; 4];
    for (i, point) in quad.iter().enumerate() {
        let pair = point.as_array()?;
        if pair.len() != 2 {
            return None;
        }
        for (j, value) in pair.iter().enumerate() {
            out[i][j] = value.as_f64()? as f32;
        }
    }
    Some(out)
}

/// 应用一个调整对象；返回是否被识别。
pub fn apply_adjustment(
    buffer: &mut Buffer,
    adjustment_type: &str,
    params: &Value,
    opacity: f32,
    canvas: (f64, f64),
) -> bool {
    let Some(kind) = AdjustmentKind::from_name(adjustment_type) else {
        return false;
    };
    if opacity <= 0.0 {
        return true;
    }
    let full_opacity = (opacity - 1.0).abs() < f32::EPSILON;
    let in_place = full_opacity && !matches!(kind, AdjustmentKind::Perspective);
    let mut owned_scratch = if in_place { None } else { Some(buffer.clone()) };
    let adjusted: &mut Buffer = match owned_scratch.as_mut() {
        Some(buf) => buf,
        None => buffer,
    };
    match kind {
        AdjustmentKind::BrightnessContrast => brightness_contrast(
            adjusted,
            params
                .get("brightness")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32,
            params
                .get("contrast")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
        ),
        AdjustmentKind::Saturation => saturation(
            adjusted,
            params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32,
        ),
        AdjustmentKind::Invert => invert(adjusted),
        AdjustmentKind::Levels => levels_channel(
            adjusted,
            params.get("black").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            params.get("white").and_then(Value::as_f64).unwrap_or(1.0) as f32,
            params.get("gamma").and_then(Value::as_f64).unwrap_or(1.0) as f32,
            params
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or("rgb"),
        ),
        AdjustmentKind::Vibrance => vibrance(
            adjusted,
            params.get("amount").and_then(Value::as_f64).unwrap_or(0.5) as f32,
        ),
        AdjustmentKind::SplitToning => split_toning(
            adjusted,
            triple(params.get("shadows")),
            triple(params.get("highlights")),
            params.get("balance").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32,
        ),
        AdjustmentKind::ColorBalance => color_balance(
            adjusted,
            triple(params.get("shadows")),
            triple(params.get("midtones")),
            triple(params.get("highlights")),
            params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32,
        ),
        AdjustmentKind::Posterize => posterize(
            adjusted,
            params.get("levels").and_then(Value::as_u64).unwrap_or(6) as u32,
        ),
        AdjustmentKind::Exposure => exposure(
            adjusted,
            params.get("ev").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        ),
        AdjustmentKind::WhiteBalance => white_balance(
            adjusted,
            params
                .get("temperature")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32,
            params.get("tint").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        ),
        AdjustmentKind::Hsl => {
            let hue = params.get("hue").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let saturation = params
                .get("saturation")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32;
            let lightness = params
                .get("lightness")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            match params.get("ranges").and_then(Value::as_object) {
                None => hsl(adjusted, hue, saturation, lightness),
                Some(ranges_obj) => {
                    let mut ranges = [HslRangeOffset::default(); 8];
                    for (index, name) in HSL_RANGE_NAMES.iter().enumerate() {
                        if let Some(range) = ranges_obj.get(*name).and_then(Value::as_object) {
                            ranges[index] = HslRangeOffset {
                                hue: range.get("hue").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                                saturation: range
                                    .get("saturation")
                                    .and_then(Value::as_f64)
                                    .unwrap_or(0.0)
                                    as f32,
                                lightness: range
                                    .get("lightness")
                                    .and_then(Value::as_f64)
                                    .unwrap_or(0.0)
                                    as f32,
                            };
                        }
                    }
                    hsl_with_ranges(adjusted, hue, saturation, lightness, &ranges)
                }
            }
        }
        AdjustmentKind::Curves => curves(
            adjusted,
            &curve_points(params),
            params
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or("rgb"),
        ),
        AdjustmentKind::BlackAndWhite => {
            let tint =
                fixed_floats(params.get("tint"), 3).map(|values| [values[0], values[1], values[2]]);
            let amount = params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            match bw_ranges(params) {
                None => black_and_white(adjusted, bw_weights(params), tint, amount),
                Some(ranges) => {
                    black_and_white_with_ranges(adjusted, bw_weights(params), tint, amount, &ranges)
                }
            }
        }
        AdjustmentKind::ChannelMixer => {
            let constants = match fixed_floats(params.get("constants"), 3) {
                Some(values) => [values[0], values[1], values[2]],
                None => [0.0, 0.0, 0.0],
            };
            channel_mixer(adjusted, mixer_matrix(params), constants)
        }
        AdjustmentKind::CalibratePrimaries => {
            channel_mixer(adjusted, calibrate_primaries_matrix(params), [0.0; 3])
        }
        AdjustmentKind::GradientMap => gradient_map(adjusted, &gradient_stops(params)),
        AdjustmentKind::ShadowsHighlights => shadows_highlights(
            adjusted,
            params.get("shadows").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            params
                .get("highlights")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32,
        ),
        AdjustmentKind::SelectiveColor => selective_color(adjusted, &selective_ranges(params)),
        AdjustmentKind::ColorLut => {
            let size = params.get("size").and_then(Value::as_u64).unwrap_or(0) as u32;
            let table: Vec<f32> = params
                .get("table")
                .and_then(Value::as_array)
                .map(|array| {
                    array
                        .iter()
                        .filter_map(Value::as_f64)
                        .map(|number| number as f32)
                        .collect()
                })
                .unwrap_or_default();
            color_lut(adjusted, size, &table)
        }
        AdjustmentKind::RedEye => red_eye(
            adjusted,
            params
                .get("strength")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
            params
                .get("threshold")
                .and_then(Value::as_f64)
                .unwrap_or(2.0) as f32,
        ),
        AdjustmentKind::Denoise => denoise(
            adjusted,
            params
                .get("luminance")
                .and_then(Value::as_f64)
                .unwrap_or(0.5) as f32,
            params.get("detail").and_then(Value::as_f64).unwrap_or(0.5) as f32,
            params.get("color").and_then(Value::as_f64).unwrap_or(0.5) as f32,
        ),
        AdjustmentKind::Lens => lens_correction(
            adjusted,
            params.get("k1").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            params.get("k2").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            params.get("tca_r").and_then(Value::as_f64).unwrap_or(1.0) as f32,
            params.get("tca_b").and_then(Value::as_f64).unwrap_or(1.0) as f32,
            params
                .get("vignette_strength")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32,
            params
                .get("auto_crop")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            canvas,
        ),
        AdjustmentKind::Perspective => {
            let Some(quad) = quad_param(params) else {
                return false;
            };
            if !perspective_warp(
                adjusted,
                quad,
                params.get("k1").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                params.get("k2").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                params
                    .get("auto_crop")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                canvas,
            ) {
                return false;
            }
        }
        AdjustmentKind::Dehaze => dehaze_adjustment(
            adjusted,
            params.get("amount").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        ),
        AdjustmentKind::Clarity => clarity_adjustment(
            adjusted,
            params.get("amount").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        ),
        AdjustmentKind::Texture => texture_adjustment(
            adjusted,
            params.get("amount").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        ),
    }
    if let Some(adjusted) = owned_scratch {
        if full_opacity {
            *buffer = adjusted;
        } else {
            let (w, h) = (buffer.width() as usize, buffer.height() as usize);
            let adj_px = adjusted.pixels();
            let row_len = w * 4;
            parallel_row_bands(buffer.pixels_mut(), w, h, |rel_y, band| {
                let src = &adj_px[rel_y * row_len..rel_y * row_len + band.len()];
                for (b, &a) in band.iter_mut().zip(src.iter()) {
                    *b += (a - *b) * opacity;
                }
            });
        }
    }
    true
}

/// `relief` 的高度源（C 期，项 12）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeightSource {
    /// 高度 = alpha（缺省，旧行为）。
    Alpha,
    /// 高度 = RGB 亮度均值。
    Luminance,
}

impl HeightSource {
    /// 由参数字符串解析；非法值返回 `None`（调用层必须报错，不许静默回落）。
    pub fn from_name(value: &str) -> Option<Self> {
        match value {
            "alpha" => Some(Self::Alpha),
            "luminance" => Some(Self::Luminance),
            _ => None,
        }
    }

    /// 参数字符串。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Alpha => "alpha",
            Self::Luminance => "luminance",
        }
    }
}

/// 旧签名包装：缺省高度源 `Alpha`，行为与改前逐位一致。
pub fn relief(
    buffer: &mut Buffer,
    azimuth_deg: f32,
    elevation_deg: f32,
    strength: f32,
    height_gain: f32,
) {
    relief_with_height_source(
        buffer,
        azimuth_deg,
        elevation_deg,
        strength,
        height_gain,
        HeightSource::Alpha,
    );
}

/// 应用一个滤镜对象；返回是否被识别。
pub fn relief_with_height_source(
    buffer: &mut Buffer,
    azimuth_deg: f32,
    elevation_deg: f32,
    strength: f32,
    height_gain: f32,
    height_source: HeightSource,
) {
    let (width, height) = (buffer.width(), buffer.height());
    if width < 3 || height < 3 || strength <= 0.0 {
        return;
    }
    let (az, el) = (
        azimuth_deg.to_radians(),
        elevation_deg.clamp(1.0, 89.0).to_radians(),
    );
    let light = [
        libm::cosf(el) * libm::cosf(az),
        libm::cosf(el) * libm::sinf(az),
        libm::sinf(el),
    ];
    let gain = height_gain.max(0.0);
    let w_usize = width as usize;
    let h_usize = height as usize;
    let total_px = w_usize * h_usize;
    let row_len = w_usize * 4;
    let half_gain = 0.5 * gain;
    let lx = light[0];
    let ly = light[1];
    let is_alpha_height = matches!(height_source, HeightSource::Alpha);
    thread_local! {
        static RELIEF_HEIGHT_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut heights = RELIEF_HEIGHT_SCRATCH.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    if heights.len() != total_px {
        heights.resize(total_px, -1.0);
    }
    struct ReliefHeightGuard(Vec<f32>);
    impl Drop for ReliefHeightGuard {
        fn drop(&mut self) {
            let v = std::mem::take(&mut self.0);
            if v.capacity() <= 8 * 1024 * 1024 {
                RELIEF_HEIGHT_SCRATCH.with(|cell| *cell.borrow_mut() = v);
            }
        }
    }
    let src_px = buffer.pixels();
    let extract_heights = |px_band: &[f32], out_band: &mut [f32]| {
        if is_alpha_height {
            for (p, dst) in px_band.chunks_exact(4).zip(out_band.iter_mut()) {
                let a = p[3];
                *dst = if a > 0.0 { a.clamp(0.0, 1.0) } else { -1.0 };
            }
        } else {
            for (p, dst) in px_band.chunks_exact(4).zip(out_band.iter_mut()) {
                *dst = if p[3] > 0.0 {
                    ((p[0] + p[1] + p[2]) * (1.0 / 3.0)).clamp(0.0, 1.0)
                } else {
                    -1.0
                };
            }
        }
    };
    #[allow(unused_mut, unused_assignments)]
    let mut did_par = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        if workers > 1 && total_px >= crate::rows::PARALLEL_MIN_PIXELS {
            let bands = crate::rows::split_bands(h_usize as u32, workers);
            if bands.len() > 1 {
                let mut jobs: Vec<(&[f32], &mut [f32])> = Vec::with_capacity(bands.len());
                let mut rest = heights.as_mut_slice();
                for &(y_off, rows) in &bands {
                    let count = rows as usize * w_usize;
                    let (head, tail) = rest.split_at_mut(count);
                    let src_start = y_off as usize * row_len;
                    jobs.push((&src_px[src_start..src_start + count * 4], head));
                    rest = tail;
                }
                std::thread::scope(|scope| {
                    for (s, d) in jobs {
                        scope.spawn(move || extract_heights(s, d));
                    }
                });
                did_par = true;
            }
        }
    }
    if !did_par {
        extract_heights(src_px, &mut heights);
    }
    let heights_guard = ReliefHeightGuard(heights);
    let hmap: &[f32] = &heights_guard.0;
    parallel_row_bands(buffer.pixels_mut(), w_usize, h_usize, |rel_y, band| {
        let band_rows = band.len() / row_len;
        for local_y in 0..band_rows {
            let y = rel_y + local_y;
            if y == 0 || y + 1 >= h_usize {
                continue;
            }
            let row_u = &hmap[(y - 1) * w_usize..y * w_usize];
            let row_c = &hmap[y * w_usize..(y + 1) * w_usize];
            let row_d = &hmap[(y + 1) * w_usize..(y + 2) * w_usize];
            let dst_mid = &mut band[local_y * row_len + 4..local_y * row_len + (w_usize - 1) * 4];
            for (((wc, &hu_raw), &hd_raw), px) in row_c
                .windows(3)
                .zip(&row_u[1..w_usize - 1])
                .zip(&row_d[1..w_usize - 1])
                .zip(dst_mid.chunks_exact_mut(4))
            {
                let h_here = wc[1];
                if h_here < 0.0 {
                    continue;
                }
                let hl = if wc[0] >= 0.0 { wc[0] } else { h_here };
                let hr = if wc[2] >= 0.0 { wc[2] } else { h_here };
                let hd = if hd_raw >= 0.0 { hd_raw } else { h_here };
                let hu = if hu_raw >= 0.0 { hu_raw } else { h_here };
                let nx = -(hr - hl) * half_gain;
                let ny = -(hd - hu) * half_gain;
                let inv_norm = 1.0 / (nx * nx + ny * ny + 1.0).sqrt();
                let tilt = (nx * lx + ny * ly) * inv_norm;
                let factor = (1.0 + strength * tilt).clamp(0.0, 4.0);
                px[0] = (px[0] * factor).clamp(0.0, 1.0);
                px[1] = (px[1] * factor).clamp(0.0, 1.0);
                px[2] = (px[2] * factor).clamp(0.0, 1.0);
            }
        }
    });
}

/// 应用一个滤镜对象；返回是否被识别。
pub fn apply_filter(
    buffer: &mut Buffer,
    filter_name: &str,
    params: &Value,
    opacity: f32,
    canvas: (f64, f64),
) -> bool {
    let Some(kind) = FilterKind::from_name(filter_name) else {
        return false;
    };
    if opacity <= 0.0 {
        return true;
    }
    let full_opacity = (opacity - 1.0).abs() < f32::EPSILON;
    let mut owned_scratch = if full_opacity {
        None
    } else {
        Some(buffer.clone())
    };
    let filtered: &mut Buffer = match owned_scratch.as_mut() {
        Some(buf) => buf,
        None => buffer,
    };
    match kind {
        FilterKind::BoxBlur => box_blur(
            filtered,
            params.get("radius").and_then(Value::as_u64).unwrap_or(1) as u32,
            params.get("passes").and_then(Value::as_u64).unwrap_or(1) as u32,
        ),
        FilterKind::GaussianBlur => gaussian_blur(
            filtered,
            params.get("sigma").and_then(Value::as_f64).unwrap_or(1.0) as f32,
        ),
        FilterKind::MotionBlur => motion_blur(
            filtered,
            params.get("angle").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            params
                .get("distance")
                .and_then(Value::as_f64)
                .unwrap_or(8.0) as f32,
            params.get("samples").and_then(Value::as_u64).unwrap_or(16) as u32,
        ),
        FilterKind::Relief => {
            let height_source = match params.get("height_source") {
                None => HeightSource::Alpha,
                Some(value) => match value.as_str().and_then(HeightSource::from_name) {
                    Some(source) => source,
                    None => return false,
                },
            };
            relief_with_height_source(
                filtered,
                params
                    .get("azimuth")
                    .and_then(Value::as_f64)
                    .unwrap_or(135.0) as f32,
                params
                    .get("elevation")
                    .and_then(Value::as_f64)
                    .unwrap_or(45.0) as f32,
                params
                    .get("strength")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.6) as f32,
                params
                    .get("height_gain")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0) as f32,
                height_source,
            )
        }
        FilterKind::Sharpen => sharpen(
            filtered,
            params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32,
            params.get("radius").and_then(Value::as_u64).unwrap_or(2) as u32,
        ),
        FilterKind::Noise => noise(
            filtered,
            params.get("amount").and_then(Value::as_f64).unwrap_or(0.05) as f32,
            params.get("seed").and_then(Value::as_u64).unwrap_or(0),
        ),
        FilterKind::FilmGrain => film_grain(
            filtered,
            params.get("amount").and_then(Value::as_f64).unwrap_or(0.3) as f32,
            params.get("size").and_then(Value::as_u64).unwrap_or(2) as u32,
            params.get("seed").and_then(Value::as_u64).unwrap_or(0),
        ),
        FilterKind::Dehaze => dehaze(
            filtered,
            triple(params.get("air")),
            params.get("omega").and_then(Value::as_f64).unwrap_or(0.85) as f32,
            params.get("floor").and_then(Value::as_f64).unwrap_or(0.1) as f32,
        ),
        FilterKind::Clarity => clarity(
            filtered,
            params.get("amount").and_then(Value::as_f64).unwrap_or(0.5) as f32,
            params.get("radius").and_then(Value::as_u64).unwrap_or(8) as u32,
        ),
        FilterKind::Glow => glow(
            filtered,
            params
                .get("threshold")
                .and_then(Value::as_f64)
                .unwrap_or(0.6) as f32,
            params.get("radius").and_then(Value::as_u64).unwrap_or(8) as u32,
            params
                .get("intensity")
                .and_then(Value::as_f64)
                .unwrap_or(0.8) as f32,
        ),
        FilterKind::Vignette => vignette(
            filtered,
            params
                .get("strength")
                .and_then(Value::as_f64)
                .unwrap_or(0.4) as f32,
            params.get("radius").and_then(Value::as_f64).unwrap_or(0.75) as f32,
            params
                .get("softness")
                .and_then(Value::as_f64)
                .unwrap_or(0.5) as f32,
            canvas,
        ),
        FilterKind::BrightnessContrast => brightness_contrast(
            filtered,
            params
                .get("brightness")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32,
            params
                .get("contrast")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
        ),
        FilterKind::Saturation => saturation(
            filtered,
            params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32,
        ),
        FilterKind::Invert => invert(filtered),
        FilterKind::Pixelate => pixelate(
            filtered,
            params
                .get("block_size")
                .and_then(Value::as_u64)
                .unwrap_or(8) as u32,
        ),
        FilterKind::Threshold => threshold_filter(
            filtered,
            params.get("level").and_then(Value::as_f64).unwrap_or(0.5) as f32,
        ),
        FilterKind::HighPass => high_pass(
            filtered,
            params.get("radius").and_then(Value::as_u64).unwrap_or(3) as u32,
        ),
        FilterKind::EdgeDetect => edge_detect(
            filtered,
            params
                .get("strength")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
        ),
        FilterKind::RadialBlur => radial_blur(
            filtered,
            params
                .get("strength")
                .and_then(Value::as_f64)
                .unwrap_or(0.15) as f32,
            params.get("samples").and_then(Value::as_u64).unwrap_or(12) as u32,
            canvas,
        ),
    }
    if let Some(filtered) = owned_scratch {
        let (w, h) = (buffer.width() as usize, buffer.height() as usize);
        let filt_px = filtered.pixels();
        let row_len = w * 4;
        parallel_row_bands(buffer.pixels_mut(), w, h, |rel_y, band| {
            let src = &filt_px[rel_y * row_len..rel_y * row_len + band.len()];
            for (b, &a) in band.iter_mut().zip(src.iter()) {
                *b += (a - *b) * opacity;
            }
        });
    }
    true
}

/// 屏幕空间的辅助：线性值 → sRGB 字节（供调试与测试）。
pub fn linear_to_display_byte(value: f32) -> u8 {
    (linear_to_srgb(value) * 255.0 + 0.5)
        .floor()
        .clamp(0.0, 255.0) as u8
}

/// 屏幕空间的辅助：sRGB 字节 → 线性值。
pub fn display_byte_to_linear(byte: u8) -> f32 {
    srgb_to_linear(byte as f32 / 255.0)
}

#[cfg(feature = "gpu")]
const GPU_BLUR_MIN_PIXELS: usize = 2_000_000;

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
const GPU_BLUR_MIN_PIXELS_DISCRETE: usize = 307_200;

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[must_use]
fn gpu_blur_min_pixels(class: yanshi_gpu::DeviceClass) -> usize {
    match class {
        yanshi_gpu::DeviceClass::Discrete => GPU_BLUR_MIN_PIXELS_DISCRETE,
        _ => GPU_BLUR_MIN_PIXELS,
    }
}

/// **∴ 当前缓存设备的**模糊门槛**✗**（**`None` ＝ 还没有设备 ✓）**（**第 246 轮 ✓；判据用 ✓）
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[doc(hidden)]
#[must_use]
pub fn blur_min_pixels_for_cached_device() -> Option<usize> {
    crate::buffer::quantizer_device_class().map(gpu_blur_min_pixels)
}
#[cfg(all(test, feature = "gpu", not(target_arch = "wasm32")))]
mod blur_threshold_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};

    #[test]
    fn the_blur_threshold_is_per_device_class_and_backed_by_measurement() {
        use yanshi_gpu::DeviceClass;
        assert_eq!(
            gpu_blur_min_pixels(DeviceClass::Discrete),
            307_200,
            "独显档应当是 640×480 ＝ 307 200（**L4 实测过的最小仍赢尺寸 ✓）"
        );
        for class in [
            DeviceClass::Integrated,
            DeviceClass::Virtual,
            DeviceClass::Cpu,
            DeviceClass::Other,
        ] {
            assert_eq!(
                gpu_blur_min_pixels(class),
                GPU_BLUR_MIN_PIXELS,
                "**{class:?}** 没有实测 ⇒ 必须留在保守档（不许把没量过的当收益）"
            );
        }
        assert!(
            GPU_BLUR_MIN_PIXELS_DISCRETE < GPU_BLUR_MIN_PIXELS,
            "独显档必须**严格低于**保守档 ⇒ 否则「分档」等于没做"
        );
    }
}

#[cfg(feature = "gpu")]
const GPU_BLUR_BUDGET_MS: u128 = 150;

#[cfg(feature = "gpu")]
#[must_use]
fn gpu_blur_budget_ms() -> u128 {
    std::env::var("YANSHI_GPU_BLUR_BUDGET_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u128>().ok())
        .unwrap_or(GPU_BLUR_BUDGET_MS)
}

#[cfg(feature = "gpu")]
const GPU_BLUR_COOLDOWN_FRAMES: u32 = 60;

#[cfg(feature = "gpu")]
static GPU_BLUR_COOLDOWN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(feature = "gpu")]
static GPU_BLUR_DEGRADES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// **∴ 读取降级次数 ✗** ★
#[cfg(feature = "gpu")]
#[must_use]
pub fn blur_degrade_count() -> usize {
    GPU_BLUR_DEGRADES.load(std::sync::atomic::Ordering::Relaxed)
}

/// **∴ 清零降级计数 ＋ 冷却 ✗**（**判据用 ✓）★
#[cfg(feature = "gpu")]
pub fn reset_blur_degrade() {
    GPU_BLUR_DEGRADES.store(0, std::sync::atomic::Ordering::Relaxed);
    GPU_BLUR_COOLDOWN.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// **∴ 当前是否处于降级期 ✗**（**供判据与诊断 ✓）★
#[cfg(feature = "gpu")]
#[must_use]
pub fn blur_degraded() -> bool {
    GPU_BLUR_COOLDOWN.load(std::sync::atomic::Ordering::Relaxed) > 0
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
fn try_gpu_gaussian_blur(buffer: &Buffer, sigma: f32) -> Option<Vec<f32>> {
    let remaining = GPU_BLUR_COOLDOWN.load(std::sync::atomic::Ordering::Relaxed);
    if remaining > 0 {
        GPU_BLUR_COOLDOWN.store(remaining - 1, std::sync::atomic::Ordering::Relaxed);
        return None;
    }
    if !crate::buffer::ensure_quantizer(crate::color::srgb_encode_table()) {
        return None;
    }
    let cache = crate::buffer::quantizer_cache();
    let guard = cache.lock().ok()?;
    let quantizer = guard.as_ref()?;
    let started = crate::probe::ProbeClock::now();
    let out = quantizer.blur_gaussian(buffer.pixels(), buffer.width(), buffer.height(), sigma)?;
    let elapsed_ms = started.elapsed().as_millis();
    if elapsed_ms > gpu_blur_budget_ms() {
        GPU_BLUR_DEGRADES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        GPU_BLUR_COOLDOWN.store(
            GPU_BLUR_COOLDOWN_FRAMES,
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    let width = buffer.width();
    let height = buffer.height();
    let kernel = gaussian_kernel(sigma)?;
    let radius = ((kernel.len() - 1) / 2) as i64;
    let count = (width as usize) * (height as usize);
    let step = 7919usize; // **∴ 质数 ⇒ **∴ 分散 ✓
    let mut sampled = 0usize;
    let mut index = 0usize;
    while sampled < 256 && index < count {
        let x = (index % width as usize) as u32;
        let y = (index / width as usize) as u32;
        let expect = gaussian_pixel_at(buffer.pixels(), width, height, &kernel, radius, x, y);
        let base = (index % count) * 4;
        for c in 0..4 {
            if out[base + c].to_bits() != expect[c].to_bits() {
                BLUR_SENTINEL_FAILURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return None;
            }
        }
        sampled += 1;
        index += step;
    }
    Some(out)
}

static BLUR_SENTINEL_FAILURES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// **∴ 读取抽检失败次数 ✗**（**判据与诊断用 ✓）★
#[must_use]
pub fn blur_sentinel_failures() -> usize {
    BLUR_SENTINEL_FAILURES.load(std::sync::atomic::Ordering::Relaxed)
}

/// **∴ 清零抽检失败计数 ✗**（**判据用 ✓）★
pub fn reset_blur_sentinel_failures() {
    BLUR_SENTINEL_FAILURES.store(0, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(any(feature = "gpu", test))]
#[must_use]
fn gaussian_kernel(sigma: f32) -> Option<Vec<f32>> {
    if sigma <= 0.0 {
        return None;
    }
    let radius = (sigma * 3.0).ceil().max(1.0) as i32;
    let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
    let mut sum = 0.0f32;
    for offset in -radius..=radius {
        let value = libm::expf(-((offset * offset) as f32) / (2.0 * sigma * sigma));
        kernel.push(value);
        sum += value;
    }
    for weight in kernel.iter_mut() {
        *weight /= sum;
    }
    Some(kernel)
}

#[cfg(feature = "gpu")]
#[must_use]
fn gaussian_pixel_at(
    input: &[f32],
    width: u32,
    height: u32,
    kernel: &[f32],
    radius: i64,
    x: u32,
    y: u32,
) -> [f32; 4] {
    // Mirror the full CPU path bit for bit: separable passes, each in
    // symmetric order (center * w0, then (clamped pair sum) * w_k for
    // k = 1..=radius). A plain kernel-order sum differs in float
    // association and would make the sentinel reject every GPU result.
    let r = radius as usize;
    let center_w = kernel[r];
    let horizontal = |sy: u32| {
        let base = ((sy * width + x) * 4) as usize;
        let mut row = [
            input[base] * center_w,
            input[base + 1] * center_w,
            input[base + 2] * center_w,
            input[base + 3] * center_w,
        ];
        for k in 1..=r {
            let weight = kernel[r - k];
            let left = (x as i64 - k as i64).clamp(0, width as i64 - 1) as u32;
            let right = (x as i64 + k as i64).clamp(0, width as i64 - 1) as u32;
            let lb = ((sy * width + left) * 4) as usize;
            let rb = ((sy * width + right) * 4) as usize;
            for c in 0..4 {
                row[c] += (input[lb + c] + input[rb + c]) * weight;
            }
        }
        row
    };
    let center = horizontal(y);
    let mut acc = [
        center[0] * center_w,
        center[1] * center_w,
        center[2] * center_w,
        center[3] * center_w,
    ];
    for k in 1..=r {
        let weight = kernel[r - k];
        let top = horizontal((y as i64 - k as i64).clamp(0, height as i64 - 1) as u32);
        let bottom = horizontal((y as i64 + k as i64).clamp(0, height as i64 - 1) as u32);
        for c in 0..4 {
            acc[c] += (top[c] + bottom[c]) * weight;
        }
    }
    acc
}

#[cfg(all(test, feature = "gpu"))]
mod sentinel_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};

    #[test]
    fn the_sentinel_reference_matches_the_full_cpu_path() {
        let (w, h) = (48u32, 32u32);
        for &sigma in &[1.0f32, 2.0, 4.0] {
            let mut cpu = Buffer::new(0, 0, w, h);
            {
                let mut st = 0x5E17_1E01u32 | 1;
                for px in cpu.pixels_mut().chunks_exact_mut(4) {
                    st = st.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let a = ((st >> 9) & 0xff) as f32 / 255.0;
                    let b = ((st >> 17) & 0xff) as f32 / 255.0;
                    px.copy_from_slice(&[a * b, a * (1.0 - b), a * 0.5, a]);
                }
            }
            let input = cpu.pixels().to_vec();
            gaussian_blur(&mut cpu, sigma);
            let kernel = gaussian_kernel(sigma).expect("核必须能生成");
            let radius = ((kernel.len() - 1) / 2) as i64;
            let mut diff = 0usize;
            for y in 0..h {
                for x in 0..w {
                    let expect = gaussian_pixel_at(&input, w, h, &kernel, radius, x, y);
                    let got = cpu.pixel(x, y);
                    for c in 0..4 {
                        if expect[c].to_bits() != got[c].to_bits() {
                            diff += 1;
                        }
                    }
                }
            }
            println!("  ★ sigma={sigma} 单点重算 vs 整帧：逐位差异 {diff}");
            assert_eq!(
                diff, 0,
                "单点重算必须与整帧 CPU 路径逐位相同（sigma={sigma}）"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};
    use serde_json::json;

    fn filled(color: [f32; 4]) -> Buffer {
        let mut buffer = Buffer::new(0, 0, 4, 4);
        buffer.fill(color);
        buffer
    }

    /// 期 3 A1 改写（原 `brightness_and_contrast_are_linear_in_straight_space`
    #[test]
    fn brightness_contrast_uses_display_pivot_semantics() {
        let mut buffer = filled([1.8, 0.4, -0.2, 1.0]);
        brightness_contrast(&mut buffer, 0.0, 1.0);
        let pixel = buffer.pixel(0, 0);
        assert!(
            (pixel[0] - 1.8).abs() < 1e-5 && (pixel[2] + 0.2).abs() < 1e-5,
            "{pixel:?}"
        );
        let mut buffer = filled([0.214_041_14, 0.214_041_14, 0.214_041_14, 1.0]);
        brightness_contrast(&mut buffer, 0.5, 1.0);
        let shown = srgb_encode_extended(buffer.pixel(0, 0)[0]);
        assert!((shown - 0.75).abs() < 0.01, "中灰显示应 +0.25：{shown}");
        let mut buffer = filled([0.214_041_14, 0.214_041_14, 0.214_041_14, 1.0]);
        brightness_contrast(&mut buffer, 0.0, 2.0);
        let shown = srgb_encode_extended(buffer.pixel(0, 0)[0]);
        assert!((shown - 0.5).abs() < 0.01, "枢轴 0.5 应不动：{shown}");
        let mut buffer = filled([0.522_521_74, 0.522_521_74, 0.522_521_74, 1.0]);
        brightness_contrast(&mut buffer, 0.0, 0.5);
        let shown = srgb_encode_extended(buffer.pixel(0, 0)[0]);
        assert!(
            (shown - 0.625).abs() < 0.01,
            "0.75 绕枢轴减半应得 0.625：{shown}"
        );
        let mut buffer = filled([4.0, 1.0, 0.25, 1.0]);
        brightness_contrast(&mut buffer, 0.0, 1.5);
        let pixel = buffer.pixel(0, 0);
        assert!(pixel[0] > 4.5, "HDR 高光不得被钳到 1：{pixel:?}");
        assert!(
            (pixel[1] / pixel[0] - 0.25).abs() < 1e-3
                && (pixel[2] / pixel[0] - 0.0625).abs() < 1e-3,
            "亮度比回写应保持通道比（色相不扭）：{pixel:?}"
        );
    }

    /// A1 双路一致：调整路径与滤镜路径同参数必须逐像素一致（同一函数）。
    #[test]
    fn brightness_contrast_adjustment_and_filter_paths_agree() {
        let mut via_adjustment = filled([0.3, 0.6, 1.4, 1.0]);
        let mut via_filter = filled([0.3, 0.6, 1.4, 1.0]);
        let params = json!({"brightness": 0.3, "contrast": 1.4});
        apply_adjustment(
            &mut via_adjustment,
            "brightness_contrast",
            &params,
            1.0,
            (4.0, 4.0),
        );
        apply_filter(
            &mut via_filter,
            "brightness_contrast",
            &params,
            1.0,
            (4.0, 4.0),
        );
        assert_eq!(via_adjustment.pixel(0, 0), via_filter.pixel(0, 0));
    }

    #[test]
    fn transparency_is_preserved_by_adjustments() {
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, [0.5, 0.0, 0.0, 0.5]);
        brightness_contrast(&mut buffer, 0.5, 1.0);
        assert_eq!(buffer.pixel(0, 0)[3], 0.5, "alpha 不变");
        assert_eq!(buffer.pixel(1, 0), [0.0; 4], "全透明像素保持全透明");
    }

    #[test]
    fn saturation_zero_is_luma_preserving() {
        let mut buffer = filled([1.0, 0.0, 0.0, 1.0]);
        saturation(&mut buffer, 0.0);
        let pixel = buffer.pixel(0, 0);
        assert!((pixel[0] - 0.2126).abs() < 1e-5, "{pixel:?}");
        assert!((pixel[1] - 0.2126).abs() < 1e-5);
        assert!((pixel[2] - 0.2126).abs() < 1e-5);

        let mut unchanged = filled([0.3, 0.6, 0.9, 1.0]);
        let before = unchanged.pixel(0, 0);
        saturation(&mut unchanged, 1.0);
        let after = unchanged.pixel(0, 0);
        for channel in 0..3 {
            assert!((before[channel] - after[channel]).abs() < 1e-5);
        }
    }

    #[test]
    fn invert_is_involution() {
        let mut buffer = filled([0.2, 0.4, 0.6, 1.0]);
        invert(&mut buffer);
        assert!((buffer.pixel(0, 0)[0] - 0.8).abs() < 1e-5);
        invert(&mut buffer);
        assert!((buffer.pixel(0, 0)[0] - 0.2).abs() < 1e-5);
    }

    /// 新增调整：曝光/白平衡/曲线都必须真的改变像素，且保持预乘不变量 rgb ≤ alpha。
    #[test]
    fn new_adjustments_change_pixels_and_keep_premultiplied() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 2, 1);
            buffer.set_pixel(0, 0, [0.25, 0.25, 0.25, 0.5]);
            buffer.set_pixel(1, 0, [0.1, 0.2, 0.3, 0.4]);
            buffer
        };
        for (name, params) in [
            ("exposure", json!({"ev": 1.0})),
            ("white_balance", json!({"temperature": 0.6, "tint": -0.3})),
            (
                "curves",
                json!({"points": [[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]]}),
            ),
            (
                "curves",
                json!({"points": [[0.0, 0.0], [0.5, 0.2], [1.0, 1.0]], "channel": "r"}),
            ),
        ] {
            let mut buffer = make();
            let before = buffer.pixel(0, 0);
            assert!(
                apply_adjustment(&mut buffer, name, &params, 1.0, (2.0, 1.0)),
                "{name} 应被识别"
            );
            assert_ne!(before, buffer.pixel(0, 0), "{name} 必须改变像素");
            for (x, y) in [(0u32, 0u32), (1, 0)] {
                let pixel = buffer.pixel(x, y);
                assert!(
                    pixel[0] <= pixel[3] + 1e-3
                        && pixel[1] <= pixel[3] + 1e-3
                        && pixel[2] <= pixel[3] + 1e-3,
                    "{name} 破坏预乘不变量：{pixel:?}"
                );
                assert!(pixel.iter().all(|v| v.is_finite()), "{name} 产出非法值");
            }
        }
        let mut buffer = make();
        apply_adjustment(
            &mut buffer,
            "exposure",
            &json!({"ev": 1.0}),
            1.0,
            (2.0, 1.0),
        );
        assert!(
            (buffer.pixel(0, 0)[0] - 0.5).abs() < 1e-4,
            "{:?}",
            buffer.pixel(0, 0)
        );
    }

    /// 新增滤镜：动感模糊/锐化/噪点/暗角都要改变像素，噪点必须**由 seed 决定**（可复现）。
    #[test]
    fn new_filters_change_pixels_and_noise_is_seeded() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 4, 1);
            for x in 0..4 {
                buffer.set_pixel(
                    x,
                    0,
                    if x < 2 {
                        [0.2, 0.2, 0.2, 0.5]
                    } else {
                        [0.45, 0.05, 0.05, 0.5]
                    },
                );
            }
            buffer
        };
        for (name, params) in [
            ("motion_blur", json!({"angle": 0.0, "distance": 3.0})),
            ("sharpen", json!({"amount": 1.5, "radius": 1})),
            ("noise", json!({"amount": 0.4, "seed": 7})),
            ("vignette", json!({"strength": 0.8, "radius": 0.1})),
            (
                "glow",
                json!({"threshold": 0.2, "radius": 2, "intensity": 1.0}),
            ),
        ] {
            let mut buffer = make();
            let before: Vec<_> = (0..4).map(|x| buffer.pixel(x, 0)).collect();
            assert!(
                apply_filter(&mut buffer, name, &params, 1.0, (4.0, 1.0)),
                "{name} 应被识别"
            );
            let after: Vec<_> = (0..4).map(|x| buffer.pixel(x, 0)).collect();
            assert_ne!(before, after, "{name} 必须改变像素");
            for pixel in &after {
                assert!(pixel.iter().all(|v| v.is_finite()));
                assert!(
                    pixel[0] <= pixel[3] + 1e-3 && pixel[1] <= pixel[3] + 1e-3,
                    "{name} 破坏预乘不变量：{pixel:?}"
                );
            }
        }
        let run = |seed: u64| {
            let mut buffer = make();
            apply_filter(
                &mut buffer,
                "noise",
                &json!({"amount": 0.6, "seed": seed}),
                1.0,
                (4.0, 1.0),
            );
            (0..4).map(|x| buffer.pixel(x, 0)).collect::<Vec<_>>()
        };
        assert_eq!(run(11), run(11), "同 seed 必须逐位一致");
        assert_ne!(run(11), run(12), "不同 seed 应产生不同噪点");
    }

    /// 动感模糊必须**只沿角度方向**扩散：单个亮点只应沿该方向拉出能量。
    #[test]
    fn motion_blur_spreads_only_along_its_angle() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 16, 16);
            buffer.set_pixel(8, 8, [1.0, 1.0, 1.0, 1.0]);
            buffer
        };
        let blur = |angle: f64| {
            let mut buffer = make();
            apply_filter(
                &mut buffer,
                "motion_blur",
                &json!({"angle": angle, "distance": 8.0, "samples": 8}),
                1.0,
                (16.0, 16.0),
            );
            buffer
        };
        let horizontal = blur(0.0);
        let vertical = blur(90.0);
        assert!(horizontal.pixel(4, 8)[3] > 0.05, "水平模糊应沿 x 扩散");
        assert!(horizontal.pixel(12, 8)[3] > 0.05, "水平模糊应沿 x 扩散");
        assert!(horizontal.pixel(8, 4)[3] < 0.01, "水平模糊不应沿 y 扩散");
        assert!(vertical.pixel(8, 4)[3] > 0.05, "竖直模糊应沿 y 扩散");
        assert!(vertical.pixel(8, 12)[3] > 0.05, "竖直模糊应沿 y 扩散");
        assert!(vertical.pixel(4, 8)[3] < 0.01, "竖直模糊不应沿 x 扩散");
        let sum = |buffer: &Buffer| {
            let mut total = 0.0;
            for y in 0..16 {
                for x in 0..16 {
                    total += buffer.pixel(x, y)[3];
                }
            }
            total
        };
        assert!(
            (sum(&horizontal) - 1.0).abs() < 1e-3,
            "模糊应保持总能量：{}",
            sum(&horizontal)
        );
    }

    /// 辉光：亮点应把光晕扩散到邻近暗部，纯暗区域不应被改动，且保持预乘不变量。
    #[test]
    fn glow_bleeds_light_into_neighbours_only() {
        let mut buffer = Buffer::new(0, 0, 16, 16);
        buffer.set_pixel(8, 8, [1.0, 1.0, 1.0, 1.0]);
        let before_corner = buffer.pixel(0, 0);
        glow(&mut buffer, 0.5, 3, 1.0);
        let spark = buffer.pixel(8, 8);
        let around = buffer.pixel(10, 8);
        let corner = buffer.pixel(0, 0);
        assert!(spark[0] > 0.9, "亮点本身应保留：{spark:?}");
        assert!(around[0] > 0.005, "邻近像素应收到光晕：{around:?}");
        assert!(
            around[3] > 0.005,
            "辉光应同时增加 alpha（否则无法扩散到笔迹外）"
        );
        assert_eq!(corner, before_corner, "远处暗部不应被改动：{corner:?}");
        for y in 0..16 {
            for x in 0..16 {
                let pixel = buffer.pixel(x, y);
                assert!(
                    pixel[0] <= pixel[3] + 1e-3 && pixel[0] >= 0.0 && pixel[0].is_finite(),
                    "辉光破坏预乘不变量：{pixel:?}"
                );
            }
        }
    }

    /// HSL：色相旋转 120° 应把红转到绿；饱和度 0 应变灰；明度偏移不该跳出色域。
    #[test]
    fn hsl_rotates_hue_and_desaturates() {
        let red = || {
            let mut buffer = Buffer::new(0, 0, 1, 1);
            buffer.set_pixel(0, 0, [1.0, 0.0, 0.0, 1.0]);
            buffer
        };
        let mut rotated = red();
        hsl(&mut rotated, 120.0, 1.0, 0.0);
        let pixel = rotated.pixel(0, 0);
        assert!(
            pixel[1] > 0.9 && pixel[0] < 0.1,
            "红转 120° 应为绿：{pixel:?}"
        );

        let mut grey = red();
        hsl(&mut grey, 0.0, 0.0, 0.0);
        let pixel = grey.pixel(0, 0);
        assert!(
            (pixel[0] - pixel[1]).abs() < 1e-3 && (pixel[1] - pixel[2]).abs() < 1e-3,
            "饱和度 0 应为中性灰：{pixel:?}"
        );

        for (hue, sat, light) in [(0.0, 1.0, 0.9), (200.0, 3.0, -0.5), (359.0, 0.2, 0.4)] {
            let mut buffer = red();
            hsl(&mut buffer, hue, sat, light);
            let pixel = buffer.pixel(0, 0);
            assert!(
                pixel
                    .iter()
                    .all(|v| v.is_finite() && *v >= 0.0 && *v <= 1.0),
                "hsl({hue},{sat},{light}) 越界：{pixel:?}"
            );
        }
    }

    /// 噪点必须**与分块无关**：同一像素在整幅渲染与偏移区域渲染里必须得到同一值。
    #[test]
    fn noise_is_independent_of_the_rendered_region() {
        let full = {
            let mut buffer = Buffer::new(0, 0, 32, 32);
            for y in 0..32 {
                for x in 0..32 {
                    buffer.set_pixel(x, y, [0.5, 0.5, 0.5, 1.0]);
                }
            }
            noise(&mut buffer, 0.5, 99);
            buffer
        };
        let mut tile = Buffer::new(16, 16, 16, 16);
        for y in 0..16 {
            for x in 0..16 {
                tile.set_pixel(x, y, [0.5, 0.5, 0.5, 1.0]);
            }
        }
        noise(&mut tile, 0.5, 99);
        for y in 0..16 {
            for x in 0..16 {
                let expected = full.pixel(x + 16, y + 16);
                let actual = tile.pixel(x, y);
                assert!(
                    (expected[0] - actual[0]).abs() < 1e-6,
                    "({x},{y}) 分块噪声 {actual:?} != 整幅 {expected:?}"
                );
            }
        }
    }

    /// 暗角：用**文档尺寸**计算，因此分块渲染与整幅渲染的角落亮度一致，且角落明显暗于中心。
    #[test]
    fn vignette_darkens_corners_and_is_tile_independent() {
        let mut full = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                full.set_pixel(x, y, [1.0, 1.0, 1.0, 1.0]);
            }
        }
        let params = json!({"strength": 0.9, "radius": 0.2, "softness": 0.6});
        vignette(&mut full, 0.9, 0.2, 0.6, (32.0, 32.0));
        let center = full.pixel(16, 16)[0];
        let corner = full.pixel(0, 0)[0];
        assert!(
            corner < center * 0.5,
            "角落应明显暗于中心：{corner} vs {center}"
        );

        let mut tile = Buffer::new(16, 16, 16, 16);
        for y in 0..16 {
            for x in 0..16 {
                tile.set_pixel(x, y, [1.0, 1.0, 1.0, 1.0]);
            }
        }
        vignette(&mut tile, 0.9, 0.2, 0.6, (32.0, 32.0));
        assert!(
            (tile.pixel(0, 0)[0] - full.pixel(16, 16)[0]).abs() < 1e-6,
            "分块渲染的左上像素应与整幅渲染的 (16,16) 一致"
        );
        assert!(
            (tile.pixel(15, 15)[0] - full.pixel(31, 31)[0]).abs() < 1e-6,
            "分块渲染的右下像素应与整幅渲染的 (31,31) 一致"
        );
        let _ = params;
    }

    /// A4-2 显示刻度探针（设计 §2 A4-2）：乘子在显示空间施加——均匀
    #[test]
    fn vignette_multiplies_in_display_space() {
        let mut buffer = Buffer::new(0, 0, 4, 4);
        let lin = srgb_to_linear(0.5);
        for y in 0..4 {
            for x in 0..4 {
                buffer.set_pixel(x, y, [lin, lin, lin, 1.0]);
            }
        }
        vignette(&mut buffer, 0.3, 0.2, 0.6, (4.0, 4.0));
        let corner = srgb_encode_extended(buffer.pixel(0, 0)[0]);
        assert!(
            (corner - 0.35).abs() < 0.01,
            "角落显示输出应 = 0.35（显示乘子 0.7）：{corner}"
        );
        let center = buffer.pixel(2, 2);
        assert_eq!(center, [lin, lin, lin, 1.0], "中心 t=0 应逐位不动");
    }

    /// 运动模糊：结果必须等于「按角度/距离/采样数取样的源像素均值」——
    #[test]
    fn motion_blur_matches_an_independent_average() {
        let mut source = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let value = ((x * 7 + y * 13) % 29) as f32 / 29.0;
                source.set_pixel(x, y, [value, value * 0.5, value * 0.25, 1.0]);
            }
        }
        let (angle, distance, samples) = (30.0f32, 6.0f32, 8u32);
        let mut blurred = source.clone();
        motion_blur(&mut blurred, angle, distance, samples);

        let radians = angle.to_radians();
        let (dx, dy) = (libm::cosf(radians), libm::sinf(radians));
        for y in 0..32u32 {
            for x in 0..32u32 {
                let mut sum = [0.0f32; 4];
                for i in 0..samples {
                    let t = (i as f32 / (samples - 1) as f32 - 0.5) * distance;
                    let sx = (x as f32 + dx * t).round().clamp(0.0, 31.0) as u32;
                    let sy = (y as f32 + dy * t).round().clamp(0.0, 31.0) as u32;
                    let pixel = source.pixel(sx, sy);
                    for channel in 0..4 {
                        sum[channel] += pixel[channel];
                    }
                }
                let scale = 1.0 / samples as f32;
                let expected = [
                    sum[0] * scale,
                    sum[1] * scale,
                    sum[2] * scale,
                    sum[3] * scale,
                ];
                let actual = blurred.pixel(x, y);
                for channel in 0..4 {
                    assert!(
                        (actual[channel] - expected[channel]).abs() < 1e-6,
                        "({x},{y}) 通道 {channel}: 实际 {:?} 与独立重算 {:?} 不符",
                        actual,
                        expected
                    );
                }
            }
        }
    }

    /// 胶片颗粒：同 seed 可复现、不同 seed 不同、块内一致、**与缓冲分块无关**（文档坐标决定）。
    #[test]
    fn film_grain_is_deterministic_seeded_and_tile_independent() {
        let make = |origin_x: i64| {
            let mut buffer = Buffer::new(origin_x, 0, 32, 8);
            buffer.fill([0.5, 0.5, 0.5, 1.0]);
            buffer
        };
        let mut first = make(0);
        film_grain(&mut first, 0.5, 2, 7);
        let mut second = make(0);
        film_grain(&mut second, 0.5, 2, 7);
        for y in 0..8 {
            for x in 0..32 {
                assert_eq!(
                    first.pixel(x, y),
                    second.pixel(x, y),
                    "同 seed 必须逐位一致"
                );
            }
        }
        let mut other = make(0);
        film_grain(&mut other, 0.5, 2, 8);
        assert_ne!(
            first.pixel(0, 0),
            other.pixel(0, 0),
            "不同 seed 应产生不同颗粒"
        );
        assert_eq!(
            first.pixel(4, 4),
            first.pixel(5, 4),
            "size=2 时同一块内应共享颗粒值"
        );
        assert_eq!(first.pixel(4, 4), first.pixel(4, 5));

        let mut whole = make(0);
        film_grain(&mut whole, 0.5, 2, 11);
        let mut right = make(16);
        film_grain(&mut right, 0.5, 2, 11);
        for y in 0..8 {
            for x in 0..16 {
                assert_eq!(
                    whole.pixel(x + 16, y),
                    right.pixel(x, y),
                    "颗粒必须只由文档坐标决定（分块渲染不得改变结果）"
                );
            }
        }
        let mut zero = make(0);
        let before = zero.pixel(3, 3);
        film_grain(&mut zero, 0.0, 99, 1);
        assert_eq!(before, zero.pixel(3, 3));
        let mut extremes = Buffer::new(0, 0, 8, 8);
        extremes.fill([0.2, 0.2, 0.2, 0.5]);
        film_grain(&mut extremes, 9.0, 0, u64::MAX);
        for y in 0..8 {
            for x in 0..8 {
                let pixel = extremes.pixel(x, y);
                assert!(
                    pixel.iter().all(|v| v.is_finite() && *v >= 0.0) && pixel[0] <= pixel[3] + 1e-3,
                    "越界参数不得破坏预乘不变量：{pixel:?}"
                );
            }
        }
    }

    /// 去雾：雾化（与大气光混合）的图像经去雾后对比度应回升；平坦雾区保持不变。
    #[test]
    fn dehaze_restores_contrast_on_a_foggy_image() {
        let air = [0.85f32, 0.88, 0.9];
        let scene = |x: u32| -> [f32; 3] {
            if x < 16 {
                [0.08, 0.08, 0.10]
            } else {
                [0.60, 0.25, 0.20]
            }
        };
        let mut buffer = Buffer::new(0, 0, 32, 8);
        for y in 0..8 {
            for x in 0..32 {
                let base = scene(x);
                buffer.set_pixel(
                    x,
                    y,
                    [
                        base[0] * 0.5 + air[0] * 0.5,
                        base[1] * 0.5 + air[1] * 0.5,
                        base[2] * 0.5 + air[2] * 0.5,
                        1.0,
                    ],
                );
            }
        }
        let before_diff = buffer.pixel(28, 4)[0] - buffer.pixel(4, 4)[0];
        dehaze(&mut buffer, air, 0.9, 0.1);
        let after_diff = buffer.pixel(28, 4)[0] - buffer.pixel(4, 4)[0];
        assert!(
            after_diff > before_diff,
            "去雾应提升对比度：{before_diff} → {after_diff}"
        );
        let mut flat = Buffer::new(0, 0, 16, 16);
        for y in 0..16 {
            for x in 0..16 {
                flat.set_pixel(x, y, [air[0], air[1], air[2], 1.0]);
            }
        }
        let flat_before = flat.pixel(8, 8)[0];
        dehaze(&mut flat, air, 0.9, 0.1);
        assert!(
            (flat.pixel(8, 8)[0] - flat_before).abs() < 0.05,
            "纯大气光区域不应被大幅改动：{flat_before} → {}",
            flat.pixel(8, 8)[0]
        );
        let mut extremes = Buffer::new(0, 0, 8, 8);
        for y in 0..8 {
            for x in 0..8 {
                extremes.set_pixel(x, y, [0.2, 0.2, 0.2, 0.4]);
            }
        }
        dehaze(&mut extremes, [9.0, -9.0, 0.5], 9.0, -9.0);
        for y in 0..8 {
            for x in 0..8 {
                let pixel = extremes.pixel(x, y);
                assert!(
                    pixel.iter().all(|v| v.is_finite() && *v >= 0.0) && pixel[0] <= pixel[3] + 1e-3,
                    "越界参数不得破坏预乘不变量：{pixel:?}"
                );
            }
        }
        let mut rgba8 = Vec::with_capacity(32 * 8 * 4);
        for _ in 0..8 {
            for x in 0..32 {
                let value = if x < 16 { 0.55f32 } else { 0.8 };
                let byte = (value * 255.0) as u8;
                rgba8.extend_from_slice(&[byte, byte, byte, 255]);
            }
        }
        let (estimated, dark_mean) = estimate_atmospheric_light(32, 8, &rgba8).expect("估计应成功");
        assert!(dark_mean > 0.4, "雾图暗通道均值应偏高：{dark_mean}");
        assert!(estimated[0] > 0.7, "大气光应接近亮部：{estimated:?}");
    }

    /// A4-3 中性灰反例（专家 Q5 的回归）：大面积暗中性前景 + 小块亮暖色
    #[test]
    fn dehaze_neutral_foreground_is_not_cast_blue() {
        let air_true = [0.85f32, 0.85, 0.85];
        let mut buffer = Buffer::new(0, 0, 32, 8);
        for y in 0..8 {
            for x in 0..32 {
                let scene = if x < 24 {
                    [0.10, 0.10, 0.10] // 暗中性前景
                } else {
                    [0.90, 0.80, 0.60] // 亮暖色块（误导估计）
                };
                buffer.set_pixel(
                    x,
                    y,
                    [
                        scene[0] * 0.5 + air_true[0] * 0.5,
                        scene[1] * 0.5 + air_true[1] * 0.5,
                        scene[2] * 0.5 + air_true[2] * 0.5,
                        1.0,
                    ],
                );
            }
        }
        dehaze_adjustment(&mut buffer, 1.0);
        let out = buffer.pixel(4, 4);
        assert!(
            out[0] > 0.15 && out[2] > 0.15,
            "暗前景不应被压到近 0（旧实现 R 通道 ≈0）：{out:?}"
        );
        let ratio = out[0] / out[2];
        assert!(
            (0.95..=1.05).contains(&ratio),
            "中性前景恢复后 R/B 应回到 [0.95, 1.05]：{ratio}（{out:?}）"
        );
    }

    /// A4-3 修正一的直接断言：dehaze 内部先阻尼大气光 ⇒ 传原始色度
    #[test]
    fn dehaze_damps_air_chromaticity_internally() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 32, 8);
            for y in 0..8 {
                for x in 0..32 {
                    let v = if x < 16 { 0.45f32 } else { 0.62 };
                    buffer.set_pixel(x, y, [v, v, v, 1.0]);
                }
            }
            buffer
        };
        let air_raw = [0.90, 0.80, 0.625];
        let air_damped = [0.849_056, 0.80, 0.768_194];
        let mut via_raw = make();
        dehaze(&mut via_raw, air_raw, 0.9, 0.1);
        let mut via_damped = make();
        dehaze(&mut via_damped, air_damped, 0.9, 0.1);
        for x in [4u32, 28] {
            let a = via_raw.pixel(x, 4);
            let b = via_damped.pixel(x, 4);
            for channel in 0..3 {
                assert!(
                    (a[channel] - b[channel]).abs() < 2e-3,
                    "内部阻尼应使两路一致（x={x} 通道 {channel}）：{a:?} vs {b:?}"
                );
            }
        }
    }

    /// 局部对比度：软边变陡、平坦区不变、极暗处抑制（中间调加权）。
    #[test]
    fn clarity_steepens_soft_edges_and_spares_flats() {
        let mut buffer = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let value = if (12..20).contains(&x) { 0.6 } else { 0.4 };
                buffer.set_pixel(x, y, [value, value, value, 1.0]);
            }
        }
        let before_left = buffer.pixel(11, 16)[0];
        let before_right = buffer.pixel(16, 16)[0];
        clarity(&mut buffer, 1.0, 8);
        let after_left = buffer.pixel(11, 16)[0];
        let after_right = buffer.pixel(16, 16)[0];
        assert!(
            (after_right - after_left) > (before_right - before_left),
            "局部对比度应拉大边缘差：{before_left}/{before_right} → {after_left}/{after_right}"
        );
        let flat_before = 0.4f32;
        let flat_after = buffer.pixel(2, 2)[0];
        assert!(
            (flat_after - flat_before).abs() < 0.02,
            "平坦区不应被改动：{flat_after}"
        );

        let mut dark = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let value = if (12..20).contains(&x) { 0.08 } else { 0.02 };
                dark.set_pixel(x, y, [value, value, value, 1.0]);
            }
        }
        let dark_before = dark.pixel(11, 16)[0];
        clarity(&mut dark, 1.0, 8);
        let dark_delta = (dark.pixel(11, 16)[0] - dark_before).abs();
        let mid_delta = (after_left - before_left).abs();
        assert!(
            dark_delta < mid_delta,
            "极暗处的提升应弱于中间调：{dark_delta} vs {mid_delta}"
        );

        let mut extremes = Buffer::new(0, 0, 8, 8);
        for y in 0..8 {
            for x in 0..8 {
                extremes.set_pixel(x, y, [0.3, 0.3, 0.3, 0.5]);
            }
        }
        clarity(&mut extremes, 9.0, 999);
        for y in 0..8 {
            for x in 0..8 {
                let pixel = extremes.pixel(x, y);
                assert!(
                    pixel.iter().all(|v| v.is_finite())
                        && pixel[0] <= pixel[3] + 1e-3
                        && pixel[0] >= 0.0,
                    "越界参数不得破坏预乘不变量：{pixel:?}"
                );
            }
        }
    }

    /// 自然饱和度：低饱和像素提升更强；灰色不变；已饱和颜色几乎不动。
    #[test]
    fn vibrance_boosts_low_saturation_more() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 3, 1);
            buffer.set_pixel(0, 0, [0.5, 0.5, 0.5, 1.0]);
            buffer.set_pixel(1, 0, [0.45, 0.5, 0.55, 1.0]);
            buffer.set_pixel(2, 0, [0.9, 0.1, 0.1, 1.0]);
            buffer
        };
        let before = make();
        let mut after = make();
        vibrance(&mut after, 1.0);
        assert_eq!(
            before.pixel(0, 0),
            after.pixel(0, 0),
            "灰色不应产生色偏（权重为 0 且差值为 0）"
        );
        let before_low = before.pixel(1, 0);
        let after_low = after.pixel(1, 0);
        assert!(
            (after_low[2] - after_low[0]).abs() > (before_low[2] - before_low[0]).abs(),
            "低饱和像素应被拉开：{before_low:?} → {after_low:?}"
        );
        let before_high = before.pixel(2, 0);
        let after_high = after.pixel(2, 0);
        let low_base = (before_low[2] - before_low[0]).abs();
        let high_base = (before_high[0] - before_high[1]).abs();
        let low_relative = ((after_low[2] - after_low[0]).abs() - low_base) / low_base;
        let high_relative = ((after_high[0] - after_high[1]).abs() - high_base) / high_base;
        assert!(
            high_relative < low_relative * 0.5,
            "已饱和颜色的**相对**提升应明显更弱：low={low_relative} high={high_relative}"
        );
        let mut zero = make();
        let snapshot = zero.pixel(1, 0);
        vibrance(&mut zero, 0.0);
        assert_eq!(snapshot, zero.pixel(1, 0));
        let mut extremes = make();
        vibrance(&mut extremes, 9.0);
        for x in 0..3 {
            let pixel = extremes.pixel(x, 0);
            assert!(
                pixel
                    .iter()
                    .all(|v| (0.0..=1.0).contains(v) && v.is_finite()),
                "越界 amount 不得产出非法值：{pixel:?}"
            );
        }
    }

    /// **名字路由**（2026-10-21）：`apply_adjustment("vibrance")` 必须走 Vibrance、
    #[test]
    fn vibrance_name_routes_to_vibrance_not_saturation() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 1, 1);
            buffer.set_pixel(0, 0, [0.45, 0.5, 0.55, 1.0]);
            buffer
        };
        let original = make().pixel(0, 0);
        let mut via_canonical = make();
        assert!(apply_adjustment(
            &mut via_canonical,
            "vibrance",
            &json!({"amount": 1.0}),
            1.0,
            (1.0, 1.0)
        ));
        assert_ne!(
            via_canonical.pixel(0, 0),
            original,
            "vibrance(amount=1) 对低饱和像素应非恒等（若与原图相同，多半又被偷换成 saturation 恒等）"
        );
        let mut via_alias = make();
        assert!(apply_adjustment(
            &mut via_alias,
            "vibrance_natural",
            &json!({"amount": 1.0}),
            1.0,
            (1.0, 1.0)
        ));
        assert_eq!(
            via_canonical.pixel(0, 0),
            via_alias.pixel(0, 0),
            "规范名 vibrance 与别名 vibrance_natural 必须逐位一致"
        );
        let mut via_saturation = make();
        assert!(apply_adjustment(
            &mut via_saturation,
            "saturation",
            &json!({"amount": 1.0}),
            1.0,
            (1.0, 1.0)
        ));
        assert_eq!(
            via_saturation.pixel(0, 0),
            original,
            "saturation(amount=1) 应恒等（对照基线）"
        );
    }

    /// 分离色调：暗部取阴影色、亮部取高光色；`balance` 移动分界。
    #[test]
    fn split_toning_tints_shadows_and_highlights() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 3, 1);
            buffer.set_pixel(0, 0, [0.05, 0.05, 0.05, 1.0]);
            buffer.set_pixel(1, 0, [0.5, 0.5, 0.5, 1.0]);
            buffer.set_pixel(2, 0, [0.6, 0.6, 0.6, 1.0]);
            buffer
        };
        let luma = |px: [f32; 4]| 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
        let mut toned = make();
        split_toning(&mut toned, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], 0.0, 1.0);
        let dark = toned.pixel(0, 0);
        let bright = toned.pixel(2, 0);
        assert!(dark[2] > dark[0], "暗部应偏蓝：{dark:?}");
        assert!(
            (luma(dark) - 0.05).abs() < 0.005,
            "暗部亮度应恢复：{} vs 0.05",
            luma(dark)
        );
        assert!(bright[0] > bright[2] + 0.1, "亮部应偏黄：{bright:?}");
        assert!(
            (luma(bright) - 0.6).abs() < 0.005,
            "亮部亮度应恢复：{} vs 0.6",
            luma(bright)
        );

        let mut shifted = make();
        split_toning(&mut shifted, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], 1.0, 1.0);
        let neutral = shifted.pixel(1, 0);
        assert!(
            neutral[2] > neutral[0],
            "balance=+1 把分界推高，中间灰应取阴影色：{neutral:?}"
        );
        let mut back = make();
        split_toning(&mut back, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], -1.0, 1.0);
        let neutral_back = back.pixel(1, 0);
        assert!(
            neutral_back[0] > neutral_back[2],
            "balance=-1 把分界压低，中间灰应取高光色：{neutral_back:?}"
        );

        let mut zero = make();
        let before = zero.pixel(1, 0);
        split_toning(&mut zero, [1.0; 3], [1.0; 3], 0.0, 0.0);
        assert_eq!(before, zero.pixel(1, 0));
        let mut extremes = make();
        split_toning(&mut extremes, [9.0; 3], [-9.0; 3], 9.0, 9.0);
        for x in 0..3 {
            let pixel = extremes.pixel(x, 0);
            assert!(
                pixel
                    .iter()
                    .all(|v| (0.0..=1.0).contains(v) && v.is_finite()),
                "越界参数不得产出非法值：{pixel:?}"
            );
        }
    }

    /// 期 5 Q1-c：权重取自 sRGB Y' 而非线性亮度——线性中灰 0.5（Y' ≈ 0.735）
    #[test]
    fn split_toning_weights_follow_display_luma() {
        let mut buffer = Buffer::new(0, 0, 1, 1);
        buffer.set_pixel(0, 0, [0.5, 0.5, 0.5, 1.0]);
        split_toning(&mut buffer, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], 0.0, 1.0);
        let px = buffer.pixel(0, 0);
        assert!(px[0] > px[2] + 0.05, "Y' 权重下中灰应取高光黄：{px:?}");
    }

    /// 期 5 Q1-c：亮度恢复——纯黑像素着色后仍为黑（亮度 0 乘任何比仍为 0）。
    #[test]
    fn split_toning_black_stays_black() {
        let mut buffer = Buffer::new(0, 0, 1, 1);
        buffer.set_pixel(0, 0, [0.0, 0.0, 0.0, 1.0]);
        split_toning(&mut buffer, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], 0.0, 1.0);
        let px = buffer.pixel(0, 0);
        assert_eq!(
            [px[0], px[1], px[2]],
            [0.0, 0.0, 0.0],
            "黑像素不应被着色：{px:?}"
        );
    }

    /// 色彩平衡（期 3 A2 改写：期望按新显示口径公式重算；旧断言钉的是
    #[test]
    fn color_balance_affects_tone_bands_separately() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 3, 1);
            buffer.set_pixel(0, 0, [0.05, 0.05, 0.05, 1.0]); // 暗
            buffer.set_pixel(1, 0, [0.5, 0.5, 0.5, 1.0]); // 中
            buffer.set_pixel(2, 0, [0.95, 0.95, 0.95, 1.0]); // 亮
            buffer
        };
        let mut shadows = make();
        color_balance(&mut shadows, [0.3, 0.0, 0.0], [0.0; 3], [0.0; 3], 1.0);
        let dark_delta = shadows.pixel(0, 0)[0] - 0.05;
        let mid_delta = shadows.pixel(1, 0)[0] - 0.5;
        let bright_delta = shadows.pixel(2, 0)[0] - 0.95;
        assert!(dark_delta > 0.012, "暗部应被显著提升：{dark_delta}");
        assert!(
            dark_delta > mid_delta && mid_delta > bright_delta,
            "阴影档增量应随亮度递减：{dark_delta}/{mid_delta}/{bright_delta}"
        );
        assert!(bright_delta < 0.002, "亮部几乎不变：{bright_delta}");

        let mut highlights = make();
        color_balance(&mut highlights, [0.0; 3], [0.0; 3], [0.0, 0.0, 0.3], 1.0);
        let bright_blue = highlights.pixel(2, 0)[2];
        let dark_blue_delta = highlights.pixel(0, 0)[2] - 0.05;
        assert!(
            bright_blue > 1.05,
            "亮部高光档蓝应越过 1.0 保留 HDR（旧实现钳到 1.0）：{bright_blue}"
        );
        assert!(dark_blue_delta < 0.005, "暗部几乎不变：{dark_blue_delta}");

        let mut extremes = make();
        color_balance(
            &mut extremes,
            [9.0, -9.0, 0.0],
            [1.0; 3],
            [0.0, 0.0, -9.0],
            1.0,
        );
        for x in 0..3 {
            let pixel = extremes.pixel(x, 0);
            assert!(
                pixel
                    .iter()
                    .all(|v| (0.0..=1.0).contains(v) && v.is_finite()),
                "越界参数不得产出非法值：{pixel:?}"
            );
        }
    }

    /// A2 amount：显示域偏移随 amount 线性缩放（0.5 ⇒ 显示位移恰半），
    #[test]
    fn color_balance_amount_scales_display_offset_and_defaults_to_one() {
        let mut full = filled([0.05, 0.05, 0.05, 1.0]);
        let mut half = filled([0.05, 0.05, 0.05, 1.0]);
        color_balance(&mut full, [0.3, 0.0, 0.0], [0.0; 3], [0.0; 3], 1.0);
        color_balance(&mut half, [0.3, 0.0, 0.0], [0.0; 3], [0.0; 3], 0.5);
        let base = srgb_encode_extended(0.05);
        let full_shift = srgb_encode_extended(full.pixel(0, 0)[0]) - base;
        let half_shift = srgb_encode_extended(half.pixel(0, 0)[0]) - base;
        assert!(
            (half_shift - full_shift * 0.5).abs() < 1e-4,
            "amount 0.5 的显示位移应恰为全量一半：{half_shift} vs {full_shift}"
        );
        let mut zero = filled([0.05, 0.4, 0.9, 1.0]);
        color_balance(&mut zero, [0.3, 0.0, 0.0], [0.0; 3], [0.0; 3], 0.0);
        assert_eq!(zero.pixel(0, 0), [0.05, 0.4, 0.9, 1.0], "amount=0 必须恒等");
        let mut implicit = filled([0.2, 0.5, 0.8, 1.0]);
        let mut explicit = filled([0.2, 0.5, 0.8, 1.0]);
        apply_adjustment(
            &mut implicit,
            "color_balance",
            &json!({"shadows": [0.3, 0.0, 0.0]}),
            1.0,
            (4.0, 4.0),
        );
        apply_adjustment(
            &mut explicit,
            "color_balance",
            &json!({"shadows": [0.3, 0.0, 0.0], "amount": 1.0}),
            1.0,
            (4.0, 4.0),
        );
        assert_eq!(
            implicit.pixel(0, 0),
            explicit.pixel(0, 0),
            "缺省 amount 必须 = 1.0"
        );
    }

    /// A2 HDR：显示值 > 1 的通道偏移按显示刻度足额施加（旧实现先钳 1.0
    #[test]
    fn color_balance_applies_full_offset_to_hdr_pixels() {
        let mut buffer = filled([0.8, 0.8, 3.0, 1.0]);
        color_balance(&mut buffer, [0.0; 3], [0.0; 3], [0.0, 0.0, -0.4], 1.0);
        let blue = buffer.pixel(0, 0)[2];
        assert!(
            blue > 2.0,
            "HDR 蓝减偏移后应仍为 HDR（新公式 ≈2.70）：{blue}"
        );
    }

    /// 分通道色阶只影响指定通道；色调分离把通道量化到有限台阶。
    #[test]
    fn levels_channel_and_posterize() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 1, 1);
            buffer.set_pixel(0, 0, [0.25, 0.5, 0.75, 1.0]);
            buffer
        };
        let mut red_only = make();
        levels_channel(&mut red_only, 0.0, 1.0, 1.0, "r");
        let pixel = red_only.pixel(0, 0);
        assert!(
            (pixel[1] - 0.5).abs() < 1e-3 && (pixel[2] - 0.75).abs() < 1e-3,
            "只应改红通道：{pixel:?}"
        );

        let mut quantized = Buffer::new(0, 0, 1, 1);
        quantized.set_pixel(0, 0, [0.2, 0.5, 0.8, 1.0]);
        posterize(&mut quantized, 3);
        let pixel = quantized.pixel(0, 0);
        assert!((pixel[0] - 0.0).abs() < 1e-3, "0.2 应量化到 0：{pixel:?}");
        assert!((pixel[1] - 0.5).abs() < 1e-3, "0.5 应保持：{pixel:?}");
        assert!((pixel[2] - 1.0).abs() < 1e-3, "0.8 应量化到 1：{pixel:?}");
        for levels in [2u32, 4, 64, 1000] {
            let mut buffer = make();
            posterize(&mut buffer, levels);
            let pixel = buffer.pixel(0, 0);
            assert!(
                pixel.iter().all(|v| (0.0..=1.0).contains(v)),
                "levels={levels} 越界：{pixel:?}"
            );
        }
    }

    /// 期 2 A1 改写：黑白点是**显示空间**值——输入以显示值 0.25/0.5/0.75
    #[test]
    fn levels_maps_black_and_white_points() {
        let gray = |display: f32| {
            let linear = srgb_to_linear(display);
            [linear, linear, linear, 1.0]
        };
        let mut buffer = Buffer::new(0, 0, 3, 1);
        buffer.set_pixel(0, 0, gray(0.25));
        buffer.set_pixel(1, 0, gray(0.5));
        buffer.set_pixel(2, 0, gray(0.75));
        levels(&mut buffer, 0.25, 0.75, 1.0);
        assert!(buffer.pixel(0, 0)[0].abs() < 1e-5);
        assert!((buffer.pixel(1, 0)[0] - srgb_to_linear(0.5)).abs() < 1e-5);
        assert!((buffer.pixel(2, 0)[0] - 1.0).abs() < 1e-5);
    }

    /// **作用空间（回归，期 2 A1）**：显示意图 `black=0.06` 必须把显示 0.06
    #[test]
    fn levels_black_point_is_in_display_space() {
        let gray = |display: f32| {
            let linear = srgb_to_linear(display);
            [linear, linear, linear, 1.0]
        };
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, gray(0.06));
        buffer.set_pixel(1, 0, gray(0.27));
        levels(&mut buffer, 0.06, 1.0, 1.0);
        assert!(
            buffer.pixel(0, 0)[0].abs() < 1e-5,
            "显示黑点 0.06 应压成黑，实得 {:?}",
            buffer.pixel(0, 0)
        );
        let expected = srgb_to_linear((0.27 - 0.06) / (1.0 - 0.06));
        assert!(
            (buffer.pixel(1, 0)[0] - expected).abs() < 1e-4,
            "显示 0.27 过 black=0.06 应为线性 {expected:.4}，实得 {:?}",
            buffer.pixel(1, 0)
        );
    }

    /// HDR/负值边界与旧线性版一致：高于白点 ⇒ 白点、低于黑点 ⇒ 黑点
    #[test]
    fn levels_clamps_out_of_range_display_values() {
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, [2.0, 2.0, 2.0, 1.0]);
        buffer.set_pixel(1, 0, [-0.5, -0.5, -0.5, 1.0]);
        levels(&mut buffer, 0.0, 1.0, 1.0);
        assert!(
            (buffer.pixel(0, 0)[0] - 1.0).abs() < 1e-5,
            "HDR 高光应钳到白点，实得 {:?}",
            buffer.pixel(0, 0)
        );
        assert!(
            buffer.pixel(1, 0)[0].abs() < 1e-5,
            "负值应钳到黑点，实得 {:?}",
            buffer.pixel(1, 0)
        );
    }

    #[test]
    fn box_blur_distributes_energy_and_keeps_alpha() {
        let mut buffer = Buffer::new(0, 0, 8, 1);
        buffer.set_pixel(4, 0, [1.0, 0.0, 0.0, 1.0]);
        box_blur(&mut buffer, 1, 1);
        assert!(buffer.pixel(4, 0)[0] < 1.0);
        assert!(buffer.pixel(3, 0)[0] > 0.0);
        assert!(buffer.pixel(5, 0)[0] > 0.0);
        let total_alpha: f32 = (0..8).map(|x| buffer.pixel(x, 0)[3]).sum();
        assert!((total_alpha - 1.0).abs() < 0.3, "alpha 总能量近似守恒");

        for x in 0..8 {
            let pixel = buffer.pixel(x, 0);
            assert!(pixel[0] >= 0.0 && pixel[3] >= 0.0);
        }
    }

    #[test]
    fn gaussian_blur_is_symmetric_and_normalized() {
        let mut buffer = Buffer::new(0, 0, 9, 1);
        buffer.set_pixel(4, 0, [1.0, 1.0, 1.0, 1.0]);
        gaussian_blur(&mut buffer, 1.0);
        let center = buffer.pixel(4, 0);
        assert!(center[3] > 0.2 && center[3] < 0.6, "center={center:?}");
        for offset in 1..=3u32 {
            let left = buffer.pixel(4 - offset, 0);
            let right = buffer.pixel(4 + offset, 0);
            assert!((left[3] - right[3]).abs() < 1e-6, "对称性");
        }
        assert_eq!(box_blur_padding(), 0);
    }

    fn box_blur_padding() -> u32 {
        FilterKind::BoxBlur.padding(&json!({"radius": 0}))
    }

    #[test]
    fn adjustment_and_filter_dispatch_by_name() {
        let mut buffer = filled([0.5, 0.5, 0.5, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "brightness_contrast",
            &json!({"brightness": 0.1, "contrast": 1.0}),
            1.0,
            (4.0, 4.0)
        ));
        assert!((buffer.pixel(0, 0)[0] - 0.579_5).abs() < 1e-3);
        assert!(!apply_adjustment(
            &mut buffer,
            "unknown",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        assert!(apply_filter(
            &mut buffer,
            "invert",
            &json!({}),
            1.0,
            (2.0, 1.0)
        ));
        assert!((buffer.pixel(0, 0)[0] - 0.420_5).abs() < 1e-3);
        assert!(!apply_filter(
            &mut buffer,
            "unknown",
            &json!({}),
            1.0,
            (2.0, 1.0)
        ));

        let mut buffer = filled([0.0, 0.0, 0.0, 1.0]);
        apply_filter(&mut buffer, "invert", &json!({}), 0.5, (2.0, 1.0));
        assert!((buffer.pixel(0, 0)[0] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn filter_padding_reports_neighborhood_needs() {
        assert_eq!(
            FilterKind::BoxBlur.padding(&json!({"radius": 3, "passes": 2})),
            6
        );
        assert_eq!(FilterKind::GaussianBlur.padding(&json!({"sigma": 2.0})), 6);
        assert_eq!(FilterKind::Invert.padding(&json!({})), 0);
    }

    /// **超大滤镜参数必须被夹到上限** ✓（2026-10-28，审计 Batch 2）：
    #[test]
    fn oversized_filter_params_are_clamped_to_the_declared_caps() {
        let mut huge = filled([0.25, 0.5, 0.75, 1.0]);
        huge.set_pixel(1, 1, [1.0, 1.0, 1.0, 1.0]);
        let mut capped = huge.clone();
        assert!(apply_filter(
            &mut huge,
            "box_blur",
            &json!({"radius": u64::MAX, "passes": 999}),
            1.0,
            (4.0, 4.0)
        ));
        assert!(apply_filter(
            &mut capped,
            "box_blur",
            &json!({"radius": MAX_BLUR_RADIUS, "passes": MAX_BLUR_PASSES}),
            1.0,
            (4.0, 4.0)
        ));
        assert_eq!(huge.pixels, capped.pixels, "超限半径／趟数必须夹到上限");

        let mut huge = filled([0.5, 0.5, 0.5, 1.0]);
        huge.set_pixel(1, 1, [1.0, 1.0, 1.0, 1.0]);
        let mut capped = huge.clone();
        assert!(apply_filter(
            &mut huge,
            "gaussian_blur",
            &json!({"sigma": f64::MAX}),
            1.0,
            (4.0, 4.0)
        ));
        assert!(apply_filter(
            &mut capped,
            "gaussian_blur",
            &json!({"sigma": MAX_BLUR_SIGMA}),
            1.0,
            (4.0, 4.0)
        ));
        assert_eq!(huge.pixels, capped.pixels, "超限 sigma 必须夹到上限");
    }

    /// **夹取函数本身就是上限** ✓（2026-10-28，审计 Batch 2）：
    #[test]
    fn blur_param_clamps_are_the_declared_constants() {
        assert_eq!(clamp_blur_radius(u32::MAX), MAX_BLUR_RADIUS);
        assert_eq!(clamp_blur_radius(MAX_BLUR_RADIUS - 1), MAX_BLUR_RADIUS - 1);
        assert_eq!(clamp_blur_passes(0), 1);
        assert_eq!(clamp_blur_passes(u32::MAX), MAX_BLUR_PASSES);
    }

    /// **padding 与实现同口径** ✓（2026-10-28，审计 Batch 2）：超限参数下声明值
    #[test]
    fn oversized_params_padding_matches_the_caps() {
        assert_eq!(
            FilterKind::BoxBlur.padding(&json!({"radius": 1e30, "passes": 1000})),
            MAX_BLUR_RADIUS * MAX_BLUR_PASSES
        );
        assert_eq!(
            FilterKind::GaussianBlur.padding(&json!({"sigma": 1e30})),
            (MAX_BLUR_SIGMA * 3.0).ceil() as u32
        );
        assert_eq!(
            FilterKind::MotionBlur.padding(&json!({"distance": 1e30})),
            (MAX_MOTION_DISTANCE / 2.0).ceil() as u32
        );
    }

    #[test]
    fn curves_lightness_channel_brightens_without_hue_shift() {
        let mut buffer = filled([0.4, 0.25, 0.15, 1.0]);
        let before = crate::color::linear_to_lab([0.4, 0.25, 0.15]);
        curves(&mut buffer, &[(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)], "l");
        let p = buffer.pixel(0, 0);
        let after = crate::color::linear_to_lab([p[0], p[1], p[2]]);
        assert!(
            after[0] > before[0] + 10.0,
            "L 应明显提高：{before:?} → {after:?}"
        );
        assert!(
            (after[1] - before[1]).abs() < 1.0 && (after[2] - before[2]).abs() < 1.0,
            "a/b 应基本不动（色相守恒）：{before:?} → {after:?}"
        );
    }

    #[test]
    fn curves_hue_channel_rotates_hue() {
        let mut buffer = filled([0.0, 0.5, 0.5, 1.0]);
        curves(&mut buffer, &[(0.0, 0.0), (0.5, 0.25), (1.0, 1.0)], "h");
        let p = buffer.pixel(0, 0);
        let (h_after, ..) = super::hsl_decompose(&[p[0], p[1], p[2]]);
        assert!(
            (h_after - 0.25).abs() < 1e-3,
            "色相应为 1/4：{p:?}（h={h_after}）"
        );
    }

    #[test]
    fn curves_saturation_channel_desaturates_to_gray() {
        let mut buffer = filled([0.8, 0.2, 0.1, 1.0]);
        let (.., l_before) = super::hsl_decompose(&[0.8, 0.2, 0.1]);
        curves(&mut buffer, &[(0.0, 0.0), (1.0, 0.0)], "s");
        let p = buffer.pixel(0, 0);
        assert!(
            (p[0] - p[1]).abs() < 1e-3 && (p[1] - p[2]).abs() < 1e-3,
            "应成灰：{p:?}"
        );
        assert!(
            (p[0] - l_before).abs() < 1e-3,
            "明度应守恒：{p:?} vs {l_before}"
        );
    }

    #[test]
    fn curves_unknown_channel_still_hits_rgb_fallback() {
        let mut buffer = filled([0.2, 0.4, 0.6, 1.0]);
        curves(&mut buffer, &[(0.0, 0.0), (1.0, 1.0)], "nope");
        let p = buffer.pixel(0, 0);
        assert!((p[0] - 0.2).abs() < 1e-4 && (p[2] - 0.6).abs() < 1e-4);
    }

    #[test]
    fn hsl_helpers_are_inverse_of_each_other() {
        for color in [
            [1.0, 0.0, 0.0],
            [0.2, 0.5, 0.8],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        ] {
            let (h, s, l) = super::hsl_decompose(&color);
            let back = super::hsl_compose(h, s, l);
            for channel in 0..3 {
                assert!(
                    (back[channel] - color[channel]).abs() < 1e-5,
                    "{color:?} 往返：{back:?}"
                );
            }
        }
    }

    #[test]
    fn red_eye_corrects_red_eye_pixel_only() {
        let mut buffer = filled([0.85, 0.08, 0.06, 1.0]);
        red_eye(&mut buffer, 1.0, 2.0);
        let p = buffer.pixel(0, 0);
        assert!((p[0] - 0.08).abs() < 0.01, "「R 应压到 0.08：{p:?}」");
        assert_eq!(p[1], 0.08, "「G 不动」");
        assert_eq!(p[2], 0.06, "「B 不动」");
        for color in [[0.76, 0.57, 0.45], [0.6, 0.25, 0.15], [0.75, 0.2, 0.25]] {
            let mut buffer = filled([color[0], color[1], color[2], 1.0]);
            red_eye(&mut buffer, 1.0, 2.0);
            assert_eq!(
                buffer.pixel(0, 0)[..3],
                color,
                "「非红眼红色应原样：{color:?} → {:?}」",
                buffer.pixel(0, 0)
            );
        }
    }

    #[test]
    fn red_eye_strength_zero_is_identity_and_half_is_halfway() {
        let mut buffer = filled([0.85, 0.08, 0.06, 1.0]);
        red_eye(&mut buffer, 0.0, 2.0);
        assert_eq!(buffer.pixel(0, 0)[0], 0.85, "「strength=0 应恒等」");
        let mut buffer = filled([0.85, 0.08, 0.06, 1.0]);
        red_eye(&mut buffer, 0.5, 2.0);
        let p = buffer.pixel(0, 0);
        assert!(
            (p[0] - (0.85 + 0.5 * (0.08 - 0.85))).abs() < 0.01,
            "「半强度应走一半：{p:?}」"
        );
    }

    #[test]
    fn adjustment_kind_names_roundtrip_with_red_eye() {
        assert_eq!(
            AdjustmentKind::from_name("red_eye"),
            Some(AdjustmentKind::RedEye),
            "「red_eye 应解析为 RedEye」"
        );
        assert_eq!(
            AdjustmentKind::RedEye.as_str(),
            "red_eye",
            "「RedEye.as_str 应为 red_eye」"
        );
        assert!(
            ADJUSTMENT_NAMES.contains(&"red_eye"),
            "「ADJUSTMENT_NAMES 应包含 red_eye」"
        );
    }

    /// P2-14：并行高斯卷积与串行逐位相同（分带/快照不改任何字节）。
    #[test]
    fn gaussian_blur_parallel_matches_serial_bitwise() {
        let (width, height) = (256u32, 192u32);
        let mut source = Buffer::new(0, 0, width, height);
        for y in 0..height {
            for x in 0..width {
                let edge = if (x / 32) % 2 == 0 { 1.6 } else { 0.05 };
                let alpha = if (y / 48) % 2 == 0 { 1.0 } else { 0.5 };
                source.set_pixel(
                    x,
                    y,
                    [
                        (x as f32 / width as f32) * edge,
                        (y as f32 / height as f32) * 0.9,
                        0.3 + 0.2 * ((x + y) % 7) as f32,
                        alpha,
                    ],
                );
            }
        }
        let sigma = 8.0f32;
        let kernel = gaussian_kernel(sigma).expect("sigma=8 应有核");
        let radius = ((kernel.len() - 1) / 2) as i32;
        let mut via_entry = source.clone();
        gaussian_blur(&mut via_entry, sigma);
        let mut via_serial = source.clone();
        convolve_horizontal_serial(&mut via_serial, &kernel, radius);
        convolve_vertical_serial(&mut via_serial, &kernel, radius);
        assert_eq!(
            via_entry.pixels(),
            via_serial.pixels(),
            "并行高斯模糊必须与串行逐位相同"
        );
        let mut via_bands = source.clone();
        let row_len = width as usize * 4;
        let split_row = height as usize / 2;
        {
            let pixels = via_bands.pixels_mut();
            let (top, bottom) = pixels.split_at_mut(split_row * row_len);
            convolve_horizontal_band(top, width as usize, &kernel, radius);
            convolve_horizontal_band(bottom, width as usize, &kernel, radius);
        }
        let snapshot = via_bands.pixels().to_vec();
        {
            let pixels = via_bands.pixels_mut();
            let (top, bottom) = pixels.split_at_mut(split_row * row_len);
            convolve_vertical_band(
                top,
                &snapshot,
                width as usize,
                height as usize,
                0,
                &kernel,
                radius,
            );
            convolve_vertical_band(
                bottom,
                &snapshot,
                width as usize,
                height as usize,
                split_row,
                &kernel,
                radius,
            );
        }
        assert_eq!(
            via_bands.pixels(),
            via_serial.pixels(),
            "手动两带卷积必须与串行逐位相同"
        );
    }
}

#[cfg(test)]
mod relief_tests {
    use super::relief;
    use crate::buffer::Buffer;

    /// 中间隆起的"厚涂堆"：alpha 呈钟形，颜色恒为中性灰。
    fn bump(w: u32, h: u32) -> Buffer {
        let mut buffer = Buffer::new(0, 0, w, h);
        let pixels = buffer.pixels_mut();
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                let dx = x as f32 / (w - 1).max(1) as f32 - 0.5;
                let dy = y as f32 / (h - 1).max(1) as f32 - 0.5;
                let bell = (1.0 - (dx * dx + dy * dy) * 8.0).clamp(0.0, 1.0);
                pixels[at] = 0.5;
                pixels[at + 1] = 0.5;
                pixels[at + 2] = 0.5;
                pixels[at + 3] = bell;
            }
        }
        buffer
    }

    /// 某一侧坡面的平均亮度（只看有颜料的像素）：`left = true` 取左半边靠外的一带。
    fn flank_luma(buffer: &Buffer, left: bool) -> f32 {
        let (w, h) = (buffer.width(), buffer.height());
        let pixels = buffer.pixels();
        let mut sum: f32 = 0.0;
        let mut n: f32 = 0.0;
        for y in 0..h {
            for x in 0..w {
                let in_band = if left {
                    x >= w / 4 && x < w / 2
                } else {
                    x >= w / 2 && x < w * 3 / 4
                };
                if !in_band {
                    continue;
                }
                let at = ((y * w + x) * 4) as usize;
                if pixels[at + 3] > 0.05 {
                    sum += (pixels[at] + pixels[at + 1] + pixels[at + 2]) / 3.0;
                    n += 1.0;
                }
            }
        }
        sum / n.max(1.0)
    }

    fn mean_luma(buffer: &Buffer) -> f32 {
        let pixels = buffer.pixels();
        let mut sum: f32 = 0.0;
        let mut n: f32 = 0.0;
        for chunk in pixels.chunks_exact(4) {
            if chunk[3] > 0.05 {
                sum += (chunk[0] + chunk[1] + chunk[2]) / 3.0;
                n += 1.0;
            }
        }
        sum / n.max(1.0)
    }

    #[test]
    fn relief_needs_light_direction_and_is_off_by_default() {
        let base = bump(64, 32);
        let mut untouched = base.clone();
        relief(&mut untouched, 0.0, 45.0, 0.0, 30.0);
        assert_eq!(untouched.pixels(), base.pixels(), "strength=0 不许动像素");
        let mut from_right = base.clone();
        relief(&mut from_right, 0.0, 45.0, 0.8, 30.0);
        let mut from_left = base.clone();
        relief(&mut from_left, 180.0, 45.0, 0.8, 30.0);
        let right_light = flank_luma(&from_right, false) - flank_luma(&from_right, true);
        let left_light = flank_luma(&from_left, false) - flank_luma(&from_left, true);
        assert!(
            right_light > 0.0,
            "光从右侧来时**右坡（迎光）**应当更亮（右坡−左坡 = {right_light}）"
        );
        assert!(
            left_light < 0.0,
            "光从左侧来时右坡应当更暗（右坡−左坡 = {left_light}）"
        );
        assert!(
            right_light * left_light < 0.0,
            "换光源方向必须让明暗对比**反号**（右光 {right_light} / 左光 {left_light}）"
        );
        let pixels = from_right.pixels();
        assert!(pixels[3] <= 1e-6, "左上角空白不该被上色");
        let mut again = base.clone();
        relief(&mut again, 0.0, 45.0, 0.8, 30.0);
        assert_eq!(again.pixels(), from_right.pixels(), "同参数必须逐位相同");
        assert!(
            (mean_luma(&from_right) - mean_luma(&base)).abs() < 0.25,
            "浮雕不该把整体亮度抬走（{} vs {}）",
            mean_luma(&from_right),
            mean_luma(&base)
        );
    }
}

#[cfg(test)]
mod relief_ambient_tests {
    use super::relief;
    use crate::buffer::Buffer;

    /// 中间隆起的厚涂堆（与 `relief_tests::bump` 同一套几何 ✓）。
    fn bump(w: u32, h: u32) -> Buffer {
        let mut buffer = Buffer::new(0, 0, w, h);
        let pixels = buffer.pixels_mut();
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                let dx = x as f32 / (w - 1).max(1) as f32 - 0.5;
                let dy = y as f32 / (h - 1).max(1) as f32 - 0.5;
                let bell = (1.0 - (dx * dx + dy * dy) * 8.0).clamp(0.0, 1.0);
                pixels[at] = 0.5;
                pixels[at + 1] = 0.5;
                pixels[at + 2] = 0.5;
                pixels[at + 3] = bell;
            }
        }
        buffer
    }

    fn stats(buffer: &Buffer) -> (f32, f32) {
        let pixels = buffer.pixels();
        let mut sum = 0.0f32;
        let mut sum_sq = 0.0f32;
        let mut n = 0.0f32;
        for chunk in pixels.chunks_exact(4) {
            if chunk[3] > 0.05 {
                let luma = (chunk[0] + chunk[1] + chunk[2]) / 3.0;
                sum += luma;
                sum_sq += luma * luma;
                n += 1.0;
            }
        }
        let mean = sum / n.max(1.0);
        let variance = (sum_sq / n.max(1.0) - mean * mean).max(0.0);
        (mean, variance.sqrt())
    }

    #[test]
    fn relief_strength_must_not_brighten_the_whole_picture() {
        let base = bump(64, 32);
        let (base_mean, base_sd) = stats(&base);
        let mut strong = base.clone();
        relief(&mut strong, 135.0, 45.0, 5.0, 24.0);
        let (strong_mean, strong_sd) = stats(&strong);
        assert!(
            (strong_mean - base_mean).abs() <= 0.05,
            "`strength = 5` 把整幅提亮了（均值 {base_mean:.4} ⇒ {strong_mean:.4}，容差 0.05）—— \
             `n·l` 里的常数环境项 `light[2]` 必须减掉，否则 `strength` 一大就过曝 ✗"
        );
        let base = bump(64, 32);
        let mut mid = base.clone();
        relief(&mut mid, 135.0, 45.0, 1.0, 24.0);
        let changed = mid
            .pixels()
            .chunks_exact(4)
            .zip(base.pixels().chunks_exact(4))
            .filter(|(a, b)| a[3] > 0.05 && (a[0] - b[0]).abs() > 1e-4)
            .count();
        assert!(
            changed > 0,
            "`strength = 1` 一个像素都没改 ⇒ 那「均值不漂」是假的（什么都没做当然不漂 ✗）"
        );
        assert!(
            strong_sd > base_sd,
            "`strength = 5` 之后**对比没有增长**（标准差 {base_sd:.4} ⇒ {strong_sd:.4}）             —— 浮雕应当**增强**局部明暗（修复后实测 +1.4）✗"
        );
    }
}

#[cfg(test)]
mod relief_height_source_tests {
    use super::{apply_filter, relief, HeightSource};
    use crate::buffer::Buffer;
    use serde_json::json;

    /// 全不透明层上的亮度隆起：alpha 处处为 1，颜色（= 亮度）呈钟形。
    fn opaque_luma_bump(w: u32, h: u32) -> Buffer {
        let mut buffer = Buffer::new(0, 0, w, h);
        let pixels = buffer.pixels_mut();
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                let dx = x as f32 / (w - 1).max(1) as f32 - 0.5;
                let dy = y as f32 / (h - 1).max(1) as f32 - 0.5;
                let bell = (1.0 - (dx * dx + dy * dy) * 8.0).clamp(0.0, 1.0);
                let luma = 0.2 + 0.6 * bell;
                pixels[at] = luma;
                pixels[at + 1] = luma;
                pixels[at + 2] = luma;
                pixels[at + 3] = 1.0;
            }
        }
        buffer
    }

    fn changed_pixels(after: &Buffer, before: &Buffer) -> usize {
        after
            .pixels()
            .chunks_exact(4)
            .zip(before.pixels().chunks_exact(4))
            .filter(|(a, b)| (a[0] - b[0]).abs() > 1e-4 || (a[1] - b[1]).abs() > 1e-4)
            .count()
    }

    fn flank_luma(buffer: &Buffer, left: bool) -> f32 {
        let (w, h) = (buffer.width(), buffer.height());
        let pixels = buffer.pixels();
        let mut sum = 0.0f32;
        let mut n = 0.0f32;
        for y in 0..h {
            for x in 0..w {
                let in_band = if left {
                    x >= w / 4 && x < w / 2
                } else {
                    x >= w / 2 && x < w * 3 / 4
                };
                if !in_band {
                    continue;
                }
                let at = ((y * w + x) * 4) as usize;
                sum += (pixels[at] + pixels[at + 1] + pixels[at + 2]) / 3.0;
                n += 1.0;
            }
        }
        sum / n.max(1.0)
    }

    #[test]
    fn height_source_parses_only_alpha_and_luminance() {
        assert_eq!(HeightSource::from_name("alpha"), Some(HeightSource::Alpha));
        assert_eq!(
            HeightSource::from_name("luminance"),
            Some(HeightSource::Luminance)
        );
        assert_eq!(HeightSource::from_name("depth"), None);
        assert_eq!(HeightSource::from_name(""), None);
        assert_eq!(HeightSource::Alpha.as_str(), "alpha");
        assert_eq!(HeightSource::Luminance.as_str(), "luminance");
    }

    #[test]
    fn alpha_default_is_unchanged_on_opaque_layer_and_matches_old_signature() {
        let base = opaque_luma_bump(64, 32);
        let mut via_default = base.clone();
        assert!(
            apply_filter(&mut via_default, "relief", &json!({}), 1.0, (64.0, 32.0)),
            "缺省参数的 relief 必须被识别"
        );
        let mut via_default_strong = base.clone();
        assert!(apply_filter(
            &mut via_default_strong,
            "relief",
            &json!({"strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        assert_eq!(
            changed_pixels(&via_default_strong, &base),
            0,
            "缺省 alpha 模式在全不透明层上必须仍是零效果（改前根因原样保留）"
        );
        let mut via_explicit = base.clone();
        assert!(apply_filter(
            &mut via_explicit,
            "relief",
            &json!({"height_source": "alpha", "strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        assert_eq!(
            via_explicit.pixels(),
            via_default_strong.pixels(),
            "显式 alpha 必须与缺省逐位相同"
        );
        let mut via_old = base.clone();
        relief(&mut via_old, 135.0, 45.0, 1.0, 24.0);
        assert_eq!(
            via_old.pixels(),
            via_default_strong.pixels(),
            "apply_filter 缺省必须与旧签名 relief() 逐位相同（缺省 azimuth 135/elevation 45）"
        );
    }

    #[test]
    fn luminance_turns_opaque_layer_from_zero_effect_to_gradient_effect() {
        let base = opaque_luma_bump(64, 32);
        let mut via_alpha = base.clone();
        assert!(apply_filter(
            &mut via_alpha,
            "relief",
            &json!({"height_source": "alpha", "strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        assert_eq!(changed_pixels(&via_alpha, &base), 0);
        let mut from_right = base.clone();
        assert!(apply_filter(
            &mut from_right,
            "relief",
            &json!({"height_source": "luminance", "azimuth": 0.0, "strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        let changed = changed_pixels(&from_right, &base);
        assert!(
            changed >= 100,
            "亮度模式在全不透明层上应有可见梯度效果，改动像素只有 {changed}"
        );
        let mut from_left = base.clone();
        assert!(apply_filter(
            &mut from_left,
            "relief",
            &json!({"height_source": "luminance", "azimuth": 180.0, "strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        let right_light = flank_luma(&from_right, false) - flank_luma(&from_right, true);
        let left_light = flank_luma(&from_left, false) - flank_luma(&from_left, true);
        assert!(
            right_light * left_light < 0.0,
            "换光源方向必须让明暗对比反号（右光 {right_light} / 左光 {left_light}），否则只是均匀缩放"
        );
    }

    #[test]
    fn invalid_height_source_is_not_silently_applied() {
        let base = opaque_luma_bump(16, 16);
        let mut buffer = base.clone();
        assert!(
            !apply_filter(
                &mut buffer,
                "relief",
                &json!({"height_source": "depth"}),
                1.0,
                (16.0, 16.0)
            ),
            "非法 height_source 在内核层必须返回未识别，不许静默按 alpha 算"
        );
        assert_eq!(
            buffer.pixels(),
            base.pixels(),
            "非法值被拒时像素必须一动不动"
        );
        let mut buffer = base.clone();
        assert!(
            !apply_filter(
                &mut buffer,
                "relief",
                &json!({"height_source": 123}),
                1.0,
                (16.0, 16.0)
            ),
            "非字符串 height_source 同样不得静默回落"
        );
    }
}

#[cfg(test)]
mod coloradj_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};
    use serde_json::json;

    fn filled(color: [f32; 4]) -> Buffer {
        let mut buffer = Buffer::new(0, 0, 4, 4);
        buffer.fill(color);
        buffer
    }

    fn px(buffer: &Buffer) -> [f32; 3] {
        let pixel = buffer.pixel(0, 0);
        [pixel[0], pixel[1], pixel[2]]
    }

    fn assert_rgb_close(actual: [f32; 3], expected: [f32; 3], label: &str) {
        for channel in 0..3 {
            assert!(
                (actual[channel] - expected[channel]).abs() < 1e-5,
                "{label} 通道 {channel}：期望 {}，实得 {}",
                expected[channel],
                actual[channel]
            );
        }
    }

    /// 权重 [1,0,0] ⇒ 输出是红通道值的灰阶（三通道同值且等于输入红通道）。
    #[test]
    fn black_and_white_red_only_weights_extract_the_red_channel() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [1.0, 0.0, 0.0], None, 1.0);
        let out = px(&buffer);
        assert_eq!(out[0], out[1], "输出必须三通道同值");
        assert_eq!(out[1], out[2], "输出必须三通道同值");
        assert!(
            (out[0] - 0.7).abs() < 1e-6,
            "输出应等于红通道值，实得 {out:?}"
        );
    }

    /// 恒等式：灰像素在**任意**权重（和为 1）下不变——含默认 Rec709。
    #[test]
    fn black_and_white_gray_pixels_are_fixed_points_for_any_unit_sum_weights() {
        for weights in [[0.2126, 0.7152, 0.0722], [1.0, 0.0, 0.0], [0.5, 0.25, 0.25]] {
            let mut buffer = filled([0.42, 0.42, 0.42, 1.0]);
            black_and_white(&mut buffer, weights, None, 1.0);
            assert_rgb_close(px(&buffer), [0.42, 0.42, 0.42], "灰像素应不变");
        }
    }

    /// tint 把灰阶按比例着色：白（灰阶 1）配 tint ⇒ 输出 = tint 本身。
    #[test]
    fn black_and_white_tint_scales_the_gray() {
        let mut buffer = filled([1.0, 1.0, 1.0, 1.0]);
        black_and_white(
            &mut buffer,
            [0.2126, 0.7152, 0.0722],
            Some([0.5, 0.25, 0.0]),
            1.0,
        );
        assert_rgb_close(px(&buffer), [0.5, 0.25, 0.0], "白经 tint 后应等于 tint");
    }

    /// **amount = 0 逐位恒等**（期 4 D2-2）：混合方向反了 ⇒ 这里给黑白值而非输入 ⇒ 红。
    #[test]
    fn bw_amount_zero_is_identity() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, 0.0);
        assert_eq!(px(&buffer), [0.7, 0.2, 0.1], "amount=0 必须逐位等于输入");
    }

    /// **amount = 1 逐位等于现行实现输出**（期 4 D2-2 金样本）：
    #[test]
    fn bw_amount_one_matches_legacy() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, 1.0);
        assert_rgb_close(
            px(&buffer),
            [0.29908, 0.29908, 0.29908],
            "amount=1 应等于旧输出",
        );
    }

    /// **amount = 0.5 为中点**（期 4 D2-2）：输出 = (输入 + 旧输出) / 2 ± 浮点容差。
    #[test]
    fn bw_amount_half_is_midpoint() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, 0.5);
        assert_rgb_close(
            px(&buffer),
            [0.49954, 0.24954, 0.19954],
            "amount=0.5 应为输入与黑白结果的中点",
        );
    }

    /// **amount 越界钳制**（期 4 D2-2）：2.0 ⇒ 1.0、−1.0 ⇒ 0.0。
    #[test]
    fn bw_amount_out_of_range_is_clamped() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, 2.0);
        assert_rgb_close(
            px(&buffer),
            [0.29908, 0.29908, 0.29908],
            "amount=2 应钳为 1",
        );
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, -1.0);
        assert_eq!(px(&buffer), [0.7, 0.2, 0.1], "amount=−1 应钳为 0");
    }

    /// **无 `ranges` 键 ⇒ 走现行三权路，逐位不变**（D2-2b 金样本回归）：
    #[test]
    fn bw_ranges_absent_bit_identical() {
        let mut via_direct = filled([0.31, 0.57, 0.83, 1.0]);
        black_and_white(&mut via_direct, [0.2126, 0.7152, 0.0722], None, 1.0);
        let mut via_dispatch = filled([0.31, 0.57, 0.83, 1.0]);
        let applied = apply_adjustment(
            &mut via_dispatch,
            "black_and_white",
            &json!({"weights": [0.2126, 0.7152, 0.0722]}),
            1.0,
            (4.0, 4.0),
        );
        assert!(applied, "black_and_white 调整必须被分发识别");
        assert_eq!(
            via_dispatch.pixel(0, 0),
            via_direct.pixel(0, 0),
            "无 ranges 时分发路径必须逐位等于现行三权路"
        );
        assert_eq!(
            via_dispatch.pixel(3, 3),
            via_direct.pixel(3, 3),
            "无 ranges 时分发路径必须逐位等于现行三权路（角像素）"
        );
    }

    /// **reds 档只动红块**（D2-2b）：红块（编码色相 0°）灰度被压、绿块
    #[test]
    fn bw_range_reds_only_moves_reds() {
        let mut ranges = [1.0f32; 8];
        ranges[0] = 0.0; // reds
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, [0.6, 0.05, 0.05, 1.0]);
        buffer.set_pixel(1, 0, [0.05, 0.6, 0.05, 1.0]);
        black_and_white_with_ranges(&mut buffer, [0.2126, 0.7152, 0.0722], None, 1.0, &ranges);
        let red = buffer.pixel(0, 0);
        assert!(
            (red[0] - 0.071).abs() < 0.01,
            "红块灰度应压到约 0.071，实得 {red:?}"
        );
        assert_eq!(red[0], red[1], "红块输出必须三通道同值");
        assert_eq!(red[1], red[2], "红块输出必须三通道同值");
        let mut legacy = Buffer::new(0, 0, 1, 1);
        legacy.set_pixel(0, 0, [0.05, 0.6, 0.05, 1.0]);
        black_and_white(&mut legacy, [0.2126, 0.7152, 0.0722], None, 1.0);
        assert_eq!(
            buffer.pixel(1, 0),
            legacy.pixel(0, 0),
            "绿块在 reds=0 下必须逐位等于现行输出"
        );
        let mut via_dispatch = Buffer::new(0, 0, 2, 1);
        via_dispatch.set_pixel(0, 0, [0.6, 0.05, 0.05, 1.0]);
        via_dispatch.set_pixel(1, 0, [0.05, 0.6, 0.05, 1.0]);
        let applied = apply_adjustment(
            &mut via_dispatch,
            "black_and_white",
            &json!({"ranges": {"reds": 0.0}}),
            1.0,
            (2.0, 1.0),
        );
        assert!(applied, "black_and_white 调整必须被分发识别");
        assert_eq!(
            via_dispatch.pixel(0, 0),
            buffer.pixel(0, 0),
            "分发 reds=0 必须与直接调用逐位一致"
        );
        assert_eq!(
            via_dispatch.pixel(1, 0),
            buffer.pixel(1, 0),
            "分发 reds=0 必须与直接调用逐位一致（绿块）"
        );
    }

    /// **档间边界混合**（D2-2b）：编码色相 15°（红/橙正中）的像素，
    #[test]
    fn bw_range_boundary_blends() {
        let mut buffer = Buffer::new(0, 0, 1, 1);
        buffer.set_pixel(0, 0, [1.0, 0.05087, 0.0, 1.0]);
        let mut ranges = [1.0f32; 8];
        ranges[0] = 0.0; // reds（oranges 保持 1.0）
        black_and_white_with_ranges(&mut buffer, [0.2126, 0.7152, 0.0722], None, 1.0, &ranges);
        let out = buffer.pixel(0, 0);
        assert!(
            (out[0] - 0.124).abs() < 0.01,
            "边界像素灰度应为基础灰的一半（约 0.124），实得 {out:?}"
        );
    }

    /// **灰像素对任意 ranges 不动**（D2-2b）：灰像素饱和度为 0 ⇒ 乘子恒 1。
    #[test]
    fn bw_ranges_gray_pixels_unaffected() {
        let mut ranges = [1.0f32; 8];
        ranges[0] = 0.0; // reds
        ranges[3] = 2.0; // greens
        ranges[5] = 0.0; // blues
        let mut buffer = filled([0.42, 0.42, 0.42, 1.0]);
        black_and_white_with_ranges(&mut buffer, [0.2126, 0.7152, 0.0722], None, 1.0, &ranges);
        assert_eq!(
            px(&buffer),
            [0.42, 0.42, 0.42],
            "灰像素在任意 ranges 下都必须逐位不动"
        );
    }

    /// **全档 1.0 ⇒ 与现行输出在 1e-5 内一致**（D2-2b）：档混合恒 1、
    #[test]
    fn bw_ranges_all_ones_near_identical() {
        let mut via_ranges = filled([0.31, 0.57, 0.83, 1.0]);
        black_and_white_with_ranges(
            &mut via_ranges,
            [0.2126, 0.7152, 0.0722],
            None,
            1.0,
            &[1.0; 8],
        );
        let mut via_legacy = filled([0.31, 0.57, 0.83, 1.0]);
        black_and_white(&mut via_legacy, [0.2126, 0.7152, 0.0722], None, 1.0);
        assert_rgb_close(
            px(&via_ranges),
            px(&via_legacy),
            "全档 1.0 应与现行输出一致（1e-5 内）",
        );
    }

    /// **ranges 路的 tint 与 amount 顺序与现行一致**（D2-2b，收尾共用）：
    #[test]
    fn bw_ranges_compose_with_tint_and_amount() {
        let mut ranges = [1.0f32; 8];
        ranges[0] = 0.0; // reds
        let mut buffer = filled([0.6, 0.05, 0.05, 1.0]);
        black_and_white_with_ranges(
            &mut buffer,
            [0.2126, 0.7152, 0.0722],
            Some([0.5, 1.0, 0.5]),
            0.5,
            &ranges,
        );
        let out = px(&buffer);
        let expected = [0.3177, 0.0604, 0.0427];
        for channel in 0..3 {
            assert!(
                (out[channel] - expected[channel]).abs() < 0.001,
                "tint + amount 在 ranges 路应与现行同顺序，通道 {channel}：期望 {}，实得 {}",
                expected[channel],
                out[channel]
            );
        }
    }

    /// **无 `ranges` 键 ⇒ 走现行标量路，逐位不变**（期 4 D2-3 金样本回归）：
    #[test]
    fn hsl_ranges_absent_bit_identical() {
        let mut via_scalar = filled([0.31, 0.57, 0.83, 1.0]);
        hsl(&mut via_scalar, 20.0, 1.3, 0.1);
        let mut via_dispatch = filled([0.31, 0.57, 0.83, 1.0]);
        let applied = apply_adjustment(
            &mut via_dispatch,
            "hsl",
            &json!({"hue": 20.0, "saturation": 1.3, "lightness": 0.1}),
            1.0,
            (4.0, 4.0),
        );
        assert!(applied, "hsl 调整必须被分发识别");
        assert_eq!(
            via_dispatch.pixel(0, 0),
            via_scalar.pixel(0, 0),
            "无 ranges 时分发路径必须逐位等于标量路"
        );
        assert_eq!(
            via_dispatch.pixel(3, 3),
            via_scalar.pixel(3, 3),
            "无 ranges 时分发路径必须逐位等于标量路（角像素）"
        );
    }

    /// **reds 档只动红块**（期 4 D2-3）：红块（编码色相 0°）饱和上升、
    #[test]
    fn hsl_range_reds_only_moves_reds() {
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, [0.6, 0.05, 0.05, 1.0]);
        buffer.set_pixel(1, 0, [0.05, 0.6, 0.05, 1.0]);
        let mut ranges = [HslRangeOffset::default(); 8];
        ranges[0] = HslRangeOffset {
            hue: 0.0,
            saturation: 50.0,
            lightness: 0.0,
        };
        hsl_with_ranges(&mut buffer, 0.0, 1.0, 0.0, &ranges);
        let red = buffer.pixel(0, 0);
        let red_enc = [
            srgb_encode_extended(red[0]),
            srgb_encode_extended(red[1]),
            srgb_encode_extended(red[2]),
        ];
        let (_, red_s, _) = hsl_decompose(&red_enc);
        assert!(
            (red_s - 0.863).abs() < 0.02,
            "红块饱和度应升到约 0.863，实测 {red_s}"
        );
        assert_eq!(
            buffer.pixel(1, 0),
            [0.05, 0.6, 0.05, 1.0],
            "绿块在 reds 档下必须逐位不变"
        );
    }

    /// **档间边界混合**（期 4 D2-3）：编码色相 15°（红/橙正中）的像素，
    #[test]
    fn hsl_range_boundary_blends() {
        let mut buffer = Buffer::new(0, 0, 1, 1);
        buffer.set_pixel(0, 0, [1.0, 0.05087, 0.0, 1.0]);
        let mut ranges = [HslRangeOffset::default(); 8];
        ranges[0] = HslRangeOffset {
            hue: 30.0,
            saturation: 0.0,
            lightness: 0.0,
        };
        ranges[1] = HslRangeOffset {
            hue: 10.0,
            saturation: 0.0,
            lightness: 0.0,
        };
        hsl_with_ranges(&mut buffer, 0.0, 1.0, 0.0, &ranges);
        let out = buffer.pixel(0, 0);
        let out_enc = [
            srgb_encode_extended(out[0]),
            srgb_encode_extended(out[1]),
            srgb_encode_extended(out[2]),
        ];
        let (hue, _, _) = hsl_decompose(&out_enc);
        let hue_deg = hue * 360.0;
        assert!(
            (hue_deg - 35.0).abs() < 2.0,
            "边界像素色相应为 35°±2°，实测 {hue_deg}°"
        );
    }

    /// 单位阵 + 零常数 ⇔ 恒等（封住行列写反／漏加常数两类错）。
    #[test]
    fn channel_mixer_identity_matrix_is_a_fixed_point() {
        let mut buffer = filled([0.31, 0.57, 0.83, 1.0]);
        channel_mixer(
            &mut buffer,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0, 0.0, 0.0],
        );
        assert_rgb_close(px(&buffer), [0.31, 0.57, 0.83], "单位阵应恒等");
    }

    /// 交换 r/b 两行 ⇒ 红蓝互换、绿不动。
    #[test]
    fn channel_mixer_swapping_rows_swaps_channels() {
        let mut buffer = filled([0.2, 0.5, 0.9, 1.0]);
        channel_mixer(
            &mut buffer,
            [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
            [0.0, 0.0, 0.0],
        );
        assert_rgb_close(px(&buffer), [0.9, 0.5, 0.2], "红蓝应互换");
    }

    /// 零矩阵 + 常数 ⇒ 每个像素都等于常数（与输入无关）。
    #[test]
    fn channel_mixer_zero_matrix_yields_the_constants() {
        let mut buffer = filled([0.77, 0.11, 0.55, 1.0]);
        channel_mixer(&mut buffer, [[0.0; 3]; 3], [0.2, 0.3, 0.4]);
        assert_rgb_close(px(&buffer), [0.2, 0.3, 0.4], "零矩阵输出应等于常数");
    }

    /// 文档值断言的容差：设计文档 §2.4/§4 的钉死值是 3 位小数（原型 f64 算出），
    fn assert_rgb_close_doc(actual: [f32; 3], expected: [f32; 3], label: &str) {
        for channel in 0..3 {
            assert!(
                (actual[channel] - expected[channel]).abs() < 2e-3,
                "{label} 通道 {channel}：期望 {}，实得 {}",
                expected[channel],
                actual[channel]
            );
        }
    }

    /// 全零参数 ⇒ 逐位单位阵（短路；恒等渲染的根基）。
    #[test]
    fn calibrate_primaries_zero_params_is_exact_identity() {
        let matrix = calibrate_primaries_matrix(&json!({}));
        assert_eq!(
            matrix,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "全零参数必须逐位单位阵"
        );
        let matrix = calibrate_primaries_matrix(&json!({
            "red_hue": 0.0,
            "red_sat": 0.0,
            "green_hue": 0.0,
            "green_sat": 0.0,
            "blue_hue": 0.0,
            "blue_sat": 0.0,
        }));
        assert_eq!(
            matrix,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "显式全零也必须逐位单位阵"
        );
    }

    /// 只动色相 ⇒ 每行行和 = 1（白精确守恒），含全部 ±100 档与组合极端；
    #[test]
    fn calibrate_primaries_hue_only_preserves_white() {
        for params in [
            json!({"red_hue": 100.0}),
            json!({"blue_hue": -100.0}),
            json!({"red_hue": 25.0, "blue_hue": -100.0}),
            json!({"red_hue": 100.0, "green_hue": 100.0, "blue_hue": 100.0}),
            json!({"red_hue": -100.0, "green_hue": -100.0, "blue_hue": -100.0}),
        ] {
            let matrix = calibrate_primaries_matrix(&params);
            for (row, values) in matrix.iter().enumerate() {
                let sum: f32 = values.iter().sum();
                assert!(
                    (sum - 1.0).abs() < 1e-3,
                    "只动色相时第 {row} 行行和应为 1，实得 {sum}（{params:?}）"
                );
                for value in values {
                    assert!(value.is_finite(), "矩阵元必须有限：{value}（{params:?}）");
                    assert!(value.abs() <= 3.0, "矩阵元应有界 ≤3：{value}（{params:?}）");
                }
            }
        }
    }

    /// 只动饱和度 ⇒ 蓝 sat −100 时纯蓝变亮度灰、纯红/纯绿不动；白出钉死文档值。
    #[test]
    fn calibrate_primaries_blue_sat_minus_100_grays_blue() {
        let matrix = calibrate_primaries_matrix(&json!({"blue_sat": -100.0}));
        let white_out: [f32; 3] = [
            matrix[0].iter().sum(),
            matrix[1].iter().sum(),
            matrix[2].iter().sum(),
        ];
        assert_rgb_close_doc(white_out, [1.298, 1.299, 0.298], "蓝 sat −100 的白出");
        let mut blue = filled([0.0, 0.0, 1.0, 1.0]);
        channel_mixer(&mut blue, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&blue), [0.298, 0.298, 0.298], "纯蓝应变亮度灰");
        let mut red = filled([1.0, 0.0, 0.0, 1.0]);
        channel_mixer(&mut red, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&red), [1.0, 0.0, 0.0], "纯红应不动");
        let mut green = filled([0.0, 1.0, 0.0, 1.0]);
        channel_mixer(&mut green, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&green), [0.0, 1.0, 0.0], "纯绿应不动");
        let matrix = calibrate_primaries_matrix(&json!({"blue_sat": -50.0}));
        let white_out: [f32; 3] = [
            matrix[0].iter().sum(),
            matrix[1].iter().sum(),
            matrix[2].iter().sum(),
        ];
        assert_rgb_close_doc(white_out, [1.274, 1.275, 0.502], "蓝 sat −50 的白出");
    }

    /// 红/绿 sat −100 同理：纯红塌到 enc(0.2126) 灰、纯绿塌到 enc(0.7152) 灰
    #[test]
    fn calibrate_primaries_red_and_green_sat_minus_100_gray_their_primary() {
        let matrix = calibrate_primaries_matrix(&json!({"red_sat": -100.0}));
        let mut red = filled([1.0, 0.0, 0.0, 1.0]);
        channel_mixer(&mut red, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&red), [0.4984, 0.4984, 0.4984], "纯红应变亮度灰");
        let matrix = calibrate_primaries_matrix(&json!({"green_sat": -100.0}));
        let mut green = filled([0.0, 1.0, 0.0, 1.0]);
        channel_mixer(&mut green, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&green), [0.8625, 0.8625, 0.8625], "纯绿应变亮度灰");
    }

    /// 色相方向（sat = 0）：蓝 hue −100 ⇒ 蓝列 XYZ 色度角 ≈188.7°；
    #[test]
    fn calibrate_primaries_hue_direction_matches_lr_convention() {
        const RGB_TO_XYZ: [[f64; 3]; 3] = [
            [0.4124, 0.3576, 0.1805],
            [0.2126, 0.7152, 0.0722],
            [0.0193, 0.1192, 0.9505],
        ];
        let col_angle = |matrix: [[f32; 3]; 3], col: usize| -> f64 {
            let c = [
                matrix[0][col] as f64,
                matrix[1][col] as f64,
                matrix[2][col] as f64,
            ];
            let xyz = [
                RGB_TO_XYZ[0][0] * c[0] + RGB_TO_XYZ[0][1] * c[1] + RGB_TO_XYZ[0][2] * c[2],
                RGB_TO_XYZ[1][0] * c[0] + RGB_TO_XYZ[1][1] * c[1] + RGB_TO_XYZ[1][2] * c[2],
                RGB_TO_XYZ[2][0] * c[0] + RGB_TO_XYZ[2][1] * c[1] + RGB_TO_XYZ[2][2] * c[2],
            ];
            let sum = xyz[0] + xyz[1] + xyz[2];
            let (x, y) = (xyz[0] / sum, xyz[1] / sum);
            let degrees = libm::atan2(y - 0.3290, x - 0.3127) * 180.0 / std::f64::consts::PI;
            (degrees + 360.0) % 360.0
        };
        let blue = calibrate_primaries_matrix(&json!({"blue_hue": -100.0}));
        let angle = col_angle(blue, 2);
        assert!(
            (angle - 188.7).abs() < 2.0,
            "蓝 hue −100 的色度角应为 188.7°±2°，实测 {angle}°"
        );
        let red = calibrate_primaries_matrix(&json!({"red_hue": 25.0}));
        let angle = col_angle(red, 0);
        assert!(
            (angle - 12.8).abs() < 2.0,
            "红 hue +25 的色度角应为 12.8°±2°，实测 {angle}°"
        );
    }

    /// 黑白两 stop：输出 = Rec709 明度的灰（纯红 ⇒ 0.2126 的灰，三通道同值）。
    #[test]
    fn gradient_map_black_white_stops_reduce_to_luma() {
        let stops = [(0.0, [0.0, 0.0, 0.0]), (1.0, [1.0, 1.0, 1.0])];
        let mut buffer = filled([1.0, 0.0, 0.0, 1.0]);
        gradient_map(&mut buffer, &stops);
        let out = px(&buffer);
        assert!(
            (out[0] - 0.2126).abs() < 1e-5,
            "纯红的明度应为 0.2126，实得 {out:?}"
        );
        assert_eq!(out[0], out[1]);
        assert_eq!(out[1], out[2]);
    }

    /// 端点精确：明度 0 的像素精确命中第一个 stop 色、明度 1 的精确命中最后一个。
    #[test]
    fn gradient_map_endpoints_hit_the_stop_colours_exactly() {
        let stops = [(0.0, [0.1, 0.2, 0.3]), (1.0, [0.9, 0.8, 0.7])];
        let mut dark = filled([0.0, 0.0, 0.0, 1.0]);
        gradient_map(&mut dark, &stops);
        assert_eq!(px(&dark), [0.1, 0.2, 0.3], "黑应精确等于首色标");
        let mut bright = filled([1.0, 1.0, 1.0, 1.0]);
        gradient_map(&mut bright, &stops);
        assert_eq!(px(&bright), [0.9, 0.8, 0.7], "白应精确等于末色标");
    }

    /// 中点 stop 也精确：灰 0.5 三段色带 ⇒ 精确命中中间 stop。
    #[test]
    fn gradient_map_middle_stop_is_hit_exactly_at_its_position() {
        let stops = [
            (0.0, [0.0, 0.0, 0.0]),
            (0.5, [0.25, 0.5, 0.75]),
            (1.0, [1.0, 1.0, 1.0]),
        ];
        let mut buffer = filled([0.5, 0.5, 0.5, 1.0]);
        gradient_map(&mut buffer, &stops);
        assert_eq!(px(&buffer), [0.25, 0.5, 0.75], "明度 0.5 应命中中间色标");
    }

    /// 显示亮度（Rec.709 权重，与 `shadows_highlights` 内同一口径）。
    fn display_luma(px: [f32; 3]) -> f32 {
        0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2]
    }

    /// 相对饱和 `(max−min)/mean`（与 `shadows_highlights_preserves_chroma_ratios` 同口径）。
    fn rel_sat_of(px: [f32; 3]) -> f32 {
        let max = px[0].max(px[1]).max(px[2]);
        let min = px[0].min(px[1]).min(px[2]);
        (max - min) / ((px[0] + px[1] + px[2]) / 3.0)
    }

    /// 合成色卡像素（显示空间）：给定显示亮度与相对饱和，构造 R 高 B 低、
    fn card_pixel(luma: f32, rel_sat: f32) -> [f32; 3] {
        let p = rel_sat / 2.0;
        let m = luma / (1.0 + 0.1404 * p);
        [(1.0 + p) * m, m, (1.0 - p) * m]
    }

    /// 对单个显示空间像素跑 `shadows_highlights`，返回显示空间输出。
    fn run_sh_display(display: [f32; 3], shadows: f32, highlights: f32) -> [f32; 3] {
        let linear = [
            srgb_to_linear(display[0]),
            srgb_to_linear(display[1]),
            srgb_to_linear(display[2]),
        ];
        let mut buffer = filled([linear[0], linear[1], linear[2], 1.0]);
        shadows_highlights(&mut buffer, shadows, highlights);
        let out = px(&buffer);
        [
            linear_to_srgb(out[0]),
            linear_to_srgb(out[1]),
            linear_to_srgb(out[2]),
        ]
    }

    /// 旧亮度比回写（期 2 A2 原式，供剂量矩阵对照）：显示空间等比缩放。
    fn ratio_scaled(display: [f32; 3], shadows: f32, highlights: f32) -> [f32; 3] {
        let luma = display_luma(display);
        let shadow_weight = (1.0 - luma) * (1.0 - luma);
        let highlight_weight = luma * luma;
        let target = (luma
            + toward(shadows, shadow_weight, luma)
            + toward(highlights, highlight_weight, luma))
        .clamp(0.0, 1.0);
        if luma > 0.0 {
            let ratio = target / luma;
            [
                (display[0] * ratio).clamp(0.0, 1.0),
                (display[1] * ratio).clamp(0.0, 1.0),
                (display[2] * ratio).clamp(0.0, 1.0),
            ]
        } else {
            let mut out = display;
            for value in out.iter_mut() {
                let current = *value;
                let mut next = current + toward(shadows, shadow_weight, current);
                next += toward(highlights, highlight_weight, current);
                *value = next.clamp(0.0, 1.0);
            }
            out
        }
    }

    /// 软拐点回写（magenta-fix P6 现行式，供品红调制对照）：显示空间按
    fn soft_knee_scaled(display: [f32; 3], shadows: f32, highlights: f32) -> [f32; 3] {
        let luma = display_luma(display);
        let shadow_weight = (1.0 - luma) * (1.0 - luma);
        let highlight_weight = luma * luma;
        let target = (luma
            + toward(shadows, shadow_weight, luma)
            + toward(highlights, highlight_weight, luma))
        .clamp(0.0, 1.0);
        if luma > 0.0 {
            let ratio = target / luma;
            let gap = soft_knee_gap(ratio);
            [
                (target + (display[0] - luma) * gap).clamp(0.0, 1.0),
                (target + (display[1] - luma) * gap).clamp(0.0, 1.0),
                (target + (display[2] - luma) * gap).clamp(0.0, 1.0),
            ]
        } else {
            let mut out = display;
            for value in out.iter_mut() {
                let current = *value;
                let mut next = current + toward(shadows, shadow_weight, current);
                next += toward(highlights, highlight_weight, current);
                *value = next.clamp(0.0, 1.0);
            }
            out
        }
    }

    /// 0/0 ⇒ 恒等（任意像素）。
    #[test]
    fn shadows_highlights_zero_is_identity() {
        let mut buffer = filled([0.23, 0.61, 0.05, 1.0]);
        shadows_highlights(&mut buffer, 0.0, 0.0);
        assert_rgb_close(px(&buffer), [0.23, 0.61, 0.05], "0/0 应恒等");
    }

    /// shadows>0：白色**恰好**不动（权重为 0）、暗部被提亮；
    #[test]
    fn shadows_lift_shadows_only() {
        let mut white = filled([1.0, 1.0, 1.0, 1.0]);
        shadows_highlights(&mut white, 1.0, 0.0);
        assert_eq!(px(&white), [1.0, 1.0, 1.0], "白色在 shadows 下必须恰好不动");

        let mut dark = filled([0.1, 0.1, 0.1, 1.0]);
        shadows_highlights(&mut dark, 1.0, 0.0);
        let dark_out = px(&dark)[0];
        assert!(dark_out > 0.1, "暗部应被提亮，实得 {dark_out}");

        let mut bright = filled([0.9, 0.9, 0.9, 1.0]);
        shadows_highlights(&mut bright, 1.0, 0.0);
        let bright_lift = px(&bright)[0] - 0.9;
        assert!(
            dark_out - 0.1 > bright_lift,
            "暗部提升量（{}）应大于亮部（{bright_lift}）",
            dark_out - 0.1
        );
    }

    /// highlights<0：黑色**恰好**不动、高光被压暗。
    #[test]
    fn highlights_press_highlights_only() {
        let mut black = filled([0.0, 0.0, 0.0, 1.0]);
        shadows_highlights(&mut black, 0.0, -1.0);
        assert_eq!(
            px(&black),
            [0.0, 0.0, 0.0],
            "黑色在 highlights 下必须恰好不动"
        );

        let mut bright = filled([0.9, 0.9, 0.9, 1.0]);
        shadows_highlights(&mut bright, 0.0, -1.0);
        assert!(px(&bright)[0] < 0.9, "高光应被压暗，实得 {:?}", px(&bright));
    }

    /// **作用空间（回归）**：缓冲是线性光、本函数的数学按显示值标定 ⇒
    #[test]
    fn shadows_highlights_math_is_in_display_space() {
        let linear = srgb_to_linear(0.5);
        let mut buffer = filled([linear, linear, linear, 1.0]);
        shadows_highlights(&mut buffer, 0.6, 0.0);
        let display = linear_to_srgb(px(&buffer)[0]);
        assert!(
            (display - 0.5375).abs() <= 0.004,
            "显示值应为单次公式 0.5375，实得 {display}"
        );
    }

    /// **亮度比回写（回归，期 2 A2）**：彩色像素过 s_h 后通道比与相对饱和
    #[test]
    fn shadows_highlights_preserves_chroma_ratios() {
        let display = [0.5f32, 0.2, 0.1];
        let linear = [
            srgb_to_linear(display[0]),
            srgb_to_linear(display[1]),
            srgb_to_linear(display[2]),
        ];
        let rel_sat = |px: [f32; 3]| {
            let max = px[0].max(px[1]).max(px[2]);
            let min = px[0].min(px[1]).min(px[2]);
            (max - min) / ((px[0] + px[1] + px[2]) / 3.0)
        };
        let mut buffer = filled([linear[0], linear[1], linear[2], 1.0]);
        shadows_highlights(&mut buffer, 0.6, -0.6);
        let out = px(&buffer);
        let out_display = [
            linear_to_srgb(out[0]),
            linear_to_srgb(out[1]),
            linear_to_srgb(out[2]),
        ];
        assert!(
            (out_display[0] / out_display[2] - 5.0).abs() < 1e-3,
            "R:B 应守恒为 5，实得 {:?}",
            out_display
        );
        assert!(
            (out_display[1] / out_display[2] - 2.0).abs() < 1e-3,
            "G:B 应守恒为 2，实得 {:?}",
            out_display
        );
        assert!(
            (rel_sat(out_display) - 1.5).abs() < 1e-3,
            "相对饱和应守恒为 1.5，实得 {}（{:?}）",
            rel_sat(out_display),
            out_display
        );
        let luma = |px: [f32; 3]| 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
        assert!(
            (luma(out_display) - 0.3748).abs() < 1e-3,
            "显示亮度应提到约 0.3748，实得 {}",
            luma(out_display)
        );
    }

    /// **软拐点 gap 四档钉死（magenta-fix，设计文档 §4.3(a)）**：
    #[test]
    fn shadows_highlights_soft_knee_gap_four_grades() {
        for (ratio, expected) in [
            (1.5f32, 1.5f32),
            (2.0, 1.7917),
            (2.456, 1.9041),
            (4.429, 2.0650),
        ] {
            let got = soft_knee_gap(ratio);
            assert!(
                (got - expected).abs() < 1e-3,
                "r={ratio} 时 gap 应为 {expected}，实得 {got}"
            );
        }
    }

    /// **拐点以下逐位一致**：ratio ≤ 1.5 时 gap 恒等于 ratio（同一值返回），
    #[test]
    fn shadows_highlights_soft_knee_gap_is_identity_below_knee() {
        for ratio in [0.0f32, 0.3, 0.9, 1.0, 1.2, 1.5] {
            assert_eq!(
                soft_knee_gap(ratio),
                ratio,
                "r={ratio} ≤ 1.5 时 gap 必须恒等于 ratio"
            );
        }
    }

    /// **C¹ 连续（magenta-fix，设计文档 §2.5）**：ratio=1.5 处左导数应为 1.0
    #[test]
    fn shadows_highlights_soft_knee_is_c1_at_knee() {
        let h = 1e-3f32;
        let left = (soft_knee_gap(1.5) - soft_knee_gap(1.5 - h)) / h;
        assert!(
            (left - 1.0).abs() < 1e-4,
            "左导数应为 1.0（容差 1e-4，f32 表示误差），实得 {left}"
        );
        let right = (soft_knee_gap(1.5 + h) - soft_knee_gap(1.5)) / h;
        assert!(
            (right - 1.0).abs() < 2e-3,
            "右割线（h=1e-3）应在 1.0 附近（实得 {right}）；极限 1.0"
        );
    }

    /// **品红调制因子值（A2 后续 ③）**：t(m) 在 m ≤ 0 时恒为 1、m = M0 处恰为 0.5、
    #[test]
    fn shadows_highlights_magenta_gap_factor_values() {
        let m0 = SHADOWS_HIGHLIGHTS_MAGENTA_M0;
        for (m, expected) in [
            (-0.01f32, 1.0f32),
            (0.0, 1.0),
            (m0, 0.5),
            (2.0 * m0, 0.2),
            (10.0 * m0, 1.0 / 101.0),
        ] {
            let got = magenta_gap_factor(m);
            assert!(
                (got - expected).abs() < 1e-6,
                "t({m}) 应为 {expected}，实得 {got}"
            );
        }
    }

    /// **m ≤ 0 逐位一致（A2 后续 ③）**：红/灰像素（m ≤ 0）在 ratio > 1.5 的提亮侧，
    #[test]
    fn shadows_highlights_magenta_modulation_is_identity_for_nonpositive_m() {
        let probes = [
            [0.05f32, 0.03, 0.02],
            [0.06, 0.03, 0.02],
            [0.05, 0.05, 0.05],
            [0.10, 0.04, 0.02],
        ];
        let mut checked = 0;
        for display in probes {
            let luma = display_luma(display);
            let shadow_weight = (1.0 - luma) * (1.0 - luma);
            let target = (luma + toward(0.4, shadow_weight, luma)).clamp(0.0, 1.0);
            let ratio = target / luma;
            assert!(ratio > 1.5, "探针像素 ratio 应 > 1.5，实得 {ratio}");
            let magenta = (display[0] - display[1]).min(display[2] - display[1]);
            assert!(magenta <= 0.0, "探针像素 m 应 ≤ 0，实得 {magenta}");
            let got = run_sh_display(display, 0.4, 0.0);
            let want = soft_knee_scaled(display, 0.4, 0.0);
            for channel in 0..3 {
                assert!(
                    (got[channel] - want[channel]).abs() < 1e-5,
                    "像素 {display:?}：m≤0 时应与软拐点回写逐位一致，通道 {channel} 实得 {} 期望 {}",
                    got[channel],
                    want[channel]
                );
            }
            checked += 1;
        }
        assert!(checked > 0, "一个像素都没对照上 ⇒ 测试恒真无效");
    }

    /// **品红像素增益收回（A2 后续 ③）**：品红向像素 [0.10, 0.05, 0.09]
    #[test]
    fn shadows_highlights_magenta_pixel_lift_reduced() {
        let display = [0.10f32, 0.05, 0.09];
        let luma = display_luma(display);
        let shadow_weight = (1.0 - luma) * (1.0 - luma);
        let target = (luma + toward(0.4, shadow_weight, luma)).clamp(0.0, 1.0);
        let ratio = target / luma;
        assert!(ratio > 1.5, "探针像素 ratio 应 > 1.5，实得 {ratio}");
        let got = run_sh_display(display, 0.4, 0.0);
        let want = soft_knee_scaled(display, 0.4, 0.0);
        let spread = |px: [f32; 3]| px[0].max(px[1]).max(px[2]) - px[0].min(px[1]).min(px[2]);
        assert!(
            spread(got) < 0.6 * spread(want),
            "品红像素离差应不到对照的六成，实得 {}（对照 {}）",
            spread(got),
            spread(want)
        );
        let out_luma = display_luma(got);
        assert!(
            (out_luma - target).abs() < 1e-3,
            "输出亮度应等于 target_luma {target}，实得 {out_luma}"
        );
    }

    /// **提亮量守恒（magenta-fix §4.2 的单元层）**：ratio>R0 的暗彩像素，
    #[test]
    fn shadows_highlights_luma_conserved_above_knee() {
        let display = [0.06f32, 0.03, 0.02];
        let luma = display_luma(display);
        let shadow_weight = (1.0 - luma) * (1.0 - luma);
        let target = (luma + toward(0.4, shadow_weight, luma)).clamp(0.0, 1.0);
        let ratio = target / luma;
        assert!(ratio > 1.5, "探针像素 ratio 应 > 1.5，实得 {ratio}");
        let out = run_sh_display(display, 0.4, 0.0);
        assert!(
            out.iter().all(|v| (0.0..=1.0).contains(v)),
            "探针像素不得触顶钳制，实得 {out:?}"
        );
        let out_luma = display_luma(out);
        assert!(
            (out_luma - target).abs() < 1e-3,
            "输出亮度应等于 target_luma {target}，实得 {out_luma}"
        );
    }

    /// **shadows≤0 逐位一致（magenta-fix §4.3(a)）**：shadows≤0 时 ratio≤1，
    #[test]
    fn shadows_highlights_nonpositive_shadows_matches_main() {
        for display in [
            [0.5f32, 0.2, 0.1],
            [0.05, 0.03, 0.02],
            [0.9, 0.7, 0.5],
            [0.2, 0.2, 0.2],
        ] {
            for (shadows, highlights) in [(-0.4f32, 0.0), (-1.0, 0.0), (0.0, -0.5), (-0.2, -0.2)] {
                let got = run_sh_display(display, shadows, highlights);
                let want = ratio_scaled(display, shadows, highlights);
                for channel in 0..3 {
                    assert!(
                        (got[channel] - want[channel]).abs() < 1e-5,
                        "({shadows},{highlights}) 像素 {display:?}：shadows≤0 应与现行逐位一致，\
                         通道 {channel} 实得 {} 期望 {}",
                        got[channel],
                        want[channel]
                    );
                }
            }
        }
    }

    /// **剂量矩阵（magenta-fix §4.3(a) Q6）**：六组 (shadows, highlights)，
    #[test]
    fn shadows_highlights_dose_matrix_below_knee_matches_main() {
        let probes = [
            [0.2f32, 0.2, 0.2],
            [0.5, 0.5, 0.5],
            [0.8, 0.8, 0.8],
            [0.5, 0.2, 0.1],
            [0.05, 0.03, 0.02],
            [0.9, 0.7, 0.5],
        ];
        for (shadows, highlights) in [
            (0.2f32, 0.0),
            (0.4, -0.35),
            (0.8, 0.0),
            (-0.4, 0.0),
            (0.0, 0.5),
            (0.0, -0.5),
        ] {
            let mut checked = 0;
            for display in probes {
                let luma = display_luma(display);
                if luma == 0.0 {
                    continue;
                }
                let shadow_weight = (1.0 - luma) * (1.0 - luma);
                let highlight_weight = luma * luma;
                let target = (luma
                    + toward(shadows, shadow_weight, luma)
                    + toward(highlights, highlight_weight, luma))
                .clamp(0.0, 1.0);
                let ratio = target / luma;
                if ratio > 1.5 {
                    continue;
                }
                let got = run_sh_display(display, shadows, highlights);
                let want = ratio_scaled(display, shadows, highlights);
                for channel in 0..3 {
                    assert!(
                        (got[channel] - want[channel]).abs() < 1e-5,
                        "({shadows},{highlights}) 像素 {display:?} ratio={ratio:.4}：\
                         r≤1.5 时应与现行一致，通道 {channel} 实得 {} 期望 {}",
                        got[channel],
                        want[channel]
                    );
                }
                checked += 1;
            }
            assert!(
                checked > 0,
                "({shadows},{highlights}) 组一个像素都没对照上 ⇒ 测试恒真无效"
            );
        }
    }

    /// **判据 A（magenta-fix §4.3(b)）**：无噪合成色卡，shadows=+0.4，
    #[test]
    fn shadows_highlights_color_card_retention() {
        for (luma_in, floor) in [(0.25f32, 0.98f32), (0.10, 0.75), (0.05, 0.40)] {
            let display = card_pixel(luma_in, 0.40);
            let rel_in = rel_sat_of(display);
            assert!(
                (rel_in - 0.40).abs() < 1e-3,
                "色卡 L={luma_in} 的 rel_sat 应为 0.40，实得 {rel_in}"
            );
            let out = run_sh_display(display, 0.4, 0.0);
            let retention = rel_sat_of(out) / rel_in;
            assert!(
                retention >= floor,
                "色卡 L={luma_in} 保持率应 ≥ {floor}，实得 {retention:.4}"
            );
        }
    }

    /// **渐变带一阶差分（magenta-fix §4.3(a) Q6-1）**：L∈[0,0.35]、
    #[test]
    fn shadows_highlights_gradient_slope_has_no_hard_kink() {
        let n = 71usize;
        let mut buffer = Buffer::new(0, 0, n as u32, 1);
        let mut lumas = Vec::with_capacity(n);
        for x in 0..n {
            let luma = 0.35 * (x as f32) / ((n - 1) as f32);
            lumas.push(luma);
            let display = card_pixel(luma, 0.30);
            let linear = [
                srgb_to_linear(display[0]),
                srgb_to_linear(display[1]),
                srgb_to_linear(display[2]),
            ];
            buffer.set_pixel(x as u32, 0, [linear[0], linear[1], linear[2], 1.0]);
        }
        shadows_highlights(&mut buffer, 0.4, 0.0);
        let mut rel_sats = Vec::with_capacity(n);
        for x in 0..n {
            let p = buffer.pixel(x as u32, 0);
            let display = [
                linear_to_srgb(p[0]),
                linear_to_srgb(p[1]),
                linear_to_srgb(p[2]),
            ];
            rel_sats.push(rel_sat_of(display));
        }
        let slope = |lo: f32, hi: f32| -> f32 {
            let pts: Vec<(f32, f32)> = lumas
                .iter()
                .zip(rel_sats.iter())
                .filter(|(l, _)| **l >= lo && **l < hi)
                .map(|(l, r)| (*l, *r))
                .collect();
            assert!(pts.len() >= 3, "窗口 [{lo},{hi}) 内点太少");
            let (count, sx, sy, sxx, sxy) = pts.iter().fold(
                (0f32, 0f32, 0f32, 0f32, 0f32),
                |(count, sx, sy, sxx, sxy), (x, y)| {
                    (count + 1.0, sx + x, sy + y, sxx + x * x, sxy + x * y)
                },
            );
            (count * sxy - sx * sy) / (count * sxx - sx * sx)
        };
        let s_low = slope(0.08, 0.12);
        let s_mid = slope(0.14, 0.18);
        let s_high = slope(0.18, 0.22);
        assert!(
            s_mid > 0.1,
            "中间窗斜率应 > 0.1（硬钳制塌到 ≈0.01），实得 {s_mid:.3}（低窗 {s_low:.3}，高窗 {s_high:.3}）"
        );
        assert!(
            s_low > s_mid && s_mid > s_high,
            "斜率应连续递减（低 {s_low:.3} > 中 {s_mid:.3} > 高 {s_high:.3}），无单步塌陷"
        );
    }

    /// **luma→0 连续性（magenta-fix §4.3(a) Q6）**：luma=1e-6 的近黑彩像素
    #[test]
    fn shadows_highlights_luma_zero_continuity() {
        let near_black = run_sh_display([2e-6, 1e-6, 0.5e-6], 0.4, 0.0);
        let black = run_sh_display([0.0, 0.0, 0.0], 0.4, 0.0);
        for channel in 0..3 {
            assert!(
                (near_black[channel] - black[channel]).abs() < 1e-3,
                "近黑与纯黑输出应在 1e-3 内连续，通道 {channel}：近黑 {}，纯黑 {}",
                near_black[channel],
                black[channel]
            );
        }
        assert!(
            (black[0] - 0.2).abs() < 1e-3,
            "纯黑输出应为 0.2，实得 {}",
            black[0]
        );
    }

    fn ranges_with(index: usize, offset: [f32; 4]) -> [[f32; 4]; 9] {
        let mut ranges = [[0.0f32; 4]; 9];
        ranges[index] = offset;
        ranges
    }

    /// 全零偏移 ⇒ CMYK 往返恒等（含黑/白/灰/纯色）。
    #[test]
    fn selective_color_zero_offsets_are_identity() {
        for color in [
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            [0.5, 0.5, 0.5, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [0.13, 0.47, 0.91, 1.0],
        ] {
            let mut buffer = filled(color);
            selective_color(&mut buffer, &[[0.0; 4]; 9]);
            assert_rgb_close(
                px(&buffer),
                [color[0], color[1], color[2]],
                "全零偏移应恒等",
            );
        }
    }

    /// reds 加 cyan ⇒ 纯红的 R 被大幅吃掉；纯绿在 reds 档权重为 0 ⇒ 不动。
    #[test]
    fn selective_color_reds_cyan_affects_red_not_green() {
        let ranges = ranges_with(0, [1.0, 0.0, 0.0, 0.0]);
        let mut red = filled([1.0, 0.0, 0.0, 1.0]);
        selective_color(&mut red, &ranges);
        let out = px(&red);
        assert!(
            out[0] < 0.05,
            "纯红加满 cyan 后红通道应被吃到 ≈0.03（差值权重 0.66），实得 {out:?}"
        );
        let mut green = filled([0.0, 1.0, 0.0, 1.0]);
        selective_color(&mut green, &ranges);
        assert_eq!(px(&green), [0.0, 1.0, 0.0], "纯绿不属于 reds，必须恰好不动");
    }

    /// 色类路由（设计探针）：**显示**明度 0.4 的近灰入 neutrals——动
    #[test]
    fn selective_color_gray_routes_to_neutrals_not_whites() {
        let gray = srgb_to_linear(0.4);
        let mut via_neutrals = filled([gray, gray, gray, 1.0]);
        selective_color(&mut via_neutrals, &ranges_with(7, [0.0, 0.0, 0.0, 1.0]));
        let out = px(&via_neutrals);
        assert!(
            out.iter().all(|v| *v < 0.01),
            "显示 0.4 灰加满 neutrals 的 k 应近黑，实得 {out:?}"
        );
        for index in [6usize, 8] {
            let mut untouched = filled([gray, gray, gray, 1.0]);
            selective_color(&mut untouched, &ranges_with(index, [0.0, 0.0, 0.0, 1.0]));
            assert_eq!(
                px(&untouched),
                [gray, gray, gray],
                "显示 0.4 灰不入档 {index}（6=whites/8=blacks），必须恰好不动"
            );
        }
    }

    /// A3 Melissa 往返：矩阵对（含 HDR 与负值）往返 ≈ 恒等；白点 (1,1,1)
    #[test]
    fn selective_color_melissa_round_trip_is_identity() {
        let inverse = mat3_inverse(&SRGB_TO_PROPHOTO).expect("常量矩阵可逆");
        let white = mat3_apply(&SRGB_TO_PROPHOTO, [1.0, 1.0, 1.0]);
        for (i, v) in white.iter().enumerate() {
            assert!((v - 1.0).abs() < 0.002, "白点第 {i} 分量应 ≈1：{white:?}");
        }
        for color in [
            [0.13, 0.47, 0.91],
            [1.0, 0.0, 0.0],
            [2.0, 0.5, 0.1],
            [0.4, -0.1, 0.2],
            [0.0, 0.0, 0.0],
        ] {
            let back = melissa_decode(melissa_encode(color), &inverse);
            for (a, b) in back.iter().zip(color.iter()) {
                assert!(
                    (a - b).abs() < 2e-3,
                    "Melissa 往返应恒等：{color:?} → {back:?}"
                );
            }
        }
    }

    /// A3 路由探针：33–36° 暖黄（显示 (0.85, 0.55, 0.15)）在新口径下
    #[test]
    fn selective_color_warm_yellow_routes_mainly_to_yellows() {
        let pixel = [
            srgb_to_linear(0.85),
            srgb_to_linear(0.55),
            srgb_to_linear(0.15),
            1.0,
        ];
        let effect = |index: usize| {
            let mut buffer = filled(pixel);
            selective_color(&mut buffer, &ranges_with(index, [0.0, 0.0, -0.3, 0.0]));
            let out = melissa_encode(px(&buffer));
            let base = melissa_encode([pixel[0], pixel[1], pixel[2]]);
            (out[0] - base[0]).abs() + (out[1] - base[1]).abs() + (out[2] - base[2]).abs()
        };
        let via_yellows = effect(1);
        let via_reds = effect(0);
        assert!(
            via_yellows > 0.02 && via_yellows >= via_reds * 1.2,
            "暖黄应以 yellows 为主：yellows {via_yellows} vs reds {via_reds}"
        );
    }

    /// A3 均匀探针：显示 0.35 与 0.65 两灰（关于 0.5 对称 ⇒ neutrals
    #[test]
    fn selective_color_neutrals_offset_is_uniform_across_lightness() {
        let delta_c = |display_gray: f32| {
            let lin = srgb_to_linear(display_gray);
            let mut buffer = filled([lin, lin, lin, 1.0]);
            selective_color(&mut buffer, &ranges_with(7, [0.4, 0.0, 0.0, 0.0]));
            let before = rgb_to_cmyk(melissa_encode([lin, lin, lin]))[0];
            let after = rgb_to_cmyk(melissa_encode(px(&buffer)))[0];
            after - before
        };
        let dark = delta_c(0.35);
        let bright = delta_c(0.65);
        assert!(dark > 0.2, "位移必须非空（防安慰剂）：{dark}");
        assert!(
            (dark - bright).abs() < 0.02,
            "同 neutrals 偏移在两亮度下 Δc 应相等：{dark} vs {bright}"
        );
    }

    /// A3 参照带：同参数（reds c +0.3）在 Melissa 口径下的 Δ 应小于
    #[test]
    fn selective_color_prophoto_round_trip_damps_delta_into_reference_band() {
        let ranges = ranges_with(0, [0.3, 0.0, 0.0, 0.0]);
        let lin = [
            srgb_to_linear(0.72),
            srgb_to_linear(0.45),
            srgb_to_linear(0.32),
        ];
        let via_melissa = selective_apply_display(melissa_encode(lin), &ranges);
        let base_melissa = melissa_encode(lin);
        let delta_melissa = (via_melissa[0] - base_melissa[0]).abs()
            + (via_melissa[1] - base_melissa[1]).abs()
            + (via_melissa[2] - base_melissa[2]).abs();
        let display = [0.72, 0.45, 0.32];
        let via_srgb = selective_apply_display(display, &ranges);
        let delta_srgb = (via_srgb[0] - display[0]).abs()
            + (via_srgb[1] - display[1]).abs()
            + (via_srgb[2] - display[2]).abs();
        let ratio = delta_melissa / delta_srgb;
        assert!(
            (0.55..=0.85).contains(&ratio),
            "Melissa/sRGB 的 Δ 比值应落在参照带 [0.55, 0.85]：{ratio}（{delta_melissa} vs {delta_srgb}）"
        );
    }

    /// 白档保底（O4）：亮饱和像素的 whites 权重不再被门控精确截到零。
    #[test]
    fn selective_color_whites_floor_reaches_bright_saturated_pixels() {
        let w = selective_weights([0.95, 0.75, 0.60]);
        assert!(
            (w[6] - 0.20).abs() < 1e-6,
            "亮饱和像素的 whites 权重应被保底到 ε=0.20，实得 w[6]={}",
            w[6]
        );
        let w = selective_weights([0.85, 0.70, 0.60]);
        assert!(
            (w[6] - 0.16).abs() < 1e-6,
            "whites 0.8 的亮饱和像素 w[6] 应为 0.16，实得 {}",
            w[6]
        );
        let w = selective_weights([0.82, 0.80, 0.78]);
        assert!(
            (w[6] - 0.50).abs() < 1e-6,
            "门下像素的 whites 权重应仍为 (1−q)=0.5，实得 {}",
            w[6]
        );
    }

    /// 九档权重和恒为 1（O4 仍须保的不变量；保底多出来的权重从色相
    #[test]
    fn selective_color_weights_sum_to_one() {
        for d in [
            [0.4, 0.4, 0.4],
            [0.1, 0.08, 0.05],
            [0.95, 0.75, 0.60],
            [0.85, 0.70, 0.60],
            [0.30, 0.55, 0.90],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        ] {
            let w = selective_weights(d);
            let sum: f32 = w.iter().sum();
            assert!(
                (sum - 1.0).abs() < 1e-6,
                "九档权重和应为 1，像素 {d:?} 实得 {sum}（{w:?}）"
            );
            assert!(
                w.iter().all(|v| *v >= 0.0),
                "权重不许为负，像素 {d:?} 实得 {w:?}"
            );
        }
    }

    /// 白档保底的功能证明：whites M+ 现在能动亮饱和像素。现行门控
    #[test]
    fn selective_color_whites_magnet_moves_bright_saturated_pixel() {
        let d = [0.95, 0.75, 0.60];
        let ranges = ranges_with(6, [0.0, 1.0, 0.0, 0.0]);
        let out = selective_apply_display(d, &ranges);
        assert_ne!(out, d, "whites M+ 应动亮饱和像素，输出却逐位等于输入");
        assert!(
            out[1] < d[1],
            "whites M+（品红 +1）应压下绿通道，实得 {out:?} vs {d:?}"
        );
    }

    /// 恒等 LUT（size=2）：格点值 = 格点坐标 ⇒ 任意颜色原样返回（含中点三线性）。
    fn identity_table(size: usize) -> Vec<f32> {
        let mut table = Vec::new();
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let denom = (size - 1) as f32;
                    table.extend_from_slice(&[
                        r as f32 / denom,
                        g as f32 / denom,
                        b as f32 / denom,
                    ]);
                }
            }
        }
        table
    }

    #[test]
    fn color_lut_identity_table_is_a_fixed_point() {
        let table = identity_table(2);
        for color in [
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            [0.5, 0.5, 0.5, 1.0],
            [0.25, 0.6, 0.9, 1.0],
        ] {
            let mut buffer = filled(color);
            color_lut(&mut buffer, 2, &table);
            assert_rgb_close(
                px(&buffer),
                [color[0], color[1], color[2]],
                "恒等 LUT 应不动颜色",
            );
        }
    }

    /// 角点精确：反相 LUT 下输入纯红（格点）⇒ 精确输出该格点值 (0,1,1)。
    #[test]
    fn color_lut_corner_values_are_hit_exactly() {
        let mut table = identity_table(2);
        for value in table.iter_mut() {
            *value = 1.0 - *value;
        }
        let mut buffer = filled([1.0, 0.0, 0.0, 1.0]);
        color_lut(&mut buffer, 2, &table);
        assert_eq!(px(&buffer), [0.0, 1.0, 1.0], "角点输入应精确命中角点输出");
    }

    /// 表形状不符 ⇒ 原样返回（渲染层对坏参数不许动像素）。
    #[test]
    fn color_lut_malformed_table_leaves_pixels_untouched() {
        let mut buffer = filled([0.3, 0.4, 0.5, 1.0]);
        color_lut(&mut buffer, 2, &[0.0, 0.0, 0.0]);
        assert_rgb_close(px(&buffer), [0.3, 0.4, 0.5], "坏表不应改像素");
    }

    /// 6 个新名字都能被 apply_adjustment 认出来（返回 true），且空参数不改像素的期望：
    #[test]
    fn apply_adjustment_recognises_the_seven_new_names() {
        for name in [
            "black_and_white",
            "channel_mixer",
            "gradient_map",
            "shadows_highlights",
            "selective_color",
            "color_lut",
            "calibrate_primaries",
        ] {
            let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
            assert!(
                apply_adjustment(&mut buffer, name, &json!({}), 1.0, (4.0, 4.0)),
                "{name} 未被 apply_adjustment 识别"
            );
        }
        let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "channel_mixer",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        assert_rgb_close(px(&buffer), [0.5, 0.3, 0.1], "channel_mixer 缺省应恒等");
        let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "calibrate_primaries",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        assert_rgb_close(
            px(&buffer),
            [0.5, 0.3, 0.1],
            "calibrate_primaries 缺省应恒等",
        );
        let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "shadows_highlights",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        assert_rgb_close(
            px(&buffer),
            [0.5, 0.3, 0.1],
            "shadows_highlights 缺省应恒等",
        );
        let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "black_and_white",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        let out = px(&buffer);
        assert_eq!(out[0], out[1], "black_and_white 缺省输出应为灰阶");
        assert_eq!(out[1], out[2], "black_and_white 缺省输出应为灰阶");
    }

    /// 名字往返：ALL 与 ADJUSTMENT_NAMES 恰好同长且一一对应（两张清单不许漂移）。
    #[test]
    fn adjustment_kind_names_roundtrip() {
        assert_eq!(
            AdjustmentKind::ALL.len(),
            ADJUSTMENT_NAMES.len(),
            "AdjustmentKind::ALL 与 ADJUSTMENT_NAMES 长度必须一致"
        );
        for kind in AdjustmentKind::ALL {
            assert_eq!(
                AdjustmentKind::from_name(kind.as_str()),
                Some(kind),
                "{} 的 from_name/as_str 不往返",
                kind.as_str()
            );
            assert!(
                ADJUSTMENT_NAMES.contains(&kind.as_str()),
                "{} 不在 ADJUSTMENT_NAMES 里",
                kind.as_str()
            );
        }
        assert_eq!(
            AdjustmentKind::from_name("vibrance"),
            Some(AdjustmentKind::Vibrance),
            "vibrance 必须解析为 Vibrance（此前被偷换成 Saturation）"
        );
        assert_eq!(
            AdjustmentKind::from_name("vibrance_natural"),
            Some(AdjustmentKind::Vibrance),
            "vibrance_natural 别名必须保留为 Vibrance"
        );
        assert_eq!(
            AdjustmentKind::from_name("saturation"),
            Some(AdjustmentKind::Saturation),
            "saturation 必须解析为 Saturation"
        );
        assert_eq!(AdjustmentKind::Vibrance.as_str(), "vibrance");
    }
}

#[cfg(test)]
mod photoretouch_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};

    fn gradient() -> Buffer {
        let mut buffer = Buffer::new(0, 0, 8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let v = (x * 8 + y) as f32 / 63.0;
                buffer.set_pixel(x, y, [v, 1.0 - v, v * 0.5, 1.0]);
            }
        }
        buffer
    }

    #[test]
    fn warp_identity_map_is_exact() {
        let before = gradient();
        let mut after = before.clone();
        warp_buffer(&mut after, |x, y| (x, y));
        assert_eq!(before.pixels(), after.pixels());
    }

    #[test]
    fn catmull_clamp_kills_ringing() {
        let mut buffer = Buffer::new(0, 0, 5, 5);
        buffer.set_pixel(1, 2, [2.0, 2.0, 2.0, 1.0]);
        buffer.set_pixel(2, 2, [2.0, 2.0, 2.0, 1.0]);
        let p = sample_catmull_rom(&buffer, 1.5, 2.0);
        assert!(
            p[0] <= 2.0 + 1e-6,
            "超调未被 2×2 钳制剪掉（原值 2.25）：{p:?}"
        );
        assert!(p[0] > 1.9, "应在内圈 max 附近：{p:?}");
    }

    #[test]
    fn heckbert_rectangle_is_identity() {
        let w = 8.0f32;
        let q = [[0.0, 0.0], [w, 0.0], [w, w], [0.0, w]];
        let hom = unit_square_to_quad(q).expect("矩形不应退化");
        for iy in 0..=4 {
            for ix in 0..=4 {
                let (u, v) = (ix as f32 / 4.0, iy as f32 / 4.0);
                let (sx, sy) = hom.map(u, v);
                assert!(
                    (sx - u * w).abs() < 1e-4 && (sy - v * w).abs() < 1e-4,
                    "({u},{v}) → ({sx},{sy})，期望 ({},{})",
                    u * w,
                    v * w
                );
            }
        }
    }

    #[test]
    fn heckbert_matches_independent_dlt() {
        let q = [[1.0, 0.0], [9.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let heck = unit_square_to_quad(q).expect("梯形不应退化");
        let dlt = dlt_solve(q);
        let h = [
            heck.a, heck.b, heck.c, heck.d, heck.e, heck.f, heck.g, heck.h,
        ];
        for (i, (a, b)) in h.iter().zip(dlt.iter()).enumerate() {
            assert!((a - b).abs() < 1e-3, "系数 {i} 漂移：Heckbert={a} DLT={b}");
        }
    }

    /// 测试内独立 DLT（8 参数，高斯消元；与 Heckbert 闭式是不同的算法 ✓）。
    fn dlt_solve(q: [[f32; 2]; 4]) -> [f32; 8] {
        let src = [(0.0f64, 0.0f64), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let mut m = [[0.0f64; 9]; 8];
        for (i, ((u, v), p)) in src.iter().zip(q.iter()).enumerate() {
            let (x, y) = (p[0] as f64, p[1] as f64);
            m[2 * i] = [*u, *v, 1.0, 0.0, 0.0, 0.0, -x * u, -x * v, x];
            m[2 * i + 1] = [0.0, 0.0, 0.0, *u, *v, 1.0, -y * u, -y * v, y];
        }
        for col in 0..8 {
            let mut pivot = col;
            for row in col..8 {
                if m[row][col].abs() > m[pivot][col].abs() {
                    pivot = row;
                }
            }
            m.swap(col, pivot);
            assert!(m[col][col].abs() > 1e-12, "DLT 退化");
            let pivot = m[col];
            for (row, mrow) in m.iter_mut().enumerate() {
                if row != col {
                    let f = mrow[col] / pivot[col];
                    for (cell, &p) in mrow.iter_mut().zip(pivot.iter()).skip(col) {
                        *cell -= f * p;
                    }
                }
            }
        }
        let mut out = [0.0f32; 8];
        for i in 0..8 {
            out[i] = (m[i][8] / m[i][i]) as f32;
        }
        out
    }

    #[test]
    fn convex_rejects_concave_quad() {
        let dart = [[0.0, 0.0], [4.0, 4.0], [8.0, 0.0], [4.0, 1.0]];
        assert!(!quad_is_convex(dart), "箭镞四边形应判为凹");
        let before = gradient();
        let mut after = before.clone();
        assert!(!perspective_warp(
            &mut after,
            dart,
            0.0,
            0.0,
            true,
            (8.0, 8.0)
        ));
        assert_eq!(before.pixels(), after.pixels());
        let rect = [[0.0, 0.0], [8.0, 0.0], [8.0, 8.0], [0.0, 8.0]];
        assert!(quad_is_convex(rect));
    }

    #[test]
    fn radial_distort_grid_matches_f64_reference() {
        let (k1, k2) = (0.15f64, -0.05f64);
        for iy in 0..10 {
            for ix in 0..10 {
                let (nx, ny) = (ix as f32 * 0.2 - 0.9, iy as f32 * 0.2 - 0.9);
                let (dx, dy) = radial_distort(nx, ny, k1 as f32, k2 as f32);
                let (nx64, ny64) = (nx as f64, ny as f64);
                let r2 = nx64 * nx64 + ny64 * ny64;
                let f = 1.0 + k1 * r2 + k2 * r2 * r2;
                let (ex, ey) = (nx64 * f, ny64 * f);
                assert!(
                    (dx as f64 - ex).abs() < 1e-5 && (dy as f64 - ey).abs() < 1e-5,
                    "({nx},{ny}) → ({dx},{dy})，期望 ({ex},{ey})"
                );
            }
        }
    }

    #[test]
    fn perspective_identity_quad_is_exact() {
        let before = gradient();
        let mut after = before.clone();
        let rect = [[0.0, 0.0], [8.0, 0.0], [8.0, 8.0], [0.0, 8.0]];
        assert!(perspective_warp(
            &mut after,
            rect,
            0.0,
            0.0,
            true,
            (8.0, 8.0)
        ));
        assert_eq!(before.pixels(), after.pixels());
    }

    /// 窗口图案：按**文档坐标**生成的可区分纹理（整幅与子缓冲同源 ⇒ 可逐位比 ✓）。
    fn pattern_window(ox: i64, oy: i64, w: u32, h: u32) -> Buffer {
        let mut buffer = Buffer::new(ox, oy, w, h);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = ((ox + i64::from(x)) as u32, (oy + i64::from(y)) as u32);
                buffer.set_pixel(
                    x,
                    y,
                    [
                        ((dx * 31 + dy * 17) % 251) as f32 / 251.0,
                        ((dx * 13 + dy * 29) % 241) as f32 / 241.0,
                        ((dx * 7 + dy * 11) % 233) as f32 / 233.0,
                        1.0,
                    ],
                );
            }
        }
        buffer
    }

    #[test]
    fn perspective_on_window_matches_full_frame() {
        let quad = [[0.0, 8.0], [64.0, 4.0], [64.0, 48.0], [0.0, 48.0]];
        let canvas = (64.0, 48.0);
        let mut full = pattern_window(0, 0, 64, 48);
        assert!(perspective_warp(&mut full, quad, 0.0, 0.0, true, canvas));
        let mut win = pattern_window(0, 8, 64, 40);
        assert!(perspective_warp(&mut win, quad, 0.0, 0.0, true, canvas));
        for y in 16..44u32 {
            for x in 0..64u32 {
                assert_eq!(
                    win.pixel(x, y - 8),
                    full.pixel(x, y),
                    "({x},{y}) 窗口与整幅不一致"
                );
            }
        }
    }

    #[test]
    fn perspective_identity_on_window_is_exact() {
        let canvas = (64.0, 48.0);
        let quad = [[0.0, 0.0], [64.0, 0.0], [64.0, 48.0], [0.0, 48.0]];
        let before = pattern_window(0, 16, 64, 32);
        let mut after = before.clone();
        assert!(perspective_warp(&mut after, quad, 0.0, 0.0, true, canvas));
        for y in 4..28u32 {
            for x in 0..64u32 {
                assert_eq!(
                    after.pixel(x, y),
                    before.pixel(x, y),
                    "恒等透视在窗口 ({x},{}) 不应改动",
                    y + 16
                );
            }
        }
    }

    #[test]
    fn lens_on_window_matches_full_frame() {
        let canvas = (64.0, 64.0);
        let mut full = pattern_window(0, 0, 64, 64);
        lens_correction(&mut full, 0.25, 0.0, 1.0, 1.0, 0.0, false, canvas);
        let mut win = pattern_window(0, 12, 64, 52);
        lens_correction(&mut win, 0.25, 0.0, 1.0, 1.0, 0.0, false, canvas);
        for y in 26..50u32 {
            for x in 0..64u32 {
                assert_eq!(
                    win.pixel(x, y - 12),
                    full.pixel(x, y),
                    "({x},{y}) 窗口与整幅不一致"
                );
            }
        }
    }

    #[test]
    fn adjustment_padding_covers_geometry_and_denoise() {
        let frame = (200.0, 150.0);
        let identity = AdjustmentKind::Perspective.padding(
            &serde_json::json!({"quad": [[0, 0], [200, 0], [200, 150], [0, 150]]}),
            frame,
        );
        let shifted = AdjustmentKind::Perspective.padding(
            &serde_json::json!({"quad": [[0, 20], [200, 16], [200, 150], [0, 150]]}),
            frame,
        );
        assert!(
            shifted >= 20,
            "顶边下拉 20px 的透视 padding 应 ≥ 20，实测 {shifted}"
        );
        assert!(
            shifted > identity,
            "非恒等透视的 padding 应大于恒等：{shifted} vs {identity}"
        );
        let lens_off = AdjustmentKind::Lens.padding(&serde_json::json!({"k1": 0.0}), frame);
        let lens_barrel = AdjustmentKind::Lens
            .padding(&serde_json::json!({"k1": 0.35, "auto_crop": false}), frame);
        assert!(
            lens_barrel >= 40,
            "k1=0.35 在 200×150 上角点位移 ~35+余量，padding 应 ≥ 40，实测 {lens_barrel}"
        );
        assert!(
            lens_barrel > lens_off,
            "畸变越大 padding 越大：{lens_barrel} vs {lens_off}"
        );
        let denoise_full = AdjustmentKind::Denoise.padding(
            &serde_json::json!({"luminance": 1.0, "detail": 1.0, "color": 1.0}),
            frame,
        );
        let denoise_off = AdjustmentKind::Denoise.padding(
            &serde_json::json!({"luminance": 0.0, "detail": 1.0, "color": 0.0}),
            frame,
        );
        assert_eq!(denoise_off, 0, "降噪两路都关 ⇒ 无邻域需求");
        assert!(
            denoise_full >= 18,
            "降噪满档 padding 应 ≥ 18，实测 {denoise_full}"
        );
        assert_eq!(
            AdjustmentKind::Invert.padding(&serde_json::json!({}), frame),
            0,
            "逐像素调整不需要外扩"
        );
    }

    #[test]
    fn lens_identity_params_do_nothing() {
        let before = gradient();
        let mut after = before.clone();
        lens_correction(&mut after, 0.0, 0.0, 1.0, 1.0, 0.0, true, (8.0, 8.0));
        assert_eq!(before.pixels(), after.pixels());
    }

    #[test]
    fn lens_distortion_moves_edge_pixel_outward() {
        let mut buffer = Buffer::new(0, 0, 16, 16);
        buffer.set_pixel(8, 2, [1.0, 1.0, 1.0, 1.0]);
        lens_correction(&mut buffer, 0.5, 0.0, 1.0, 1.0, 0.0, false, (16.0, 16.0));
        let p = buffer.pixel(8, 2);
        assert!(
            p[0] < 0.5,
            "桶形畸变后 (8,2) 应变暗（亮点被推向上方）：{p:?}"
        );
    }

    #[test]
    fn denoise_zero_params_is_exact_identity() {
        let before = gradient();
        let mut after = before.clone();
        denoise(&mut after, 0.0, 0.5, 0.0);
        assert_eq!(before.pixels(), after.pixels());
    }

    #[test]
    fn denoise_flat_noise_is_smoothed() {
        let mut buffer = Buffer::filled(0, 0, 32, 32, [0.5, 0.5, 0.5, 1.0]);
        buffer.set_pixel(16, 16, [0.9, 0.9, 0.9, 1.0]);
        denoise(&mut buffer, 1.0, 0.5, 0.0);
        let spike = buffer.pixel(16, 16);
        assert!(spike[0] < 0.7, "脉冲噪点应被拉向平坦值：{spike:?}");
        let flat = buffer.pixel(0, 0);
        assert!((flat[0] - 0.5).abs() < 1e-4, "平坦区不应动：{flat:?}");
    }

    #[test]
    fn denoise_preserves_step_edge() {
        let mut buffer = Buffer::new(0, 0, 8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let v = if x < 4 { 0.2 } else { 0.8 };
                buffer.set_pixel(x, y, [v, v, v, 1.0]);
            }
        }
        denoise(&mut buffer, 1.0, 0.5, 0.0);
        let (l, r) = (buffer.pixel(3, 4)[0], buffer.pixel(4, 4)[0]);
        assert!(r - l > 0.4, "台阶边应保持：左 {l} 右 {r}");
    }
}

#[cfg(test)]
mod presence_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};

    fn pattern_buffer() -> Buffer {
        let mut buffer = Buffer::new(0, 0, 16, 16);
        for y in 0..16u32 {
            for x in 0..16u32 {
                let v = ((x * 31 + y * 17) % 251) as f32 / 251.0;
                buffer.set_pixel(x, y, [v, 1.0 - v, v * 0.5, 1.0]);
            }
        }
        buffer.set_pixel(3, 3, [0.2, 0.1, 0.05, 0.5]);
        buffer
    }

    fn std_of(buffer: &Buffer, channel: usize) -> f32 {
        let values: Vec<f32> = buffer
            .pixels()
            .chunks_exact(4)
            .map(|pixel| pixel[channel])
            .collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let var = values.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / values.len() as f32;
        var.sqrt()
    }

    /// 带通能量：`mean((blur_small(I) − blur_large(I))²)`（R 通道；用方框模糊实现，
    fn band_energy(buffer: &Buffer, small: u32, large: u32) -> f32 {
        let mut lo = buffer.clone();
        box_blur(&mut lo, small, 2);
        let mut hi = buffer.clone();
        box_blur(&mut hi, large, 2);
        let mut sum = 0.0f32;
        let mut count = 0usize;
        for (a, b) in lo.pixels().chunks_exact(4).zip(hi.pixels().chunks_exact(4)) {
            let d = a[0] - b[0];
            sum += d * d;
            count += 1;
        }
        sum / count as f32
    }

    #[test]
    fn presence_zero_amount_is_exact_identity() {
        let before = pattern_buffer();
        for apply in [
            dehaze_adjustment as fn(&mut Buffer, f32),
            clarity_adjustment,
            texture_adjustment,
        ] {
            let mut after = before.clone();
            apply(&mut after, 0.0);
            assert_eq!(before.pixels(), after.pixels(), "amount=0 必须逐位恒等");
        }
        for name in ["dehaze", "clarity", "texture"] {
            for params in [serde_json::json!({"amount": 0.0}), serde_json::json!({})] {
                let mut after = before.clone();
                assert!(
                    apply_adjustment(&mut after, name, &params, 1.0, (16.0, 16.0)),
                    "{name} 应被 apply_adjustment 识别"
                );
                assert_eq!(
                    before.pixels(),
                    after.pixels(),
                    "{name} 缺省/零参数必须逐位恒等"
                );
            }
        }
    }

    #[test]
    fn presence_names_agree_in_all_four_places() {
        let cases = [
            (AdjustmentKind::Dehaze, "dehaze"),
            (AdjustmentKind::Clarity, "clarity"),
            (AdjustmentKind::Texture, "texture"),
        ];
        assert_eq!(AdjustmentKind::ALL.len(), 26);
        assert_eq!(ADJUSTMENT_NAMES.len(), 26);
        for (kind, name) in cases {
            assert_eq!(kind.as_str(), name);
            assert_eq!(
                AdjustmentKind::from_name(kind.as_str()),
                Some(kind),
                "{name} 的 from_name/as_str 必须往返"
            );
            assert!(
                ADJUSTMENT_NAMES.contains(&name),
                "{name} 必须在 ADJUSTMENT_NAMES（服务端校验名单）里"
            );
            assert!(AdjustmentKind::ALL.contains(&kind), "{name} 必须在 ALL 里");
        }
    }

    #[test]
    fn presence_padding_is_declared_and_zero_when_off() {
        let frame = (200.0, 150.0);
        let off = serde_json::json!({"amount": 0.0});
        let on = serde_json::json!({"amount": 1.0});
        for kind in [
            AdjustmentKind::Dehaze,
            AdjustmentKind::Clarity,
            AdjustmentKind::Texture,
        ] {
            assert_eq!(
                kind.padding(&off, frame),
                0,
                "{} 关时不应外扩",
                kind.as_str()
            );
            assert!(
                kind.padding(&on, frame) > 0,
                "{} 开时必须外扩",
                kind.as_str()
            );
        }
        assert!(
            AdjustmentKind::Clarity.padding(&on, frame)
                > AdjustmentKind::Texture.padding(&on, frame),
            "clarity 半径大于 texture ⇒ padding 应更大"
        );
    }

    /// 合成雾图：上部天空 = 纯雾色（大气光可估 ✓），下部场景两色块被 50% 雾混合。
    fn foggy_scene() -> Buffer {
        let air = [0.85f32, 0.88, 0.90];
        let mut buffer = Buffer::new(0, 0, 32, 16);
        for y in 0..16u32 {
            for x in 0..32u32 {
                let pixel = if y < 4 {
                    [air[0], air[1], air[2], 1.0]
                } else if x < 16 {
                    [
                        0.08 * 0.5 + air[0] * 0.5,
                        0.08 * 0.5 + air[1] * 0.5,
                        0.10 * 0.5 + air[2] * 0.5,
                        1.0,
                    ]
                } else {
                    [
                        0.60 * 0.5 + air[0] * 0.5,
                        0.25 * 0.5 + air[1] * 0.5,
                        0.20 * 0.5 + air[2] * 0.5,
                        1.0,
                    ]
                };
                buffer.set_pixel(x, y, pixel);
            }
        }
        buffer
    }

    #[test]
    fn dehaze_amount_monotonically_restores_fog_contrast() {
        let base = foggy_scene();
        let c0 = std_of(&base, 0);
        let mut previous = c0;
        for amount in [0.35f32, 0.7, 1.0] {
            let mut after = base.clone();
            dehaze_adjustment(&mut after, amount);
            let contrast = std_of(&after, 0);
            assert!(
                contrast > previous,
                "dehaze {amount} 后对比度应单调上升：{previous} → {contrast}（原始 {c0}）"
            );
            previous = contrast;
        }
        let mut hazed = base.clone();
        dehaze_adjustment(&mut hazed, -0.6);
        assert!(
            std_of(&hazed, 0) < c0,
            "dehaze 负值应加雾降对比：{} vs 原始 {c0}",
            std_of(&hazed, 0)
        );
    }

    /// 中频样本：8px 方块波（周期 16px），中间调 0.45/0.55。
    fn midband_sample() -> Buffer {
        let mut buffer = Buffer::new(0, 0, 64, 64);
        for y in 0..64u32 {
            for x in 0..64u32 {
                let v = if (x / 8) % 2 == 0 { 0.45 } else { 0.55 };
                buffer.set_pixel(x, y, [v, v, v, 1.0]);
            }
        }
        buffer
    }

    #[test]
    fn clarity_amount_monotonically_raises_midband_energy() {
        let base = midband_sample();
        let e0 = band_energy(&base, 2, 16);
        let mut previous = e0;
        for amount in [0.5f32, 1.0] {
            let mut after = base.clone();
            clarity_adjustment(&mut after, amount);
            let energy = band_energy(&after, 2, 16);
            assert!(
                energy > previous,
                "clarity {amount} 后中频能量应上升：{previous} → {energy}（原始 {e0}）"
            );
            previous = energy;
        }
        let mut softened = base.clone();
        clarity_adjustment(&mut softened, -0.8);
        assert!(
            band_energy(&softened, 2, 16) < e0,
            "clarity 负值应压中频能量：{} vs 原始 {e0}",
            band_energy(&softened, 2, 16)
        );
        let flat = Buffer::filled(0, 0, 32, 32, [0.5, 0.5, 0.5, 1.0]);
        let mut after = flat.clone();
        clarity_adjustment(&mut after, 1.0);
        assert_eq!(flat.pixels(), after.pixels(), "平坦区 clarity 不应改动");
    }

    /// 高频样本：平滑大块底 + 小幅细纹理（±0.04 的确定性hash纹理，无三角函数 ✓）。
    fn highband_sample() -> Buffer {
        let mut buffer = Buffer::new(0, 0, 64, 64);
        for y in 0..64u32 {
            for x in 0..64u32 {
                let base = if x < 32 { 0.45 } else { 0.55 };
                let grain = (((x * 7 + y * 13) % 5) as f32 - 2.0) * 0.02;
                let v = base + grain;
                buffer.set_pixel(x, y, [v, v, v, 1.0]);
            }
        }
        buffer
    }

    #[test]
    fn texture_amount_monotonically_raises_highband_energy() {
        let base = highband_sample();
        let e0 = band_energy(&base, 1, 4);
        let mut previous = e0;
        for amount in [0.5f32, 1.0] {
            let mut after = base.clone();
            texture_adjustment(&mut after, amount);
            let energy = band_energy(&after, 1, 4);
            assert!(
                energy > previous,
                "texture {amount} 后高频能量应上升：{previous} → {energy}（原始 {e0}）"
            );
            previous = energy;
        }
        let mut smoothed = base.clone();
        texture_adjustment(&mut smoothed, -0.8);
        assert!(
            band_energy(&smoothed, 1, 4) < e0,
            "texture 负值应压高频能量：{} vs 原始 {e0}",
            band_energy(&smoothed, 1, 4)
        );
        let mid0 = band_energy(&base, 2, 16);
        let mut after = base.clone();
        texture_adjustment(&mut after, 1.0);
        let high_gain = band_energy(&after, 1, 4) / e0;
        let mid_gain = band_energy(&after, 2, 16) / mid0.max(1e-9);
        assert!(
            high_gain > mid_gain,
            "texture 应更偏向高频：高频增益 {high_gain} vs 中频增益 {mid_gain}"
        );
    }

    /// 显示灰阶对（左/右两半）的 clarity 总响应（Σ|ΔY'|）。
    fn clarity_step_response(dark: f32, bright: f32) -> f32 {
        let mut buffer = Buffer::new(0, 0, 32, 16);
        for y in 0..16u32 {
            for x in 0..32u32 {
                let d = if x < 16 { dark } else { bright };
                let lin = srgb_to_linear(d);
                buffer.set_pixel(x, y, [lin, lin, lin, 1.0]);
            }
        }
        let before: Vec<f32> = buffer
            .pixels()
            .chunks_exact(4)
            .map(|p| srgb_encode_extended(p[0]))
            .collect();
        clarity_adjustment(&mut buffer, 1.0);
        buffer
            .pixels()
            .chunks_exact(4)
            .zip(before.iter())
            .map(|(p, b)| (srgb_encode_extended(p[0]) - b).abs())
            .sum()
    }

    /// A4-1 掩模中心探针：小落差（0.04 显示）灰阶对，中心在显示 0.5 的
    #[test]
    fn clarity_midtone_mask_is_centered_on_display_midgray() {
        let mid = clarity_step_response(0.48, 0.52);
        let high = clarity_step_response(0.73, 0.77);
        assert!(
            mid > high,
            "掩模中心应在显示中灰：中间对响应 {mid} 应大于高光对 {high}"
        );
    }

    /// A4-1 HDR 探针：线性 0.8（Y' ≈ 0.906）/ 2.0（Y' ≈ 1.354）灰阶对——
    #[test]
    fn clarity_responds_in_hdr_without_clamping() {
        let mut buffer = Buffer::new(0, 0, 32, 16);
        for y in 0..16u32 {
            for x in 0..32u32 {
                let v = if x < 16 { 0.8 } else { 2.0 };
                buffer.set_pixel(x, y, [v, v, v, 1.0]);
            }
        }
        let before = buffer.clone();
        clarity_adjustment(&mut buffer, 1.0);
        assert_ne!(
            before.pixel(12, 8),
            buffer.pixel(12, 8),
            "边界低侧（Y'≈0.906、掩模权重 ≈0.34）必须有响应"
        );
        let deep = buffer.pixel(28, 8);
        assert!(
            (deep[0] - 2.0).abs() < 1e-4,
            "HDR 高侧应原样保留 2.0（掩模抑制 ≠ 钳到 1.0）：{deep:?}"
        );
    }

    /// A4-1 参照能量带：平滑正弦 Y' 图案（周期 32、幅 0.2）上，生产实现
    #[test]
    fn clarity_energy_matches_gaussian_reference_within_band() {
        let (w, h) = (64u32, 64u32);
        let plane = |x: u32| 0.5 + 0.2 * libm::sinf(2.0 * std::f32::consts::PI * x as f32 / 32.0);
        let mut buffer = Buffer::new(0, 0, w, h);
        for y in 0..h {
            for x in 0..w {
                let lin = srgb_to_linear(plane(x));
                buffer.set_pixel(x, y, [lin, lin, lin, 1.0]);
            }
        }
        let mut prod = buffer.clone();
        clarity_adjustment(&mut prod, 1.0);
        let energy = |buf: &Buffer| -> f64 {
            buf.pixels()
                .chunks_exact(4)
                .enumerate()
                .map(|(i, p)| {
                    let d = srgb_encode_extended(p[0]) - plane((i as u32) % w);
                    (d * d) as f64
                })
                .sum()
        };
        let e_prod = energy(&prod);
        let sigma = 3.63f32;
        let radius = (3.0 * sigma).ceil() as i32;
        let kernel: Vec<f32> = (-radius..=radius)
            .map(|t| libm::expf(-(t as f32) * (t as f32) / (2.0 * sigma * sigma)))
            .collect();
        let ksum: f32 = kernel.iter().sum();
        let src: Vec<f32> = (0..w * h).map(|i| plane(i % w)).collect();
        let mut blurred = vec![0.0f32; (w * h) as usize];
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let mut acc = 0.0f32;
                for (ki, t) in (-radius..=radius).enumerate() {
                    let cx = (x + t).clamp(0, w as i32 - 1);
                    acc += kernel[ki] * src[(y * w as i32 + cx) as usize];
                }
                blurred[(y * w as i32 + x) as usize] = acc / ksum;
            }
        }
        let mut e_ref = 0.0f64;
        for (i, yv) in src.iter().enumerate() {
            let detail = yv - blurred[i];
            let centered = 2.0 * yv - 1.0;
            let weight = (1.0 - centered * centered).clamp(0.0, 1.0);
            let new_y = yv + detail * weight;
            let lin = srgb_to_linear(*yv) * (new_y / yv);
            let d = srgb_encode_extended(lin) - yv;
            e_ref += (d * d) as f64;
        }
        let ratio = e_prod / e_ref;
        assert!(
            (0.9..=1.1).contains(&ratio),
            "clarity ΔY' 能量与高斯参照之比应在 ±10% 内：{ratio}（prod {e_prod} vs ref {e_ref}）"
        );
    }
}

#[cfg(test)]
mod audit_lock_tests_1440 {
    use super::{denoise, FilterKind};
    use crate::buffer::Buffer;
    use serde_json::json;

    /// **relief 的邻域是 ±1**（`alpha_at(x±1, y±1)` ✓），但 padding 的 match
    #[test]
    fn relief_declares_the_neighbourhood_it_reads() {
        assert_eq!(
            FilterKind::Relief.padding(&json!({})),
            1,
            "relief 读 ±1 邻域 ⇒ padding 必须申报 1"
        );
    }

    /// **预乘不变量 `rgb ≤ alpha`**：√ 空间 YCbCr 逆变换对高色度跳变能推出 rr > 1
    #[test]
    fn denoise_keeps_premultiplied_invariant() {
        let mut buffer = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let color = if x < 16 {
                    [0.95, 0.05, 0.05]
                } else {
                    [0.05, 0.95, 0.95]
                };
                buffer.set_pixel(x, y, [color[0], color[1], color[2], 0.6]);
            }
        }
        denoise(&mut buffer, 0.5, 0.5, 1.0);
        for chunk in buffer.pixels().chunks_exact(4) {
            let a = chunk[3];
            for channel in 0..3 {
                assert!(
                    chunk[channel] <= a + 1e-6,
                    "预乘不变量被破：rgb={} > alpha={a}（像素 {:?}）",
                    chunk[channel],
                    chunk
                );
            }
        }
    }

    #[test]
    fn fg07_new_filters_execute_cleanly() {
        for (name, params) in [
            ("pixelate", serde_json::json!({"block_size": 4})),
            ("threshold", serde_json::json!({"level": 0.5})),
            ("high_pass", serde_json::json!({"radius": 2})),
            ("edge_detect", serde_json::json!({"strength": 1.5})),
            (
                "radial_blur",
                serde_json::json!({"strength": 0.2, "samples": 6}),
            ),
        ] {
            let mut buf = Buffer::new(0, 0, 16, 16);
            for y in 0..16 {
                for x in 0..16 {
                    let v = if x < 8 { 0.2 } else { 0.8 };
                    buf.set_pixel(x, y, [v, v * 0.5, 0.1, 1.0]);
                }
            }
            assert!(crate::filter::apply_filter(
                &mut buf,
                name,
                &params,
                1.0,
                (16.0, 16.0)
            ));
            assert!(buf.pixels().iter().all(|v| v.is_finite()));
        }
    }
}
