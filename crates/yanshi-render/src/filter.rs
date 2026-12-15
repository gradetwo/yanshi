//! 调整与滤镜内核（设计文档 4.2 / 6.1）。

use crate::buffer::Buffer;
#[cfg(test)]
use crate::color::srgb_decode_extended_fast;
use crate::color::{linear_to_srgb, srgb_to_linear, SRGB_ENCODE_LUT_SIZE};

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
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::black_and_white_with_ranges_row(band, weights, tint, amount, &clamped);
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
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::black_and_white_row(band, weights, tint, amount);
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
    const LUT_N: usize = 1025;
    let fallback = [(0.0, [0.0, 0.0, 0.0]), (1.0, [1.0, 1.0, 1.0])];
    let stops: &[(f32, [f32; 3])] = if stops.len() >= 2 { stops } else { &fallback };
    let mut lut_r = [0.0f32; LUT_N];
    let mut lut_g = [0.0f32; LUT_N];
    let mut lut_b = [0.0f32; LUT_N];
    let inv = 1.0 / (LUT_N - 1) as f32;
    for i in 0..LUT_N {
        let c = gradient_sample(stops, i as f32 * inv);
        lut_r[i] = c[0];
        lut_g[i] = c[1];
        lut_b[i] = c[2];
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::gradient_map_row(band, &lut_r, &lut_g, &lut_b);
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
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::color_lut_row(band, table, size);
    });
}

/// 亮度/对比度（**期 3 A1：显示空间枢轴口径，原地替换旧线性口径**）。
pub fn brightness_contrast(buffer: &mut Buffer, brightness: f32, contrast: f32) {
    if brightness == 0.0 && contrast == 1.0 {
        return;
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::brightness_contrast_row(band, brightness, contrast);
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
    let ch = match channel {
        "r" => 0u8,
        "g" => 1u8,
        "b" => 2u8,
        _ => 3u8,
    };
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::levels_row(band, &lut, black_linear, white_linear, ch);
    });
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
            crate::simd::film_grain_row(row, block_w, first_rem, start_bx, seed, row_hash, scale);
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
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::red_eye_row(band, strength, threshold);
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

#[cfg(test)]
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

#[cfg(test)]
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
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::hsl_row(band, hue_shift, saturation, lightness);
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
    let clamped: [[f32; 3]; 8] = std::array::from_fn(|i| {
        [
            ranges[i].hue.clamp(-180.0, 180.0) * (1.0 / 360.0),
            ranges[i].saturation.clamp(-100.0, 100.0) * 0.01,
            ranges[i].lightness.clamp(-100.0, 100.0) * 0.01,
        ]
    });
    if hue_shift == 0.0
        && saturation == 1.0
        && lightness == 0.0
        && clamped
            .iter()
            .all(|&[dh, ds, dl]| dh == 0.0 && ds == 0.0 && dl == 0.0)
    {
        return;
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::hsl_with_ranges_row(band, hue_shift, saturation, lightness, &clamped);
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
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    match channel {
        "r" => parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
            crate::simd::curves_rgb_row(band, &lut, 0);
        }),
        "g" => parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
            crate::simd::curves_rgb_row(band, &lut, 1);
        }),
        "b" => parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
            crate::simd::curves_rgb_row(band, &lut, 2);
        }),
        "l" => parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
            crate::simd::curves_l_row(band, &lut);
        }),
        "h" => parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
            crate::simd::curves_hs_row(band, &lut, true);
        }),
        "s" => parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
            crate::simd::curves_hs_row(band, &lut, false);
        }),
        _ => parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
            crate::simd::curves_rgb_row(band, &lut, 3);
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
    let common_x0 = offsets.iter().map(|o| o.3).max().unwrap_or(0);
    let common_x1 = offsets.iter().map(|o| o.4).min().unwrap_or(w);
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        let mut sample_offs = [0usize; 64];
        let n_samples = offsets.len();
        for (ry, dst_row) in band.chunks_exact_mut(row_len).enumerate() {
            let y_f = (y0 + ry) as f32;
            if common_x1 > common_x0 {
                for (si, &(_, offset_y, ox_pos, _, _)) in offsets.iter().enumerate() {
                    let sy = (y_f + offset_y).round().clamp(0.0, max_y) as usize;
                    sample_offs[si] = sy * row_len + ((common_x0 as i64 + ox_pos) as usize) * 4;
                }
                crate::simd::motion_blur_row_interior(
                    &mut dst_row[common_x0 * 4..common_x1 * 4],
                    source,
                    &sample_offs[..n_samples],
                    scale,
                );
                if common_x0 > 0 {
                    dst_row[..common_x0 * 4].fill(0.0);
                }
                if common_x1 < w {
                    dst_row[common_x1 * 4..].fill(0.0);
                }
                for &(offset_x, offset_y, _, _, _) in &offsets {
                    let sy = (y_f + offset_y).round().clamp(0.0, max_y) as usize;
                    let src_row = &source[sy * row_len..(sy + 1) * row_len];
                    for x in 0..common_x0 {
                        let sx = (x as f32 + offset_x).round().clamp(0.0, max_x) as usize * 4;
                        let dp = &mut dst_row[x * 4..x * 4 + 4];
                        dp[0] += src_row[sx];
                        dp[1] += src_row[sx + 1];
                        dp[2] += src_row[sx + 2];
                        dp[3] += src_row[sx + 3];
                    }
                    for x in common_x1..w {
                        let sx = (x as f32 + offset_x).round().clamp(0.0, max_x) as usize * 4;
                        let dp = &mut dst_row[x * 4..x * 4 + 4];
                        dp[0] += src_row[sx];
                        dp[1] += src_row[sx + 1];
                        dp[2] += src_row[sx + 2];
                        dp[3] += src_row[sx + 3];
                    }
                }
                if common_x0 > 0 {
                    crate::simd::scale_in_place(&mut dst_row[..common_x0 * 4], scale);
                }
                if common_x1 < w {
                    crate::simd::scale_in_place(&mut dst_row[common_x1 * 4..], scale);
                }
            } else {
                dst_row.fill(0.0);
                for &(offset_x, offset_y, _, _, _) in &offsets {
                    let sy = (y_f + offset_y).round().clamp(0.0, max_y) as usize;
                    let src_row = &source[sy * row_len..(sy + 1) * row_len];
                    for x in 0..w {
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
    let ox = origin.x as i64;
    let oy = origin.y as i64;
    let row_len = w * 4;
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let row_hash = ((oy + (y0 + ry) as i64) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            crate::simd::noise_row(row, amount, seed, row_hash, ox);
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
        crate::simd::high_pass_blend_row(band, low_band);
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
        crate::simd::extract_linear_luma_row(px_band, out_band);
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
            // Interior 1..w-1 (SIMD Sobel)
            if w > 2 {
                let mid_dst = &mut row[4..(w - 1) * 4];
                crate::simd::edge_detect_sobel_row(row_m, row_c, row_p, mid_dst, strength);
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
    let inv_n = 1.0 / samples as f32;
    let step_t = inv_n * strength;
    let row_len = w * 4;
    parallel_row_bands(buffer.pixels_mut(), w, h, |y0, band| {
        for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
            let fy = (y0 + ry) as f32;
            crate::simd::radial_blur_row(row, src, w, h, fy, cx, cy, samples, step_t, inv_n);
        }
    });
}

/// 局部对比度（clarity）：大半径非锐化掩模，并按亮度做中间调加权。
pub fn clarity(buffer: &mut Buffer, amount: f32, radius: u32) {
    let amount = amount.clamp(0.0, 2.0);
    if amount <= 0.0 {
        return;
    }
    thread_local! {
        static CLARITY_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut scratch = CLARITY_SCRATCH.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    let src_px = buffer.pixels();
    if scratch.len() != src_px.len() {
        scratch.resize(src_px.len(), 0.0);
    }
    scratch.copy_from_slice(src_px);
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
        crate::simd::clarity_blend_row(band, low_band, amount);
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
    if trans_vec.len() < n {
        trans_vec.resize(n, 0.0);
    }
    struct DehazeTransGuard(Vec<f32>);
    impl Drop for DehazeTransGuard {
        fn drop(&mut self) {
            let v = std::mem::take(&mut self.0);
            if v.capacity() <= 8 * 1024 * 1024 {
                DEHAZE_TRANS_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut trans_guard = DehazeTransGuard(trans_vec);
    let transmission = &mut trans_guard.0[..n];
    let extract_chunk = |src: &[f32], dst: &mut [f32]| {
        crate::simd::dehaze_extract_transmission_row(src, dst, omega_over_air);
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
        let len = band.len() / 4;
        crate::simd::dehaze_apply_row(band, &trans_ref[start..start + len], air, air_luma, t_floor);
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
    // AoS layout [count, sum_r, sum_g, sum_b] keeps all 4 fields for a bucket in a single
    // 32-byte half-cache-line, and 2-way interleaving eliminates store-forwarding stalls on runs.
    let mut b0 = [[0u64; 4]; 256];
    let mut b1 = [[0u64; 4]; 256];
    let pairs = slice.chunks_exact(8);
    let rem = pairs.remainder();
    for pair in pairs {
        let r0 = pair[0];
        let g0 = pair[1];
        let bl0 = pair[2];
        let d0 = usize::from(r0.min(g0).min(bl0));
        let e0 = &mut b0[d0];
        e0[0] += 1;
        e0[1] += u64::from(r0);
        e0[2] += u64::from(g0);
        e0[3] += u64::from(bl0);

        let r1 = pair[4];
        let g1 = pair[5];
        let bl1 = pair[6];
        let d1 = usize::from(r1.min(g1).min(bl1));
        let e1 = &mut b1[d1];
        e1[0] += 1;
        e1[1] += u64::from(r1);
        e1[2] += u64::from(g1);
        e1[3] += u64::from(bl1);
    }
    for p in rem.chunks_exact(4) {
        let r = p[0];
        let g = p[1];
        let bl = p[2];
        let d = usize::from(r.min(g).min(bl));
        let e = &mut b0[d];
        e[0] += 1;
        e[1] += u64::from(r);
        e[2] += u64::from(g);
        e[3] += u64::from(bl);
    }
    let mut b = AtmBuckets {
        counts: [0u32; 256],
        sum_r: [0u64; 256],
        sum_g: [0u64; 256],
        sum_b: [0u64; 256],
        dark_sum: 0,
    };
    for d in 0..256 {
        let c = b0[d][0] + b1[d][0];
        b.counts[d] = c as u32;
        b.sum_r[d] = b0[d][1] + b1[d][1];
        b.sum_g[d] = b0[d][2] + b1[d][2];
        b.sum_b[d] = b0[d][3] + b1[d][3];
        b.dark_sum += c * (d as u64);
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
    let nx2_row: Vec<f32> = (0..width)
        .map(|x| {
            let nx = ((origin.x + x as f64 - cx) * inv_max) as f32;
            nx * nx
        })
        .collect();
    let nx2_slice = nx2_row.as_slice();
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
                let len = row_slice.len() / 4;
                crate::simd::vignette_span_row(
                    row_slice,
                    &nx2_slice[x_start..x_start + len],
                    ny2,
                    radius,
                    radius_sq,
                    inv_soft,
                    strength,
                );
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

#[path = "filter_geometry.rs"]
mod filter_geometry;
#[allow(unused_imports)]
use filter_geometry::{
    geo_auto_crop_scale, geo_displacement_bound, merged_geo_warp, radial_distort,
    sample_catmull_rom_slice, sample_edge_clamped, unit_square_to_quad,
};
#[allow(unused_imports)]
pub use filter_geometry::{
    lens_correction, perspective_warp, quad_is_convex, sample_catmull_rom, warp_buffer, LensParams,
};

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

fn box_blur_scalar_with_scratch(
    data: &mut [f32],
    scratch: &mut [f32],
    w: u32,
    h: u32,
    radius: u32,
    allow_parallel: bool,
) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let (w, h) = (w as usize, h as usize);
    let n = w * h;
    debug_assert!(scratch.len() >= n);
    let inv_window = 1.0 / (radius as usize * 2 + 1) as f32;
    let r = radius as i64;

    #[allow(unused_mut, unused_assignments)]
    let mut par_workers = 1usize;
    #[cfg(not(target_arch = "wasm32"))]
    if allow_parallel && n >= crate::rows::PARALLEL_MIN_PIXELS {
        par_workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
    }

    // Horizontal pass: 8-row AVX2 sliding window, data (read-only) -> scratch (fully overwritten).
    let mut horiz_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    if par_workers > 1 {
        let bands = crate::rows::split_bands(h as u32, par_workers);
        if bands.len() > 1 {
            let src_all = &data[..n];
            let mut rest_dst = &mut scratch[..n];
            let mut jobs: Vec<(&[f32], &mut [f32])> = Vec::with_capacity(bands.len());
            for &(y0, band_rows) in &bands {
                let count = band_rows as usize * w;
                let s_off = y0 as usize * w;
                let (head, tail) = rest_dst.split_at_mut(count);
                jobs.push((&src_all[s_off..s_off + count], head));
                rest_dst = tail;
            }
            std::thread::scope(|scope| {
                for (s, d) in jobs {
                    scope.spawn(move || {
                        crate::simd::box_blur_scalar_horiz_band_simd(s, d, w, r, inv_window)
                    });
                }
            });
            horiz_done = true;
        }
    }
    if !horiz_done {
        crate::simd::box_blur_scalar_horiz_band_simd(
            &data[..n],
            &mut scratch[..n],
            w,
            r,
            inv_window,
        );
    }

    // Vertical pass: row-major sliding accumulator driven by AVX2 row kernels, scratch -> data.
    let snapshot: &[f32] = &scratch[..n];
    let mut vert_done = false;
    #[cfg(not(target_arch = "wasm32"))]
    if par_workers > 1 {
        let bands = crate::rows::split_bands(h as u32, par_workers);
        if bands.len() > 1 {
            let mut jobs: Vec<(usize, &mut [f32])> = Vec::with_capacity(bands.len());
            let mut rest = &mut data[..n];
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
        box_blur_scalar_vert_band(&mut data[..n], snapshot, w, h, 0, r, inv_window);
    }
}

fn box_blur_scalar_inner(data: &mut [f32], w: u32, h: u32, radius: u32, allow_parallel: bool) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let n = w as usize * h as usize;
    // Retain initialized length across calls to avoid 8.3 MB memset(0) on every blur;
    // the horizontal pass overwrites every element of `snapshot_vec[..n]`.
    thread_local! {
        static SCALAR_VERT_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut snapshot_vec = SCALAR_VERT_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if snapshot_vec.len() < n {
        snapshot_vec.resize(n, 0.0);
    }
    struct ScalarVertGuard(Vec<f32>);
    impl Drop for ScalarVertGuard {
        fn drop(&mut self) {
            let v = std::mem::take(&mut self.0);
            if v.capacity() <= 8 * 1024 * 1024 {
                SCALAR_VERT_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut snapshot_guard = ScalarVertGuard(snapshot_vec);
    box_blur_scalar_with_scratch(
        data,
        &mut snapshot_guard.0[..n],
        w,
        h,
        radius,
        allow_parallel,
    );
}

fn box_blur_scalar(data: &mut [f32], w: u32, h: u32, radius: u32) {
    box_blur_scalar_inner(data, w, h, radius, true);
}

/// 计算自引导滤波的平滑线性系数 `(mean_a, mean_b)`，结果分别写回 `mean_ii`（即 `mean_a`）与 `mean_i`（即 `mean_b`）。
#[allow(clippy::too_many_arguments)]
fn guided_filter_self_ab_with_scratch(
    y: &[f32],
    mean_i: &mut [f32],
    mean_ii: &mut [f32],
    blur_s0: &mut [f32],
    blur_s1: &mut [f32],
    w: u32,
    h: u32,
    radius: u32,
    epsilon: f32,
) -> usize {
    let n = (w as usize) * (h as usize);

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
            let h1 =
                scope.spawn(|| box_blur_scalar_with_scratch(mean_i, blur_s0, w, h, radius, false));
            box_blur_scalar_with_scratch(mean_ii, blur_s1, w, h, radius, false);
            let _ = h1.join();
        });
        did_par_mean = true;
    }
    if !did_par_mean {
        box_blur_scalar_with_scratch(mean_i, blur_s0, w, h, radius, false);
        box_blur_scalar_with_scratch(mean_ii, blur_s0, w, h, radius, false);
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
            let h1 = scope.spawn(|| box_blur_scalar_with_scratch(a, blur_s0, w, h, radius, false));
            box_blur_scalar_with_scratch(b, blur_s1, w, h, radius, false);
            let _ = h1.join();
        });
        did_par_ab = true;
    }
    if !did_par_ab {
        box_blur_scalar_with_scratch(a, blur_s0, w, h, radius, false);
        box_blur_scalar_with_scratch(b, blur_s0, w, h, radius, false);
    }
    gf_workers
}

#[allow(clippy::too_many_arguments)]
fn guided_filter_self_blend_with_scratch(
    y: &mut [f32],
    mean_i: &mut [f32],
    mean_ii: &mut [f32],
    blur_s0: &mut [f32],
    blur_s1: &mut [f32],
    w: u32,
    h: u32,
    radius: u32,
    epsilon: f32,
    blend: f32,
) {
    let n = (w as usize) * (h as usize);
    let gf_workers = guided_filter_self_ab_with_scratch(
        y, mean_i, mean_ii, blur_s0, blur_s1, w, h, radius, epsilon,
    );
    let a = mean_ii;
    let b = mean_i;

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
    // Lease 7 planes (y, cb, cr, mean_i, mean_ii, blur_s0, blur_s1) from one thread-local pool
    // without clearing/zeroing on warm calls, avoiding ~91 MB of memset(0) + worker OS allocs.
    thread_local! {
        static DENOISE_YCBCR_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut ycbcr_vec = DENOISE_YCBCR_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if ycbcr_vec.len() < n * 7 {
        ycbcr_vec.resize(n * 7, 0.0);
    }
    struct DenoiseYcbcrGuard(Vec<f32>);
    impl Drop for DenoiseYcbcrGuard {
        fn drop(&mut self) {
            let v = std::mem::take(&mut self.0);
            if v.capacity() <= 32 * 1024 * 1024 {
                DENOISE_YCBCR_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut ycbcr_guard = DenoiseYcbcrGuard(ycbcr_vec);
    let (ycbcr_planes, gf_planes) = ycbcr_guard.0[..n * 7].split_at_mut(n * 3);
    let (y, cb_cr) = ycbcr_planes.split_at_mut(n);
    let (cb, cr) = cb_cr.split_at_mut(n);
    let (mean_pair, blur_pair) = gf_planes.split_at_mut(n * 2);
    let (mean_i, mean_ii) = mean_pair.split_at_mut(n);
    let (blur_s0, blur_s1) = blur_pair.split_at_mut(n);

    // Fused RGBA -> √Linear -> YCbCr encode (eliminates r, g, b, alpha intermediate buffers).
    let encode_chunk = |src: &[f32], y_dst: &mut [f32], cb_dst: &mut [f32], cr_dst: &mut [f32]| {
        crate::simd::denoise_rgba_to_ycbcr_row(src, y_dst, cb_dst, cr_dst);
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

    // Run balanced 2-way parallel phases reusing pre-leased blur_s0/blur_s1 (zero OS allocs, zero oversubscription).
    if luminance > 0.0 {
        guided_filter_self_blend_with_scratch(
            y, mean_i, mean_ii, blur_s0, blur_s1, w, h, luma_r, epsilon, luminance,
        );
    }
    if chroma_r > 0 {
        #[allow(unused_mut, unused_assignments)]
        let mut did_par_chroma = false;
        #[cfg(not(target_arch = "wasm32"))]
        if n >= crate::rows::PARALLEL_MIN_PIXELS && crate::render::workers(None) > 1 {
            std::thread::scope(|scope| {
                let h_cb = scope
                    .spawn(|| box_blur_scalar_with_scratch(cb, blur_s0, w, h, chroma_r, false));
                box_blur_scalar_with_scratch(cr, blur_s1, w, h, chroma_r, false);
                let _ = h_cb.join();
            });
            did_par_chroma = true;
        }
        if !did_par_chroma {
            box_blur_scalar_with_scratch(cb, blur_s0, w, h, chroma_r, false);
            box_blur_scalar_with_scratch(cr, blur_s0, w, h, chroma_r, false);
        }
    }

    // Parallel YCbCr -> Linear RGBA decode (alpha preserved in-place from buffer.pixels()).
    let y_ref: &[f32] = &*y;
    let cb_ref: &[f32] = &*cb;
    let cr_ref: &[f32] = &*cr;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        let start = y0 * wu;
        let len = band.len() / 4;
        crate::simd::denoise_ycbcr_to_rgba_row(
            &y_ref[start..start + len],
            &cb_ref[start..start + len],
            &cr_ref[start..start + len],
            band,
        );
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
    // 5 平面零 memset 缓冲池：(luma, mean_i/b, mean_ii/a, blur_s0, blur_s1)，
    // 直接把导向滤波系数 (mean_a, mean_b) 融进最终应用核，省去 base 拷贝与 guided_apply 整帧写回。
    thread_local! {
        static GUIDED_DETAIL_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut scratch = GUIDED_DETAIL_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if scratch.len() < n * 5 {
        scratch.resize(n * 5, 0.0);
    }
    struct GuidedDetailScratchGuard(Vec<f32>);
    impl Drop for GuidedDetailScratchGuard {
        fn drop(&mut self) {
            let v = std::mem::take(&mut self.0);
            if v.capacity() <= 30 * 1024 * 1024 {
                GUIDED_DETAIL_SCRATCH.with(|c| *c.borrow_mut() = v);
            }
        }
    }
    let mut scratch_guard = GuidedDetailScratchGuard(scratch);
    let (luma, gf_planes) = scratch_guard.0[..n * 5].split_at_mut(n);
    let (mean_pair, blur_pair) = gf_planes.split_at_mut(n * 2);
    let (mean_i, mean_ii) = mean_pair.split_at_mut(n);
    let (blur_s0, blur_s1) = blur_pair.split_at_mut(n);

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
                    let mut rest = &mut *luma;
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
        extract_luma(buffer.pixels(), luma);
    }

    guided_filter_self_ab_with_scratch(
        luma, mean_i, mean_ii, blur_s0, blur_s1, w, h, radius, epsilon,
    );

    let luma_ref: &[f32] = luma;
    let mean_a_ref: &[f32] = mean_ii;
    let mean_b_ref: &[f32] = mean_i;
    parallel_row_bands(buffer.pixels_mut(), wu, hu, |y0, band| {
        let start = y0 * wu;
        let count = band.len() / 4;
        crate::simd::guided_detail_apply_ab_row(
            band,
            &luma_ref[start..start + count],
            &mean_a_ref[start..start + count],
            &mean_b_ref[start..start + count],
            amount,
            midtone_weighted,
        );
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
    let row_len = w * 4;
    let total_floats = h * row_len;
    let mut snapshot_guard = BoxBlurScratchGuard(snapshot);
    if snapshot_guard.0.len() != total_floats {
        snapshot_guard.0.resize(total_floats, 0.0);
    }
    let inv_window = 1.0f32 / (radius * 2 + 1) as f32;
    let radius_i64 = radius as i64;
    for _ in 0..passes {
        let h_y0 = cur_y0;
        let h_y1 = cur_y1 + 1;
        let next_y0 = cur_y0.saturating_sub(r);
        let next_y1 = (cur_y1 + r).min(h - 1);
        let v_y0 = next_y0;
        let v_y1 = next_y1 + 1;
        // Zero only the vertical margin rows outside [h_y0, h_y1) that vertical pass can read.
        if h_y0 > 0 {
            let z0 = v_y0.saturating_sub(r);
            snapshot_guard.0[z0 * row_len..h_y0 * row_len].fill(0.0);
        }
        if h_y1 < h {
            let z1 = (v_y1 + r).min(h);
            snapshot_guard.0[h_y1 * row_len..z1 * row_len].fill(0.0);
        }
        // Pass 1: horizontal blur directly buffer -> snapshot (zero full-frame / per-row copy).
        {
            let src_all: &[f32] = buffer.pixels();
            parallel_row_bands(
                &mut snapshot_guard.0[h_y0 * row_len..h_y1 * row_len],
                w,
                h_y1 - h_y0,
                |rel_y, out_band| {
                    let src_off = (h_y0 + rel_y) * row_len;
                    blur_horizontal_band_into(
                        out_band,
                        &src_all[src_off..src_off + out_band.len()],
                        w,
                        radius,
                    );
                },
            );
        }
        // Pass 2: vertical blur directly snapshot -> buffer.
        #[allow(unused_mut, unused_assignments)]
        let mut workers = 1usize;
        #[cfg(not(target_arch = "wasm32"))]
        if w * (v_y1 - v_y0) >= crate::rows::PARALLEL_MIN_PIXELS {
            workers = crate::render::workers(None).min(crate::rows::MAX_WORKERS);
        }
        crate::simd::blur_vertical_strips(
            buffer.pixels_mut(),
            &snapshot_guard.0,
            row_len,
            h,
            v_y0,
            v_y1,
            radius_i64,
            inv_window,
            workers,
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
    let v_y0 = nz_y0.saturating_sub(radius as usize);
    let v_y1 = (nz_y1 + 1 + radius as usize).min(h);
    convolve_separable_ranges(buffer, &kernel, radius, nz_y0, nz_y1 + 1, v_y0, v_y1);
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
    parallel_row_bands(buffer.pixels_mut(), w, h, |rel_y, dst_band| {
        let src_band = &pixels[rel_y * row_len..rel_y * row_len + dst_band.len()];
        crate::simd::rgba8_to_premul_f32_row(src_band, dst_band);
    });
    gaussian_blur(&mut buffer, sigma);
    let mut out = vec![0u8; count * 4];
    let src_f32 = buffer.pixels();
    let convert_out = |row_start: usize, rows: usize, dst_band: &mut [u8]| {
        let src_band = &src_f32[row_start * row_len..(row_start + rows) * row_len];
        crate::simd::premul_f32_to_rgba8_row(src_band, dst_band);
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

#[inline]
fn blur_horizontal_border_init(
    src_row: &[f32],
    out_row: &mut [f32],
    width: usize,
    r_i64: i64,
    last: i64,
    inner_start: usize,
    inv_window: f32,
) -> [f32; 4] {
    let mut acc = [0.0f32; 4];
    for offset in -r_i64..=r_i64 {
        let base = (offset.clamp(0, last) as usize) * 4;
        acc[0] += src_row[base];
        acc[1] += src_row[base + 1];
        acc[2] += src_row[base + 2];
        acc[3] += src_row[base + 3];
    }
    for x in 0..inner_start {
        let dst = x * 4;
        out_row[dst] = acc[0] * inv_window;
        out_row[dst + 1] = acc[1] * inv_window;
        out_row[dst + 2] = acc[2] * inv_window;
        out_row[dst + 3] = acc[3] * inv_window;
        if x + 1 < width {
            let leave = ((x as i64 - r_i64).clamp(0, last) as usize) * 4;
            let enter = ((x as i64 + r_i64 + 1).clamp(0, last) as usize) * 4;
            acc[0] += src_row[enter] - src_row[leave];
            acc[1] += src_row[enter + 1] - src_row[leave + 1];
            acc[2] += src_row[enter + 2] - src_row[leave + 2];
            acc[3] += src_row[enter + 3] - src_row[leave + 3];
        }
    }
    acc
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn blur_horizontal_border_tail(
    src_row: &[f32],
    out_row: &mut [f32],
    mut acc: [f32; 4],
    width: usize,
    r_i64: i64,
    last: i64,
    inner_end: usize,
    inv_window: f32,
) {
    for x in inner_end..width {
        let dst = x * 4;
        out_row[dst] = acc[0] * inv_window;
        out_row[dst + 1] = acc[1] * inv_window;
        out_row[dst + 2] = acc[2] * inv_window;
        out_row[dst + 3] = acc[3] * inv_window;
        if x + 1 < width {
            let leave = ((x as i64 - r_i64).clamp(0, last) as usize) * 4;
            let enter = ((x as i64 + r_i64 + 1).clamp(0, last) as usize) * 4;
            acc[0] += src_row[enter] - src_row[leave];
            acc[1] += src_row[enter + 1] - src_row[leave + 1];
            acc[2] += src_row[enter + 2] - src_row[leave + 2];
            acc[3] += src_row[enter + 3] - src_row[leave + 3];
        }
    }
}

fn blur_horizontal_band_into(out_band: &mut [f32], src_band: &[f32], width: usize, radius: u32) {
    let row_len = width * 4;
    let rows = out_band.len() / row_len;
    let inv_window = 1.0f32 / (radius * 2 + 1) as f32;
    let r = radius as usize;
    let r_i64 = radius as i64;
    let last = width as i64 - 1;
    let inner_start = r.min(width);
    let inner_end = width.saturating_sub(r + 1).max(inner_start);

    let mut ry = 0usize;
    while ry + 4 <= rows {
        let s0 = &src_band[ry * row_len..(ry + 1) * row_len];
        let s1 = &src_band[(ry + 1) * row_len..(ry + 2) * row_len];
        let s2 = &src_band[(ry + 2) * row_len..(ry + 3) * row_len];
        let s3 = &src_band[(ry + 3) * row_len..(ry + 4) * row_len];
        let chunk = &mut out_band[ry * row_len..(ry + 4) * row_len];
        let (d0, rest) = chunk.split_at_mut(row_len);
        let (d1, rest) = rest.split_at_mut(row_len);
        let (d2, d3) = rest.split_at_mut(row_len);

        let mut a0 =
            blur_horizontal_border_init(s0, d0, width, r_i64, last, inner_start, inv_window);
        let mut a1 =
            blur_horizontal_border_init(s1, d1, width, r_i64, last, inner_start, inv_window);
        let mut a2 =
            blur_horizontal_border_init(s2, d2, width, r_i64, last, inner_start, inv_window);
        let mut a3 =
            blur_horizontal_border_init(s3, d3, width, r_i64, last, inner_start, inv_window);

        crate::simd::blur_horizontal_4rows_interior(
            s0,
            s1,
            s2,
            s3,
            d0,
            d1,
            d2,
            d3,
            &mut a0,
            &mut a1,
            &mut a2,
            &mut a3,
            inner_start,
            inner_end,
            r,
            inv_window,
        );

        blur_horizontal_border_tail(s0, d0, a0, width, r_i64, last, inner_end, inv_window);
        blur_horizontal_border_tail(s1, d1, a1, width, r_i64, last, inner_end, inv_window);
        blur_horizontal_border_tail(s2, d2, a2, width, r_i64, last, inner_end, inv_window);
        blur_horizontal_border_tail(s3, d3, a3, width, r_i64, last, inner_end, inv_window);
        ry += 4;
    }
    while ry < rows {
        let s = &src_band[ry * row_len..(ry + 1) * row_len];
        let d = &mut out_band[ry * row_len..(ry + 1) * row_len];
        let mut acc =
            blur_horizontal_border_init(s, d, width, r_i64, last, inner_start, inv_window);
        crate::simd::blur_horizontal_interior(
            s,
            d,
            &mut acc,
            inner_start,
            inner_end,
            r,
            inv_window,
        );
        blur_horizontal_border_tail(s, d, acc, width, r_i64, last, inner_end, inv_window);
        ry += 1;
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

#[cfg(test)]
fn convolve_horizontal_serial(buffer: &mut Buffer, kernel: &[f32], radius: i32) {
    let width = buffer.width() as usize;
    if width == 0 || buffer.height() == 0 {
        return;
    }
    convolve_horizontal_band(buffer.pixels_mut(), width, kernel, radius);
}

fn convolve_horizontal_row_into(
    out_row: &mut [f32],
    src_row: &[f32],
    width: usize,
    kernel: &[f32],
    r_usize: usize,
) {
    let inner_start = r_usize.min(width);
    let inner_end = width.saturating_sub(r_usize).max(inner_start);
    let inner_floats = (inner_end - inner_start) * 4;
    let center_w = kernel[r_usize];
    // Left & right borders: same symmetric accumulation order as the interior.
    for x in (0..inner_start).chain(inner_end..width) {
        let center = &src_row[x * 4..x * 4 + 4];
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
                acc[c] += (src_row[left * 4 + c] + src_row[right * 4 + c]) * weight;
            }
        }
        out_row[x * 4..x * 4 + 4].copy_from_slice(&acc);
    }
    if inner_floats > 0 {
        crate::simd::convolve_horizontal_interior(
            out_row,
            src_row,
            inner_start * 4,
            inner_floats,
            kernel,
            r_usize,
        );
    }
}

fn convolve_horizontal_band_into(
    out_band: &mut [f32],
    src_band: &[f32],
    width: usize,
    kernel: &[f32],
    radius: i32,
) {
    let row_len = width * 4;
    let rows = out_band.len() / row_len;
    let r_usize = radius.max(0) as usize;
    for r in 0..rows {
        let off = r * row_len;
        convolve_horizontal_row_into(
            &mut out_band[off..off + row_len],
            &src_band[off..off + row_len],
            width,
            kernel,
            r_usize,
        );
    }
}

#[cfg(test)]
fn convolve_horizontal_band(pixels: &mut [f32], width: usize, kernel: &[f32], radius: i32) {
    let row_len = width * 4;
    let rows = pixels.len() / row_len;
    let r_usize = radius.max(0) as usize;
    let mut snapshot = vec![0.0f32; row_len];
    for r in 0..rows {
        let off = r * row_len;
        snapshot.copy_from_slice(&pixels[off..off + row_len]);
        convolve_horizontal_row_into(
            &mut pixels[off..off + row_len],
            &snapshot,
            width,
            kernel,
            r_usize,
        );
    }
}

fn convolve_separable_ranges(
    buffer: &mut Buffer,
    kernel: &[f32],
    radius: i32,
    h_y0: usize,
    h_y1: usize,
    v_y0: usize,
    v_y1: usize,
) {
    let width = buffer.width() as usize;
    let height = buffer.height() as usize;
    let h_rows = h_y1.saturating_sub(h_y0);
    let v_rows = v_y1.saturating_sub(v_y0);
    if width == 0 || height == 0 || h_rows == 0 || v_rows == 0 {
        return;
    }
    thread_local! {
        static CONVOLVE_V_SCRATCH: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let row_len = width * 4;
    let total_floats = height * row_len;
    let mut snap_buf = CONVOLVE_V_SCRATCH.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if snap_buf.len() != total_floats {
        snap_buf.resize(total_floats, 0.0);
    }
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
    let mut snap_guard = ConvolveVScratchGuard(snap_buf);
    // Rows outside [h_y0, h_y1) in buffer are all zeros; zero the vertical margin in snap_buf.
    if h_y0 > 0 {
        let z0 = v_y0.saturating_sub(radius.max(0) as usize);
        snap_guard.0[z0 * row_len..h_y0 * row_len].fill(0.0);
    }
    if h_y1 < height {
        let z1 = (v_y1 + radius.max(0) as usize).min(height);
        snap_guard.0[h_y1 * row_len..z1 * row_len].fill(0.0);
    }
    // Pass 1: horizontal convolution directly buffer -> snap_buf (zero full-frame copy).
    {
        let src_all: &[f32] = buffer.pixels();
        parallel_row_bands(
            &mut snap_guard.0[h_y0 * row_len..h_y1 * row_len],
            width,
            h_rows,
            |rel_y, out_band| {
                let src_off = (h_y0 + rel_y) * row_len;
                convolve_horizontal_band_into(
                    out_band,
                    &src_all[src_off..src_off + out_band.len()],
                    width,
                    kernel,
                    radius,
                );
            },
        );
    }
    // Pass 2: vertical convolution snap_buf -> buffer.
    let snapshot: &[f32] = &snap_guard.0;
    parallel_row_bands(
        &mut buffer.pixels_mut()[v_y0 * row_len..v_y1 * row_len],
        width,
        v_rows,
        |rel_y, band| {
            convolve_vertical_band(band, snapshot, width, height, v_y0 + rel_y, kernel, radius);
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
    let row_len = width * 4;
    let rows = out_pixels.len() / row_len;
    let r_usize = radius.max(0) as usize;
    for r in 0..rows {
        let y = row_start + r;
        let out_row = &mut out_pixels[r * row_len..(r + 1) * row_len];
        crate::simd::convolve_vertical_row(out_row, snapshot, row_len, height, y, kernel, r_usize);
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
        crate::simd::relief_extract_heights_row(px_band, out_band, is_alpha_height);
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
            crate::simd::relief_apply_row(
                row_u, row_c, row_d, dst_mid, half_gain, lx, ly, strength,
            );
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
#[path = "filter_tests.rs"]
mod filter_tests;
