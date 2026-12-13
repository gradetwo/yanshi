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
    let mut denoms = Vec::with_capacity(count);
    for phase in 0..count {
        denoms.push(frame.white_levels[phase] - frame.black_levels[phase]);
    }
    if period == 2 {
        for (y, (dst_row, src_row)) in out
            .chunks_exact_mut(width)
            .zip(frame.mosaic.chunks_exact(width))
            .enumerate()
        {
            let row_base = (y & 1) * 2;
            let b0 = frame.black_levels[row_base];
            let d0 = denoms[row_base];
            let b1 = frame.black_levels[row_base + 1];
            let d1 = denoms[row_base + 1];
            let mut dst_chunks = dst_row.chunks_exact_mut(2);
            let mut src_chunks = src_row.chunks_exact(2);
            for (d, s) in dst_chunks.by_ref().zip(src_chunks.by_ref()) {
                d[0] = ((s[0] - b0) / d0).min(1.0);
                d[1] = ((s[1] - b1) / d1).min(1.0);
            }
            if let (Some(d_rem), Some(&s_rem)) = (
                dst_chunks.into_remainder().first_mut(),
                src_chunks.remainder().first(),
            ) {
                *d_rem = ((s_rem - b0) / d0).min(1.0);
            }
        }
    } else {
        for (y, (dst_row, src_row)) in out
            .chunks_exact_mut(width)
            .zip(frame.mosaic.chunks_exact(width))
            .enumerate()
        {
            let row_base = (y % period) * period;
            let mut px = 0usize;
            for (d, &raw) in dst_row.iter_mut().zip(src_row.iter()) {
                let phase = row_base + px;
                *d = ((raw - frame.black_levels[phase]) / denoms[phase]).min(1.0);
                px += 1;
                if px == period {
                    px = 0;
                }
            }
        }
    }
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

fn reflect_index(i: isize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let period = (2 * n - 2) as isize;
    let m = i.rem_euclid(period);
    if m >= n as isize {
        (period - m) as usize
    } else {
        m as usize
    }
}

/// ④ 解马赛克：输入归一化 + 已乘 WB 的马赛克平面，输出 RGB 三元组平面。
pub fn demosaic(
    plane: &[f32],
    width: usize,
    height: usize,
    cfa: CfaGrid,
    kind: Demosaic,
) -> Vec<f32> {
    match cfa.bayer() {
        Some(pattern) => demosaic_bayer(plane, width, height, pattern, kind),
        None => demosaic_grid(plane, width, height, &cfa),
    }
}

#[inline]
fn demosaic_bayer_pixel_slow(
    plane: &[f32],
    width: usize,
    height: usize,
    cfa: CfaPattern,
    weights: [f32; 3],
    x: isize,
    y: isize,
) -> [f32; 3] {
    let [alpha, beta, gamma] = weights;
    let sample = |sx: isize, sy: isize| -> f32 {
        plane[reflect_index(sy, height) * width + reflect_index(sx, width)]
    };
    let here = cfa.channel_at(x as usize, y as usize);
    let center = sample(x, y);
    let lap_axial =
        center - (sample(x - 2, y) + sample(x + 2, y) + sample(x, y - 2) + sample(x, y + 2)) * 0.25;
    let mut rgb = [0.0f32; 3];
    rgb[here.index()] = center;
    for channel in [Channel::R, Channel::G, Channel::B] {
        if channel == here {
            continue;
        }
        let estimate = if channel == Channel::G {
            let base =
                (sample(x - 1, y) + sample(x + 1, y) + sample(x, y - 1) + sample(x, y + 1)) * 0.25;
            base + alpha * lap_axial
        } else if here == Channel::G {
            let horizontal = cfa.channel_at((x + 1) as usize, y as usize) == channel;
            let base = if horizontal {
                (sample(x - 1, y) + sample(x + 1, y)) * 0.5
            } else {
                (sample(x, y - 1) + sample(x, y + 1)) * 0.5
            };
            let lap_diag = center
                - (sample(x - 1, y - 1)
                    + sample(x - 1, y + 1)
                    + sample(x + 1, y - 1)
                    + sample(x + 1, y + 1))
                    * 0.25;
            base + beta * lap_diag
        } else {
            let base = (sample(x - 1, y - 1)
                + sample(x - 1, y + 1)
                + sample(x + 1, y - 1)
                + sample(x + 1, y + 1))
                * 0.25;
            base + gamma * lap_axial
        };
        rgb[channel.index()] = estimate;
    }
    rgb
}

fn demosaic_bayer(
    plane: &[f32],
    width: usize,
    height: usize,
    cfa: CfaPattern,
    kind: Demosaic,
) -> Vec<f32> {
    debug_assert_eq!(plane.len(), width * height);
    let (alpha, beta, gamma) = match kind {
        Demosaic::MalvarHeCutler => (0.5f32, 0.625f32, 0.75f32),
        Demosaic::Bilinear => (0.0, 0.0, 0.0),
    };
    let mut out = vec![0.0f32; width * height * 3];
    if width == 0 || height == 0 {
        return out;
    }
    let row_stride = width * 3;
    let bands = if width.saturating_mul(height) >= 65_536 {
        grid_band_count(height)
    } else {
        1
    };
    let rows_per_band = height.div_ceil(bands.max(1));
    let chunks: Vec<&mut [f32]> = out.chunks_mut(rows_per_band * row_stride).collect();
    run_row_bands(chunks, |band_out, band_idx| {
        let y_start = band_idx * rows_per_band;
        let band_rows = band_out.len() / row_stride;
        for local_y in 0..band_rows {
            let y = y_start + local_y;
            let dst_row = &mut band_out[local_y * row_stride..(local_y + 1) * row_stride];
            if y < 2 || y + 2 >= height || width < 5 {
                for x in 0..width {
                    let rgb = demosaic_bayer_pixel_slow(
                        plane,
                        width,
                        height,
                        cfa,
                        [alpha, beta, gamma],
                        x as isize,
                        y as isize,
                    );
                    dst_row[x * 3..x * 3 + 3].copy_from_slice(&rgb);
                }
                continue;
            }
            for x in [0usize, 1, width - 2, width - 1] {
                let rgb = demosaic_bayer_pixel_slow(
                    plane,
                    width,
                    height,
                    cfa,
                    [alpha, beta, gamma],
                    x as isize,
                    y as isize,
                );
                dst_row[x * 3..x * 3 + 3].copy_from_slice(&rgb);
            }
            let rm2 = &plane[(y - 2) * width..(y - 1) * width];
            let rm1 = &plane[(y - 1) * width..y * width];
            let r0 = &plane[y * width..(y + 1) * width];
            let rp1 = &plane[(y + 1) * width..(y + 2) * width];
            let rp2 = &plane[(y + 2) * width..(y + 3) * width];

            let c_even = cfa.channel_at(0, y & 1);
            let c_odd = cfa.channel_at(1, y & 1);
            let x_end = width - 2;
            let inner_dst = &mut dst_row[6..x_end * 3];

            match (c_even, c_odd) {
                (Channel::R, Channel::G) => {
                    let mut pairs = inner_dst.chunks_exact_mut(6);
                    let mut x = 2usize;
                    for pair in &mut pairs {
                        // Even x: R
                        let c = r0[x];
                        let lap = c - (r0[x - 2] + r0[x + 2] + rm2[x] + rp2[x]) * 0.25;
                        let g = (r0[x - 1] + r0[x + 1] + rm1[x] + rp1[x]) * 0.25 + alpha * lap;
                        let b = (rm1[x - 1] + rp1[x - 1] + rm1[x + 1] + rp1[x + 1]) * 0.25
                            + gamma * lap;
                        pair[0] = c;
                        pair[1] = g;
                        pair[2] = b;

                        // Odd x+1: G (R horizontal, B vertical)
                        let x1 = x + 1;
                        let c1 = r0[x1];
                        let lap_d =
                            c1 - (rm1[x1 - 1] + rp1[x1 - 1] + rm1[x1 + 1] + rp1[x1 + 1]) * 0.25;
                        let r1 = (r0[x1 - 1] + r0[x1 + 1]) * 0.5 + beta * lap_d;
                        let b1 = (rm1[x1] + rp1[x1]) * 0.5 + beta * lap_d;
                        pair[3] = r1;
                        pair[4] = c1;
                        pair[5] = b1;
                        x += 2;
                    }
                    let rem = pairs.into_remainder();
                    if rem.len() == 3 {
                        let c = r0[x];
                        let lap = c - (r0[x - 2] + r0[x + 2] + rm2[x] + rp2[x]) * 0.25;
                        let g = (r0[x - 1] + r0[x + 1] + rm1[x] + rp1[x]) * 0.25 + alpha * lap;
                        let b = (rm1[x - 1] + rp1[x - 1] + rm1[x + 1] + rp1[x + 1]) * 0.25
                            + gamma * lap;
                        rem[0] = c;
                        rem[1] = g;
                        rem[2] = b;
                    }
                }
                (Channel::G, Channel::R) => {
                    let mut pairs = inner_dst.chunks_exact_mut(6);
                    let mut x = 2usize;
                    for pair in &mut pairs {
                        // Even x: G (R horizontal, B vertical)
                        let c = r0[x];
                        let lap_d = c - (rm1[x - 1] + rp1[x - 1] + rm1[x + 1] + rp1[x + 1]) * 0.25;
                        let r = (r0[x - 1] + r0[x + 1]) * 0.5 + beta * lap_d;
                        let b = (rm1[x] + rp1[x]) * 0.5 + beta * lap_d;
                        pair[0] = r;
                        pair[1] = c;
                        pair[2] = b;

                        // Odd x+1: R
                        let x1 = x + 1;
                        let c1 = r0[x1];
                        let lap = c1 - (r0[x1 - 2] + r0[x1 + 2] + rm2[x1] + rp2[x1]) * 0.25;
                        let g1 = (r0[x1 - 1] + r0[x1 + 1] + rm1[x1] + rp1[x1]) * 0.25 + alpha * lap;
                        let b1 = (rm1[x1 - 1] + rp1[x1 - 1] + rm1[x1 + 1] + rp1[x1 + 1]) * 0.25
                            + gamma * lap;
                        pair[3] = c1;
                        pair[4] = g1;
                        pair[5] = b1;
                        x += 2;
                    }
                    let rem = pairs.into_remainder();
                    if rem.len() == 3 {
                        let c = r0[x];
                        let lap_d = c - (rm1[x - 1] + rp1[x - 1] + rm1[x + 1] + rp1[x + 1]) * 0.25;
                        let r = (r0[x - 1] + r0[x + 1]) * 0.5 + beta * lap_d;
                        let b = (rm1[x] + rp1[x]) * 0.5 + beta * lap_d;
                        rem[0] = r;
                        rem[1] = c;
                        rem[2] = b;
                    }
                }
                (Channel::B, Channel::G) => {
                    let mut pairs = inner_dst.chunks_exact_mut(6);
                    let mut x = 2usize;
                    for pair in &mut pairs {
                        // Even x: B
                        let c = r0[x];
                        let lap = c - (r0[x - 2] + r0[x + 2] + rm2[x] + rp2[x]) * 0.25;
                        let r = (rm1[x - 1] + rp1[x - 1] + rm1[x + 1] + rp1[x + 1]) * 0.25
                            + gamma * lap;
                        let g = (r0[x - 1] + r0[x + 1] + rm1[x] + rp1[x]) * 0.25 + alpha * lap;
                        pair[0] = r;
                        pair[1] = g;
                        pair[2] = c;

                        // Odd x+1: G (B horizontal, R vertical)
                        let x1 = x + 1;
                        let c1 = r0[x1];
                        let lap_d =
                            c1 - (rm1[x1 - 1] + rp1[x1 - 1] + rm1[x1 + 1] + rp1[x1 + 1]) * 0.25;
                        let r1 = (rm1[x1] + rp1[x1]) * 0.5 + beta * lap_d;
                        let b1 = (r0[x1 - 1] + r0[x1 + 1]) * 0.5 + beta * lap_d;
                        pair[3] = r1;
                        pair[4] = c1;
                        pair[5] = b1;
                        x += 2;
                    }
                    let rem = pairs.into_remainder();
                    if rem.len() == 3 {
                        let c = r0[x];
                        let lap = c - (r0[x - 2] + r0[x + 2] + rm2[x] + rp2[x]) * 0.25;
                        let r = (rm1[x - 1] + rp1[x - 1] + rm1[x + 1] + rp1[x + 1]) * 0.25
                            + gamma * lap;
                        let g = (r0[x - 1] + r0[x + 1] + rm1[x] + rp1[x]) * 0.25 + alpha * lap;
                        rem[0] = r;
                        rem[1] = g;
                        rem[2] = c;
                    }
                }
                _ => {
                    // (Channel::G, Channel::B)
                    let mut pairs = inner_dst.chunks_exact_mut(6);
                    let mut x = 2usize;
                    for pair in &mut pairs {
                        // Even x: G (B horizontal, R vertical)
                        let c = r0[x];
                        let lap_d = c - (rm1[x - 1] + rp1[x - 1] + rm1[x + 1] + rp1[x + 1]) * 0.25;
                        let r = (rm1[x] + rp1[x]) * 0.5 + beta * lap_d;
                        let b = (r0[x - 1] + r0[x + 1]) * 0.5 + beta * lap_d;
                        pair[0] = r;
                        pair[1] = c;
                        pair[2] = b;

                        // Odd x+1: B
                        let x1 = x + 1;
                        let c1 = r0[x1];
                        let lap = c1 - (r0[x1 - 2] + r0[x1 + 2] + rm2[x1] + rp2[x1]) * 0.25;
                        let r1 = (rm1[x1 - 1] + rp1[x1 - 1] + rm1[x1 + 1] + rp1[x1 + 1]) * 0.25
                            + gamma * lap;
                        let g1 = (r0[x1 - 1] + r0[x1 + 1] + rm1[x1] + rp1[x1]) * 0.25 + alpha * lap;
                        pair[3] = r1;
                        pair[4] = g1;
                        pair[5] = c1;
                        x += 2;
                    }
                    let rem = pairs.into_remainder();
                    if rem.len() == 3 {
                        let c = r0[x];
                        let lap_d = c - (rm1[x - 1] + rp1[x - 1] + rm1[x + 1] + rp1[x + 1]) * 0.25;
                        let r = (rm1[x] + rp1[x]) * 0.5 + beta * lap_d;
                        let b = (r0[x - 1] + r0[x + 1]) * 0.5 + beta * lap_d;
                        rem[0] = r;
                        rem[1] = c;
                        rem[2] = b;
                    }
                }
            }
        }
    });
    out
}

fn demosaic_grid(plane: &[f32], width: usize, height: usize, cfa: &CfaGrid) -> Vec<f32> {
    demosaic_grid_impl(
        plane,
        width,
        height,
        cfa,
        GridTapSet::Full,
        grid_band_count(height),
    )
}

fn demosaic_grid_quick(plane: &[f32], width: usize, height: usize, cfa: &CfaGrid) -> Vec<f32> {
    demosaic_grid_impl(
        plane,
        width,
        height,
        cfa,
        GridTapSet::Quick,
        grid_band_count(height),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GridTapSet {
    Full,
    Quick,
}

type PhaseTaps = [Vec<(isize, isize, f32)>; 3];

fn build_phase_taps(cfa: &CfaGrid, set: GridTapSet) -> Vec<PhaseTaps> {
    let period = cfa.period();
    let radius = period.div_ceil(2) as isize;
    let mut phases: Vec<PhaseTaps> = Vec::with_capacity(period * period);
    for py in 0..period as isize {
        for px in 0..period as isize {
            let mut per_channel: PhaseTaps = [Vec::new(), Vec::new(), Vec::new()];
            for target in [Channel::R, Channel::G, Channel::B] {
                let mut full: Vec<(isize, isize, f32)> = Vec::new();
                let mut quick: Vec<(isize, isize, f32)> = Vec::new();
                for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        let cx = (px + dx).rem_euclid(period as isize) as usize;
                        let cy = (py + dy).rem_euclid(period as isize) as usize;
                        if cfa.channel_at(cx, cy) == target {
                            let w = 1.0 / (1.0 + (dx * dx + dy * dy) as f32);
                            full.push((dx, dy, w));
                            if dx * dx + dy * dy <= 5 {
                                quick.push((dx, dy, w));
                            }
                        }
                    }
                }
                per_channel[target.index()] = match set {
                    GridTapSet::Full => full,
                    GridTapSet::Quick => {
                        if quick.is_empty() {
                            full
                        } else {
                            quick
                        }
                    }
                };
            }
            phases.push(per_channel);
        }
    }
    phases
}

#[allow(clippy::too_many_arguments)]
fn grid_weighted_slow(
    plane: &[f32],
    green: Option<&[f32]>,
    width: usize,
    height: usize,
    cfa: &CfaGrid,
    radius: isize,
    x: isize,
    y: isize,
    want: Channel,
    diff: bool,
    set: GridTapSet,
) -> f32 {
    let sample = |sx: isize, sy: isize| -> f32 {
        plane[reflect_index(sy, height) * width + reflect_index(sx, width)]
    };
    let value = |sx: isize, sy: isize| -> f32 {
        let base = sample(sx, sy);
        if diff {
            let g = green.expect("差分面必须带 G 面")
                [reflect_index(sy, height) * width + reflect_index(sx, width)];
            base - g
        } else {
            base
        }
    };
    let mut sum = 0.0f32;
    let mut wsum = 0.0f32;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if set == GridTapSet::Quick && dx * dx + dy * dy > 5 {
                continue;
            }
            let cx = reflect_index(x + dx, width);
            let cy = reflect_index(y + dy, height);
            if cfa.channel_at(cx, cy) == want {
                let w = 1.0 / (1.0 + (dx * dx + dy * dy) as f32);
                sum += w * value(x + dx, y + dy);
                wsum += w;
            }
        }
    }
    if wsum == 0.0 && set == GridTapSet::Quick {
        return grid_weighted_slow(
            plane,
            green,
            width,
            height,
            cfa,
            radius,
            x,
            y,
            want,
            diff,
            GridTapSet::Full,
        );
    }
    if wsum > 0.0 {
        sum / wsum
    } else {
        0.0
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn grid_band_count(height: usize) -> usize {
    if height < 64 {
        return 1;
    }
    let threads = std::env::var("YANSHI_RENDER_WORKERS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n >= 1)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
        })
        .min(8);
    threads.min((height / 32).max(1))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn grid_band_count(_height: usize) -> usize {
    1
}

pub(crate) fn run_row_bands<T: Send>(chunks: Vec<&mut [T]>, job: impl Fn(&mut [T], usize) + Sync) {
    if chunks.len() <= 1 {
        for (index, chunk) in chunks.into_iter().enumerate() {
            job(chunk, index);
        }
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let job_ref = &job;
        let mut iter = chunks.into_iter().enumerate();
        if let Some((first_idx, first_chunk)) = iter.next() {
            std::thread::scope(|scope| {
                for (index, chunk) in iter {
                    scope.spawn(move || job_ref(chunk, index));
                }
                job_ref(first_chunk, first_idx);
            });
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        for (index, chunk) in chunks.into_iter().enumerate() {
            job(chunk, index);
        }
    }
}

#[inline(always)]
fn eval_phase_taps(src: &[f32], center: usize, taps: &[(isize, f32)], wsum: f32) -> f32 {
    if wsum <= 0.0 {
        return 0.0;
    }
    let mut sum = 0.0f32;
    for &(off, w) in taps {
        sum += w * src[center.wrapping_add_signed(off)];
    }
    sum / wsum
}

#[inline(always)]
fn eval_phase_taps_diff(
    plane: &[f32],
    green: &[f32],
    center: usize,
    taps: &[(isize, f32)],
    wsum: f32,
) -> f32 {
    if wsum <= 0.0 {
        return 0.0;
    }
    let mut sum = 0.0f32;
    for &(off, w) in taps {
        let at = center.wrapping_add_signed(off);
        sum += w * (plane[at] - green[at]);
    }
    sum / wsum
}

fn demosaic_grid_impl(
    plane: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaGrid,
    set: GridTapSet,
    bands: usize,
) -> Vec<f32> {
    debug_assert_eq!(plane.len(), width * height);
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let period = cfa.period();
    let radius = period.div_ceil(2) as isize;
    let r_u = radius as usize;
    let taps = build_phase_taps(cfa, set);
    let w_i = width as isize;
    let h_i = height as isize;

    // Precompute flat (offset, weight) taps, exact wsum, and channel per phase
    let num_phases = period * period;
    let mut phase_channels = Vec::with_capacity(num_phases);
    for py in 0..period {
        for px in 0..period {
            phase_channels.push(cfa.channel_at(px, py));
        }
    }
    type FlatPhaseTaps = [(Vec<(isize, f32)>, f32); 3];
    let mut flat_taps: Vec<FlatPhaseTaps> = Vec::with_capacity(num_phases);
    for phase in &taps {
        let build_ch = |ch: usize| -> (Vec<(isize, f32)>, f32) {
            let src = &phase[ch];
            let mut out = Vec::with_capacity(src.len());
            let mut wsum = 0.0f32;
            for &(dx, dy, w) in src {
                out.push((dy * w_i + dx, w));
                wsum += w;
            }
            (out, wsum)
        };
        flat_taps.push([build_ch(0), build_ch(1), build_ch(2)]);
    }

    let bands = bands.max(1).min(height.max(1));
    let band_rows = height.div_ceil(bands);
    let has_interior = width > 2 * r_u && height > 2 * r_u;
    let x_inner_start = r_u;
    let x_inner_end = width.saturating_sub(r_u);
    let y_inner_start = r_u;
    let y_inner_end = height.saturating_sub(r_u);
    let interior = |x: isize, y: isize| -> bool {
        x - radius >= 0 && x + radius < w_i && y - radius >= 0 && y + radius < h_i
    };

    let mut green = vec![0.0f32; width * height];
    {
        let chunks: Vec<&mut [f32]> = green.chunks_mut(band_rows * width).collect();
        let phase_channels_ref = &phase_channels;
        let flat_taps_ref = &flat_taps;
        run_row_bands(chunks, |chunk, band| {
            let y_start = band * band_rows;
            let rows = chunk.len() / width;
            let mut py = y_start % period;
            for ly in 0..rows {
                let y_u = y_start + ly;
                let y = y_u as isize;
                let row_base = y_u * width;
                let g_row = &mut chunk[ly * width..(ly + 1) * width];
                if has_interior && y_u >= y_inner_start && y_u < y_inner_end {
                    let phase_row = py * period;
                    for x_u in 0..x_inner_start {
                        let center = row_base + x_u;
                        g_row[x_u] = if phase_channels_ref[phase_row + (x_u % period)] == Channel::G
                        {
                            plane[center]
                        } else {
                            grid_weighted_slow(
                                plane,
                                None,
                                width,
                                height,
                                cfa,
                                radius,
                                x_u as isize,
                                y,
                                Channel::G,
                                false,
                                set,
                            )
                        };
                    }
                    let mut px = x_inner_start % period;
                    for (offset, dst) in g_row[x_inner_start..x_inner_end].iter_mut().enumerate() {
                        let x_u = x_inner_start + offset;
                        let phase_idx = phase_row + px;
                        let center = row_base + x_u;
                        *dst = if phase_channels_ref[phase_idx] == Channel::G {
                            plane[center]
                        } else {
                            let (ref t, wsum) = flat_taps_ref[phase_idx][Channel::G.index()];
                            eval_phase_taps(plane, center, t, wsum)
                        };
                        px += 1;
                        if px == period {
                            px = 0;
                        }
                    }
                    for x_u in x_inner_end..width {
                        let center = row_base + x_u;
                        g_row[x_u] = if phase_channels_ref[phase_row + (x_u % period)] == Channel::G
                        {
                            plane[center]
                        } else {
                            grid_weighted_slow(
                                plane,
                                None,
                                width,
                                height,
                                cfa,
                                radius,
                                x_u as isize,
                                y,
                                Channel::G,
                                false,
                                set,
                            )
                        };
                    }
                } else {
                    for x_u in 0..width {
                        let x = x_u as isize;
                        let center = row_base + x_u;
                        g_row[x_u] = if cfa.channel_at(x_u, y_u) == Channel::G {
                            plane[center]
                        } else if interior(x, y) {
                            let (ref t, wsum) =
                                flat_taps_ref[cfa.phase_at(x_u, y_u)][Channel::G.index()];
                            eval_phase_taps(plane, center, t, wsum)
                        } else {
                            grid_weighted_slow(
                                plane,
                                None,
                                width,
                                height,
                                cfa,
                                radius,
                                x,
                                y,
                                Channel::G,
                                false,
                                set,
                            )
                        };
                    }
                }
                py += 1;
                if py == period {
                    py = 0;
                }
            }
        });
    }

    let green_ref = &green;
    let mut out = vec![0.0f32; width * height * 3];
    {
        let chunks: Vec<&mut [f32]> = out.chunks_mut(band_rows * width * 3).collect();
        let phase_channels_ref = &phase_channels;
        let flat_taps_ref = &flat_taps;
        run_row_bands(chunks, |chunk, band| {
            let y_start = band * band_rows;
            let rows = chunk.len() / (width * 3);
            let mut py = y_start % period;
            for ly in 0..rows {
                let y_u = y_start + ly;
                let y = y_u as isize;
                let row_base = y_u * width;
                let out_row = &mut chunk[ly * width * 3..(ly + 1) * width * 3];
                if has_interior && y_u >= y_inner_start && y_u < y_inner_end {
                    let phase_row = py * period;
                    for x_u in 0..x_inner_start {
                        let here = phase_channels_ref[phase_row + (x_u % period)];
                        let center = row_base + x_u;
                        let g = green_ref[center];
                        let r = if here == Channel::R {
                            plane[center]
                        } else {
                            g + grid_weighted_slow(
                                plane,
                                Some(green_ref),
                                width,
                                height,
                                cfa,
                                radius,
                                x_u as isize,
                                y,
                                Channel::R,
                                true,
                                set,
                            )
                        };
                        let b = if here == Channel::B {
                            plane[center]
                        } else {
                            g + grid_weighted_slow(
                                plane,
                                Some(green_ref),
                                width,
                                height,
                                cfa,
                                radius,
                                x_u as isize,
                                y,
                                Channel::B,
                                true,
                                set,
                            )
                        };
                        let o = x_u * 3;
                        out_row[o] = r;
                        out_row[o + 1] = g;
                        out_row[o + 2] = b;
                    }
                    let mut px = x_inner_start % period;
                    for x_u in x_inner_start..x_inner_end {
                        let phase_idx = phase_row + px;
                        let here = phase_channels_ref[phase_idx];
                        let center = row_base + x_u;
                        let g = green_ref[center];
                        let phase_taps = &flat_taps_ref[phase_idx];
                        let r = if here == Channel::R {
                            plane[center]
                        } else {
                            let (ref t, wsum) = phase_taps[Channel::R.index()];
                            g + eval_phase_taps_diff(plane, green_ref, center, t, wsum)
                        };
                        let b = if here == Channel::B {
                            plane[center]
                        } else {
                            let (ref t, wsum) = phase_taps[Channel::B.index()];
                            g + eval_phase_taps_diff(plane, green_ref, center, t, wsum)
                        };
                        let o = x_u * 3;
                        out_row[o] = r;
                        out_row[o + 1] = g;
                        out_row[o + 2] = b;
                        px += 1;
                        if px == period {
                            px = 0;
                        }
                    }
                    for x_u in x_inner_end..width {
                        let here = phase_channels_ref[phase_row + (x_u % period)];
                        let center = row_base + x_u;
                        let g = green_ref[center];
                        let r = if here == Channel::R {
                            plane[center]
                        } else {
                            g + grid_weighted_slow(
                                plane,
                                Some(green_ref),
                                width,
                                height,
                                cfa,
                                radius,
                                x_u as isize,
                                y,
                                Channel::R,
                                true,
                                set,
                            )
                        };
                        let b = if here == Channel::B {
                            plane[center]
                        } else {
                            g + grid_weighted_slow(
                                plane,
                                Some(green_ref),
                                width,
                                height,
                                cfa,
                                radius,
                                x_u as isize,
                                y,
                                Channel::B,
                                true,
                                set,
                            )
                        };
                        let o = x_u * 3;
                        out_row[o] = r;
                        out_row[o + 1] = g;
                        out_row[o + 2] = b;
                    }
                } else {
                    for x_u in 0..width {
                        let x = x_u as isize;
                        let here = cfa.channel_at(x_u, y_u);
                        let center = row_base + x_u;
                        let g = green_ref[center];
                        let mut rgb = [0.0f32; 3];
                        rgb[Channel::G.index()] = g;
                        for target in [Channel::R, Channel::B] {
                            rgb[target.index()] = if here == target {
                                plane[center]
                            } else if interior(x, y) {
                                let (ref t, wsum) =
                                    flat_taps_ref[cfa.phase_at(x_u, y_u)][target.index()];
                                g + eval_phase_taps_diff(plane, green_ref, center, t, wsum)
                            } else {
                                g + grid_weighted_slow(
                                    plane,
                                    Some(green_ref),
                                    width,
                                    height,
                                    cfa,
                                    radius,
                                    x,
                                    y,
                                    target,
                                    true,
                                    set,
                                )
                            };
                        }
                        rgb[here.index()] = plane[center];
                        let o = x_u * 3;
                        out_row[o..o + 3].copy_from_slice(&rgb);
                    }
                }
                py += 1;
                if py == period {
                    py = 0;
                }
            }
        });
    }
    out
}

/// 解析阈值的饱和系数 τ_clip（设计 5.5 定版）：物理饱和天花板
pub const HIGHLIGHT_TAU_CLIP: f32 = 0.98;

/// 软过渡起点 τ_0（设计 5.5 定版）：`s_c` 在 `τ_0·T_c` 以下为 0、
pub const HIGHLIGHT_TAU_0: f32 = 0.92;

/// μ_ref 下限钳 ε_floor（设计 5.5「规格必补」，附录 A13）：归一化域内
pub const HIGHLIGHT_MU_REF_FLOOR: f32 = 1e-4;

/// 色度门控过渡带下界（本包定版，依据见 `highlight_recover` 门控注释）：
pub const HIGHLIGHT_GATE_CHROMA_LO: f32 = 0.48;

/// 色度门控过渡带上界：κ ≥ 本值 ⇒ 门全关（色度可恢复，禁止 desat）。
pub const HIGHLIGHT_GATE_CHROMA_HI: f32 = 0.62;

/// 单通道软饱和权重 `s = clamp((I − τ_0·T) / ((1 − τ_0)·T), 0, 1)`
pub fn highlight_softness(value: f32, ceiling: f32) -> f32 {
    ((value - HIGHLIGHT_TAU_0 * ceiling) / ((1.0 - HIGHLIGHT_TAU_0) * ceiling)).clamp(0.0, 1.0)
}

fn highlight_terms(value: f32, ceiling: f32) -> (f32, f32) {
    let s = highlight_softness(value, ceiling);
    (s, 1.0 - s)
}

/// ④′ 高光恢复（保底机制）：就地作用于已白平衡的线性相机 RGB 平面。
pub fn highlight_recover(
    rgb: &mut [f32],
    width: usize,
    height: usize,
    wb: [f32; 3],
    vig: Option<&[f32]>,
) -> Result<()> {
    if rgb.len() != width * height * 3 {
        return Err(RawError::InvalidFrame(format!(
            "高光恢复输入长度 {} 与尺寸 {width}×{height}×3 对不上",
            rgb.len()
        )));
    }
    if wb.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::InvalidFrame(format!(
            "高光恢复的 WB 乘子非法（须正有限）：{wb:?}"
        )));
    }
    if let Some(gain) = vig {
        if gain.len() != width * height || gain.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::InvalidFrame(
                "暗角增益场长度不对或含非正／非有限值".to_string(),
            ));
        }
    }
    if width == 0 || height == 0 {
        return Ok(());
    }
    #[inline(always)]
    fn pixel_fields_from(p: [f32; 3], t: [f32; 3]) -> [f32; 8] {
        let mut fields = [0.0f32; 8];
        for c in 0..3 {
            let value = p[c];
            let tc = t[c];
            if value <= HIGHLIGHT_TAU_0 * tc {
                fields[0] += value;
                fields[1] += 1.0;
                fields[2 + 2 * c] = 1.0;
                fields[3 + 2 * c] = value / tc;
            } else {
                let (_, u) = highlight_terms(value, tc);
                fields[0] += u * value;
                fields[1] += u;
                fields[2 + 2 * c] = u;
                fields[3 + 2 * c] = u * (value / tc);
            }
        }
        fields
    }
    let hsum_row_into = |fields: &[[f32; 8]], out: &mut Vec<[f32; 8]>| {
        out.resize(width, [0.0f32; 8]);
        if width == 1 {
            for k in 0..8 {
                out[0][k] = fields[0][k] + fields[0][k] + fields[0][k];
            }
            return;
        }
        // x = 0 (reflect(-1) == 1)
        for k in 0..8 {
            out[0][k] = fields[1][k] + fields[0][k] + fields[1][k];
        }
        for x in 1..width - 1 {
            let fm = &fields[x - 1];
            let fc = &fields[x];
            let fp = &fields[x + 1];
            let dst = &mut out[x];
            for k in 0..8 {
                dst[k] = fm[k] + fc[k] + fp[k];
            }
        }
        // x = width - 1 (reflect(width) == width - 2)
        let last = width - 1;
        for k in 0..8 {
            out[last][k] = fields[last - 1][k] + fields[last][k] + fields[last - 1][k];
        }
    };
    let row_len = width * 3;
    let base_ceil = [
        HIGHLIGHT_TAU_CLIP * wb[0],
        HIGHLIGHT_TAU_CLIP * wb[1],
        HIGHLIGHT_TAU_CLIP * wb[2],
    ];
    let base_thresh = [
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[0],
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[1],
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[2],
    ];
    let bands = if width * height >= 65_536 && height >= 4 {
        grid_band_count(height)
    } else {
        1
    };
    let rows_per_band = height.div_ceil(bands);
    // Snapshot only the 1-row top/bottom boundary halo of each band before mutating in place.
    let mut halos: Vec<(Vec<f32>, Vec<f32>)> = Vec::new();
    if bands > 1 {
        halos.reserve(bands);
        for b in 0..bands {
            let y_start = b * rows_per_band;
            let y_end = (y_start + rows_per_band).min(height);
            let top_halo = if y_start > 0 {
                let r = y_start - 1;
                rgb[r * row_len..(r + 1) * row_len].to_vec()
            } else {
                Vec::new()
            };
            let bot_halo = if y_end < height {
                rgb[y_end * row_len..(y_end + 1) * row_len].to_vec()
            } else {
                Vec::new()
            };
            halos.push((top_halo, bot_halo));
        }
    }
    let halos_ref = &halos;
    let chunks: Vec<&mut [f32]> = rgb.chunks_mut(rows_per_band * row_len).collect();
    run_row_bands(chunks, |band_rgb, band_idx| {
        let y_start = band_idx * rows_per_band;
        let band_rows = band_rgb.len() / row_len;
        let y_end = y_start + band_rows;
        let mut slots: [Vec<[f32; 8]>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        let mut slot_row = [usize::MAX; 3];
        let mut raw_fields: Vec<[f32; 8]> = Vec::new();
        for local_y in 0..band_rows {
            let y = y_start + local_y;
            let row_slice = &band_rgb[local_y * row_len..(local_y + 1) * row_len];
            let row_has_active = match vig {
                None => row_slice.chunks_exact(3).any(|p| {
                    let c0 = (p[0] > base_thresh[0] || p[0].is_nan()) as u8;
                    let c1 = (p[1] > base_thresh[1] || p[1].is_nan()) as u8;
                    let c2 = (p[2] > base_thresh[2] || p[2].is_nan()) as u8;
                    c0 + c1 + c2 >= 2
                }),
                Some(field) => {
                    let vrow = &field[y * width..(y + 1) * width];
                    row_slice.chunks_exact(3).zip(vrow.iter()).any(|(p, &g)| {
                        let c0 = (p[0] > base_thresh[0] * g || p[0].is_nan()) as u8;
                        let c1 = (p[1] > base_thresh[1] * g || p[1].is_nan()) as u8;
                        let c2 = (p[2] > base_thresh[2] * g || p[2].is_nan()) as u8;
                        c0 + c1 + c2 >= 2
                    })
                }
            };
            if !row_has_active {
                continue;
            }
            let rows = [
                reflect_index(y as isize - 1, height),
                y,
                reflect_index(y as isize + 1, height),
            ];
            for &src_row in &rows {
                let slot = src_row % 3;
                if slot_row[slot] != src_row {
                    let src_slice: &[f32] = if src_row < y_start {
                        &halos_ref[band_idx].0
                    } else if src_row >= y_end {
                        &halos_ref[band_idx].1
                    } else {
                        let ly = src_row - y_start;
                        &band_rgb[ly * row_len..(ly + 1) * row_len]
                    };
                    raw_fields.clear();
                    raw_fields.reserve(width);
                    match vig {
                        None => {
                            for p in src_slice.chunks_exact(3) {
                                raw_fields.push(pixel_fields_from([p[0], p[1], p[2]], base_ceil));
                            }
                        }
                        Some(field) => {
                            let vrow = &field[src_row * width..(src_row + 1) * width];
                            for (p, &g) in src_slice.chunks_exact(3).zip(vrow.iter()) {
                                let t = [
                                    HIGHLIGHT_TAU_CLIP * g * wb[0],
                                    HIGHLIGHT_TAU_CLIP * g * wb[1],
                                    HIGHLIGHT_TAU_CLIP * g * wb[2],
                                ];
                                raw_fields.push(pixel_fields_from([p[0], p[1], p[2]], t));
                            }
                        }
                    }
                    hsum_row_into(&raw_fields, &mut slots[slot]);
                    slot_row[slot] = src_row;
                }
            }
            let s0 = &slots[rows[0] % 3];
            let s1 = &slots[rows[1] % 3];
            let s2 = &slots[rows[2] % 3];
            let dst_row = &mut band_rgb[local_y * row_len..(local_y + 1) * row_len];
            for (x, pixel) in dst_row.chunks_exact_mut(3).enumerate() {
                let value = [pixel[0], pixel[1], pixel[2]];
                let t = match vig {
                    None => base_ceil,
                    Some(field) => {
                        let g = field[y * width + x];
                        [
                            HIGHLIGHT_TAU_CLIP * g * wb[0],
                            HIGHLIGHT_TAU_CLIP * g * wb[1],
                            HIGHLIGHT_TAU_CLIP * g * wb[2],
                        ]
                    }
                };
                let active_c = (value[0] > HIGHLIGHT_TAU_0 * t[0] || value[0].is_nan()) as u8
                    + (value[1] > HIGHLIGHT_TAU_0 * t[1] || value[1].is_nan()) as u8
                    + (value[2] > HIGHLIGHT_TAU_0 * t[2] || value[2].is_nan()) as u8;
                if active_c < 2 {
                    continue;
                }
                let mut s_sum = 0.0f32;
                for c in 0..3 {
                    let (sc, _) = highlight_terms(value[c], t[c]);
                    s_sum += sc;
                }
                let alpha_base = (s_sum - 1.0).clamp(0.0, 1.0);
                if alpha_base <= 0.0 {
                    continue; // 至多一个通道进软区：desat 不触发，逐位不变。
                }
                let a0 = &s0[x];
                let a1 = &s1[x];
                let a2 = &s2[x];
                let mut win = [0.0f32; 8];
                for k in 0..8 {
                    win[k] = (a0[k] + a1[k]) + a2[k];
                }
                let mu_ref = if win[1] > 0.0 {
                    (win[0] / win[1]).max(HIGHLIGHT_MU_REF_FLOOR)
                } else {
                    HIGHLIGHT_MU_REF_FLOOR
                };
                let mut m = [0.0f32; 3];
                for c in 0..3 {
                    let weight = win[2 + 2 * c];
                    m[c] = if weight > 0.0 {
                        win[3 + 2 * c] / weight
                    } else {
                        value[c] / t[c]
                    };
                }
                let m_max = m[0].max(m[1]).max(m[2]);
                let m_min = m[0].min(m[1]).min(m[2]);
                let kappa = if m_max > 0.0 {
                    1.0 - m_min / m_max
                } else {
                    0.0 // 窗口全负（极端暗场）：无色度断言可依，不拦 desat。
                };
                let gate = ((HIGHLIGHT_GATE_CHROMA_HI - kappa)
                    / (HIGHLIGHT_GATE_CHROMA_HI - HIGHLIGHT_GATE_CHROMA_LO))
                    .clamp(0.0, 1.0);
                let alpha = alpha_base * gate;
                if alpha <= 0.0 {
                    continue; // 门控关：色度可恢复，不许脱色，逐位不变。
                }
                let l_hi = value[0].max(value[1]).max(value[2]).max(mu_ref);
                for c in 0..3 {
                    let estimate = (1.0 - alpha) * value[c] + alpha * l_hi;
                    pixel[c] = value[c].max(estimate);
                }
            }
        }
    });
    Ok(())
}

/// ④′′ 扩散步长表（写死，确定性纪律）：3×3 盒扩散先密后疏
pub const CHROMA_DIFFUSION_STRIDES: [usize; 7] = [1, 1, 2, 4, 8, 16, 32];

/// ④′′ 分块扩散：一个中心块的行数（halo 另计，halo = 步长和 =
pub const CHROMA_TILE_ROWS: usize = 256;

/// 锚点影响的可信下限：扩散权重 W ≤ 此值视为无证据，像素不动。
pub const CHROMA_MIN_ANCHOR_WEIGHT: f32 = 0.02;

/// ④′′ 真色度恢复：就地作用于已白平衡的线性相机 RGB 平面（④′ 之后）。
pub fn highlight_chroma_recover(
    rgb: &mut [f32],
    width: usize,
    height: usize,
    wb: [f32; 3],
    vig: Option<&[f32]>,
) -> Result<()> {
    if rgb.len() != width * height * 3 {
        return Err(RawError::InvalidFrame(format!(
            "真色度恢复输入长度 {} 与尺寸 {width}×{height}×3 对不上",
            rgb.len()
        )));
    }
    if wb.iter().any(|&v| !is_positive_finite(v)) {
        return Err(RawError::InvalidFrame(format!(
            "真色度恢复的 WB 乘子非法（须正有限）：{wb:?}"
        )));
    }
    if let Some(gain) = vig {
        if gain.len() != width * height || gain.iter().any(|&v| !is_positive_finite(v)) {
            return Err(RawError::InvalidFrame(
                "暗角增益场长度不对或含非正／非有限值".to_string(),
            ));
        }
    }
    if width == 0 || height == 0 {
        return Ok(());
    }
    let npix = width * height;
    let ceiling_at = |i: usize| -> [f32; 3] {
        let g = vig.map_or(1.0, |field| field[i]);
        [
            HIGHLIGHT_TAU_CLIP * g * wb[0],
            HIGHLIGHT_TAU_CLIP * g * wb[1],
            HIGHLIGHT_TAU_CLIP * g * wb[2],
        ]
    };
    let base_thresh = [
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[0],
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[1],
        HIGHLIGHT_TAU_0 * HIGHLIGHT_TAU_CLIP * wb[2],
    ];
    let mut any_clipped = false;
    let mut any_anchor = false;
    match vig {
        None => {
            for p in rgb.chunks_exact(3) {
                let (r, g, b) = (p[0], p[1], p[2]);
                if r > base_thresh[0] || g > base_thresh[1] || b > base_thresh[2] {
                    any_clipped = true;
                } else if r.max(g).max(b) > 0.0 {
                    any_anchor = true;
                }
                if any_clipped && any_anchor {
                    break;
                }
            }
        }
        Some(field_v) => {
            for i in 0..npix {
                let gv = field_v[i];
                let (r, g, b) = (rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]);
                if r > base_thresh[0] * gv || g > base_thresh[1] * gv || b > base_thresh[2] * gv {
                    any_clipped = true;
                } else if r.max(g).max(b) > 0.0 {
                    any_anchor = true;
                }
                if any_clipped && any_anchor {
                    break;
                }
            }
        }
    }
    if !any_clipped {
        return Ok(()); // 无饱和：逐位不变，早退（常态路径零成本之外的保证）。
    }
    if !any_anchor {
        return Ok(()); // 整帧无锚点（全饱和）：无证据，保留 ④′ 结果。
    }
    let halo: usize = CHROMA_DIFFUSION_STRIDES.iter().sum();
    let row_len = width * 5;
    let mut field: Vec<f32> = Vec::new();
    let mut next: Vec<f32> = Vec::new();
    let mut y0 = 0usize;
    while y0 < height {
        let y1 = (y0 + CHROMA_TILE_ROWS).min(height);
        let tile_has_clipped = match vig {
            None => rgb[y0 * width * 3..y1 * width * 3]
                .chunks_exact(3)
                .any(|p| p[0] > base_thresh[0] || p[1] > base_thresh[1] || p[2] > base_thresh[2]),
            Some(field_v) => rgb[y0 * width * 3..y1 * width * 3]
                .chunks_exact(3)
                .zip(field_v[y0 * width..y1 * width].iter())
                .any(|(p, &gv)| {
                    p[0] > base_thresh[0] * gv
                        || p[1] > base_thresh[1] * gv
                        || p[2] > base_thresh[2] * gv
                }),
        };
        if !tile_has_clipped {
            y0 = y1;
            continue;
        }
        let a = y0.saturating_sub(halo);
        let b = (y1 + halo).min(height);
        let trows = b - a;
        let needed = trows * row_len;
        if field.len() < needed {
            field.resize(needed, 0.0f32);
        }
        if next.len() < needed {
            next.resize(needed, 0.0f32);
        }
        let init_bands = if trows * width >= 65_536 {
            grid_band_count(trows)
        } else {
            1
        };
        let init_rpb = trows.div_ceil(init_bands);
        let rgb_ro: &[f32] = &*rgb;
        {
            let chunks: Vec<&mut [f32]> = field[..needed].chunks_mut(init_rpb * row_len).collect();
            run_row_bands(chunks, |band, band_idx| {
                let ly_start = band_idx * init_rpb;
                for (off_y, dst_row) in band.chunks_exact_mut(row_len).enumerate() {
                    let gy = a + ly_start + off_y;
                    let src_row = &rgb_ro[gy * width * 3..(gy + 1) * width * 3];
                    match vig {
                        None => {
                            for (dst, p) in dst_row.chunks_exact_mut(5).zip(src_row.chunks_exact(3))
                            {
                                let (r, g, b) = (p[0], p[1], p[2]);
                                if r <= base_thresh[0] && g <= base_thresh[1] && b <= base_thresh[2]
                                {
                                    let l = r.max(g).max(b);
                                    if l > 0.0 {
                                        dst[0] = r / l;
                                        dst[1] = g / l;
                                        dst[2] = b / l;
                                        dst[3] = l;
                                        dst[4] = 1.0;
                                        continue;
                                    }
                                }
                                dst[0] = 0.0;
                                dst[1] = 0.0;
                                dst[2] = 0.0;
                                dst[3] = 0.0;
                                dst[4] = 0.0;
                            }
                        }
                        Some(field_v) => {
                            let vrow = &field_v[gy * width..(gy + 1) * width];
                            for ((dst, p), &gv) in dst_row
                                .chunks_exact_mut(5)
                                .zip(src_row.chunks_exact(3))
                                .zip(vrow.iter())
                            {
                                let (r, g, b) = (p[0], p[1], p[2]);
                                if r <= base_thresh[0] * gv
                                    && g <= base_thresh[1] * gv
                                    && b <= base_thresh[2] * gv
                                {
                                    let l = r.max(g).max(b);
                                    if l > 0.0 {
                                        dst[0] = r / l;
                                        dst[1] = g / l;
                                        dst[2] = b / l;
                                        dst[3] = l;
                                        dst[4] = 1.0;
                                        continue;
                                    }
                                }
                                dst[0] = 0.0;
                                dst[1] = 0.0;
                                dst[2] = 0.0;
                                dst[3] = 0.0;
                                dst[4] = 0.0;
                            }
                        }
                    }
                }
            });
        }
        let mut rem_halo = halo;
        for &stride in CHROMA_DIFFUSION_STRIDES.iter() {
            rem_halo -= stride;
            let ly_lo = y0.saturating_sub(rem_halo) - a;
            let ly_hi = (y1 + rem_halo).min(height) - a;
            let active_rows = ly_hi - ly_lo;
            let s_usize = stride;
            let s = stride as isize;
            let left_end = s_usize.min(width);
            let right_start = width.saturating_sub(s_usize).max(left_end);
            let off = s_usize * 5;
            let interior_start = left_end * 5;
            let interior_len = (right_start - left_end) * 5;
            let diff_bands = if active_rows * width >= 32_768 {
                grid_band_count(active_rows)
            } else {
                1
            };
            let diff_rpb = active_rows.div_ceil(diff_bands);
            let src_field: &[f32] = &field[..needed];
            {
                let dst_slice = &mut next[ly_lo * row_len..ly_hi * row_len];
                let chunks: Vec<&mut [f32]> = dst_slice.chunks_mut(diff_rpb * row_len).collect();
                run_row_bands(chunks, |band, band_idx| {
                    let band_ly_start = ly_lo + band_idx * diff_rpb;
                    for (off_y, dst_row) in band.chunks_exact_mut(row_len).enumerate() {
                        let ly = band_ly_start + off_y;
                        let y = (a + ly) as isize;
                        let ym = reflect_index(y - s, height).clamp(a, b - 1) - a;
                        let yp = reflect_index(y + s, height).clamp(a, b - 1) - a;
                        let rm = &src_field[ym * row_len..(ym + 1) * row_len];
                        let rc = &src_field[ly * row_len..(ly + 1) * row_len];
                        let rp = &src_field[yp * row_len..(yp + 1) * row_len];
                        // Left border
                        for x in 0..left_end {
                            let xm = reflect_index(x as isize - s, width) * 5;
                            let xc = x * 5;
                            let xp = reflect_index(x as isize + s, width) * 5;
                            for k in 0..5 {
                                let acc = (((((((rm[xm + k] + rm[xc + k]) + rm[xp + k])
                                    + rc[xm + k])
                                    + rc[xc + k])
                                    + rc[xp + k])
                                    + rp[xm + k])
                                    + rp[xc + k])
                                    + rp[xp + k];
                                dst_row[xc + k] = acc / 9.0;
                            }
                        }
                        // Interior: flat contiguous slices for auto-vectorization with zero bounds checks
                        if interior_len > 0 {
                            let rm_m =
                                &rm[interior_start - off..interior_start - off + interior_len];
                            let rm_c = &rm[interior_start..interior_start + interior_len];
                            let rm_p =
                                &rm[interior_start + off..interior_start + off + interior_len];
                            let rc_m =
                                &rc[interior_start - off..interior_start - off + interior_len];
                            let rc_c = &rc[interior_start..interior_start + interior_len];
                            let rc_p =
                                &rc[interior_start + off..interior_start + off + interior_len];
                            let rp_m =
                                &rp[interior_start - off..interior_start - off + interior_len];
                            let rp_c = &rp[interior_start..interior_start + interior_len];
                            let rp_p =
                                &rp[interior_start + off..interior_start + off + interior_len];
                            let dst = &mut dst_row[interior_start..interior_start + interior_len];
                            for i in 0..interior_len {
                                let acc = (((((((rm_m[i] + rm_c[i]) + rm_p[i]) + rc_m[i])
                                    + rc_c[i])
                                    + rc_p[i])
                                    + rp_m[i])
                                    + rp_c[i])
                                    + rp_p[i];
                                dst[i] = acc / 9.0;
                            }
                        }
                        // Right border
                        for x in right_start..width {
                            let xm = reflect_index(x as isize - s, width) * 5;
                            let xc = x * 5;
                            let xp = reflect_index(x as isize + s, width) * 5;
                            for k in 0..5 {
                                let acc = (((((((rm[xm + k] + rm[xc + k]) + rm[xp + k])
                                    + rc[xm + k])
                                    + rc[xc + k])
                                    + rc[xp + k])
                                    + rp[xm + k])
                                    + rp[xc + k])
                                    + rp[xp + k];
                                dst_row[xc + k] = acc / 9.0;
                            }
                        }
                    }
                });
            }
            std::mem::swap(&mut field, &mut next);
        }
        let tile_rows = y1 - y0;
        let wb_bands = if tile_rows * width >= 65_536 {
            grid_band_count(tile_rows)
        } else {
            1
        };
        let wb_rpb = tile_rows.div_ceil(wb_bands);
        let field_ro: &[f32] = &field[..needed];
        let tile_rgb = &mut rgb[y0 * width * 3..y1 * width * 3];
        let chunks: Vec<&mut [f32]> = tile_rgb.chunks_mut(wb_rpb * width * 3).collect();
        run_row_bands(chunks, |band, band_idx| {
            let gy_start = y0 + band_idx * wb_rpb;
            for (off_y, rgb_row) in band.chunks_exact_mut(width * 3).enumerate() {
                let gy = gy_start + off_y;
                let ly = gy - a;
                let field_row = &field_ro[ly * row_len..(ly + 1) * row_len];
                for (x, pixel) in rgb_row.chunks_exact_mut(3).enumerate() {
                    let i = gy * width + x;
                    let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
                    let gv = vig.map_or(1.0, |v| v[i]);
                    if r <= base_thresh[0] * gv
                        && g <= base_thresh[1] * gv
                        && b <= base_thresh[2] * gv
                    {
                        continue;
                    }
                    let t = ceiling_at(i);
                    let s = [
                        highlight_softness(r, t[0]),
                        highlight_softness(g, t[1]),
                        highlight_softness(b, t[2]),
                    ];
                    if s[0] == 0.0 && s[1] == 0.0 && s[2] == 0.0 {
                        continue;
                    }
                    let base = x * 5;
                    let w = field_row[base + 4];
                    if w <= CHROMA_MIN_ANCHOR_WEIGHT {
                        continue;
                    }
                    let q = [
                        (field_row[base] / w).max(0.0),
                        (field_row[base + 1] / w).max(0.0),
                        (field_row[base + 2] / w).max(0.0),
                    ];
                    let value = [r, g, b];
                    let mut l_est: Option<f32> = None;
                    for c in 0..3 {
                        if s[c] < 1.0 && q[c] > 1e-6 {
                            let candidate = value[c] / q[c];
                            l_est = Some(l_est.map_or(candidate, |l: f32| l.max(candidate)));
                        }
                    }
                    let l = match l_est {
                        Some(l) => l,
                        None => field_row[base + 3] / w,
                    };
                    if !l.is_finite() || l <= 0.0 {
                        continue;
                    }
                    for c in 0..3 {
                        if s[c] <= 0.0 {
                            continue;
                        }
                        let estimate = value[c].max(l * q[c]);
                        pixel[c] = (1.0 - s[c]) * value[c] + s[c] * estimate;
                    }
                }
            }
        });
        y0 = y1;
    }
    Ok(())
}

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
        let t = (x - TONE_SEG_X0[idx]) / TONE_SEG_DX[idx];
        TONE_SEG_Y0[idx] + t * TONE_SEG_DY[idx]
    } else {
        1.000 + (x - 1.00) * TONE_SEG_DY[6] / TONE_SEG_DX[6]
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
    let mut plane = normalize_mosaic(frame)?;
    let vig_field: Option<Vec<f32>> = lens_plan.and_then(|plan| {
        plan.vignette
            .as_ref()
            .map(|model| crate::lens::vignette_gain_field(model, frame.width, frame.height))
    });
    if let Some(field) = &vig_field {
        for (value, gain) in plane.iter_mut().zip(field.iter()) {
            *value *= gain;
        }
    }
    if options.wb == crate::frame::WbMode::Auto {
        notes.push(
            "wb=auto 当前未实现独立自动白平衡估计，已回退使用文件 as-shot 白平衡乘子".to_string(),
        );
    }
    let multipliers = renormalized_wb_multipliers(frame)?;
    apply_wb(&mut plane, frame, multipliers);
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
    let mut rgb = rgb_camera;
    let ccm_bands = if rgb.len() >= 192_000 {
        grid_band_count(rgb.len() / 1024)
    } else {
        1
    };
    if ccm_bands <= 1 {
        for pixel in rgb.chunks_exact_mut(3) {
            let out = mat3_mul_vec(&m_total, [pixel[0], pixel[1], pixel[2]]);
            pixel[0] = out[0] * gain;
            pixel[1] = out[1] * gain;
            pixel[2] = out[2] * gain;
        }
    } else {
        let pixels_per_band = (rgb.len() / 3).div_ceil(ccm_bands);
        let chunks: Vec<&mut [f32]> = rgb.chunks_mut(pixels_per_band * 3).collect();
        run_row_bands(chunks, |band, _| {
            for pixel in band.chunks_exact_mut(3) {
                let out = mat3_mul_vec(&m_total, [pixel[0], pixel[1], pixel[2]]);
                pixel[0] = out[0] * gain;
                pixel[1] = out[1] * gain;
                pixel[2] = out[2] * gain;
            }
        });
    }
    let orientation = effective_orientation(frame.orientation);
    let (out_w, out_h, mut rgb) = if orientation == 1 {
        (frame.width, frame.height, rgb)
    } else {
        apply_orientation_rgb(&rgb, frame.width, frame.height, orientation)
    };
    if options.tone == ToneMode::Standard && options.tone_strength != 0.0 {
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
mod tests {
    use super::*;

    #[test]
    fn reflect_index_mirrors_without_repeating_edge() {
        let cases = [
            (-4, 2usize),
            (-3, 3),
            (-2, 2),
            (-1, 1),
            (0, 0),
            (3, 3),
            (4, 2),
            (5, 1),
            (6, 0),
            (7, 1),
        ];
        for (input, expected) in cases {
            assert_eq!(reflect_index(input, 4), expected, "reflect({input})");
        }
        assert_eq!(reflect_index(-7, 1), 0);
        assert_eq!(reflect_index(9, 2), 1);
    }

    #[test]
    fn mccamy_calibration_points() {
        let d65 = cct_mccamy(0.31271, 0.32902);
        assert!((d65 - 6504.0).abs() < 25.0, "D65 算得 {d65}K");
        let a = cct_mccamy(0.44757, 0.40745);
        assert!((a - 2857.0).abs() < 25.0, "光源 A 算得 {a}K");
    }

    #[test]
    fn clamp_exit_zeroes_negatives_and_nan_but_rejects_inf() {
        let mut values = [-0.25, 0.5, f32::NAN, 2.0];
        clamp_exit(&mut values).unwrap();
        assert_eq!(values, [0.0, 0.5, 0.0, 2.0]);
        let mut with_inf = [1.0, f32::INFINITY];
        assert!(clamp_exit(&mut with_inf).is_err());
    }

    fn xtrans_grid_for_test() -> CfaGrid {
        let pattern = "GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG";
        let cells: Vec<Channel> = pattern
            .chars()
            .map(|c| match c {
                'R' => Channel::R,
                'G' => Channel::G,
                'B' => Channel::B,
                other => panic!("pattern 含未知字符 {other}"),
            })
            .collect();
        CfaGrid::new(6, cells, pattern.to_string()).expect("6×6 网格必须可构造")
    }

    fn random_plane(w: usize, h: usize, seed: u32) -> Vec<f32> {
        let mut state = seed.max(1);
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state % 10_000) as f32 / 10_000.0
        };
        (0..w * h).map(|_| next()).collect()
    }

    fn demosaic_grid_reference(
        plane: &[f32],
        width: usize,
        height: usize,
        cfa: &CfaGrid,
    ) -> Vec<f32> {
        let radius = cfa.period().div_ceil(2) as isize;
        let sample = |x: isize, y: isize| -> f32 {
            plane[reflect_index(y, height) * width + reflect_index(x, width)]
        };
        let chan = |x: isize, y: isize| -> Channel {
            cfa.channel_at(reflect_index(x, width), reflect_index(y, height))
        };
        let weighted =
            |x: isize, y: isize, want: Channel, value: &dyn Fn(isize, isize) -> f32| -> f32 {
                let mut sum = 0.0f32;
                let mut wsum = 0.0f32;
                for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        if chan(x + dx, y + dy) == want {
                            let w = 1.0 / (1.0 + (dx * dx + dy * dy) as f32);
                            sum += w * value(x + dx, y + dy);
                            wsum += w;
                        }
                    }
                }
                if wsum > 0.0 {
                    sum / wsum
                } else {
                    0.0
                }
            };
        let mut green = vec![0.0f32; width * height];
        for y in 0..height as isize {
            for x in 0..width as isize {
                green[y as usize * width + x as usize] = if chan(x, y) == Channel::G {
                    sample(x, y)
                } else {
                    weighted(x, y, Channel::G, &|sx, sy| sample(sx, sy))
                };
            }
        }
        let g_at = |x: isize, y: isize| -> f32 {
            green[reflect_index(y, height) * width + reflect_index(x, width)]
        };
        let mut out = vec![0.0f32; width * height * 3];
        for y in 0..height as isize {
            for x in 0..width as isize {
                let here = chan(x, y);
                let g = g_at(x, y);
                let mut rgb = [0.0f32; 3];
                rgb[Channel::G.index()] = g;
                for target in [Channel::R, Channel::B] {
                    rgb[target.index()] = if here == target {
                        sample(x, y)
                    } else {
                        g + weighted(x, y, target, &|sx, sy| sample(sx, sy) - g_at(sx, sy))
                    };
                }
                rgb[here.index()] = sample(x, y);
                let o = (y as usize * width + x as usize) * 3;
                out[o..o + 3].copy_from_slice(&rgb);
            }
        }
        out
    }

    #[test]
    fn demosaic_grid_phase_table_bit_identical() {
        let grid = xtrans_grid_for_test();
        for (w, h, seed) in [
            (7usize, 5usize, 11u32),
            (13, 11, 22),
            (36, 24, 33),
            (61, 47, 44),
        ] {
            let plane = random_plane(w, h, seed);
            let reference = demosaic_grid_reference(&plane, w, h, &grid);
            let tabled = demosaic_grid_impl(&plane, w, h, &grid, GridTapSet::Full, 1);
            assert_eq!(
                tabled, reference,
                "相位表路径与旧实现必须逐位一致（{w}×{h}）"
            );
            let via_entry = demosaic_grid(&plane, w, h, &grid);
            assert_eq!(via_entry, reference, "公开入口必须逐位一致（{w}×{h}）");
        }
    }

    #[test]
    fn demosaic_grid_parallel_bit_identical() {
        let grid = xtrans_grid_for_test();
        let (w, h) = (120usize, 90usize);
        let plane = random_plane(w, h, 77);
        let reference = demosaic_grid_reference(&plane, w, h, &grid);
        for bands in [1usize, 2, 4, 7] {
            let out = demosaic_grid_impl(&plane, w, h, &grid, GridTapSet::Full, bands);
            assert_eq!(out, reference, "带数 {bands} 必须与标量旧实现逐位一致");
        }
    }

    #[test]
    fn demosaic_grid_quick_keeps_constant_field_and_differs_on_texture() {
        let grid = xtrans_grid_for_test();
        let (w, h) = (24usize, 18usize);
        let mut plane = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                plane[y * w + x] = match grid.channel_at(x, y) {
                    Channel::R => 0.8,
                    Channel::G => 0.5,
                    Channel::B => 0.3,
                };
            }
        }
        let quick = demosaic_grid_impl(&plane, w, h, &grid, GridTapSet::Quick, 2);
        for pixel in quick.chunks_exact(3) {
            assert!(
                (pixel[0] - 0.8).abs() < 1e-6
                    && (pixel[1] - 0.5).abs() < 1e-6
                    && (pixel[2] - 0.3).abs() < 1e-6,
                "快速档恒色场应逐像素 ≈ [0.8, 0.5, 0.3]，实得 {pixel:?}"
            );
        }
        let plane = random_plane(48, 36, 99);
        let full = demosaic_grid_impl(&plane, 48, 36, &grid, GridTapSet::Full, 1);
        let quick = demosaic_grid_impl(&plane, 48, 36, &grid, GridTapSet::Quick, 1);
        assert_ne!(quick, full, "快速档在纹理上应与全档不同（过滤未生效？）");
    }

    #[test]
    fn tone_curve_is_monotone_anchored() {
        assert_eq!(tone_curve_value(0.0, 1.0).to_bits(), 0.0f32.to_bits());
        for (x, y) in TONE_CURVE_POINTS {
            let got = tone_curve_value(*x, 1.0);
            assert!(
                (got - y).abs() < 1e-6,
                "控制点 ({x}, {y}) 处应 ≈ {y}，实得 {got}"
            );
        }
        let mut prev = tone_curve_value(0.0, 1.0);
        for i in 1..=1000 {
            let x = i as f32 / 1000.0;
            let y = tone_curve_value(x, 1.0);
            assert!(y + 1e-6 >= prev, "曲线在 x={x} 处回落：{prev} → {y}");
            prev = y;
        }
        for x in [
            -0.0f32,
            -1.5,
            0.0,
            0.18,
            0.5,
            1.0,
            2.0,
            f32::NAN,
            f32::INFINITY,
        ] {
            assert_eq!(
                tone_curve_value(x, 0.0).to_bits(),
                x.to_bits(),
                "强度 0 时 x={x} 应逐位直通"
            );
        }
        let pts = TONE_CURVE_POINTS;
        assert_eq!(pts.first(), Some(&(0.0, 0.0)));
        assert_eq!(pts.last(), Some(&(1.0, 1.0)));
        for w in pts.windows(2) {
            assert!(
                w[1].0 > w[0].0 && w[1].1 >= w[0].1,
                "控制点表必须单调：{w:?}"
            );
        }
        let y_at = |x: f32| tone_curve_value(x, 1.0);
        assert!(y_at(0.02) >= 0.01, "toe 不许把近黑压成 0");
        assert!(y_at(0.9) >= 0.85, "肩部滚降不许吃掉一档以上");
    }

    #[test]
    fn tone_preserves_signed_passthrough() {
        let mut buf = [-0.5f32, -0.0, 0.25, f32::NAN, f32::INFINITY];
        let before = buf;
        apply_baseline_tone(&mut buf, 1.0);
        assert_eq!(buf[0].to_bits(), before[0].to_bits(), "负值须直通");
        assert_eq!(buf[1].to_bits(), before[1].to_bits(), "-0.0 须直通");
        assert!(buf[3].is_nan(), "NaN 须直通");
        assert_eq!(buf[4], f32::INFINITY, "+Inf 须直通");
        let mut out = buf.to_vec();
        assert!(
            clamp_exit(&mut out).is_err(),
            "+Inf 到出口应报错，实得 {out:?}"
        );
        let mut nan_only = [f32::NAN];
        clamp_exit(&mut nan_only).unwrap();
        assert_eq!(nan_only[0], 0.0);
    }

    #[test]
    fn tone_extrapolates_above_one() {
        let v15 = tone_curve_value(1.5, 1.0);
        let v20 = tone_curve_value(2.0, 1.0);
        assert!((v15 - 1.575).abs() < 1e-6, "x=1.5 应 ≈ 1.575，实得 {v15}");
        assert!((v20 - 2.15).abs() < 1e-6, "x=2.0 应 ≈ 2.15，实得 {v20}");
        assert!((v20 - v15 - 0.575).abs() < 1e-6, "外推斜率应为 1.15");
        assert!(v15.is_finite() && v20.is_finite(), "有限输入 ⇒ 有限输出");
        assert!(v15 > 1.0, "外推值不许钳到 1");
    }

    #[test]
    fn tone_strength_is_continuous() {
        let mut prev = tone_curve_value(0.4, 0.0);
        for i in 1..=100 {
            let s = i as f32 / 100.0;
            let y = tone_curve_value(0.4, s);
            assert!((y - prev).abs() < 0.01, "强度 {s} 处跳变：{prev} → {y}");
            prev = y;
        }
        let mut prev = tone_curve_value(0.0, 1.0);
        for i in 1..=1000 {
            let y = tone_curve_value(i as f32 / 1000.0, 1.0);
            assert!(
                (y - prev).abs() < 0.005,
                "x={} 处跳变：{prev} → {y}",
                i as f32 / 1000.0
            );
            prev = y;
        }
    }

    #[test]
    fn tone_evaluator_matches_its_control_table() {
        let mut buf: Vec<f32> = (0..=20).map(|i| i as f32 / 20.0).collect();
        let mut expected = buf.clone();
        for v in expected.iter_mut() {
            *v = tone_curve_value(*v, 1.0);
        }
        apply_baseline_tone(&mut buf, 1.0);
        assert_eq!(buf, expected, "⑧′ 步必须与 tone_curve_value 逐位一致");
    }

    #[test]
    fn developed_dimensions_applies_orientation_then_preview_edge() {
        assert_eq!(developed_dimensions(24, 16, 1, None), (24, 16));
        assert_eq!(developed_dimensions(24, 16, 8, None), (16, 24));
        assert_eq!(developed_dimensions(24, 16, 5, None), (16, 24));
        assert_eq!(developed_dimensions(24, 16, 3, None), (24, 16));
        assert_eq!(developed_dimensions(24, 16, 9, None), (24, 16));
        assert_eq!(developed_dimensions(24, 16, 1, Some(12)), (12, 8));
        assert_eq!(developed_dimensions(24, 16, 8, Some(12)), (8, 12));
        assert_eq!(developed_dimensions(24, 16, 1, Some(64)), (24, 16));
    }
}
