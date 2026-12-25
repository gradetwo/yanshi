//! 调整与滤镜参数解析、浮雕及统一分发入口（由 `filter.rs` 拆分）。

use super::*;

pub(super) fn triple(value: Option<&Value>) -> [f32; 3] {
    let Some(array) = value.and_then(Value::as_array) else {
        return [0.0, 0.0, 0.0];
    };
    let mut out = [0.0f32; 3];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = array.get(index).and_then(Value::as_f64).unwrap_or(0.0) as f32;
    }
    out
}

pub(super) fn fixed_floats(value: Option<&Value>, len: usize) -> Option<Vec<f32>> {
    let array = value?.as_array()?;
    if array.len() != len {
        return None;
    }
    array
        .iter()
        .map(|item| item.as_f64().map(|number| number as f32))
        .collect()
}

pub(super) fn bw_ranges(params: &Value) -> Option<[f32; 8]> {
    let ranges_obj = params.get("ranges")?.as_object()?;
    let mut ranges = [1.0f32; 8];
    for (index, name) in HSL_RANGE_NAMES.iter().enumerate() {
        if let Some(value) = ranges_obj.get(*name).and_then(Value::as_f64) {
            ranges[index] = value as f32;
        }
    }
    Some(ranges)
}

pub(super) fn bw_weights(params: &Value) -> [f32; 3] {
    match fixed_floats(params.get("weights"), 3) {
        Some(values) => [values[0], values[1], values[2]],
        None => [0.2126, 0.7152, 0.0722],
    }
}

pub(super) fn mixer_matrix(params: &Value) -> [[f32; 3]; 3] {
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

pub(super) fn srgb_encode_signed(value: f64) -> f64 {
    if value < 0.0 {
        -srgb_encode_signed(-value)
    } else if value <= 0.0031308 {
        12.92 * value
    } else {
        1.055 * libm::pow(value, 1.0 / 2.4) - 0.055
    }
}

pub(super) fn solve_3x3_cols(cols: &[[f64; 3]; 3], rhs: [f64; 3]) -> Option<[f64; 3]> {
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

pub(super) fn gradient_stops(params: &Value) -> Vec<(f32, [f32; 3])> {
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

pub(super) fn selective_ranges(params: &Value) -> [[f32; 4]; 9] {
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

pub(super) fn curve_points(params: &Value) -> Vec<(f32, f32)> {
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

pub(super) fn quad_param(params: &Value) -> Option<[[f32; 2]; 4]> {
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

#[cfg(feature = "gpu")]
fn try_relief_gpu(
    buffer: &mut Buffer,
    is_alpha_height: bool,
    half_gain: f32,
    lx: f32,
    ly: f32,
    strength: f32,
) -> bool {
    let gpu = match crate::filter::spatial_blur_gpu_cache()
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
    gpu.apply_relief(
        buffer.pixels_mut(),
        w,
        h,
        is_alpha_height,
        half_gain,
        lx,
        ly,
        strength,
    )
    .is_ok()
}

#[cfg(not(feature = "gpu"))]
fn try_relief_gpu(
    _buffer: &mut Buffer,
    _is_alpha_height: bool,
    _half_gain: f32,
    _lx: f32,
    _ly: f32,
    _strength: f32,
) -> bool {
    false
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
    if try_relief_gpu(buffer, is_alpha_height, half_gain, lx, ly, strength) {
        return;
    }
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

/// 若该滤镜对象（满不透明度）支持在共享 GPU 上做显存直连滤镜链融合，则提取其 `SpatialFilterOp`。
#[cfg(feature = "gpu")]
pub(crate) fn extract_gpu_chain_op(
    buffer: &Buffer,
    filter_name: &str,
    params: &Value,
    opacity: f32,
    canvas: (f64, f64),
) -> Option<yanshi_gpu::spatial_blur::SpatialFilterOp> {
    use yanshi_gpu::spatial_blur::SpatialFilterOp;
    let full_opacity = (opacity - 1.0).abs() < f32::EPSILON;
    if opacity <= 0.0 {
        return None;
    }
    let kind = FilterKind::from_name(filter_name)?;
    if !full_opacity
        && !matches!(
            kind,
            FilterKind::BrightnessContrast
                | FilterKind::Saturation
                | FilterKind::Invert
                | FilterKind::Threshold
                | FilterKind::Pixelate
        )
    {
        return None;
    }
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 {
        return None;
    }
    match kind {
        FilterKind::BoxBlur => {
            let radius =
                clamp_blur_radius(params.get("radius").and_then(Value::as_u64).unwrap_or(1) as u32);
            let passes =
                clamp_blur_passes(params.get("passes").and_then(Value::as_u64).unwrap_or(1) as u32);
            if radius == 0 || radius > 64 {
                return None;
            }
            Some(SpatialFilterOp::BoxBlur { radius, passes })
        }
        FilterKind::GaussianBlur => {
            let sigma = (params.get("sigma").and_then(Value::as_f64).unwrap_or(1.0) as f32)
                .min(MAX_BLUR_SIGMA);
            if sigma <= 0.0 || sigma > 64.0 {
                return None;
            }
            Some(SpatialFilterOp::GaussianBlur { sigma })
        }
        FilterKind::MotionBlur => {
            let angle = params.get("angle").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let distance = (params
                .get("distance")
                .and_then(Value::as_f64)
                .unwrap_or(8.0) as f32)
                .clamp(0.0, MAX_MOTION_DISTANCE);
            let samples =
                (params.get("samples").and_then(Value::as_u64).unwrap_or(16) as u32).clamp(2, 64);
            let radians = angle.to_radians();
            Some(SpatialFilterOp::MotionBlur {
                distance,
                dx: libm::cosf(radians),
                dy: libm::sinf(radians),
                samples,
            })
        }
        FilterKind::RadialBlur => {
            let strength = (params
                .get("strength")
                .and_then(Value::as_f64)
                .unwrap_or(0.15) as f32)
                .clamp(0.0, 1.0);
            if strength <= 0.0 {
                return None;
            }
            let samples =
                (params.get("samples").and_then(Value::as_u64).unwrap_or(12) as u32).clamp(2, 32);
            let origin = buffer.bbox();
            let cx = (canvas.0 * 0.5 - origin.x) as f32;
            let cy = (canvas.1 * 0.5 - origin.y) as f32;
            let inv_n = 1.0 / samples as f32;
            let step_t = inv_n * strength;
            Some(SpatialFilterOp::RadialBlur {
                cx,
                cy,
                samples,
                step_t,
                inv_n,
            })
        }
        FilterKind::EdgeDetect => {
            let strength = params
                .get("strength")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32;
            Some(SpatialFilterOp::EdgeDetect { strength })
        }
        FilterKind::Relief => {
            let height_source = match params.get("height_source") {
                None => HeightSource::Alpha,
                Some(value) => value.as_str().and_then(HeightSource::from_name)?,
            };
            let az = (params
                .get("azimuth")
                .and_then(Value::as_f64)
                .unwrap_or(135.0) as f32)
                .to_radians();
            let el = (params
                .get("elevation")
                .and_then(Value::as_f64)
                .unwrap_or(45.0) as f32)
                .clamp(1.0, 89.0)
                .to_radians();
            let strength = params
                .get("strength")
                .and_then(Value::as_f64)
                .unwrap_or(0.6) as f32;
            let height_gain = (params
                .get("height_gain")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32)
                .max(0.0);
            Some(SpatialFilterOp::Relief {
                is_alpha_height: matches!(height_source, HeightSource::Alpha),
                half_gain: 0.5 * height_gain,
                lx: libm::cosf(el) * libm::cosf(az),
                ly: libm::cosf(el) * libm::sinf(az),
                strength,
            })
        }
        FilterKind::Vignette => {
            let strength = (params
                .get("strength")
                .and_then(Value::as_f64)
                .unwrap_or(0.4) as f32)
                .clamp(0.0, 1.0);
            let radius = (params.get("radius").and_then(Value::as_f64).unwrap_or(0.75) as f32)
                .clamp(0.0, 2.0);
            let softness = (params
                .get("softness")
                .and_then(Value::as_f64)
                .unwrap_or(0.5) as f32)
                .clamp(0.02, 2.0);
            let (cx, cy) = (canvas.0 / 2.0, canvas.1 / 2.0);
            let max_distance = ((cx * cx + cy * cy).sqrt()).max(1e-3);
            let origin = buffer.bbox();
            Some(SpatialFilterOp::Vignette {
                origin_minus_cx: (origin.x - cx) as f32,
                origin_minus_cy: (origin.y - cy) as f32,
                inv_max: (1.0 / max_distance) as f32,
                radius,
                inv_soft: 1.0 / softness,
                strength,
            })
        }
        FilterKind::BrightnessContrast => {
            let brightness = params
                .get("brightness")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let contrast = params
                .get("contrast")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32;
            Some(SpatialFilterOp::BrightnessContrast {
                brightness,
                contrast,
                opacity,
            })
        }
        FilterKind::Saturation => {
            let amount = params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            Some(SpatialFilterOp::Saturation { amount, opacity })
        }
        FilterKind::Invert => Some(SpatialFilterOp::Invert { opacity }),
        FilterKind::Threshold => {
            let level = params.get("level").and_then(Value::as_f64).unwrap_or(0.5) as f32;
            Some(SpatialFilterOp::Threshold { level, opacity })
        }
        FilterKind::Pixelate => {
            let block_size = (params
                .get("block_size")
                .or_else(|| params.get("size"))
                .and_then(Value::as_u64)
                .unwrap_or(8) as u32)
                .clamp(2, 128);
            Some(SpatialFilterOp::Pixelate {
                block_size,
                opacity,
            })
        }
        FilterKind::Sharpen => {
            let amount = (params.get("amount").and_then(Value::as_f64).unwrap_or(0.5) as f32)
                .clamp(0.0, 5.0);
            let radius =
                (params.get("radius").and_then(Value::as_u64).unwrap_or(1) as u32).clamp(1, 8);
            Some(SpatialFilterOp::Sharpen { amount, radius })
        }
        FilterKind::HighPass => {
            let radius =
                (params.get("radius").and_then(Value::as_u64).unwrap_or(3) as u32).clamp(1, 32);
            Some(SpatialFilterOp::HighPass { radius })
        }
        FilterKind::Glow => {
            let threshold = (params
                .get("threshold")
                .and_then(Value::as_f64)
                .unwrap_or(0.75) as f32)
                .clamp(0.0, 1.0);
            let radius =
                (params.get("radius").and_then(Value::as_u64).unwrap_or(6) as u32).clamp(1, 64);
            let intensity = (params
                .get("intensity")
                .and_then(Value::as_f64)
                .unwrap_or(0.8) as f32)
                .clamp(0.0, 4.0);
            Some(SpatialFilterOp::Glow {
                threshold,
                radius,
                intensity,
            })
        }
        _ => None,
    }
}

/// 若该调整对象（满不透明度）支持在共享 GPU 上做显存直连滤镜链融合
/// （支持 `color_lut`、`exposure`、`brightness_contrast`、`saturation`、`invert`），
/// 则提取其 `SpatialFilterOp`。
#[cfg(feature = "gpu")]
pub(crate) fn extract_gpu_adjustment_chain_op(
    buffer: &Buffer,
    kind_name: &str,
    params: &Value,
    opacity: f32,
    canvas: (f64, f64),
) -> Option<yanshi_gpu::spatial_blur::SpatialFilterOp> {
    use yanshi_gpu::spatial_blur::SpatialFilterOp;
    let full_opacity = (opacity - 1.0).abs() < f32::EPSILON;
    if opacity <= 0.0 || buffer.width() == 0 || buffer.height() == 0 {
        return None;
    }
    let kind = AdjustmentKind::from_name(kind_name)?;
    match kind {
        AdjustmentKind::ColorLut => {
            if !full_opacity {
                return None;
            }
            let size = params.get("size").and_then(Value::as_u64).unwrap_or(0) as u32;
            if !(2..=65).contains(&size) {
                return None;
            }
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
            let expected = (size as usize)
                .checked_mul(size as usize)
                .and_then(|n| n.checked_mul(size as usize))
                .and_then(|n| n.checked_mul(3))?;
            if table.len() != expected {
                return None;
            }
            Some(SpatialFilterOp::ColorLut { size, table })
        }
        AdjustmentKind::Lens => {
            if !full_opacity {
                return None;
            }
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
            let frame = (canvas.0 as f32, canvas.1 as f32);
            let scale = geo_auto_crop_scale(None, &lens, frame);
            let bbox = buffer.bbox();
            Some(SpatialFilterOp::GeoWarp {
                hom: None,
                k1: lens.k1,
                k2: lens.k2,
                tca_r: lens.tca_r,
                tca_b: lens.tca_b,
                v1: 2.0 * lens.vignette_strength,
                v2: 0.5 * lens.vignette_strength,
                scale,
                wf: frame.0,
                hf: frame.1,
                fox: bbox.x as f32,
                foy: bbox.y as f32,
            })
        }
        AdjustmentKind::Perspective => {
            if !full_opacity {
                return None;
            }
            let quad = quad_param(params)?;
            if !quad_is_convex(quad) {
                return None;
            }
            let hom = unit_square_to_quad(quad)?;
            let lens = LensParams {
                k1: params.get("k1").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                k2: params.get("k2").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                auto_crop: params
                    .get("auto_crop")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                ..LensParams::default()
            };
            let frame = (canvas.0 as f32, canvas.1 as f32);
            let scale = geo_auto_crop_scale(Some(quad), &lens, frame);
            let bbox = buffer.bbox();
            Some(SpatialFilterOp::GeoWarp {
                hom: Some([hom.a, hom.b, hom.c, hom.d, hom.e, hom.f, hom.g, hom.h]),
                k1: lens.k1,
                k2: lens.k2,
                tca_r: lens.tca_r,
                tca_b: lens.tca_b,
                v1: 0.0,
                v2: 0.0,
                scale,
                wf: frame.0,
                hf: frame.1,
                fox: bbox.x as f32,
                foy: bbox.y as f32,
            })
        }
        AdjustmentKind::Exposure => {
            let ev = params.get("ev").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            Some(SpatialFilterOp::Exposure { ev, opacity })
        }
        AdjustmentKind::BrightnessContrast => {
            let brightness = params
                .get("brightness")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let contrast = params
                .get("contrast")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32;
            Some(SpatialFilterOp::BrightnessContrast {
                brightness,
                contrast,
                opacity,
            })
        }
        AdjustmentKind::Saturation => {
            let amount = params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            Some(SpatialFilterOp::Saturation { amount, opacity })
        }
        AdjustmentKind::Invert => Some(SpatialFilterOp::Invert { opacity }),
        AdjustmentKind::Levels => {
            let black = params.get("black").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let white = params.get("white").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            let gamma = params.get("gamma").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            let channel = match params
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or("rgb")
            {
                "r" => 0u32,
                "g" => 1u32,
                "b" => 2u32,
                _ => 3u32,
            };
            Some(SpatialFilterOp::Levels {
                black,
                white,
                gamma,
                channel,
                opacity,
            })
        }
        AdjustmentKind::Vibrance => {
            let amount = params.get("amount").and_then(Value::as_f64).unwrap_or(0.5) as f32;
            Some(SpatialFilterOp::Vibrance { amount, opacity })
        }
        AdjustmentKind::WhiteBalance => {
            let temperature = params
                .get("temperature")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            let tint = params.get("tint").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            Some(SpatialFilterOp::WhiteBalance {
                temperature,
                tint,
                opacity,
            })
        }
        AdjustmentKind::Posterize => {
            let levels = params.get("levels").and_then(Value::as_u64).unwrap_or(6) as u32;
            Some(SpatialFilterOp::Posterize { levels, opacity })
        }
        AdjustmentKind::ChannelMixer => {
            let constants = match fixed_floats(params.get("constants"), 3) {
                Some(values) => [values[0], values[1], values[2]],
                None => [0.0, 0.0, 0.0],
            };
            Some(SpatialFilterOp::ChannelMixer {
                matrix: mixer_matrix(params),
                constants,
                opacity,
            })
        }
        AdjustmentKind::CalibratePrimaries => Some(SpatialFilterOp::ChannelMixer {
            matrix: calibrate_primaries_matrix(params),
            constants: [0.0; 3],
            opacity,
        }),
        AdjustmentKind::ColorBalance => {
            let amount = params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            let scale = 0.25 * amount;
            let prep = |v: f32| v.clamp(-1.0, 1.0) * scale;
            Some(SpatialFilterOp::ColorBalance {
                shadows: triple(params.get("shadows")).map(prep),
                midtones: triple(params.get("midtones")).map(prep),
                highlights: triple(params.get("highlights")).map(prep),
                opacity,
            })
        }
        AdjustmentKind::SplitToning => {
            let amount = (params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32)
                .clamp(0.0, 1.0);
            let balance = (params.get("balance").and_then(Value::as_f64).unwrap_or(0.0) as f32)
                .clamp(-1.0, 1.0);
            Some(SpatialFilterOp::SplitToning {
                shadows: triple(params.get("shadows")).map(|v| v.clamp(-1.0, 1.0) * amount),
                highlights: triple(params.get("highlights")).map(|v| v.clamp(-1.0, 1.0) * amount),
                lo: 0.25 + balance * 0.25,
                opacity,
            })
        }
        AdjustmentKind::BlackAndWhite => {
            let tint =
                fixed_floats(params.get("tint"), 3).map(|values| [values[0], values[1], values[2]]);
            let amount = params.get("amount").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            match bw_ranges(params) {
                None => Some(SpatialFilterOp::BlackAndWhite {
                    weights: bw_weights(params),
                    tint,
                    amount,
                    opacity,
                }),
                Some(ranges) => Some(SpatialFilterOp::BlackAndWhiteRanges {
                    weights: bw_weights(params),
                    tint,
                    amount,
                    ranges: std::array::from_fn(|i| ranges[i].clamp(0.0, 2.0)),
                    opacity,
                }),
            }
        }
        AdjustmentKind::ShadowsHighlights => {
            let shadows = params.get("shadows").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let highlights = params
                .get("highlights")
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as f32;
            Some(SpatialFilterOp::ShadowsHighlights {
                shadows,
                highlights,
                opacity,
            })
        }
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
            let hue_shift = hue.clamp(-360.0, 360.0) / 360.0;
            match params.get("ranges").and_then(Value::as_object) {
                None => Some(SpatialFilterOp::Hsl {
                    hue_shift,
                    saturation,
                    lightness,
                    opacity,
                }),
                Some(ranges_obj) => {
                    let mut clamped = [[0.0f32; 3]; 8];
                    for (index, name) in HSL_RANGE_NAMES.iter().enumerate() {
                        if let Some(range) = ranges_obj.get(*name).and_then(Value::as_object) {
                            let rh = range.get("hue").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                            let rs = range
                                .get("saturation")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0) as f32;
                            let rl = range
                                .get("lightness")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0) as f32;
                            clamped[index] = [
                                rh.clamp(-180.0, 180.0) * (1.0 / 360.0),
                                rs.clamp(-100.0, 100.0) * 0.01,
                                rl.clamp(-100.0, 100.0) * 0.01,
                            ];
                        }
                    }
                    Some(SpatialFilterOp::HslRanges {
                        hue_shift,
                        saturation,
                        lightness,
                        ranges: clamped,
                        opacity,
                    })
                }
            }
        }
        AdjustmentKind::SelectiveColor => {
            let ranges = selective_ranges(params);
            let mut active_mask = 0u32;
            for (i, range) in ranges.iter().enumerate() {
                if *range != [0.0; 4] {
                    active_mask |= 1u32 << i;
                }
            }
            Some(SpatialFilterOp::SelectiveColor {
                ranges,
                active_mask,
                opacity,
            })
        }
        AdjustmentKind::Curves => {
            let pts = curve_points(params);
            let lut = filter_color::build_curves_lut(&pts)?;
            let channel = match params
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or("rgb")
            {
                "r" => 0u32,
                "g" => 1u32,
                "b" => 2u32,
                "l" => 4u32,
                "h" => 5u32,
                "s" => 6u32,
                _ => 3u32,
            };
            Some(SpatialFilterOp::CurvesLut {
                channel,
                lut,
                opacity,
            })
        }
        AdjustmentKind::GradientMap => {
            let lut_rgb = filter_color::build_gradient_map_lut(&gradient_stops(params));
            Some(SpatialFilterOp::GradientMapLut { lut_rgb, opacity })
        }
        _ => None,
    }
}

/// 尝试在共享 `SpatialBlurGpu` 上以单次上传 + 单次提交 + 单次回读执行连续滤镜链；
/// 无硬件 GPU 或画布像素低于阈值时返回 `false`，由调用方无缝回退到逐滤镜 CPU/GPU 路径。
#[cfg(feature = "gpu")]
pub(crate) fn try_apply_filter_chain_gpu(
    buffer: &mut Buffer,
    ops: &[yanshi_gpu::spatial_blur::SpatialFilterOp],
) -> bool {
    if ops.len() < 2 {
        return false;
    }
    let gpu = match crate::filter::spatial_blur_gpu_cache()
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
    gpu.apply_filter_chain(buffer.pixels_mut(), w, h, ops)
        .is_ok()
}

#[cfg(all(test, feature = "gpu"))]
mod relief_gpu_tests {
    use super::*;

    #[test]
    fn relief_gpu_matches_cpu_luma_and_alpha() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过 relief 对比测试: {e}");
                return;
            }
        };
        let (w, h) = (64u32, 48u32);
        let mut base = Buffer::new(0, 0, w, h);
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let px = base.pixels_mut();
                let a = if (x + y) % 17 == 0 {
                    0.0
                } else {
                    0.25 + 0.75 * (x as f32 / w as f32)
                };
                px[idx] = (x as f32 / w as f32) * a;
                px[idx + 1] = (y as f32 / h as f32) * a;
                px[idx + 2] = 0.4 * a;
                px[idx + 3] = a;
            }
        }
        for (src_kind, is_alpha) in [
            (HeightSource::Luminance, false),
            (HeightSource::Alpha, true),
        ] {
            let mut cpu_buf = base.clone();
            relief_with_height_source(&mut cpu_buf, 35.0, 40.0, 1.2, 3.0, src_kind);

            let mut gpu_buf = base.clone();
            let az = 35.0f32.to_radians();
            let el = 40.0f32.to_radians();
            let lx = libm::cosf(el) * libm::cosf(az);
            let ly = libm::cosf(el) * libm::sinf(az);
            gpu.apply_relief(gpu_buf.pixels_mut(), w, h, is_alpha, 1.5, lx, ly, 1.2)
                .expect("GPU relief failed");

            let max_diff = cpu_buf
                .pixels()
                .iter()
                .zip(gpu_buf.pixels().iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(
                max_diff < 1e-5,
                "relief GPU vs CPU 偏差过大 (is_alpha={is_alpha}): {max_diff}"
            );
        }
    }

    #[test]
    fn filter_chain_gpu_matches_sequential_cpu() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过滤镜链融合对比测试: {e}");
                return;
            }
        };
        let (w, h) = (64u32, 48u32);
        let mut cpu_buf = Buffer::new(4, 6, w, h);
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let px = cpu_buf.pixels_mut();
                let a = 0.5 + 0.5 * (x as f32 / w as f32);
                px[idx] = (0.1 + 0.85 * (x as f32 / w as f32)) * a;
                px[idx + 1] = (0.15 + 0.75 * (y as f32 / h as f32)) * a;
                px[idx + 2] = 0.45 * a;
                px[idx + 3] = a;
            }
        }
        let mut gpu_buf = cpu_buf.clone();
        let canvas = (80.0f64, 64.0f64);
        // 构造 5³ 非恒等暖色 3D LUT 表用于混合 Filter + Adjustment 链融合测试
        let lut_size = 5usize;
        let mut lut_table = Vec::with_capacity(lut_size * lut_size * lut_size * 3);
        for b in 0..lut_size {
            for g in 0..lut_size {
                for r in 0..lut_size {
                    let rf = r as f32 / (lut_size - 1) as f32;
                    let gf = g as f32 / (lut_size - 1) as f32;
                    let bf = b as f32 / (lut_size - 1) as f32;
                    lut_table.push((rf * 1.08).min(1.0));
                    lut_table.push((gf * 0.96).min(1.0));
                    lut_table.push((bf * 0.88).min(1.0));
                }
            }
        }
        let lut_params = serde_json::json!({"size": lut_size, "table": lut_table});

        let mut ops = Vec::new();
        let f_box = serde_json::json!({"radius": 3, "passes": 2});
        ops.push(extract_gpu_chain_op(&gpu_buf, "box_blur", &f_box, 1.0, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "box_blur", &f_box, 1.0, canvas));

        let f_gauss = serde_json::json!({"sigma": 2.2});
        ops.push(extract_gpu_chain_op(&gpu_buf, "gaussian_blur", &f_gauss, 1.0, canvas).unwrap());
        assert!(apply_filter(
            &mut cpu_buf,
            "gaussian_blur",
            &f_gauss,
            1.0,
            canvas
        ));

        let f1 = serde_json::json!({"angle": 25.0, "distance": 6.0, "samples": 10});
        ops.push(extract_gpu_chain_op(&gpu_buf, "motion_blur", &f1, 1.0, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "motion_blur", &f1, 1.0, canvas));

        let f2 = serde_json::json!({"strength": 1.1});
        ops.push(extract_gpu_chain_op(&gpu_buf, "edge_detect", &f2, 1.0, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "edge_detect", &f2, 1.0, canvas));

        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "color_lut", &lut_params, 1.0, canvas)
                .unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "color_lut",
            &lut_params,
            1.0,
            canvas
        ));

        let f3 = serde_json::json!({"azimuth": 40.0, "elevation": 35.0, "strength": 0.9, "height_gain": 2.0, "height_source": "luminance"});
        ops.push(extract_gpu_chain_op(&gpu_buf, "relief", &f3, 1.0, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "relief", &f3, 1.0, canvas));

        let a_exp = serde_json::json!({"ev": 0.35});
        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "exposure", &a_exp, 0.65, canvas).unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "exposure",
            &a_exp,
            0.65,
            canvas
        ));

        let a_bc = serde_json::json!({"brightness": 0.12, "contrast": 1.15});
        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "brightness_contrast", &a_bc, 1.0, canvas)
                .unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "brightness_contrast",
            &a_bc,
            1.0,
            canvas
        ));

        let f_sat = serde_json::json!({"amount": 1.35});
        ops.push(extract_gpu_chain_op(&gpu_buf, "saturation", &f_sat, 1.0, canvas).unwrap());
        assert!(apply_filter(
            &mut cpu_buf,
            "saturation",
            &f_sat,
            1.0,
            canvas
        ));

        let a_vib = serde_json::json!({"amount": 0.65});
        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "vibrance", &a_vib, 1.0, canvas).unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "vibrance",
            &a_vib,
            1.0,
            canvas
        ));

        let a_wb = serde_json::json!({"temperature": 0.3, "tint": -0.15});
        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "white_balance", &a_wb, 1.0, canvas).unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "white_balance",
            &a_wb,
            1.0,
            canvas
        ));

        let a_lvl =
            serde_json::json!({"black": 0.05, "white": 0.92, "gamma": 1.15, "channel": "rgb"});
        ops.push(extract_gpu_adjustment_chain_op(&gpu_buf, "levels", &a_lvl, 1.0, canvas).unwrap());
        assert!(apply_adjustment(
            &mut cpu_buf,
            "levels",
            &a_lvl,
            1.0,
            canvas
        ));

        let a_cm = serde_json::json!({"r": [0.95, 0.05, 0.0], "g": [0.0, 0.98, 0.02], "b": [0.02, 0.0, 0.96], "constants": [0.01, 0.0, -0.01]});
        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "channel_mixer", &a_cm, 0.75, canvas)
                .unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "channel_mixer",
            &a_cm,
            0.75,
            canvas
        ));

        let a_cb = serde_json::json!({"shadows": [0.15, -0.05, -0.1], "midtones": [0.05, 0.05, -0.05], "highlights": [-0.05, 0.0, 0.12], "amount": 0.8});
        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "color_balance", &a_cb, 0.8, canvas).unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "color_balance",
            &a_cb,
            0.8,
            canvas
        ));

        let a_st = serde_json::json!({"shadows": [0.0, 0.05, 0.12], "highlights": [0.12, 0.04, 0.0], "balance": 0.1, "amount": 0.7});
        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "split_toning", &a_st, 0.85, canvas).unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "split_toning",
            &a_st,
            0.85,
            canvas
        ));

        let a_lens = serde_json::json!({"k1": -0.06, "k2": 0.01, "tca_r": 1.002, "tca_b": 0.998, "vignette_strength": 0.05, "auto_crop": true});
        ops.push(extract_gpu_adjustment_chain_op(&gpu_buf, "lens", &a_lens, 1.0, canvas).unwrap());
        assert!(apply_adjustment(&mut cpu_buf, "lens", &a_lens, 1.0, canvas));

        let f_inv = serde_json::json!({});
        ops.push(extract_gpu_chain_op(&gpu_buf, "invert", &f_inv, 1.0, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "invert", &f_inv, 1.0, canvas));

        let f_sharp = serde_json::json!({"amount": 0.85, "radius": 2});
        ops.push(extract_gpu_chain_op(&gpu_buf, "sharpen", &f_sharp, 1.0, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "sharpen", &f_sharp, 1.0, canvas));

        let f_glow = serde_json::json!({"threshold": 0.35, "radius": 3, "intensity": 0.6});
        ops.push(extract_gpu_chain_op(&gpu_buf, "glow", &f_glow, 1.0, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "glow", &f_glow, 1.0, canvas));

        let f_hp = serde_json::json!({"radius": 2});
        ops.push(extract_gpu_chain_op(&gpu_buf, "high_pass", &f_hp, 1.0, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "high_pass", &f_hp, 1.0, canvas));

        let f4 = serde_json::json!({"strength": 0.65, "radius": 0.3, "softness": 0.5});
        ops.push(extract_gpu_chain_op(&gpu_buf, "vignette", &f4, 1.0, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "vignette", &f4, 1.0, canvas));
        gpu.apply_filter_chain(gpu_buf.pixels_mut(), w, h, &ops)
            .expect("GPU filter chain failed");

        let max_diff = cpu_buf
            .pixels()
            .iter()
            .zip(gpu_buf.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff < 5e-4,
            "21-stage GPU 全量滤镜+镜头+半透明分级链 vs CPU 顺序执行偏差过大: {max_diff}"
        );
    }

    #[test]
    fn posterize_and_threshold_gpu_matches_cpu() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过 posterize/threshold 对比测试: {e}");
                return;
            }
        };
        let (w, h) = (32u32, 24u32);
        let mut base = Buffer::new(0, 0, w, h);
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let px = base.pixels_mut();
                let a = if (x + y) % 13 == 0 {
                    0.0
                } else {
                    0.35 + 0.65 * (x as f32 / w as f32)
                };
                // 避开半整数与精确阈值边界，避免浮点舍入跳变
                px[idx] = (0.07 + 0.81 * (x as f32 / w as f32)) * a;
                px[idx + 1] = (0.11 + 0.77 * (y as f32 / h as f32)) * a;
                px[idx + 2] = 0.43 * a;
                px[idx + 3] = a;
            }
        }
        let canvas = (32.0, 24.0);
        let mut cpu_post = base.clone();
        let mut gpu_post = base.clone();
        let p_post = serde_json::json!({"levels": 5});
        let op_post =
            extract_gpu_adjustment_chain_op(&gpu_post, "posterize", &p_post, 1.0, canvas).unwrap();
        assert!(apply_adjustment(
            &mut cpu_post,
            "posterize",
            &p_post,
            1.0,
            canvas
        ));
        gpu.apply_filter_chain(gpu_post.pixels_mut(), w, h, &[op_post])
            .expect("GPU posterize failed");
        let diff_post = cpu_post
            .pixels()
            .iter()
            .zip(gpu_post.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            diff_post < 1e-5,
            "posterize GPU vs CPU 偏差过大: {diff_post}"
        );

        let mut cpu_thr = base.clone();
        let mut gpu_thr = base;
        let p_thr = serde_json::json!({"level": 0.42});
        let op_thr = extract_gpu_chain_op(&gpu_thr, "threshold", &p_thr, 1.0, canvas).unwrap();
        assert!(apply_filter(&mut cpu_thr, "threshold", &p_thr, 1.0, canvas));
        gpu.apply_filter_chain(gpu_thr.pixels_mut(), w, h, &[op_thr])
            .expect("GPU threshold failed");
        let diff_thr = cpu_thr
            .pixels()
            .iter()
            .zip(gpu_thr.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(diff_thr < 1e-6, "threshold GPU vs CPU 偏差过大: {diff_thr}");
    }

    #[test]
    fn curves_hsl_bw_shadows_gradient_gpu_matches_cpu() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!(
                    "无 GPU/软件 Vulkan 适配器，跳过 curves/hsl/bw/sh/gradient 对比测试: {e}"
                );
                return;
            }
        };
        let (w, h) = (32u32, 24u32);
        let mut cpu_buf = Buffer::new(0, 0, w, h);
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let px = cpu_buf.pixels_mut();
                let a = if (x + y) % 11 == 0 {
                    0.0
                } else if (x * 3 + y) % 5 == 0 {
                    1.0
                } else {
                    0.25 + 0.70 * (x as f32 / w as f32)
                };
                px[idx] = (0.05 + 0.85 * (x as f32 / w as f32)) * a;
                px[idx + 1] = (0.08 + 0.82 * (y as f32 / h as f32)) * a;
                px[idx + 2] = (0.15 + 0.70 * ((x + y) as f32 / (w + h) as f32)) * a;
                px[idx + 3] = a;
            }
        }
        let mut gpu_buf = cpu_buf.clone();
        let canvas = (32.0, 24.0);
        let mut ops = Vec::new();

        let steps: Vec<(&str, serde_json::Value, f32)> = vec![
            (
                "shadows_highlights",
                serde_json::json!({"shadows": 0.45, "highlights": -0.35}),
                0.85,
            ),
            (
                "hsl",
                serde_json::json!({"hue": 35.0, "saturation": 1.25, "lightness": -0.05}),
                0.8,
            ),
            (
                "curves",
                serde_json::json!({"channel": "rgb", "points": [[0.0, 0.02], [0.35, 0.28], [0.7, 0.82], [1.0, 0.98]]}),
                0.9,
            ),
            (
                "curves",
                serde_json::json!({"channel": "r", "points": [[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]]}),
                1.0,
            ),
            (
                "curves",
                serde_json::json!({"channel": "l", "points": [[0.0, 0.05], [0.5, 0.58], [1.0, 0.96]]}),
                0.85,
            ),
            (
                "curves",
                serde_json::json!({"channel": "h", "points": [[0.0, 0.05], [0.5, 0.55], [1.0, 0.95]]}),
                0.75,
            ),
            (
                "curves",
                serde_json::json!({"channel": "s", "points": [[0.0, 0.0], [0.5, 0.65], [1.0, 0.95]]}),
                0.9,
            ),
            (
                "black_and_white",
                serde_json::json!({"weights": [0.3, 0.59, 0.11], "tint": [1.05, 0.95, 0.85], "amount": 0.65}),
                0.7,
            ),
            (
                "gradient_map",
                serde_json::json!({"stops": [[0.0, [0.05, 0.08, 0.18]], [0.5, [0.65, 0.45, 0.25]], [1.0, [0.98, 0.95, 0.88]]]}),
                0.75,
            ),
        ];

        for (kind, params, opacity) in &steps {
            ops.push(
                extract_gpu_adjustment_chain_op(&gpu_buf, kind, params, *opacity, canvas)
                    .unwrap_or_else(|| panic!("expected GPU op for {kind}")),
            );
            assert!(apply_adjustment(
                &mut cpu_buf,
                kind,
                params,
                *opacity,
                canvas
            ));
        }

        gpu.apply_filter_chain(gpu_buf.pixels_mut(), w, h, &ops)
            .expect("GPU curves/hsl/bw/sh/gradient chain failed");

        let max_diff = cpu_buf
            .pixels()
            .iter()
            .zip(gpu_buf.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff < 5e-4,
            "9-stage GPU Curves(RGB/R/L/H/S)+HSL+B&W+ShadowsHighlights+GradientMap 链 vs CPU 偏差过大: {max_diff}"
        );
    }

    #[test]
    fn ranges_and_pixelate_gpu_matches_cpu() {
        let gpu = match yanshi_gpu::spatial_blur::SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过 ranges/pixelate 对比测试: {e}");
                return;
            }
        };
        let (w, h) = (35u32, 27u32);
        let mut cpu_buf = Buffer::new(0, 0, w, h);
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let px = cpu_buf.pixels_mut();
                let a = if (x + y) % 13 == 0 {
                    0.0
                } else if (x * 5 + y) % 4 == 0 {
                    1.0
                } else {
                    0.3 + 0.65 * (x as f32 / w as f32)
                };
                px[idx] = (0.06 + 0.86 * (x as f32 / w as f32)) * a;
                px[idx + 1] = (0.09 + 0.81 * (y as f32 / h as f32)) * a;
                px[idx + 2] = (0.12 + 0.76 * ((x + y) as f32 / (w + h) as f32)) * a;
                px[idx + 3] = a;
            }
        }
        let mut gpu_buf = cpu_buf.clone();
        let canvas = (w as f64, h as f64);
        let mut ops = Vec::new();

        let p_hsl = serde_json::json!({
            "hue": 12.0,
            "saturation": 1.1,
            "lightness": 0.02,
            "ranges": {
                "reds": {"hue": 18.0, "saturation": 25.0, "lightness": -5.0},
                "greens": {"hue": -22.0, "saturation": -15.0, "lightness": 8.0},
                "blues": {"hue": 10.0, "saturation": 30.0, "lightness": -10.0}
            }
        });
        ops.push(extract_gpu_adjustment_chain_op(&gpu_buf, "hsl", &p_hsl, 0.85, canvas).unwrap());
        assert!(apply_adjustment(&mut cpu_buf, "hsl", &p_hsl, 0.85, canvas));

        let p_sel = serde_json::json!({
            "adjust": {
                "reds": {"cyan": -0.25, "magenta": 0.15, "yellow": 0.2, "black": -0.1},
                "yellows": {"cyan": 0.1, "yellow": -0.2},
                "neutrals": {"cyan": 0.05, "black": 0.08},
                "whites": {"black": -0.12}
            }
        });
        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "selective_color", &p_sel, 0.8, canvas)
                .unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "selective_color",
            &p_sel,
            0.8,
            canvas
        ));

        let p_bw = serde_json::json!({
            "weights": [0.25, 0.65, 0.10],
            "tint": [1.04, 0.96, 0.88],
            "amount": 0.6,
            "ranges": {"reds": 1.4, "oranges": 1.2, "blues": 0.6, "magentas": 1.3}
        });
        ops.push(
            extract_gpu_adjustment_chain_op(&gpu_buf, "black_and_white", &p_bw, 0.75, canvas)
                .unwrap(),
        );
        assert!(apply_adjustment(
            &mut cpu_buf,
            "black_and_white",
            &p_bw,
            0.75,
            canvas
        ));

        let p_pix = serde_json::json!({"block_size": 6});
        ops.push(extract_gpu_chain_op(&gpu_buf, "pixelate", &p_pix, 0.7, canvas).unwrap());
        assert!(apply_filter(&mut cpu_buf, "pixelate", &p_pix, 0.7, canvas));

        gpu.apply_filter_chain(gpu_buf.pixels_mut(), w, h, &ops)
            .expect("GPU ranges/pixelate chain failed");

        let max_diff = cpu_buf
            .pixels()
            .iter()
            .zip(gpu_buf.pixels().iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff < 5e-4,
            "4-stage GPU HslRanges+SelectiveColor+BwRanges+Pixelate 链 vs CPU 偏差过大: {max_diff}"
        );
    }
}
