//! RAW 去马赛克（Bayer / X-Trans / 通用 CFA 网格）与行带并发调度（由 `develop.rs` 拆分）。

use super::*;

pub(super) fn reflect_index(i: isize, n: usize) -> usize {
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
pub(super) fn demosaic_bayer_pixel_slow(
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

pub(super) fn demosaic_bayer(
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

pub(super) fn demosaic_grid(plane: &[f32], width: usize, height: usize, cfa: &CfaGrid) -> Vec<f32> {
    demosaic_grid_impl(
        plane,
        width,
        height,
        cfa,
        GridTapSet::Full,
        grid_band_count(height),
    )
}

pub(super) fn demosaic_grid_quick(
    plane: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaGrid,
) -> Vec<f32> {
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
pub(super) enum GridTapSet {
    Full,
    Quick,
}

type PhaseTaps = [Vec<(isize, isize, f32)>; 3];

pub(super) fn build_phase_taps(cfa: &CfaGrid, set: GridTapSet) -> Vec<PhaseTaps> {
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
pub(super) fn grid_weighted_slow(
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
pub(super) fn eval_phase_taps(src: &[f32], center: usize, taps: &[(isize, f32)], wsum: f32) -> f32 {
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
pub(super) fn eval_phase_taps_diff(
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

pub(super) fn demosaic_grid_impl(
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
