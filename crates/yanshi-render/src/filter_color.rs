use super::parallel_row_bands;
use crate::buffer::Buffer;
#[cfg(test)]
use crate::color::srgb_decode_extended_fast;
use crate::color::{linear_to_srgb, srgb_to_linear, SRGB_ENCODE_LUT_SIZE};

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
pub(super) fn soft_knee_gap(ratio: f32) -> f32 {
    if ratio <= SHADOWS_HIGHLIGHTS_KNEE_R0 {
        ratio
    } else {
        let excess = ratio - SHADOWS_HIGHLIGHTS_KNEE_R0;
        let span = SHADOWS_HIGHLIGHTS_KNEE_GMAX - SHADOWS_HIGHLIGHTS_KNEE_R0;
        SHADOWS_HIGHLIGHTS_KNEE_R0 + (excess * span) / (excess + span)
    }
}

#[cfg(test)]
pub(super) const SHADOWS_HIGHLIGHTS_MAGENTA_M0: f32 = 0.005;

#[cfg(test)]
#[inline(always)]
pub(super) fn magenta_gap_factor(m: f32) -> f32 {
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
pub(super) fn toward(amount: f32, weight: f32, value: f32) -> f32 {
    let room = if amount >= 0.0 { 1.0 - value } else { value };
    amount * weight * room * 0.5
}

/// **可选颜色**的 9 个色类名（参数 `adjust` 的键；工具层校验与渲染层共用 ⇒ 只此一处 ✓）。
pub const SELECTIVE_COLOR_RANGES: [&str; 9] = [
    "reds", "yellows", "greens", "cyans", "blues", "magentas", "whites", "neutrals", "blacks",
];

pub(super) const SRGB_TO_PROPHOTO: [[f32; 3]; 3] = [
    [0.529_201, 0.330_110, 0.140_653],
    [0.098_394, 0.873_509, 0.028_148],
    [0.016_861, 0.117_561, 0.864_617],
];

#[cfg(test)]
pub(super) fn mat3_apply(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

pub(super) fn mat3_inverse(m: &[[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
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
pub(super) fn melissa_encode(color: [f32; 3]) -> [f32; 3] {
    let pp = mat3_apply(&SRGB_TO_PROPHOTO, color);
    [
        crate::color::srgb_encode_extended_fast(pp[0]),
        crate::color::srgb_encode_extended_fast(pp[1]),
        crate::color::srgb_encode_extended_fast(pp[2]),
    ]
}

#[cfg(test)]
pub(super) fn melissa_decode(d: [f32; 3], inverse: &[[f32; 3]; 3]) -> [f32; 3] {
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
pub(super) fn selective_weights(d: [f32; 3]) -> [f32; 9] {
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
pub(super) fn selective_apply_display_masked(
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
pub(super) fn selective_apply_display(d: [f32; 3], ranges: &[[f32; 4]; 9]) -> [f32; 3] {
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
pub(super) fn rgb_to_cmyk(color: [f32; 3]) -> [f32; 4] {
    rgb_to_cmyk_with_max(color, color[0].max(color[1]).max(color[2]))
}

#[cfg(test)]
#[inline(always)]
pub(super) fn rgb_to_cmyk_with_max(color: [f32; 3], max: f32) -> [f32; 4] {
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
pub(super) fn cmyk_to_rgb_display(cmyk: [f32; 4]) -> [f32; 3] {
    let keep = 1.0 - cmyk[3];
    [
        (1.0 - cmyk[0]) * keep,
        (1.0 - cmyk[1]) * keep,
        (1.0 - cmyk[2]) * keep,
    ]
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
fn color_lut_gpu_cache() -> &'static std::sync::OnceLock<Option<yanshi_gpu::color_lut::ColorLutGpu>>
{
    static CACHE: std::sync::OnceLock<Option<yanshi_gpu::color_lut::ColorLutGpu>> =
        std::sync::OnceLock::new();
    &CACHE
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
fn try_color_lut_gpu(buffer: &mut Buffer, size: u32, table: &[f32]) -> bool {
    let pixel_count = (buffer.width() as usize).saturating_mul(buffer.height() as usize);
    let gpu = color_lut_gpu_cache()
        .get_or_init(|| yanshi_gpu::color_lut::ColorLutGpu::new().ok())
        .as_ref();
    let Some(gpu) = gpu else {
        return false;
    };
    let min_px = if yanshi_gpu::spectral::allow_software_from_env() {
        1
    } else {
        yanshi_gpu::color_lut::color_lut_min_pixels(gpu.device_class())
    };
    if pixel_count < min_px {
        return false;
    }
    gpu.apply_color_lut(buffer.pixels_mut(), size, table)
        .is_ok()
}

/// **颜色 LUT**（纯函数 ✓，不碰文件系统）：`table` 为 `size³ × 3` 扁平表；
/// 启用 `gpu` feature 且存在硬件 GPU 且像素量达标时自动走 WebGPU Compute Shader，否则无缝回退 CPU SIMD 多线程管线。
pub fn color_lut(buffer: &mut Buffer, size: u32, table: &[f32]) {
    let size_usize = size as usize;
    if size_usize < 2 || table.len() != size_usize * size_usize * size_usize * 3 {
        return;
    }
    #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
    if try_color_lut_gpu(buffer, size, table) {
        return;
    }
    let (w, h) = (buffer.width() as usize, buffer.height() as usize);
    parallel_row_bands(buffer.pixels_mut(), w, h, |_, band| {
        crate::simd::color_lut_row(band, table, size_usize);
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
pub(super) fn hsl_decompose(color: &[f32; 3]) -> (f32, f32, f32) {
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
pub(super) fn hsl_compose(h: f32, s: f32, l: f32) -> [f32; 3] {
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

/// 为 GPU 显存滤镜链构造 3×1025 平坦渐变映射 LUT（依次为 R/G/B 各 1025 项）。
#[cfg(feature = "gpu")]
pub(crate) fn build_gradient_map_lut(stops: &[(f32, [f32; 3])]) -> Vec<f32> {
    const LUT_N: usize = 1025;
    let fallback = [(0.0, [0.0, 0.0, 0.0]), (1.0, [1.0, 1.0, 1.0])];
    let stops: &[(f32, [f32; 3])] = if stops.len() >= 2 { stops } else { &fallback };
    let mut out = vec![0.0f32; LUT_N * 3];
    let inv = 1.0 / (LUT_N - 1) as f32;
    for i in 0..LUT_N {
        let c = gradient_sample(stops, i as f32 * inv);
        out[i] = c[0];
        out[LUT_N + i] = c[1];
        out[LUT_N * 2 + i] = c[2];
    }
    out
}

/// 为 GPU 显存滤镜链构造 4097 项单调三次曲线 LUT。
#[cfg(feature = "gpu")]
pub(crate) fn build_curves_lut(points: &[(f32, f32)]) -> Option<Vec<f32>> {
    if points.len() < 2 {
        return None;
    }
    let curve = MonotoneCurve::new(points);
    let inv = 1.0 / (SRGB_ENCODE_LUT_SIZE - 1) as f32;
    Some(
        (0..SRGB_ENCODE_LUT_SIZE)
            .map(|i| curve.eval(i as f32 * inv))
            .collect(),
    )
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

#[cfg(all(test, feature = "gpu", not(target_arch = "wasm32")))]
mod color_lut_gpu_tests {
    use super::*;

    #[test]
    fn color_lut_gpu_matches_cpu_simd_path() {
        let gpu = match yanshi_gpu::color_lut::ColorLutGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过 color_lut GPU 一致性测试: {e}");
                return;
            }
        };
        let size = 9usize;
        let mut table = Vec::with_capacity(size * size * size * 3);
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let rf = r as f32 / (size - 1) as f32;
                    let gf = g as f32 / (size - 1) as f32;
                    let bf = b as f32 / (size - 1) as f32;
                    table.push((rf * 0.88 + 0.08 * gf).clamp(0.0, 1.0));
                    table.push((gf * 0.94 + 0.03 * bf).clamp(0.0, 1.0));
                    table.push((bf * 0.82 + 0.06 * rf).clamp(0.0, 1.0));
                }
            }
        }
        let mut buf_cpu = Buffer::new(0, 0, 64, 32);
        for (idx, px) in buf_cpu.pixels_mut().chunks_exact_mut(4).enumerate() {
            let a = match idx % 6 {
                0 => 0.0,
                1 => 1.0,
                _ => ((idx % 9) as f32 + 1.0) / 10.0,
            };
            px[0] = ((idx * 29) % 256) as f32 / 255.0 * a;
            px[1] = ((idx * 61) % 256) as f32 / 255.0 * a;
            px[2] = ((idx * 97) % 256) as f32 / 255.0 * a;
            px[3] = a;
        }
        let mut buf_gpu = buf_cpu.clone();

        // CPU SIMD 基准
        let (w, h) = (buf_cpu.width() as usize, buf_cpu.height() as usize);
        parallel_row_bands(buf_cpu.pixels_mut(), w, h, |_, band| {
            crate::simd::color_lut_row(band, &table, size);
        });
        // GPU Compute
        gpu.apply_color_lut(buf_gpu.pixels_mut(), size as u32, &table)
            .expect("GPU 3D LUT failed");

        let max_err = buf_cpu
            .pixels()
            .iter()
            .zip(buf_gpu.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-5,
            "yanshi-render color_lut GPU vs CPU SIMD mismatch: max_err={max_err}"
        );
    }
}
