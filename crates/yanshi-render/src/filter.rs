//! 调整与滤镜内核（设计文档 4.2 / 6.1）。

use crate::buffer::Buffer;
use crate::color::{linear_to_srgb, srgb_to_linear};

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

#[path = "filter_color.rs"]
mod filter_color;
#[allow(unused_imports)]
pub use filter_color::{
    black_and_white, black_and_white_with_ranges, brightness_contrast, channel_mixer,
    color_balance, color_lut, curves, exposure, film_grain, gradient_map, hsl, hsl_with_ranges,
    invert, levels, levels_channel, posterize, red_eye, saturation, selective_color,
    shadows_highlights, split_toning, vibrance, white_balance, HslRangeOffset, HSL_RANGE_NAMES,
    SELECTIVE_COLOR_RANGES,
};
#[cfg(test)]
#[allow(unused_imports)]
use filter_color::{
    cmyk_to_rgb_display, hsl_compose, hsl_decompose, magenta_gap_factor, mat3_apply, mat3_inverse,
    melissa_decode, melissa_encode, rgb_to_cmyk, rgb_to_cmyk_with_max, selective_apply_display,
    selective_apply_display_masked, selective_weights, soft_knee_gap, toward,
    SHADOWS_HIGHLIGHTS_MAGENTA_M0, SRGB_TO_PROPHOTO,
};

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(crate) fn spatial_blur_gpu_cache(
) -> &'static std::sync::OnceLock<Option<yanshi_gpu::spatial_blur::SpatialBlurGpu>> {
    static CACHE: std::sync::OnceLock<Option<yanshi_gpu::spatial_blur::SpatialBlurGpu>> =
        std::sync::OnceLock::new();
    &CACHE
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
fn try_motion_blur_gpu(buffer: &mut Buffer, distance: f32, dx: f32, dy: f32, samples: u32) -> bool {
    let pixel_count = (buffer.width() as usize).saturating_mul(buffer.height() as usize);
    let gpu = spatial_blur_gpu_cache()
        .get_or_init(|| yanshi_gpu::spatial_blur::SpatialBlurGpu::new().ok())
        .as_ref();
    let Some(gpu) = gpu else {
        return false;
    };
    let min_px = if yanshi_gpu::spectral::allow_software_from_env() {
        1
    } else {
        yanshi_gpu::spatial_blur::spatial_blur_min_pixels(gpu.device_class())
    };
    if pixel_count < min_px {
        return false;
    }
    let (w, h) = (buffer.width(), buffer.height());
    gpu.apply_motion_blur(buffer.pixels_mut(), w, h, distance, dx, dy, samples)
        .is_ok()
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
fn try_radial_blur_gpu(
    buffer: &mut Buffer,
    cx: f32,
    cy: f32,
    samples: u32,
    step_t: f32,
    inv_n: f32,
) -> bool {
    let pixel_count = (buffer.width() as usize).saturating_mul(buffer.height() as usize);
    let gpu = spatial_blur_gpu_cache()
        .get_or_init(|| yanshi_gpu::spatial_blur::SpatialBlurGpu::new().ok())
        .as_ref();
    let Some(gpu) = gpu else {
        return false;
    };
    let min_px = if yanshi_gpu::spectral::allow_software_from_env() {
        1
    } else {
        yanshi_gpu::spatial_blur::spatial_blur_min_pixels(gpu.device_class())
    };
    if pixel_count < min_px {
        return false;
    }
    let (w, h) = (buffer.width(), buffer.height());
    gpu.apply_radial_blur(buffer.pixels_mut(), w, h, cx, cy, samples, step_t, inv_n)
        .is_ok()
}

/// 动感模糊：沿给定角度按 `samples` 个采样点平均（预乘空间平均，边界按 clamp 复制）；
/// 启用 `gpu` feature 且存在硬件 GPU 且像素量达标时自动走 WebGPU Compute Shader，否则无缝回退 CPU SIMD 多线程管线。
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
    let radians = angle_degrees.to_radians();
    let (dx, dy) = (libm::cosf(radians), libm::sinf(radians));
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    if try_motion_blur_gpu(buffer, distance, dx, dy, samples) {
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
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    if let Some(gpu) = spatial_blur_gpu_cache()
        .get_or_init(|| yanshi_gpu::spatial_blur::SpatialBlurGpu::new().ok())
    {
        let (bw, bh) = (buffer.width(), buffer.height());
        if w.saturating_mul(h)
            >= yanshi_gpu::spatial_blur::spatial_blur_min_pixels(gpu.device_class())
            && gpu
                .apply_sharpen(buffer.pixels_mut(), bw, bh, amount, radius.clamp(1, 8))
                .is_ok()
        {
            return;
        }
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
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    if let Some(gpu) = spatial_blur_gpu_cache()
        .get_or_init(|| yanshi_gpu::spatial_blur::SpatialBlurGpu::new().ok())
    {
        let (bw, bh) = (buffer.width(), buffer.height());
        if (bw as usize).saturating_mul(bh as usize)
            >= yanshi_gpu::spatial_blur::spatial_blur_min_pixels(gpu.device_class())
            && gpu
                .apply_glow(
                    buffer.pixels_mut(),
                    bw,
                    bh,
                    threshold,
                    radius.clamp(1, 64),
                    intensity,
                )
                .is_ok()
        {
            return;
        }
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
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    if let Some(gpu) = spatial_blur_gpu_cache()
        .get_or_init(|| yanshi_gpu::spatial_blur::SpatialBlurGpu::new().ok())
    {
        let (bw, bh) = (buffer.width(), buffer.height());
        if w.saturating_mul(h)
            >= yanshi_gpu::spatial_blur::spatial_blur_min_pixels(gpu.device_class())
            && gpu
                .apply_high_pass(buffer.pixels_mut(), bw, bh, radius.clamp(1, 32))
                .is_ok()
        {
            return;
        }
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

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
fn try_edge_detect_gpu(buffer: &mut Buffer, strength: f32) -> bool {
    let pixel_count = (buffer.width() as usize).saturating_mul(buffer.height() as usize);
    let gpu = spatial_blur_gpu_cache()
        .get_or_init(|| yanshi_gpu::spatial_blur::SpatialBlurGpu::new().ok())
        .as_ref();
    let Some(gpu) = gpu else {
        return false;
    };
    let min_px = if yanshi_gpu::spectral::allow_software_from_env() {
        1
    } else {
        yanshi_gpu::spatial_blur::spatial_blur_min_pixels(gpu.device_class())
    };
    if pixel_count < min_px {
        return false;
    }
    let (w, h) = (buffer.width(), buffer.height());
    gpu.apply_edge_detect(buffer.pixels_mut(), w, h, strength)
        .is_ok()
}

/// 边缘检测（FG-07）：3×3 Sobel 亮度梯度幅值；
/// 启用 `gpu` feature 且存在硬件 GPU 且像素量达标时自动走 WebGPU Compute Shader，否则无缝回退 CPU SIMD 多线程管线。
pub fn edge_detect(buffer: &mut Buffer, strength: f32) {
    let strength = strength.clamp(0.0, 8.0);
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w < 2 || h < 2 || strength <= 0.0 {
        return;
    }
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    if try_edge_detect_gpu(buffer, strength) {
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

/// 径向缩放模糊（FG-07）：沿画布中心射线方向均匀采样平均；
/// 启用 `gpu` feature 且存在硬件 GPU 且像素量达标时自动走 WebGPU Compute Shader，否则无缝回退 CPU SIMD 多线程管线。
pub fn radial_blur(buffer: &mut Buffer, strength: f32, samples: u32, canvas: (f64, f64)) {
    let strength = strength.clamp(0.0, 1.0);
    let samples = samples.clamp(2, 32) as usize;
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    if w == 0 || h == 0 || strength <= 0.0 {
        return;
    }
    let origin = buffer.bbox();
    let cx = (canvas.0 * 0.5 - origin.x) as f32;
    let cy = (canvas.1 * 0.5 - origin.y) as f32;
    let inv_n = 1.0 / samples as f32;
    let step_t = inv_n * strength;
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    if try_radial_blur_gpu(buffer, cx, cy, samples as u32, step_t, inv_n) {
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
                    let partials: Option<Vec<AtmBuckets>> = std::thread::scope(|scope| {
                        let handles: Vec<_> = active
                            .chunks(chunk_bytes)
                            .map(|c| scope.spawn(move || accumulate_atm_buckets(c)))
                            .collect();
                        handles.into_iter().map(|h| h.join().ok()).collect()
                    });
                    partials.map(|partials| {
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
                        merged
                    })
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

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[allow(clippy::too_many_arguments)]
fn try_vignette_gpu(
    buffer: &mut Buffer,
    origin_minus_cx: f32,
    origin_minus_cy: f32,
    inv_max: f32,
    radius: f32,
    inv_soft: f32,
    strength: f32,
) -> bool {
    let gpu = match spatial_blur_gpu_cache()
        .get_or_init(|| yanshi_gpu::spatial_blur::SpatialBlurGpu::new().ok())
    {
        Some(g) => g,
        None => return false,
    };
    let (w, h) = (buffer.width(), buffer.height());
    let total_px = (w as usize).saturating_mul(h as usize);
    if total_px < yanshi_gpu::spatial_blur::spatial_blur_min_pixels(gpu.device_class()) {
        return false;
    }
    gpu.apply_vignette(
        buffer.pixels_mut(),
        w,
        h,
        origin_minus_cx,
        origin_minus_cy,
        inv_max,
        radius,
        inv_soft,
        strength,
    )
    .is_ok()
}

#[cfg(not(feature = "gpu"))]
#[allow(clippy::too_many_arguments)]
fn try_vignette_gpu(
    _buffer: &mut Buffer,
    _origin_minus_cx: f32,
    _origin_minus_cy: f32,
    _inv_max: f32,
    _radius: f32,
    _inv_soft: f32,
    _strength: f32,
) -> bool {
    false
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
    if try_vignette_gpu(
        buffer,
        (origin.x - cx) as f32,
        (origin.y - cy) as f32,
        inv_max as f32,
        radius,
        inv_soft,
        strength,
    ) {
        return;
    }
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

#[path = "filter_blur.rs"]
mod filter_blur;
pub use filter_blur::*;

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

#[path = "filter_dispatch.rs"]
mod filter_dispatch;
use filter_dispatch::quad_param;
pub use filter_dispatch::{
    apply_adjustment, apply_filter, calibrate_primaries_matrix, relief, relief_with_height_source,
    HeightSource,
};
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(crate) use filter_dispatch::{
    extract_gpu_adjustment_chain_op, extract_gpu_chain_op, try_apply_filter_chain_gpu,
};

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

#[cfg(test)]
#[path = "filter_tests.rs"]
mod filter_tests;

#[cfg(all(test, feature = "gpu", not(target_arch = "wasm32")))]
mod spatial_blur_gpu_tests {
    use super::*;

    fn make_pattern_buffer(w: u32, h: u32) -> Buffer {
        let mut buf = Buffer::new(0, 0, w, h);
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let a = if (x + y) % 7 == 0 { 0.5 } else { 1.0 };
                let r = ((x * 13 + y * 5) % 256) as f32 / 255.0 * a;
                let g = ((x * 7 + y * 19) % 256) as f32 / 255.0 * a;
                let b = ((x * 23 + y * 11) % 256) as f32 / 255.0 * a;
                buf.pixels_mut()[idx] = r;
                buf.pixels_mut()[idx + 1] = g;
                buf.pixels_mut()[idx + 2] = b;
                buf.pixels_mut()[idx + 3] = a;
            }
        }
        buf
    }

    #[test]
    fn motion_blur_gpu_matches_cpu_simd_path() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过 motion_blur GPU 一致性测试: {e}");
                return;
            }
        };
        let (w, h) = (64u32, 48u32);
        let mut buf_cpu = make_pattern_buffer(w, h);
        let mut buf_gpu = buf_cpu.clone();

        let angle = 37.0f32;
        let distance = 11.5f32;
        let samples = 17u32;
        motion_blur(&mut buf_cpu, angle, distance, samples);

        let rad = angle.to_radians();
        gpu.apply_motion_blur(
            buf_gpu.pixels_mut(),
            w,
            h,
            distance,
            libm::cosf(rad),
            libm::sinf(rad),
            samples,
        )
        .expect("GPU motion_blur failed");

        let max_err = buf_cpu
            .pixels()
            .iter()
            .zip(buf_gpu.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-5,
            "motion_blur GPU vs CPU SIMD mismatch: max_err={max_err}"
        );
    }

    #[test]
    fn radial_blur_gpu_matches_cpu_simd_path() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过 radial_blur GPU 一致性测试: {e}");
                return;
            }
        };
        let (w, h) = (64u32, 48u32);
        let mut buf_cpu = make_pattern_buffer(w, h);
        let mut buf_gpu = buf_cpu.clone();

        let strength = 0.45f32;
        let samples = 14u32;
        let canvas = (w as f64, h as f64);
        radial_blur(&mut buf_cpu, strength, samples, canvas);

        let inv_n = 1.0 / samples as f32;
        let step_t = inv_n * strength;
        gpu.apply_radial_blur(
            buf_gpu.pixels_mut(),
            w,
            h,
            w as f32 * 0.5,
            h as f32 * 0.5,
            samples,
            step_t,
            inv_n,
        )
        .expect("GPU radial_blur failed");

        let max_err = buf_cpu
            .pixels()
            .iter()
            .zip(buf_gpu.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-5,
            "radial_blur GPU vs CPU SIMD mismatch: max_err={max_err}"
        );
    }

    #[test]
    fn edge_detect_gpu_matches_cpu_simd_path() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过 edge_detect GPU 一致性测试: {e}");
                return;
            }
        };
        let (w, h) = (64u32, 48u32);
        let mut buf_cpu = make_pattern_buffer(w, h);
        let mut buf_gpu = buf_cpu.clone();

        edge_detect(&mut buf_cpu, 2.2);
        gpu.apply_edge_detect(buf_gpu.pixels_mut(), w, h, 2.2)
            .expect("GPU edge_detect failed");

        let max_err = buf_cpu
            .pixels()
            .iter()
            .zip(buf_gpu.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-5,
            "edge_detect GPU vs CPU SIMD mismatch: max_err={max_err}"
        );
    }

    #[test]
    fn vignette_gpu_matches_cpu() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过 vignette 对比测试: {e}");
                return;
            }
        };
        let (w, h) = (64u32, 48u32);
        let mut cpu_buf = Buffer::new(12, 8, w, h);
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let px = cpu_buf.pixels_mut();
                let a = if (x + y) % 13 == 0 {
                    0.0
                } else {
                    0.4 + 0.6 * (x as f32 / w as f32)
                };
                px[idx] = (0.15 + 0.8 * (x as f32 / w as f32)) * a;
                px[idx + 1] = (0.1 + 0.85 * (y as f32 / h as f32)) * a;
                px[idx + 2] = 0.5 * a;
                px[idx + 3] = a;
            }
        }
        let mut gpu_buf = cpu_buf.clone();
        let canvas = (96.0f64, 72.0f64);
        vignette(&mut cpu_buf, 0.75, 0.35, 0.45, canvas);

        let (cx, cy) = (canvas.0 / 2.0, canvas.1 / 2.0);
        let inv_max = (1.0 / (cx * cx + cy * cy).sqrt().max(1e-3)) as f32;
        gpu.apply_vignette(
            gpu_buf.pixels_mut(),
            w,
            h,
            (12.0 - cx) as f32,
            (8.0 - cy) as f32,
            inv_max,
            0.35,
            1.0 / 0.45,
            0.75,
        )
        .expect("GPU vignette failed");

        let max_diff = cpu_buf
            .pixels()
            .iter()
            .zip(gpu_buf.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_diff < 1e-4, "vignette GPU vs CPU 偏差过大: {max_diff}");
    }
}
