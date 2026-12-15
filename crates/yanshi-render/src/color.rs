//! 色彩空间与 alpha 表示（设计文档 6.1）。

/// 线性光、预乘 alpha 的 RGBA 像素。
pub type LinearRgba = [f32; 4];

/// sRGB 传递函数的逆（字节 → 线性光，输入归一化到 `[0, 1]`）。
pub fn srgb_to_linear(value: f32) -> f32 {
    let v = value.clamp(0.0, 1.0);
    if v <= 0.040_45 {
        v / 12.92
    } else {
        libm::powf((v + 0.055) / 1.055, 2.4)
    }
}

/// 线性光 → sRGB 传递函数（输入 `[0, 1]`）。
pub fn linear_to_srgb(value: f32) -> f32 {
    let v = value.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * libm::powf(v, 1.0 / 2.4) - 0.055
    }
}

/// **扩展（保符号）sRGB 编码**：线性 → 显示，定义域为全体实数。
pub fn srgb_encode_extended(value: f32) -> f32 {
    if value < 0.0 {
        -srgb_encode_extended(-value)
    } else if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * libm::powf(value, 1.0 / 2.4) - 0.055
    }
}

/// **扩展（保符号）sRGB 解码**：[`srgb_encode_extended`] 的逆。
pub fn srgb_decode_extended(value: f32) -> f32 {
    if value < 0.0 {
        -srgb_decode_extended(-value)
    } else if value <= 0.040_45 {
        value / 12.92
    } else {
        libm::powf((value + 0.055) / 1.055, 2.4)
    }
}

const SRGB_DECODE_LUT_SIZE: usize = 256;

fn srgb_decode_lut() -> &'static [f32; SRGB_DECODE_LUT_SIZE] {
    static LUT: std::sync::OnceLock<[f32; SRGB_DECODE_LUT_SIZE]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0f32; SRGB_DECODE_LUT_SIZE];
        for (index, slot) in table.iter_mut().enumerate() {
            *slot = srgb_to_linear(index as f32 / 255.0);
        }
        table
    })
}

const SRGB_DECODE_FIX15_LUT_SIZE: usize = 32641;

fn srgb_decode_fix15_lut() -> &'static [f32; SRGB_DECODE_FIX15_LUT_SIZE] {
    static LUT: std::sync::OnceLock<[f32; SRGB_DECODE_FIX15_LUT_SIZE]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0f32; SRGB_DECODE_FIX15_LUT_SIZE];
        for (index, slot) in table.iter_mut().enumerate() {
            *slot = srgb_to_linear(index as f32 / 32640.0);
        }
        table
    })
}

/// **取出 fix15 解码查表**（供逐像素循环**只取一次**）。
pub fn srgb_decode_fix15_table() -> &'static [f32; SRGB_DECODE_FIX15_LUT_SIZE] {
    srgb_decode_fix15_lut()
}

/// 用**已取好的表**做一次 fix15 解码（与 `srgb_to_linear(value as f32 / 32640.0)` 逐位一致）。
#[inline]
pub fn decode_fix15_with_table(table: &[f32; SRGB_DECODE_FIX15_LUT_SIZE], value: u16) -> f32 {
    table[(value as usize).min(SRGB_DECODE_FIX15_LUT_SIZE - 1)]
}

/// 字节 → 线性光分量（查 [`srgb_decode_lut`]；**逐位等于** `srgb_to_linear(byte as f32 / 255.0)`）。
pub fn byte_to_linear(byte: u8) -> f32 {
    srgb_decode_lut()[byte as usize]
}

/// **取出解码查表**（供逐像素循环**只取一次**）。
pub fn srgb_decode_table() -> &'static [f32; SRGB_DECODE_LUT_SIZE] {
    srgb_decode_lut()
}

/// 用**已取好的表**做一次解码（与 [`byte_to_linear`] 逐位一致，只是省掉取表）。
#[inline]
pub fn decode_with_table(table: &[f32; SRGB_DECODE_LUT_SIZE], byte: u8) -> f32 {
    table[byte as usize]
}

/// 用**已取好的表**做一次 u8x4 → 线性预乘（与 [`u8x4_to_linear_premul`] 逐位一致）。
#[inline]
pub fn u8x4_to_linear_premul_with_table(
    table: &[f32; SRGB_DECODE_LUT_SIZE],
    pixel: [u8; 4],
) -> LinearRgba {
    let alpha = pixel[3] as f32 / 255.0;
    [
        table[pixel[0] as usize] * alpha,
        table[pixel[1] as usize] * alpha,
        table[pixel[2] as usize] * alpha,
        alpha,
    ]
}

/// 显示编码用的 sRGB 查找表（**仅用于显示/预览/缩略图等输出编码**）。
pub const SRGB_ENCODE_LUT_SIZE: usize = 4097;

fn srgb_encode_lut() -> &'static [f32; SRGB_ENCODE_LUT_SIZE] {
    static LUT: std::sync::OnceLock<[f32; SRGB_ENCODE_LUT_SIZE]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0f32; SRGB_ENCODE_LUT_SIZE];
        for (index, slot) in table.iter_mut().enumerate() {
            let linear = index as f32 / (SRGB_ENCODE_LUT_SIZE - 1) as f32;
            *slot = linear_to_srgb(linear);
        }
        table
    })
}

/// 查表版 sRGB 编码（显示路径；误差 ≤1 LSB，见 [`srgb_encode_lut`]）。
pub fn linear_to_srgb_fast(value: f32) -> f32 {
    let clamped = value.clamp(0.0, 1.0);
    let index = (clamped * (SRGB_ENCODE_LUT_SIZE - 1) as f32).round() as usize;
    srgb_encode_lut()[index.min(SRGB_ENCODE_LUT_SIZE - 1)]
}

/// 线性光分量 → 字节（四舍五入到最近整数）。
pub fn linear_to_byte(value: f32) -> u8 {
    (linear_to_srgb_fast(value) * 255.0 + 0.5)
        .floor()
        .clamp(0.0, 255.0) as u8
}

/// 精确版（逐次 `powf`），供对精度敏感的路径与对照测试使用。
pub fn linear_to_byte_exact(value: f32) -> u8 {
    (linear_to_srgb(value) * 255.0 + 0.5)
        .floor()
        .clamp(0.0, 255.0) as u8
}

/// u8 RGBA（直通 alpha，显示空间）→ 线性光预乘像素。
pub fn u8x4_to_linear_premul(pixel: [u8; 4]) -> LinearRgba {
    let alpha = pixel[3] as f32 / 255.0;
    [
        byte_to_linear(pixel[0]) * alpha,
        byte_to_linear(pixel[1]) * alpha,
        byte_to_linear(pixel[2]) * alpha,
        alpha,
    ]
}

/// **取出显示编码查表** ✓（供逐像素循环**只取一次** ✓）。
pub fn srgb_encode_table() -> &'static [f32; SRGB_ENCODE_LUT_SIZE] {
    srgb_encode_lut()
}

fn srgb_decode_f32_lut() -> &'static [f32; SRGB_ENCODE_LUT_SIZE] {
    static LUT: std::sync::OnceLock<[f32; SRGB_ENCODE_LUT_SIZE]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0f32; SRGB_ENCODE_LUT_SIZE];
        for (i, slot) in table.iter_mut().enumerate() {
            *slot = srgb_to_linear(i as f32 / (SRGB_ENCODE_LUT_SIZE - 1) as f32);
        }
        table
    })
}

/// Public accessor for the 4097-entry sRGB decode f32 LUT (for hoisting out of tight loops).
pub fn srgb_decode_f32_table() -> &'static [f32; SRGB_ENCODE_LUT_SIZE] {
    srgb_decode_f32_lut()
}

/// Degree-7 Chebyshev polynomial sRGB encode on `[0.0031308, 1.0]` in `t = v^(1/4)`.
/// Max absolute error across `[0, 1]` is `5.10e-7` (60× tighter than 4097-entry LUT),
/// zero memory loads, zero L1 cache footprint, 100% deterministic IEEE-754 arithmetic.
#[inline(always)]
pub fn srgb_encode_unit_poly(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        return value * 12.92;
    }
    if value == 1.0 {
        return 1.0;
    }
    let t = value.sqrt().sqrt();
    let p = -0.067_992_26_f32;
    let p = p * t + 0.358_946_38_f32;
    let p = p * t - 0.833_786_55_f32;
    let p = p * t + 1.146_515_f32;
    let p = p * t - 1.120_849_3_f32;
    let p = p * t + 1.450_242_f32;
    let p = p * t + 0.125_506_09_f32;
    p * t - 0.058_581_68_f32
}

/// Degree-5 Chebyshev polynomial sRGB decode on `[0.04045, 1.0]` via `u^2 * P_5(u^(1/4))`,
/// where `u = (v + 0.055) / 1.055`. Max absolute error across `[0, 1]` is `5.52e-7`
/// (`1.06e-9` near `0.05`), zero memory loads, zero L1 cache footprint, 100% deterministic IEEE-754.
#[inline(always)]
pub fn srgb_decode_unit_poly(value: f32) -> f32 {
    if value <= 0.040_45 {
        return value * (1.0 / 12.92);
    }
    if value == 1.0 {
        return 1.0;
    }
    let u = (value + 0.055) * (1.0 / 1.055);
    let t = u.sqrt().sqrt();
    let p = -0.027_101_511_f32;
    let p = p * t + 0.147_810_01_f32;
    let p = p * t - 0.386_835_16_f32;
    let p = p * t + 1.024_366_9_f32;
    let p = p * t + 0.256_027_37_f32;
    let p = p * t - 0.014_267_676_5_f32;
    (u * u) * p
}

/// Fast polynomial sRGB encode on `[0, 1]` (exact `srgb_encode_extended` outside `[0, 1]`).
#[inline(always)]
pub fn srgb_encode_extended_fast_with_table(
    _table: &[f32; SRGB_ENCODE_LUT_SIZE],
    value: f32,
) -> f32 {
    if !(0.0..=1.0).contains(&value) {
        return srgb_encode_extended(value);
    }
    srgb_encode_unit_poly(value)
}

/// Fast polynomial sRGB decode on `[0, 1]` (exact `srgb_decode_extended` outside `[0, 1]`).
#[inline(always)]
pub fn srgb_decode_extended_fast_with_table(
    _table: &[f32; SRGB_ENCODE_LUT_SIZE],
    value: f32,
) -> f32 {
    if !(0.0..=1.0).contains(&value) {
        return srgb_decode_extended(value);
    }
    srgb_decode_unit_poly(value)
}

/// Fast linear-interpolated sRGB encode on `[0, 1]` (exact `srgb_encode_extended` outside `[0, 1]`).
#[inline(always)]
pub fn srgb_encode_extended_fast(value: f32) -> f32 {
    srgb_encode_extended_fast_with_table(srgb_encode_lut(), value)
}

/// Fast linear-interpolated sRGB decode on `[0, 1]` (exact `srgb_decode_extended` outside `[0, 1]`).
#[inline(always)]
pub fn srgb_decode_extended_fast(value: f32) -> f32 {
    srgb_decode_extended_fast_with_table(srgb_decode_f32_lut(), value)
}

/// Direct `[u8; 4097]` sRGB encode LUT (4 KiB, L1-resident).
pub fn srgb_encode_u8_table() -> &'static [u8; SRGB_ENCODE_LUT_SIZE] {
    static LUT: std::sync::OnceLock<[u8; SRGB_ENCODE_LUT_SIZE]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let ftable = srgb_encode_lut();
        let mut out = [0u8; SRGB_ENCODE_LUT_SIZE];
        for (dst, &v) in out.iter_mut().zip(ftable.iter()) {
            *dst = (v * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8;
        }
        out
    })
}

/// Fast LUT encode directly to `u8` without `roundf`/`floorf` libm calls.
#[inline(always)]
pub fn encode_u8_with_table(table: &[u8; SRGB_ENCODE_LUT_SIZE], value: f32) -> u8 {
    let clamped = value.clamp(0.0, 1.0);
    let index = (clamped * (SRGB_ENCODE_LUT_SIZE - 1) as f32 + 0.5) as usize;
    table[index.min(SRGB_ENCODE_LUT_SIZE - 1)]
}

/// 用**已取好的表**做一次编码 ✓（与 [`linear_to_srgb_fast`] 逐位一致 ✓，只是省掉取表 ✓）。
#[inline(always)]
pub fn encode_with_table(table: &[f32; SRGB_ENCODE_LUT_SIZE], value: f32) -> f32 {
    let clamped = value.clamp(0.0, 1.0);
    let index = (clamped * (SRGB_ENCODE_LUT_SIZE - 1) as f32 + 0.5) as usize;
    table[index.min(SRGB_ENCODE_LUT_SIZE - 1)]
}

/// 线性光预乘像素 → u8 RGBA（直通 alpha，显示空间）。
#[inline]
pub fn linear_premul_to_u8x4(pixel: LinearRgba) -> [u8; 4] {
    linear_premul_to_u8x4_u8lut(srgb_encode_u8_table(), pixel)
}

/// Fast `linear_premul_to_u8x4` using the 4 KiB `[u8; 4097]` LUT.
#[inline(always)]
pub fn linear_premul_to_u8x4_u8lut(
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    pixel: LinearRgba,
) -> [u8; 4] {
    let alpha = pixel[3].clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return [0, 0, 0, 0];
    }
    if alpha >= 1.0 {
        return [
            encode_u8_with_table(table, pixel[0]),
            encode_u8_with_table(table, pixel[1]),
            encode_u8_with_table(table, pixel[2]),
            255,
        ];
    }
    let inv_alpha = 1.0 / alpha;
    [
        encode_u8_with_table(table, pixel[0] * inv_alpha),
        encode_u8_with_table(table, pixel[1] * inv_alpha),
        encode_u8_with_table(table, pixel[2] * inv_alpha),
        (alpha * 255.0 + 0.5) as u8,
    ]
}

/// Fast background composite using the 4 KiB `[u8; 4097]` LUT.
#[inline(always)]
pub fn composite_over_linear_u8lut(
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    pixel: LinearRgba,
    bg: LinearRgba,
) -> [u8; 4] {
    let one_minus_alpha = 1.0 - pixel[3];
    linear_premul_to_u8x4_u8lut(
        table,
        [
            pixel[0] + bg[0] * one_minus_alpha,
            pixel[1] + bg[1] * one_minus_alpha,
            pixel[2] + bg[2] * one_minus_alpha,
            pixel[3] + bg[3] * one_minus_alpha,
        ],
    )
}

/// **带表版本** ✓：与 [`linear_premul_to_u8x4`] 逐位一致 ✓（同一套算式 ✓），
#[inline(always)]
pub fn linear_premul_to_u8x4_with(
    table: &[f32; SRGB_ENCODE_LUT_SIZE],
    pixel: LinearRgba,
) -> [u8; 4] {
    let alpha = pixel[3].clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return [0, 0, 0, 0];
    }
    let inv_alpha = 1.0 / alpha;
    let byte = |value: f32| (encode_with_table(table, value) * 255.0 + 0.5) as u8;
    [
        byte(pixel[0] * inv_alpha),
        byte(pixel[1] * inv_alpha),
        byte(pixel[2] * inv_alpha),
        (alpha * 255.0 + 0.5) as u8,
    ]
}

/// **带表版本**的背景合成 ✓（与 [`composite_over_linear`] 逐位一致 ✓）。
#[inline]
pub fn composite_over_linear_with(
    table: &[f32; SRGB_ENCODE_LUT_SIZE],
    pixel: LinearRgba,
    bg: LinearRgba,
) -> [u8; 4] {
    let one_minus_alpha = 1.0 - pixel[3];
    linear_premul_to_u8x4_with(
        table,
        [
            pixel[0] + bg[0] * one_minus_alpha,
            pixel[1] + bg[1] * one_minus_alpha,
            pixel[2] + bg[2] * one_minus_alpha,
            pixel[3] + bg[3] * one_minus_alpha,
        ],
    )
}

/// 把 u8 背景色解码为**线性预乘**（供逐像素合成复用 ✓）。
pub fn background_linear_premul(background: [u8; 4]) -> LinearRgba {
    u8x4_to_linear_premul(background)
}

/// 把预乘像素合成到**已经解码好**的线性背景上，输出显示空间 u8 RGBA ✓。
pub fn composite_over_linear(pixel: LinearRgba, bg: LinearRgba) -> [u8; 4] {
    let out = [
        pixel[0] + bg[0] * (1.0 - pixel[3]),
        pixel[1] + bg[1] * (1.0 - pixel[3]),
        pixel[2] + bg[2] * (1.0 - pixel[3]),
        pixel[3] + bg[3] * (1.0 - pixel[3]),
    ];
    linear_premul_to_u8x4(out)
}

/// 把预乘像素合成到不透明背景上，输出显示空间 u8 RGBA。
pub fn composite_over_background(pixel: LinearRgba, background: [u8; 4]) -> [u8; 4] {
    composite_over_linear(pixel, background_linear_premul(background))
}

/// 直通（非预乘）线性颜色 → 预乘。
pub fn premultiply(straight: LinearRgba) -> LinearRgba {
    let alpha = straight[3];
    [
        straight[0] * alpha,
        straight[1] * alpha,
        straight[2] * alpha,
        alpha,
    ]
}

/// 预乘 → 直通（alpha 为 0 时返回全透明黑）。
pub fn unpremultiply(premultiplied: LinearRgba) -> LinearRgba {
    let alpha = premultiplied[3];
    if alpha <= 0.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    [
        premultiplied[0] / alpha,
        premultiplied[1] / alpha,
        premultiplied[2] / alpha,
        alpha,
    ]
}

/// **显式颜色单位**（C1）：调用方用 `color_space` 参数说清浮点数组是什么空间。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorSpace {
    /// 0..1 浮点数组按 sRGB 字节解释（`v*255` 取整再解码）。
    Srgb,
    /// 浮点数组按线性直通（即使分量 > 1 也不 reroute 到字节分支）。
    Linear,
}

impl ColorSpace {
    /// **按名解析**（P2-9）：`update_stroke` 写进对象 `data.color_space` 的字符串，
    pub fn from_name(text: &str) -> Option<Self> {
        match text {
            "srgb" => Some(Self::Srgb),
            "linear" => Some(Self::Linear),
            _ => None,
        }
    }
}

/// 带显式空间的颜色解析（C1）：`parse_spec_color` 的带参形态。
pub fn parse_spec_color_with_space(
    value: &serde_json::Value,
    space: Option<ColorSpace>,
) -> Option<LinearRgba> {
    use serde_json::Value;
    let space = match space {
        None => return parse_spec_color(value),
        Some(space) => space,
    };
    if !matches!(value, Value::Array(_)) {
        return parse_spec_color(value);
    }
    let items = value.as_array()?;
    let numbers: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
    if numbers.len() < 3 || numbers.len() != items.len() {
        return None;
    }
    match space {
        ColorSpace::Srgb => {
            if numbers.iter().all(|component| *component <= 1.0) {
                let bytes: Vec<Value> = numbers
                    .iter()
                    .map(|component| Value::from((component * 255.0).round()))
                    .collect();
                parse_spec_color(&Value::Array(bytes))
            } else {
                parse_spec_color(value)
            }
        }
        ColorSpace::Linear => {
            let channel = |index: usize, default: f32| {
                numbers.get(index).copied().unwrap_or(default as f64) as f32
            };
            let color = [
                channel(0, 0.0),
                channel(1, 0.0),
                channel(2, 0.0),
                channel(3, 1.0),
            ];
            if color
                .iter()
                .any(|component| !component.is_finite() || *component < 0.0)
            {
                return None;
            }
            Some(color)
        }
    }
}

/// 解析工具/原子里的颜色描述，统一为**直通线性** RGBA（`0..1`）。
pub fn parse_spec_color(value: &serde_json::Value) -> Option<LinearRgba> {
    use serde_json::Value;
    match value {
        Value::Array(items) => {
            let numbers: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
            if numbers.len() < 3 || numbers.len() != items.len() {
                return None;
            }
            if numbers.iter().any(|component| *component > 1.0) {
                let byte = |index: usize, default: u8| -> Option<u8> {
                    let raw = numbers.get(index).copied().unwrap_or(default as f64);
                    if !(0.0..=255.0).contains(&raw) {
                        return None;
                    }
                    Some(raw.round() as u8)
                };
                let alpha_raw = numbers.get(3).copied().unwrap_or(255.0);
                let alpha_byte = if alpha_raw == 1.0 { 255 } else { byte(3, 255)? };
                let bytes = [byte(0, 0)?, byte(1, 0)?, byte(2, 0)?, alpha_byte];
                Some(straight_linear_from_bytes(bytes))
            } else {
                let channel = |index: usize, default: f32| {
                    numbers.get(index).copied().unwrap_or(default as f64) as f32
                };
                let color = [
                    channel(0, 0.0),
                    channel(1, 0.0),
                    channel(2, 0.0),
                    channel(3, 1.0),
                ];
                if color
                    .iter()
                    .any(|component| !component.is_finite() || *component < 0.0)
                {
                    return None;
                }
                Some(color)
            }
        }
        Value::Object(map) => {
            for key in map.keys() {
                if !matches!(key.as_str(), "r" | "g" | "b" | "a") {
                    return None;
                }
            }
            let raw = |key: &str| -> Option<Option<f64>> {
                match map.get(key) {
                    None => Some(None),
                    Some(Value::Number(number)) => Some(number.as_f64()),
                    Some(_) => None,
                }
            };
            let (r, g, b, a) = (raw("r")?, raw("g")?, raw("b")?, raw("a")?);
            let present: Vec<f64> = [r, g, b, a].into_iter().flatten().collect();
            if present.iter().any(|component| *component > 1.0) {
                let byte = |value: Option<f64>, default: u8| -> Option<u8> {
                    let raw = value.unwrap_or(default as f64);
                    if !(0.0..=255.0).contains(&raw) {
                        return None;
                    }
                    Some(raw.round() as u8)
                };
                let alpha_raw = a.unwrap_or(255.0);
                let alpha_byte = if alpha_raw == 1.0 { 255 } else { byte(a, 255)? };
                Some(straight_linear_from_bytes([
                    byte(r, 0)?,
                    byte(g, 0)?,
                    byte(b, 0)?,
                    alpha_byte,
                ]))
            } else {
                let channel = |value: Option<f64>, default: f32| -> f32 {
                    value.unwrap_or(default as f64) as f32
                };
                let color = [
                    channel(r, 0.0),
                    channel(g, 0.0),
                    channel(b, 0.0),
                    channel(a, 1.0),
                ];
                if color
                    .iter()
                    .any(|component| !component.is_finite() || *component < 0.0)
                {
                    return None;
                }
                Some(color)
            }
        }
        Value::String(text) => parse_hex_color(text),
        _ => None,
    }
}

/// `#RGB` / `#RRGGBB` / `#RRGGBBAA` → 直通线性。
pub fn parse_hex_color(text: &str) -> Option<LinearRgba> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    let expand = |pair: &str| u8::from_str_radix(pair, 16).ok();
    let bytes = match hex.len() {
        3 => [
            expand(&hex[0..1].repeat(2))?,
            expand(&hex[1..2].repeat(2))?,
            expand(&hex[2..3].repeat(2))?,
            255,
        ],
        6 | 8 => [
            expand(&hex[0..2])?,
            expand(&hex[2..4])?,
            expand(&hex[4..6])?,
            if hex.len() == 8 {
                expand(&hex[6..8])?
            } else {
                255
            },
        ],
        _ => return None,
    };
    Some(straight_linear_from_bytes(bytes))
}

/// sRGB 字节 → 直通线性 RGBA。
pub fn straight_linear_from_bytes(bytes: [u8; 4]) -> LinearRgba {
    let premultiplied = u8x4_to_linear_premul(bytes);
    unpremultiply(premultiplied)
}

/// 颜色描述是否可解析；不可解析时给出给人看的错误说明（5.7 `invalid_argument`）。
pub fn color_error(value: &serde_json::Value) -> Option<String> {
    if parse_spec_color(value).is_some() {
        return None;
    }
    Some(format!(
        "颜色格式非法：{}；支持 [r,g,b,a]（0-1 线性或 0-255 sRGB 字节）、\
         {{\"r\":0-255 或 0-1,\"g\":…,\"b\":…,\"a\":…}} 或 \"#RRGGBB\"",
        compact(value)
    ))
}

fn compact(value: &serde_json::Value) -> String {
    let text = value.to_string();
    if text.len() > 48 {
        format!("{}…", &text[..48])
    } else {
        text
    }
}

/// **RGB 字节 → HSV（色相是 0–1 的圆周分数）** ✓ —— 从 `yanshi-server` 搬来的**唯一一处**实现 ✓。
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (rf, gf, bf) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let hue = if delta <= f32::EPSILON {
        0.0
    } else if max == rf {
        60.0 * (((gf - bf) / delta) % 6.0)
    } else if max == gf {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    let hue = if hue < 0.0 { hue + 360.0 } else { hue };
    let sat = if max <= f32::EPSILON {
        0.0
    } else {
        delta / max
    };
    (hue / 360.0, sat, max)
}

/// **HSL → sRGB（u8）**。
pub fn hsl_to_srgb(h_deg: f64, s: f64, l: f64) -> [u8; 3] {
    let h = h_deg.rem_euclid(360.0) / 360.0;
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    if s <= f64::EPSILON {
        let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
        return [v, v, v];
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to_rgb = |t: f64| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [
        (hue_to_rgb(h + 1.0 / 3.0) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8,
        (hue_to_rgb(h) * 255.0).round().clamp(0.0, 255.0) as u8,
        (hue_to_rgb(h - 1.0 / 3.0) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8,
    ]
}

/// **线性 sRGB → CIE Lab（D65 白点）**（测试报告 §三.2 ✓）。
///
/// 须与 PWA 本地实现 `api-local.js::p2cLinearToLab` 保持逐位一致（`tool-pwa-pixel-stats.mjs` 强判据）。
#[inline]
pub fn linear_to_lab(linear: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = linear;
    let x = 0.4124 * r + 0.3576 * g + 0.1805 * b;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = 0.0193 * r + 0.1192 * g + 0.9505 * b;
    let (xn, yn, zn) = (0.95047_f32, 1.0_f32, 1.08883_f32);
    let f = |t: f32| {
        if t > 0.008_856 {
            libm::cbrtf(t)
        } else {
            7.787 * t + 16.0 / 116.0
        }
    };
    let (fx, fy, fz) = (f(x / xn), f(y / yn), f(z / zn));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// **CIE Lab → 线性 sRGB（D65 白点）**：`linear_to_lab` 的逆 ✓。
#[inline]
pub fn lab_to_linear(lab: [f32; 3]) -> [f32; 3] {
    const INV_116: f32 = 1.0 / 116.0;
    const INV_500: f32 = 1.0 / 500.0;
    const INV_200: f32 = 1.0 / 200.0;
    const LAB_OFFSET: f32 = 16.0 / 116.0;
    const INV_7_787: f32 = 1.0 / 7.787;
    let (l, a, b) = (lab[0], lab[1], lab[2]);
    let fy = (l + 16.0) * INV_116;
    let (fx, fz) = (a * INV_500 + fy, fy - b * INV_200);
    #[inline(always)]
    fn finv(t: f32) -> f32 {
        let t3 = t * t * t;
        if t3 > 0.008_856 {
            t3
        } else {
            (t - LAB_OFFSET) * INV_7_787
        }
    }
    let (x, y, z) = (0.95047_f32 * finv(fx), finv(fy), 1.08883_f32 * finv(fz));
    [
        3.2406 * x - 1.5372 * y - 0.4986 * z,
        -0.9689 * x + 1.8758 * y + 0.0415 * z,
        0.0557 * x - 0.2040 * y + 1.0570 * z,
    ]
}
/// **CIE76 色差**（§三.2 ✓）：Lab 空间里的欧氏距离 ✓。**同一个颜色恒为 0** ✓（判据的一侧靠它 ✓）。
pub fn delta_e_cie76(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (dl, da, db) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    (dl * dl + da * da + db * db).sqrt()
}

/// 便捷入口：直接比较两个**线性 RGB** 的色差 ✓（调用方不必自己转 Lab ✓）。
pub fn delta_e_linear_rgb(a: [f32; 3], b: [f32; 3]) -> f32 {
    delta_e_cie76(linear_to_lab(a), linear_to_lab(b))
}

/// **★ 颜色混合模式（P2 #16）★**（第 254 轮）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMixing {
    /// sRGB 空间线性插值 —— **缺省**，与今天的画布逐字节相同。
    Rgb,
    /// **线性光混色**（sRGB → linear → 混合 → sRGB）：**物理正确**的混色。
    Linear,
    /// **光谱颜料混色**（Kubelka-Munk 的 K/S 空间）：黄 + 蓝 => **绿**，而不是灰。
    Pigment,
}

impl ColorMixing {
    /// 解析工具参数里的名字（不认识就返回 `None`，由调用方报 `invalid_argument`）。
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "rgb" => Some(Self::Rgb),
            "linear" => Some(Self::Linear),
            "pigment" => Some(Self::Pigment),
            _ => None,
        }
    }

    /// 规范名（回执里原样回给调用方）。
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Rgb => "rgb",
            Self::Linear => "linear",
            Self::Pigment => "pigment",
        }
    }
}

/// 按模式混合两个 sRGB 字节色：`t=0` 返回 `a`、`t=1` 返回 `b`。
#[must_use]
pub fn mix_colors(mode: ColorMixing, a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    match mode {
        ColorMixing::Rgb => {
            let mix = |x: u8, y: u8| {
                (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
        }
        ColorMixing::Linear => {
            let to_lin = |c: u8| srgb_to_linear(f32::from(c) / 255.0);
            let mix = |x: u8, y: u8| {
                let lx = to_lin(x);
                let ly = to_lin(y);
                let l = lx + (ly - lx) * t;
                (linear_to_srgb(l).clamp(0.0, 1.0) * 255.0).round() as u8
            };
            [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
        }
        ColorMixing::Pigment => {
            let to_unit = |c: u8| f32::from(c) / 255.0;
            let (from, to) = (
                [to_unit(a[0]), to_unit(a[1]), to_unit(a[2])],
                [to_unit(b[0]), to_unit(b[1]), to_unit(b[2])],
            );
            let (Ok(from_ks), Ok(to_ks)) = (
                neco_pigment::rgb_to_ks(from[0], from[1], from[2]),
                neco_pigment::rgb_to_ks(to[0], to[1], to[2]),
            ) else {
                return mix_colors(ColorMixing::Rgb, a, b, t);
            };
            let mixed = neco_pigment::ks_mix(&from_ks, &to_ks, t);
            let rgb = neco_pigment::ks_to_srgb(&mixed, neco_pigment::illuminant_d65());
            let to_byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            [to_byte(rgb[0]), to_byte(rgb[1]), to_byte(rgb[2])]
        }
    }
}

#[cfg(test)]
#[path = "color_tests.rs"]
mod color_tests;
