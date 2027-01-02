//! 展开管线（设计 v3 第 5 章）：归一化 → ② 暗角 → WB → 解马赛克 →

use crate::error::{RawError, Result};
use crate::frame::{
    AppliedLensProfile, CalibrationMatrix, CfaGrid, CfaPattern, Channel, Demosaic, DevelopOptions,
    DevelopedImage, HighlightMode, LensCorrectionPlan, RawDevelopRecord, RawFrame, RecordContext,
    ToneMode, WarpModel,
};

const BRADFORD_CONE: [[f32; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

const XYZ_D65_TO_SRGB: [[f32; 3]; 3] = [
    [3.2404542, -1.5371385, -0.4985314],
    [-0.969266, 1.8760108, 0.0415560],
    [0.0556434, -0.2040259, 1.0572252],
];

const D65_WHITE_XYZ: [f32; 3] = [0.95047, 1.0, 1.08883];

fn mat3_mul(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

fn mat3_mul_vec(a: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        a[0][0] * v[0] + a[0][1] * v[1] + a[0][2] * v[2],
        a[1][0] * v[0] + a[1][1] * v[1] + a[1][2] * v[2],
        a[2][0] * v[0] + a[2][1] * v[1] + a[2][2] * v[2],
    ]
}

fn mat3_inverse(a: &[[f32; 3]; 3]) -> Result<[[f32; 3]; 3]> {
    let (a00, a01, a02) = (a[0][0], a[0][1], a[0][2]);
    let (a10, a11, a12) = (a[1][0], a[1][1], a[1][2]);
    let (a20, a21, a22) = (a[2][0], a[2][1], a[2][2]);
    let c00 = a11 * a22 - a12 * a21;
    let c01 = a12 * a20 - a10 * a22;
    let c02 = a10 * a21 - a11 * a20;
    let det = a00 * c00 + a01 * c01 + a02 * c02;
    if !det.is_finite() || det.abs() < 1e-12 {
        return Err(RawError::SingularColorMatrix { det });
    }
    let inv_det = 1.0 / det;
    Ok([
        [
            c00 * inv_det,
            (a02 * a21 - a01 * a22) * inv_det,
            (a01 * a12 - a02 * a11) * inv_det,
        ],
        [
            c01 * inv_det,
            (a00 * a22 - a02 * a20) * inv_det,
            (a02 * a10 - a00 * a12) * inv_det,
        ],
        [
            c02 * inv_det,
            (a01 * a20 - a00 * a21) * inv_det,
            (a00 * a11 - a01 * a10) * inv_det,
        ],
    ])
}

fn is_positive_finite(v: f32) -> bool {
    v.is_finite() && v > 0.0
}

fn validate_levels(frame: &RawFrame) -> Result<()> {
    let phases = frame.cfa.period() * frame.cfa.period();
    if frame.black_levels.len() != phases || frame.white_levels.len() != phases {
        return Err(RawError::InvalidFrame(format!(
            "电平数组长度（黑 {}／白 {}）与 CFA 相位数 {phases} 对不上",
            frame.black_levels.len(),
            frame.white_levels.len()
        )));
    }
    for phase in 0..phases {
        let (black, white) = (frame.black_levels[phase], frame.white_levels[phase]);
        if white.partial_cmp(&black) != Some(std::cmp::Ordering::Greater) {
            return Err(RawError::InvalidLevels {
                phase,
                white,
                black,
            });
        }
    }
    Ok(())
}

/// ① 归一化：输出与马赛克同尺寸的 f32 平面（可含负值、上界截 1）。
pub fn normalize_mosaic(frame: &RawFrame) -> Result<Vec<f32>> {
    validate_levels(frame)?;
    let width = frame.width;
    let height = frame.height;
    let mut out = vec![0.0f32; frame.mosaic.len()];
    if width == 0 || height == 0 {
        return Ok(out);
    }
    let period = frame.cfa.period();
    let count = period * period;
    let mut inv_denoms = Vec::with_capacity(count);
    for phase in 0..count {
        inv_denoms.push(1.0 / (frame.white_levels[phase] - frame.black_levels[phase]));
    }
    let bands = if width.saturating_mul(height) >= 65_536 {
        grid_band_count(height)
    } else {
        1
    };
    let rows_per_band = height.div_ceil(bands.max(1));
    let dst_bands: Vec<&mut [f32]> = out.chunks_mut(rows_per_band * width).collect();
    let mosaic = &frame.mosaic;
    let blacks = &frame.black_levels;
    run_row_bands(dst_bands, |band_dst, band_idx| {
        let y_start = band_idx * rows_per_band;
        let band_rows = band_dst.len() / width;
        let band_src = &mosaic[y_start * width..(y_start + band_rows) * width];
        if period == 2 {
            for (local_y, (dst_row, src_row)) in band_dst
                .chunks_exact_mut(width)
                .zip(band_src.chunks_exact(width))
                .enumerate()
            {
                let y = y_start + local_y;
                let row_base = (y & 1) * 2;
                let b0 = blacks[row_base];
                let id0 = inv_denoms[row_base];
                let b1 = blacks[row_base + 1];
                let id1 = inv_denoms[row_base + 1];
                let mut dst_chunks = dst_row.chunks_exact_mut(2);
                let mut src_chunks = src_row.chunks_exact(2);
                for (d, s) in dst_chunks.by_ref().zip(src_chunks.by_ref()) {
                    d[0] = ((s[0] - b0) * id0).min(1.0);
                    d[1] = ((s[1] - b1) * id1).min(1.0);
                }
                if let (Some(d_rem), Some(&s_rem)) = (
                    dst_chunks.into_remainder().first_mut(),
                    src_chunks.remainder().first(),
                ) {
                    *d_rem = ((s_rem - b0) * id0).min(1.0);
                }
            }
        } else {
            for (local_y, (dst_row, src_row)) in band_dst
                .chunks_exact_mut(width)
                .zip(band_src.chunks_exact(width))
                .enumerate()
            {
                let y = y_start + local_y;
                let row_base = (y % period) * period;
                let mut px = 0usize;
                for (d, &raw) in dst_row.iter_mut().zip(src_row.iter()) {
                    let phase = row_base + px;
                    *d = ((raw - blacks[phase]) * inv_denoms[phase]).min(1.0);
                    px += 1;
                    if px == period {
                        px = 0;
                    }
                }
            }
        }
    });
    Ok(out)
}

/// 文件口径的原始 WB 乘子（未归一化）：乘子优先；只有中性坐标时取倒数。
pub fn raw_wb_multipliers(frame: &RawFrame) -> Result<[f32; 3]> {
    if let Some(w) = frame.wb_multipliers {
        return Ok(w);
    }
    if let Some(n) = frame.as_shot_neutral {
        if n.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::MissingWhiteBalance);
        }
        return Ok([1.0 / n[0], 1.0 / n[1], 1.0 / n[2]]);
    }
    Err(RawError::MissingWhiteBalance)
}

/// 相机原生中性坐标 n（复合色彩链的 diag(n) 用）：中性坐标优先；
pub fn as_shot_neutral(frame: &RawFrame) -> Result<[f32; 3]> {
    if let Some(n) = frame.as_shot_neutral {
        if n.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::MissingWhiteBalance);
        }
        return Ok(n);
    }
    let w = raw_wb_multipliers(frame)?;
    if w.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::MissingWhiteBalance);
    }
    Ok([1.0 / w[0], 1.0 / w[1], 1.0 / w[2]])
}

/// 重归一化（硬规范）：w_c = w0_c / min(w0)，使 min_c w_c = 1.0——
pub fn renormalized_wb_multipliers(frame: &RawFrame) -> Result<[f32; 3]> {
    let w0 = raw_wb_multipliers(frame)?;
    if w0.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::MissingWhiteBalance);
    }
    let min = w0[0].min(w0[1]).min(w0[2]);
    Ok([w0[0] / min, w0[1] / min, w0[2] / min])
}

/// ③ 把重归一化后的乘子逐像素乘到归一化马赛克平面上（按采样通道）。
pub fn apply_wb(plane: &mut [f32], frame: &RawFrame, multipliers: [f32; 3]) {
    let width = frame.width;
    if width == 0 || plane.is_empty() {
        return;
    }
    let period = frame.cfa.period();
    if period == 2 {
        let row0 = [
            multipliers[frame.cfa.channel_at(0, 0).index()],
            multipliers[frame.cfa.channel_at(1, 0).index()],
        ];
        let row1 = [
            multipliers[frame.cfa.channel_at(0, 1).index()],
            multipliers[frame.cfa.channel_at(1, 1).index()],
        ];
        for (y, row) in plane.chunks_exact_mut(width).enumerate() {
            let [m0, m1] = if (y & 1) == 0 { row0 } else { row1 };
            let mut chunks = row.chunks_exact_mut(2);
            for pair in chunks.by_ref() {
                pair[0] *= m0;
                pair[1] *= m1;
            }
            if let Some(rem) = chunks.into_remainder().first_mut() {
                *rem *= m0;
            }
        }
    } else {
        let mut table = Vec::with_capacity(period * period);
        for py in 0..period {
            for px in 0..period {
                table.push(multipliers[frame.cfa.channel_at(px, py).index()]);
            }
        }
        for (y, row) in plane.chunks_exact_mut(width).enumerate() {
            let row_mults = &table[(y % period) * period..(y % period + 1) * period];
            let mut px = 0usize;
            for value in row.iter_mut() {
                *value *= row_mults[px];
                px += 1;
                if px == period {
                    px = 0;
                }
            }
        }
    }
}

#[path = "develop_demosaic.rs"]
mod develop_demosaic;
pub use develop_demosaic::demosaic;
#[allow(unused_imports)]
use develop_demosaic::*;
pub(crate) use develop_demosaic::{grid_band_count, run_row_bands};

#[path = "develop_highlight.rs"]
mod develop_highlight;
pub use develop_highlight::*;

#[inline(always)]
fn fast_floorf(v: f32) -> f32 {
    if (0.0..8_388_608.0).contains(&v) {
        (v as i32) as f32
    } else {
        libm::floorf(v)
    }
}

#[inline]
fn sample_bilinear(
    plane: &[f32],
    width: usize,
    height: usize,
    channel: usize,
    sx: f32,
    sy: f32,
) -> f32 {
    let x0 = fast_floorf(sx);
    let y0 = fast_floorf(sy);
    let fx = sx - x0;
    let fy = sy - y0;
    let ix = x0 as isize;
    let iy = y0 as isize;
    let (rx0, rx1) = if ix >= 0 && (ix as usize) + 1 < width {
        (ix as usize, ix as usize + 1)
    } else {
        (reflect_index(ix, width), reflect_index(ix + 1, width))
    };
    let (ry0, ry1) = if iy >= 0 && (iy as usize) + 1 < height {
        (iy as usize, iy as usize + 1)
    } else {
        (reflect_index(iy, height), reflect_index(iy + 1, height))
    };
    let omx = 1.0 - fx;
    let omy = 1.0 - fy;
    let w00 = omx * omy;
    let w10 = fx * omy;
    let w01 = omx * fy;
    let w11 = fx * fy;
    let r0_base = ry0 * width;
    let r1_base = ry1 * width;
    let mut acc = 0.0f32;
    acc += w00 * plane[(r0_base + rx0) * 3 + channel];
    acc += w10 * plane[(r0_base + rx1) * 3 + channel];
    acc += w01 * plane[(r1_base + rx0) * 3 + channel];
    acc += w11 * plane[(r1_base + rx1) * 3 + channel];
    acc
}

#[inline]
fn sample_bilinear_rgb(plane: &[f32], width: usize, height: usize, sx: f32, sy: f32) -> [f32; 3] {
    let x0 = fast_floorf(sx);
    let y0 = fast_floorf(sy);
    let fx = sx - x0;
    let fy = sy - y0;
    let ix = x0 as isize;
    let iy = y0 as isize;
    let (rx0, rx1) = if ix >= 0 && (ix as usize) + 1 < width {
        (ix as usize, ix as usize + 1)
    } else {
        (reflect_index(ix, width), reflect_index(ix + 1, width))
    };
    let (ry0, ry1) = if iy >= 0 && (iy as usize) + 1 < height {
        (iy as usize, iy as usize + 1)
    } else {
        (reflect_index(iy, height), reflect_index(iy + 1, height))
    };
    let omx = 1.0 - fx;
    let omy = 1.0 - fy;
    let w00 = omx * omy;
    let w10 = fx * omy;
    let w01 = omx * fy;
    let w11 = fx * fy;
    let i00 = (ry0 * width + rx0) * 3;
    let i10 = (ry0 * width + rx1) * 3;
    let i01 = (ry1 * width + rx0) * 3;
    let i11 = (ry1 * width + rx1) * 3;
    let mut out = [0.0f32; 3];
    for c in 0..3 {
        let mut acc = 0.0f32;
        acc += w00 * plane[i00 + c];
        acc += w10 * plane[i10 + c];
        acc += w01 * plane[i01 + c];
        acc += w11 * plane[i11 + c];
        out[c] = acc;
    }
    out
}

/// ⑤ 把 warp 模型作用于 RGB 三元组平面（一次重采样，逐通道各自
pub fn warp_rgb(rgb: &[f32], width: usize, height: usize, model: &WarpModel) -> Vec<f32> {
    debug_assert_eq!(rgb.len(), width * height * 3);
    if model.is_identity() {
        return rgb.to_vec();
    }
    let scale = crate::lens::auto_crop_scale(model, width, height);
    let (cx, cy, half_diag) = crate::lens::frame_geometry(width, height);
    let mut out = vec![0.0f32; rgb.len()];
    if width == 0 || height == 0 {
        return out;
    }
    let bands = grid_band_count(height);
    let rows_per_band = height.div_ceil(bands);
    let chunks: Vec<&mut [f32]> = out.chunks_mut(rows_per_band * width * 3).collect();
    run_row_bands(chunks, |band_out, band_idx| {
        let y_start = band_idx * rows_per_band;
        let band_rows = band_out.len() / (width * 3);
        match *model {
            WarpModel::PtlensTca {
                ptlens: [a, b, c],
                tca: None,
                crop_ratio: s,
            } => {
                let d_const = 1.0 - a - b - c;
                for local_y in 0..band_rows {
                    let y = y_start + local_y;
                    let oy = cy + (y as f32 - cy) / scale;
                    let dy = (oy - cy) / half_diag * s;
                    let dy2 = dy * dy;
                    let dst_row = &mut band_out[local_y * width * 3..(local_y + 1) * width * 3];
                    for x in 0..width {
                        let ox = cx + (x as f32 - cx) / scale;
                        let dx = (ox - cx) / half_diag * s;
                        let r = (dx * dx + dy2).sqrt();
                        let poly = (d_const + c * r + b * r * r + a * r * r * r).max(0.05);
                        let sx = cx + (dx * poly) / s * half_diag;
                        let sy = cy + (dy * poly) / s * half_diag;
                        let p = sample_bilinear_rgb(rgb, width, height, sx, sy);
                        dst_row[x * 3..x * 3 + 3].copy_from_slice(&p);
                    }
                }
            }
            WarpModel::PtlensTca {
                ptlens: [a, b, c],
                tca: Some(t),
                crop_ratio: s,
            } => {
                let d_const = 1.0 - a - b - c;
                for local_y in 0..band_rows {
                    let y = y_start + local_y;
                    let oy = cy + (y as f32 - cy) / scale;
                    let dy = (oy - cy) / half_diag * s;
                    let dy2 = dy * dy;
                    let dst_row = &mut band_out[local_y * width * 3..(local_y + 1) * width * 3];
                    for x in 0..width {
                        let ox = cx + (x as f32 - cx) / scale;
                        let dx = (ox - cx) / half_diag * s;
                        let r = (dx * dx + dy2).sqrt();
                        let poly = (d_const + c * r + b * r * r + a * r * r * r).max(0.05);
                        let base_sx = dx * poly;
                        let base_sy = dy * poly;
                        let base_r2 = base_sx * base_sx + base_sy * base_sy;
                        let fr = if t.poly3 { t.vr + t.br * base_r2 } else { t.vr };
                        let fb = if t.poly3 { t.vb + t.bb * base_r2 } else { t.vb };
                        let sx0 = cx + (base_sx * fr) / s * half_diag;
                        let sy0 = cy + (base_sy * fr) / s * half_diag;
                        let sx1 = cx + base_sx / s * half_diag;
                        let sy1 = cy + base_sy / s * half_diag;
                        let sx2 = cx + (base_sx * fb) / s * half_diag;
                        let sy2 = cy + (base_sy * fb) / s * half_diag;
                        let o = x * 3;
                        dst_row[o] = sample_bilinear(rgb, width, height, 0, sx0, sy0);
                        dst_row[o + 1] = sample_bilinear(rgb, width, height, 1, sx1, sy1);
                        dst_row[o + 2] = sample_bilinear(rgb, width, height, 2, sx2, sy2);
                    }
                }
            }
            WarpModel::OpcodeWarp { .. } => {
                for local_y in 0..band_rows {
                    let y = y_start + local_y;
                    let dst_row = &mut band_out[local_y * width * 3..(local_y + 1) * width * 3];
                    for x in 0..width {
                        for channel in 0..3 {
                            let (sx, sy) = crate::lens::warp_source_coord(
                                model, channel, x as f32, y as f32, width, height, scale,
                            );
                            dst_row[x * 3 + channel] =
                                sample_bilinear(rgb, width, height, channel, sx, sy);
                        }
                    }
                }
            }
        }
    });
    out
}

/// McCamy (1992) 相关色温近似，**标准符号形式**（设计 5.5／附录 A20）：
pub fn cct_mccamy(x: f32, y: f32) -> f32 {
    let ne = (x - 0.3320) / (y - 0.1858);
    let t = -449.0 * ne * ne * ne + 3525.0 * ne * ne - 6823.3 * ne + 5520.33;
    t.clamp(1500.0, 25000.0)
}

fn bradford_adaptation(src_white: [f32; 3], dst_white: [f32; 3]) -> Result<[[f32; 3]; 3]> {
    let src_cone = mat3_mul_vec(&BRADFORD_CONE, src_white);
    let dst_cone = mat3_mul_vec(&BRADFORD_CONE, dst_white);
    if src_cone.iter().any(|&v| v == 0.0 || !v.is_finite()) {
        return Err(RawError::InvalidFrame(
            "场景白点的 Bradford 锥响应含零／非有限分量".to_string(),
        ));
    }
    let scale = [
        [dst_cone[0] / src_cone[0], 0.0, 0.0],
        [0.0, dst_cone[1] / src_cone[1], 0.0],
        [0.0, 0.0, dst_cone[2] / src_cone[2]],
    ];
    let cone_inv = mat3_inverse(&BRADFORD_CONE)?;
    Ok(mat3_mul(&mat3_mul(&cone_inv, &scale), &BRADFORD_CONE))
}

fn interpolate_cm(low: &CalibrationMatrix, high: &CalibrationMatrix, alpha: f32) -> [[f32; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = alpha * low.xyz_to_cam[i][j] + (1.0 - alpha) * high.xyz_to_cam[i][j];
        }
    }
    out
}

/// 复合色彩链的产物：矩阵本体 + 实际插值权重 + 场景白点。
pub struct CompositeColor {
    /// 复合矩阵 M_total（已逐行行和归一化）。
    pub matrix: [[f32; 3]; 3],
    /// 双标定插值实际用的 α（单矩阵时 `None`）。
    pub alpha: Option<f32>,
    /// 场景白点 w_XYZ（Y=1 归一）。
    pub white_xyz: [f32; 3],
}

/// 构造复合色彩矩阵。
pub fn composite_color_matrix(
    calibrations: &[CalibrationMatrix],
    neutral: [f32; 3],
    notes: &mut Vec<String>,
) -> Result<CompositeColor> {
    if calibrations.is_empty() {
        return Err(RawError::MissingColorMatrix);
    }
    let (cm, alpha) = if calibrations.len() == 1 {
        (calibrations[0].xyz_to_cam, None)
    } else {
        let mut sorted: Vec<&CalibrationMatrix> = calibrations.iter().collect();
        sorted.sort_by(|a, b| {
            a.illuminant_kelvin
                .unwrap_or(f32::INFINITY)
                .partial_cmp(&b.illuminant_kelvin.unwrap_or(f32::INFINITY))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let low = sorted[0];
        let high = sorted[sorted.len() - 1];
        match (low.illuminant_kelvin, high.illuminant_kelvin) {
            (Some(t_low), Some(t_high)) if t_high > t_low => {
                let m1 = 1.0e6 / t_low;
                let m2 = 1.0e6 / t_high;
                let (mut x, mut y) = (0.3127f32, 0.3290f32); // D65 初值（DNG 规范）
                let mut cm = low.xyz_to_cam;
                let mut alpha = 1.0f32;
                for _ in 0..5 {
                    let t = cct_mccamy(x, y);
                    let mired = 1.0e6 / t;
                    alpha = ((mired - m2) / (m1 - m2)).clamp(0.0, 1.0);
                    cm = interpolate_cm(low, high, alpha);
                    let w = mat3_mul_vec(&mat3_inverse(&cm)?, neutral);
                    let sum = w[0] + w[1] + w[2];
                    if !is_positive_finite(sum) {
                        return Err(RawError::InvalidFrame(
                            "场景白点色度迭代发散（XYZ 和非正）".to_string(),
                        ));
                    }
                    x = w[0] / sum;
                    y = w[1] / sum;
                }
                (cm, Some(alpha))
            }
            _ => {
                notes.push(
                    "双标定矩阵有一端缺色温（无 CCT 定版值），未做插值、退为单矩阵展开".to_string(),
                );
                (low.xyz_to_cam, None)
            }
        }
    };
    let cm_inv = mat3_inverse(&cm)?;
    let w_raw = mat3_mul_vec(&cm_inv, neutral);
    if !is_positive_finite(w_raw[1]) {
        return Err(RawError::InvalidFrame(format!(
            "场景白点 Y 分量非法：{w_raw:?}"
        )));
    }
    let w_xyz = [w_raw[0] / w_raw[1], 1.0, w_raw[2] / w_raw[1]];
    let bradford = bradford_adaptation(w_xyz, D65_WHITE_XYZ)?;
    let mut cm_inv_diag = cm_inv;
    for row in cm_inv_diag.iter_mut() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell *= neutral[j];
        }
    }
    let mut m_total = mat3_mul(&XYZ_D65_TO_SRGB, &mat3_mul(&bradford, &cm_inv_diag));
    for row in m_total.iter_mut() {
        let sum: f32 = row.iter().sum();
        if !is_positive_finite(sum) {
            return Err(RawError::InvalidFrame(format!(
                "复合色彩矩阵行和非法：{row:?}"
            )));
        }
        for cell in row.iter_mut() {
            *cell /= sum;
        }
    }
    Ok(CompositeColor {
        matrix: m_total,
        alpha,
        white_xyz: w_xyz,
    })
}

/// ⑨ 出口截零 + 有限性守门。`f32::max` 在一侧为 NaN 时返回另一侧，
pub fn clamp_exit(values: &mut [f32]) -> Result<()> {
    // Only +Inf stays non-finite after `v.max(0.0)` (-Inf and NaN clamp to 0.0).
    // Checking per 1024-float chunk lets LLVM auto-vectorize both the check and `vmaxps`.
    const CHUNK: usize = 1024;
    for (chunk_idx, chunk) in values.chunks_mut(CHUNK).enumerate() {
        let mut has_pos_inf = false;
        for &v in chunk.iter() {
            has_pos_inf |= v == f32::INFINITY;
        }
        if !has_pos_inf {
            for v in chunk.iter_mut() {
                *v = v.max(0.0);
            }
        } else {
            let base = chunk_idx * CHUNK;
            for (j, v) in chunk.iter_mut().enumerate() {
                *v = v.max(0.0);
                if !v.is_finite() {
                    return Err(RawError::NonFiniteOutput(format!(
                        "像素分量 #{} = {v}",
                        base + j
                    )));
                }
            }
        }
    }
    Ok(())
}

/// ⑧ 把方向变换作用于线性 RGB 三元组平面，返回（新宽，新高，新平面）。
pub fn apply_orientation_rgb(
    rgb: &[f32],
    width: usize,
    height: usize,
    orientation: u32,
) -> (usize, usize, Vec<f32>) {
    debug_assert_eq!(rgb.len(), width * height * 3);
    if !(2..=8).contains(&orientation) {
        return (width, height, rgb.to_vec());
    }
    let (out_w, out_h) = yanshi_core::orientation::output_size(width, height, orientation);
    let mut out = vec![0.0f32; out_w * out_h * 3];
    if width == 0 || height == 0 {
        return (out_w, out_h, out);
    }
    const TILE: usize = 32;
    let bands = if out_w * out_h >= 65_536 {
        grid_band_count(out_h)
    } else {
        1
    };
    let rows_per_band = out_h.div_ceil(bands);
    let out_row_len = out_w * 3;
    let chunks: Vec<&mut [f32]> = out.chunks_mut(rows_per_band * out_row_len).collect();
    run_row_bands(chunks, |band_out, band_idx| {
        let y_start = band_idx * rows_per_band;
        let band_rows = band_out.len() / out_row_len;
        match orientation {
            2 => {
                // (sx, sy) = (w - 1 - x, y)
                let row_len = width * 3;
                for (local_y, drow) in band_out.chunks_exact_mut(row_len).enumerate() {
                    let y = y_start + local_y;
                    let srow = &rgb[y * row_len..(y + 1) * row_len];
                    for (dst, src) in drow.chunks_exact_mut(3).zip(srow.chunks_exact(3).rev()) {
                        dst.copy_from_slice(src);
                    }
                }
            }
            3 => {
                // (sx, sy) = (w - 1 - x, h - 1 - y)
                let row_len = width * 3;
                for (local_y, drow) in band_out.chunks_exact_mut(row_len).enumerate() {
                    let sy = height - 1 - (y_start + local_y);
                    let srow = &rgb[sy * row_len..(sy + 1) * row_len];
                    for (dst, src) in drow.chunks_exact_mut(3).zip(srow.chunks_exact(3).rev()) {
                        dst.copy_from_slice(src);
                    }
                }
            }
            4 => {
                // (sx, sy) = (x, h - 1 - y)
                let row_len = width * 3;
                for (local_y, drow) in band_out.chunks_exact_mut(row_len).enumerate() {
                    let sy = height - 1 - (y_start + local_y);
                    drow.copy_from_slice(&rgb[sy * row_len..(sy + 1) * row_len]);
                }
            }
            5 => {
                // (sx, sy) = (y, x)
                for ty in (0..band_rows).step_by(TILE) {
                    let y_end = (ty + TILE).min(band_rows);
                    for tx in (0..out_w).step_by(TILE) {
                        let x_end = (tx + TILE).min(out_w);
                        for local_y in ty..y_end {
                            let y = y_start + local_y;
                            let drow = local_y * out_w;
                            for x in tx..x_end {
                                let s = (x * width + y) * 3;
                                let d = (drow + x) * 3;
                                band_out[d] = rgb[s];
                                band_out[d + 1] = rgb[s + 1];
                                band_out[d + 2] = rgb[s + 2];
                            }
                        }
                    }
                }
            }
            6 => {
                // (sx, sy) = (y, h - 1 - x)
                for ty in (0..band_rows).step_by(TILE) {
                    let y_end = (ty + TILE).min(band_rows);
                    for tx in (0..out_w).step_by(TILE) {
                        let x_end = (tx + TILE).min(out_w);
                        for local_y in ty..y_end {
                            let y = y_start + local_y;
                            let drow = local_y * out_w;
                            for x in tx..x_end {
                                let sy = height - 1 - x;
                                let s = (sy * width + y) * 3;
                                let d = (drow + x) * 3;
                                band_out[d] = rgb[s];
                                band_out[d + 1] = rgb[s + 1];
                                band_out[d + 2] = rgb[s + 2];
                            }
                        }
                    }
                }
            }
            7 => {
                // (sx, sy) = (w - 1 - y, h - 1 - x)
                for ty in (0..band_rows).step_by(TILE) {
                    let y_end = (ty + TILE).min(band_rows);
                    for tx in (0..out_w).step_by(TILE) {
                        let x_end = (tx + TILE).min(out_w);
                        for local_y in ty..y_end {
                            let sx = width - 1 - (y_start + local_y);
                            let drow = local_y * out_w;
                            for x in tx..x_end {
                                let sy = height - 1 - x;
                                let s = (sy * width + sx) * 3;
                                let d = (drow + x) * 3;
                                band_out[d] = rgb[s];
                                band_out[d + 1] = rgb[s + 1];
                                band_out[d + 2] = rgb[s + 2];
                            }
                        }
                    }
                }
            }
            8 => {
                // (sx, sy) = (w - 1 - y, x)
                for ty in (0..band_rows).step_by(TILE) {
                    let y_end = (ty + TILE).min(band_rows);
                    for tx in (0..out_w).step_by(TILE) {
                        let x_end = (tx + TILE).min(out_w);
                        for local_y in ty..y_end {
                            let sx = width - 1 - (y_start + local_y);
                            let drow = local_y * out_w;
                            for x in tx..x_end {
                                let s = (x * width + sx) * 3;
                                let d = (drow + x) * 3;
                                band_out[d] = rgb[s];
                                band_out[d + 1] = rgb[s + 1];
                                band_out[d + 2] = rgb[s + 2];
                            }
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    });
    (out_w, out_h, out)
}

/// 方向值的生效口径：文件值在 1..=8 时原样，其余（缺失／损坏）按 1。
pub fn effective_orientation(file_value: u32) -> u32 {
    if (1..=8).contains(&file_value) {
        file_value
    } else {
        1
    }
}

/// 组装 `raw_develop` 留痕记录（设计 5.6）：`develop` 与导入计划
#[allow(clippy::too_many_arguments)]
pub fn assemble_record(
    frame: &RawFrame,
    options: &DevelopOptions,
    ctx: &RecordContext,
    wb_multipliers: [f32; 3],
    baseline_exposure_ev: f32,
    color_alpha: Option<f32>,
    lens_match: Option<String>,
    applied_lens_profile: Option<AppliedLensProfile>,
) -> RawDevelopRecord {
    RawDevelopRecord {
        version: 1,
        source_blob: None,
        source_format: ctx.source_format.clone(),
        camera_make: ctx.camera_make.clone(),
        camera_model: ctx.camera_model.clone(),
        lens: ctx.lens.clone(),
        wb: options.wb,
        highlight_recovery: options.highlight,
        demosaic: options.demosaic,
        pre_exposure_ev: options.pre_exposure_ev,
        baseline_exposure_ev,
        wb_multipliers,
        black_levels: frame.black_levels.clone(),
        white_levels: frame.white_levels.clone(),
        cfa: frame.cfa.name().to_string(),
        orientation_applied: effective_orientation(frame.orientation),
        decoder_name: ctx.decoder_name.clone(),
        decoder_version: ctx.decoder_version.clone(),
        color_alpha,
        lens_exif: ctx.lens_exif.clone(),
        lens_match,
        applied_lens_profile,
        developed_max_edge: options.max_output_edge,
        tone: options.tone,
        tone_strength: options.tone_strength,
    }
}

/// 展开输出尺寸（B3 回显用）：与 `develop()` 的 ⑧⑨ 两步同口径——先按
pub fn developed_dimensions(
    width: u32,
    height: u32,
    orientation: u32,
    max_edge: Option<u32>,
) -> (u32, u32) {
    let (w, h) =
        yanshi_core::orientation::output_size(width as usize, height as usize, orientation);
    let (w, h) = match max_edge {
        Some(edge) => downscale_dimensions(w, h, edge),
        None => (w, h),
    };
    (w as u32, h as u32)
}

fn downscale_dimensions(width: usize, height: usize, max_edge: u32) -> (usize, usize) {
    let max_dim = width.max(height);
    if max_dim <= max_edge as usize {
        return (width, height);
    }
    let new_w = ((width as u64 * u64::from(max_edge)) / max_dim as u64).max(1) as usize;
    let new_h = ((height as u64 * u64::from(max_edge)) / max_dim as u64).max(1) as usize;
    (new_w, new_h)
}

fn downscale_rgb_to_edge(
    rgb: Vec<f32>,
    width: usize,
    height: usize,
    max_edge: u32,
) -> (usize, usize, Vec<f32>) {
    let max_dim = width.max(height);
    if max_dim <= max_edge as usize {
        return (width, height, rgb);
    }
    let (new_w, new_h) = downscale_dimensions(width, height, max_edge);
    let scale_x = width as f64 / new_w as f64;
    let scale_y = height as f64 / new_h as f64;
    let mut col_weights: Vec<(usize, f64)> = Vec::with_capacity(width + new_w);
    let mut col_ranges: Vec<(usize, usize)> = Vec::with_capacity(new_w);
    for ox in 0..new_w {
        let x0 = ox as f64 * scale_x;
        let x1 = (ox + 1) as f64 * scale_x;
        let sx_from = x0.floor() as usize;
        let sx_to = (x1.ceil() as usize).min(width);
        let start = col_weights.len();
        for sx in sx_from..sx_to {
            let wx = (x1.min((sx + 1) as f64) - x0.max(sx as f64)).max(0.0);
            if wx != 0.0 {
                col_weights.push((sx * 3, wx));
            }
        }
        col_ranges.push((start, col_weights.len()));
    }
    let mut out = vec![0.0f32; new_w * new_h * 3];
    let bands = grid_band_count(new_h);
    let rows_per_band = new_h.div_ceil(bands);
    let chunks: Vec<&mut [f32]> = out.chunks_mut(rows_per_band * new_w * 3).collect();
    let col_weights_ref = &col_weights;
    let col_ranges_ref = &col_ranges;
    let rgb_ref = &rgb;
    let src_row_len = width * 3;
    run_row_bands(chunks, |band_out, band_idx| {
        let oy_start = band_idx * rows_per_band;
        let band_rows = band_out.len() / (new_w * 3);
        let mut acc_row = vec![[0.0f64; 4]; new_w];
        for local_oy in 0..band_rows {
            let oy = oy_start + local_oy;
            let y0 = oy as f64 * scale_y;
            let y1 = (oy + 1) as f64 * scale_y;
            let sy_from = y0.floor() as usize;
            let sy_to = (y1.ceil() as usize).min(height);
            acc_row.fill([0.0f64; 4]);
            for sy in sy_from..sy_to {
                let wy = (y1.min((sy + 1) as f64) - y0.max(sy as f64)).max(0.0);
                if wy == 0.0 {
                    continue;
                }
                let src_row = &rgb_ref[sy * src_row_len..(sy + 1) * src_row_len];
                for (acc, &(w_start, w_end)) in acc_row.iter_mut().zip(col_ranges_ref.iter()) {
                    let mut a0 = acc[0];
                    let mut a1 = acc[1];
                    let mut a2 = acc[2];
                    let mut ws = acc[3];
                    for &(sx3, wx) in &col_weights_ref[w_start..w_end] {
                        let wgt = wx * wy;
                        a0 += f64::from(src_row[sx3]) * wgt;
                        a1 += f64::from(src_row[sx3 + 1]) * wgt;
                        a2 += f64::from(src_row[sx3 + 2]) * wgt;
                        ws += wgt;
                    }
                    acc[0] = a0;
                    acc[1] = a1;
                    acc[2] = a2;
                    acc[3] = ws;
                }
            }
            let dst_row = &mut band_out[local_oy * new_w * 3..(local_oy + 1) * new_w * 3];
            for (dst, acc) in dst_row.chunks_exact_mut(3).zip(acc_row.iter()) {
                let wsum = acc[3];
                dst[0] = (acc[0] / wsum) as f32;
                dst[1] = (acc[1] / wsum) as f32;
                dst[2] = (acc[2] / wsum) as f32;
            }
        }
    });
    (new_w, new_h, out)
}

/// 基调曲线控制点（设计 §3.3 初值表，线性域）：温和 S 形——暗部在恒等线
pub const TONE_CURVE_POINTS: &[(f32, f32)] = &[
    (0.00, 0.000),
    (0.02, 0.015),
    (0.05, 0.038),
    (0.18, 0.175),
    (0.40, 0.415),
    (0.70, 0.725),
    (0.90, 0.885),
    (1.00, 1.000),
];

/// 基调曲线求值：分段线性插值 + 强度混合 `lerp(in, curve(in), strength)`。
const TONE_SEG_X0: [f32; 7] = [0.00, 0.02, 0.05, 0.18, 0.40, 0.70, 0.90];
const TONE_SEG_Y0: [f32; 7] = [0.000, 0.015, 0.038, 0.175, 0.415, 0.725, 0.885];
const TONE_SEG_DX: [f32; 7] = [
    0.02 - 0.00,
    0.05 - 0.02,
    0.18 - 0.05,
    0.40 - 0.18,
    0.70 - 0.40,
    0.90 - 0.70,
    1.00 - 0.90,
];
const TONE_SEG_DY: [f32; 7] = [
    0.015 - 0.000,
    0.038 - 0.015,
    0.175 - 0.038,
    0.415 - 0.175,
    0.725 - 0.415,
    0.885 - 0.725,
    1.000 - 0.885,
];
const TONE_SEG_SLOPE: [f32; 7] = [
    TONE_SEG_DY[0] / TONE_SEG_DX[0],
    TONE_SEG_DY[1] / TONE_SEG_DX[1],
    TONE_SEG_DY[2] / TONE_SEG_DX[2],
    TONE_SEG_DY[3] / TONE_SEG_DX[3],
    TONE_SEG_DY[4] / TONE_SEG_DX[4],
    TONE_SEG_DY[5] / TONE_SEG_DX[5],
    TONE_SEG_DY[6] / TONE_SEG_DX[6],
];

#[inline]
pub fn tone_curve_value(x: f32, strength: f32) -> f32 {
    if strength == 0.0 || !x.is_finite() || x <= 0.0 {
        return x;
    }
    let curved = if x <= 1.0 {
        let idx = usize::from(x > 0.02)
            + usize::from(x > 0.05)
            + usize::from(x > 0.18)
            + usize::from(x > 0.40)
            + usize::from(x > 0.70)
            + usize::from(x > 0.90);
        TONE_SEG_Y0[idx] + (x - TONE_SEG_X0[idx]) * TONE_SEG_SLOPE[idx]
    } else {
        1.000 + (x - 1.00) * TONE_SEG_SLOPE[6]
    };
    x + (curved - x) * strength
}

/// ⑧′ 把基调曲线作用于线性 RGB 三元组平面（原地，不新增缓冲，
pub fn apply_baseline_tone(rgb: &mut [f32], strength: f32) {
    if strength == 0.0 || rgb.is_empty() {
        return;
    }
    let bands = if rgb.len() >= 192_000 {
        grid_band_count(rgb.len() / 1024)
    } else {
        1
    };
    if bands <= 1 {
        for v in rgb.iter_mut() {
            *v = tone_curve_value(*v, strength);
        }
    } else {
        let chunk_len = rgb.len().div_ceil(bands);
        let chunks: Vec<&mut [f32]> = rgb.chunks_mut(chunk_len).collect();
        run_row_bands(chunks, |band, _| {
            for v in band.iter_mut() {
                *v = tone_curve_value(*v, strength);
            }
        });
    }
}

/// 展开一帧（无镜头校正）：设计 5.1 主链，行为与前三包逐位一致。
pub fn develop(
    frame: &RawFrame,
    options: &DevelopOptions,
    ctx: &RecordContext,
) -> Result<DevelopedImage> {
    develop_with_lens(frame, options, ctx, None)
}

/// 一次带镜头校正的展开所需的三件套（计划 + 留痕 + 匹配状态标签）：
pub struct LensExecution<'a> {
    pub plan: &'a LensCorrectionPlan,
    pub profile: &'a AppliedLensProfile,
    /// 五态标签：matched / manual（develop 路径只会出现这两种；
    pub lens_match: &'a str,
}

/// 展开一帧（可带镜头校正计划）：`lens` 为 None 时与 `develop`
pub fn develop_with_lens(
    frame: &RawFrame,
    options: &DevelopOptions,
    ctx: &RecordContext,
    lens: Option<LensExecution<'_>>,
) -> Result<DevelopedImage> {
    let lens_plan = lens.as_ref().map(|exec| exec.plan);
    options.validate()?;
    if frame.width == 0 || frame.height == 0 || frame.mosaic.len() != frame.width * frame.height {
        return Err(RawError::InvalidFrame(format!(
            "帧尺寸 {}×{} 与像素数 {} 对不上",
            frame.width,
            frame.height,
            frame.mosaic.len()
        )));
    }
    let mut notes = Vec::new();
    let vig_field: Option<Vec<f32>> = lens_plan.and_then(|plan| {
        plan.vignette
            .as_ref()
            .map(|model| crate::lens::vignette_gain_field(model, frame.width, frame.height))
    });
    if options.wb == crate::frame::WbMode::Auto {
        notes.push(
            "wb=auto 当前未实现独立自动白平衡估计，已回退使用文件 as-shot 白平衡乘子".to_string(),
        );
    }
    let multipliers = renormalized_wb_multipliers(frame)?;
    // 融合 ① 归一化 + ② 暗角 + ③ 白平衡 为单遍并行带状扫描（消除 2× 全帧 DRAM 读写）
    let plane = {
        validate_levels(frame)?;
        let width = frame.width;
        let height = frame.height;
        let period = frame.cfa.period();
        let count = period * period;
        let mut inv_denoms = Vec::with_capacity(count);
        for phase in 0..count {
            inv_denoms.push(1.0 / (frame.white_levels[phase] - frame.black_levels[phase]));
        }
        let mut wb_table = Vec::with_capacity(count);
        for py in 0..period {
            for px in 0..period {
                wb_table.push(multipliers[frame.cfa.channel_at(px, py).index()]);
            }
        }
        let mut out = vec![0.0f32; frame.mosaic.len()];
        let bands = if width.saturating_mul(height) >= 65_536 {
            grid_band_count(height)
        } else {
            1
        };
        let rows_per_band = height.div_ceil(bands.max(1));
        let dst_bands: Vec<&mut [f32]> = out.chunks_mut(rows_per_band * width).collect();
        let mosaic = &frame.mosaic;
        let blacks = &frame.black_levels;
        let vig_ref = vig_field.as_deref();
        run_row_bands(dst_bands, |band_dst, band_idx| {
            let y_start = band_idx * rows_per_band;
            let band_rows = band_dst.len() / width;
            let band_src = &mosaic[y_start * width..(y_start + band_rows) * width];
            let band_vig = vig_ref.map(|f| &f[y_start * width..(y_start + band_rows) * width]);
            if period == 2 {
                for (local_y, (dst_row, src_row)) in band_dst
                    .chunks_exact_mut(width)
                    .zip(band_src.chunks_exact(width))
                    .enumerate()
                {
                    let y = y_start + local_y;
                    let row_base = (y & 1) * 2;
                    let b0 = blacks[row_base];
                    let id0 = inv_denoms[row_base];
                    let m0 = wb_table[row_base];
                    let b1 = blacks[row_base + 1];
                    let id1 = inv_denoms[row_base + 1];
                    let m1 = wb_table[row_base + 1];
                    if let Some(v_all) = band_vig {
                        let v_row = &v_all[local_y * width..(local_y + 1) * width];
                        let mut d_it = dst_row.chunks_exact_mut(2);
                        let mut s_it = src_row.chunks_exact(2);
                        let mut v_it = v_row.chunks_exact(2);
                        for ((d, s), v) in d_it.by_ref().zip(s_it.by_ref()).zip(v_it.by_ref()) {
                            d[0] = ((s[0] - b0) * id0).min(1.0) * v[0] * m0;
                            d[1] = ((s[1] - b1) * id1).min(1.0) * v[1] * m1;
                        }
                        if let (Some(dr), Some(&sr)) = (d_it.into_remainder().first_mut(), s_it.remainder().first()) {
                            let vr = v_it.remainder()[0];
                            *dr = ((sr - b0) * id0).min(1.0) * vr * m0;
                        }
                    } else {
                        let mut d_it = dst_row.chunks_exact_mut(2);
                        let mut s_it = src_row.chunks_exact(2);
                        for (d, s) in d_it.by_ref().zip(s_it.by_ref()) {
                            d[0] = ((s[0] - b0) * id0).min(1.0) * m0;
                            d[1] = ((s[1] - b1) * id1).min(1.0) * m1;
                        }
                        if let (Some(dr), Some(&sr)) = (d_it.into_remainder().first_mut(), s_it.remainder().first()) {
                            *dr = ((sr - b0) * id0).min(1.0) * m0;
                        }
                    }
                }
            } else {
                for (local_y, (dst_row, src_row)) in band_dst
                    .chunks_exact_mut(width)
                    .zip(band_src.chunks_exact(width))
                    .enumerate()
                {
                    let y = y_start + local_y;
                    let row_base = (y % period) * period;
                    let v_row = band_vig.map(|v| &v[local_y * width..(local_y + 1) * width]);
                    let mut px = 0usize;
                    for (x, (d, &raw)) in dst_row.iter_mut().zip(src_row.iter()).enumerate() {
                        let phase = row_base + px;
                        let mut v = ((raw - blacks[phase]) * inv_denoms[phase]).min(1.0);
                        if let Some(vr) = v_row {
                            v *= vr[x];
                        }
                        *d = v * wb_table[phase];
                        px += 1;
                        if px == period {
                            px = 0;
                        }
                    }
                }
            }
        });
        out
    };
    let quick_grid = options.max_output_edge.is_some() && frame.cfa.bayer().is_none();
    if quick_grid {
        notes.push(
            "预览档快速解马赛克（C3-d 简化 tap 集）：预览像素与全档成品不同源，勿当成品用"
                .to_string(),
        );
    }
    let mut rgb_camera = if quick_grid {
        demosaic_grid_quick(&plane, frame.width, frame.height, &frame.cfa)
    } else {
        demosaic(
            &plane,
            frame.width,
            frame.height,
            frame.cfa.clone(),
            options.demosaic,
        )
    };
    drop(plane);
    highlight_recover(
        &mut rgb_camera,
        frame.width,
        frame.height,
        multipliers,
        vig_field.as_deref(),
    )?;
    if options.highlight == HighlightMode::Chroma {
        highlight_chroma_recover(
            &mut rgb_camera,
            frame.width,
            frame.height,
            multipliers,
            vig_field.as_deref(),
        )?;
    }
    drop(vig_field);
    let rgb_camera = match lens_plan.and_then(|plan| plan.warp.as_ref()) {
        Some(model) => warp_rgb(&rgb_camera, frame.width, frame.height, model),
        None => rgb_camera,
    };
    let neutral = as_shot_neutral(frame)?;
    let composite = composite_color_matrix(&frame.color_matrices, neutral, &mut notes)?;
    let m_total = composite.matrix;
    let alpha = composite.alpha;
    let baseline = match frame.baseline_exposure_ev {
        Some(ev) => ev,
        None => {
            notes.push(
                "BaselineExposure 不可得（rawler 0.7.2 未暴露该标签），按 0 EV 处理".to_string(),
            );
            0.0
        }
    };
    let gain = libm::powf(2.0, baseline + options.pre_exposure_ev);
    let m_scaled = [
        [m_total[0][0] * gain, m_total[0][1] * gain, m_total[0][2] * gain],
        [m_total[1][0] * gain, m_total[1][1] * gain, m_total[1][2] * gain],
        [m_total[2][0] * gain, m_total[2][1] * gain, m_total[2][2] * gain],
    ];
    let mut rgb = rgb_camera;
    let orientation = effective_orientation(frame.orientation);
    let do_tone = options.tone == ToneMode::Standard && options.tone_strength != 0.0;
    let tone_s = options.tone_strength;
    let can_fuse_exit = orientation == 1 && options.max_output_edge.is_none();

    let ccm_bands = if rgb.len() >= 192_000 {
        grid_band_count(rgb.len() / 1024)
    } else {
        1
    };

    let (out_w, out_h, rgb) = if can_fuse_exit {
        // 融合 ⑦ CCM*gain + ⑧' 基调曲线 + ⑨ 出口截零守门 为单遍并行扫描（3× DRAM 带宽削减）
        let inf_idx = std::sync::atomic::AtomicUsize::new(usize::MAX);
        let pixels_per_band = (rgb.len() / 3).div_ceil(ccm_bands.max(1));
        let chunks: Vec<&mut [f32]> = rgb.chunks_mut(pixels_per_band * 3).collect();
        let inf_ref = &inf_idx;
        run_row_bands(chunks, |band, band_idx| {
            let base = band_idx * pixels_per_band * 3;
            let mut local_inf = usize::MAX;
            if do_tone {
                for (pi, pixel) in band.chunks_exact_mut(3).enumerate() {
                    let out = mat3_mul_vec(&m_scaled, [pixel[0], pixel[1], pixel[2]]);
                    let r = tone_curve_value(out[0], tone_s).max(0.0);
                    let g = tone_curve_value(out[1], tone_s).max(0.0);
                    let b = tone_curve_value(out[2], tone_s).max(0.0);
                    if (!r.is_finite() || !g.is_finite() || !b.is_finite()) && local_inf == usize::MAX {
                        let off = base + pi * 3;
                        local_inf = if !r.is_finite() { off } else if !g.is_finite() { off + 1 } else { off + 2 };
                    }
                    pixel[0] = r;
                    pixel[1] = g;
                    pixel[2] = b;
                }
            } else {
                for (pi, pixel) in band.chunks_exact_mut(3).enumerate() {
                    let out = mat3_mul_vec(&m_scaled, [pixel[0], pixel[1], pixel[2]]);
                    let r = out[0].max(0.0);
                    let g = out[1].max(0.0);
                    let b = out[2].max(0.0);
                    if (!r.is_finite() || !g.is_finite() || !b.is_finite()) && local_inf == usize::MAX {
                        let off = base + pi * 3;
                        local_inf = if !r.is_finite() { off } else if !g.is_finite() { off + 1 } else { off + 2 };
                    }
                    pixel[0] = r;
                    pixel[1] = g;
                    pixel[2] = b;
                }
            }
            if local_inf != usize::MAX {
                inf_ref.fetch_min(local_inf, std::sync::atomic::Ordering::Relaxed);
            }
        });
        let found_inf = inf_idx.load(std::sync::atomic::Ordering::Relaxed);
        if found_inf != usize::MAX {
            return Err(RawError::NonFiniteOutput(format!(
                "像素分量 #{} = {}",
                found_inf, rgb[found_inf]
            )));
        }
        if do_tone {
            notes.push(format!(
                "基调曲线 standard 已应用（tone_strength={}）",
                options.tone_strength
            ));
        } else if options.tone == ToneMode::Off
            && options.tone_strength != 0.0
            && options.tone_strength != 1.0
        {
            notes.push(format!(
                "tone=off：已给 tone_strength={}，已忽略",
                options.tone_strength
            ));
        }
        (frame.width, frame.height, rgb)
    } else {
        if ccm_bands <= 1 {
            for pixel in rgb.chunks_exact_mut(3) {
                let out = mat3_mul_vec(&m_scaled, [pixel[0], pixel[1], pixel[2]]);
                pixel[0] = out[0];
                pixel[1] = out[1];
                pixel[2] = out[2];
            }
        } else {
            let pixels_per_band = (rgb.len() / 3).div_ceil(ccm_bands);
            let chunks: Vec<&mut [f32]> = rgb.chunks_mut(pixels_per_band * 3).collect();
            run_row_bands(chunks, |band, _| {
                for pixel in band.chunks_exact_mut(3) {
                    let out = mat3_mul_vec(&m_scaled, [pixel[0], pixel[1], pixel[2]]);
                    pixel[0] = out[0];
                    pixel[1] = out[1];
                    pixel[2] = out[2];
                }
            });
        }
        let (out_w, out_h, mut rgb) = if orientation == 1 {
            (frame.width, frame.height, rgb)
        } else {
            apply_orientation_rgb(&rgb, frame.width, frame.height, orientation)
        };
        if do_tone {
            apply_baseline_tone(&mut rgb, options.tone_strength);
            notes.push(format!(
                "基调曲线 standard 已应用（tone_strength={}）",
                options.tone_strength
            ));
        } else if options.tone == ToneMode::Off
            && options.tone_strength != 0.0
            && options.tone_strength != 1.0
        {
            notes.push(format!(
                "tone=off：已给 tone_strength={}，已忽略",
                options.tone_strength
            ));
        }
        let (out_w, out_h, mut rgb) = match options.max_output_edge {
            Some(edge) => {
                let shrunk = downscale_rgb_to_edge(rgb, out_w, out_h, edge);
                notes.push(format!(
                    "预览档展开（max_output_edge={edge}）：输出 {}×{}，预览像素与全档成品不同源，勿当成品用",
                    shrunk.0, shrunk.1
                ));
                shrunk
            }
            None => (out_w, out_h, rgb),
        };
        clamp_exit(&mut rgb)?;
        (out_w, out_h, rgb)
    };
    let (lens_match, applied) = match &lens {
        Some(exec) => (
            Some(exec.lens_match.to_string()),
            Some(exec.profile.clone()),
        ),
        None => (None, None),
    };
    let record = assemble_record(
        frame,
        options,
        ctx,
        multipliers,
        baseline,
        alpha,
        lens_match,
        applied,
    );
    Ok(DevelopedImage {
        width: out_w as u32,
        height: out_h as u32,
        rgb_linear: rgb,
        record,
        notes,
    })
}

#[cfg(test)]
#[path = "develop_tests.rs"]
mod tests;
