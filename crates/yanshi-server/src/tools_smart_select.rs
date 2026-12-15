//! `smart_select` 魔棒扫描线选区、孔洞修补与边缘细化子模块。

use super::*;

#[inline]
pub(super) fn rgba_to_oklaba_with_lut(lut: &[f32; 256], r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    if a == 0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let alpha = a as f32 * (1.0 / 255.0);
    let lab = srgb_u8_to_oklab_with_lut(lut, r, g, b);
    [
        alpha * lab[0],
        alpha * 2.0 * lab[1],
        alpha * 2.0 * lab[2],
        alpha,
    ]
}

#[cfg(test)]
#[inline]
pub(in crate::tools) fn rgba_to_oklaba(r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    rgba_to_oklaba_with_lut(srgb_u8_to_linear_lut(), r, g, b, a)
}

#[inline]
pub(in crate::tools) fn oklaba_dist_sq(c1: [f32; 4], c2: [f32; 4]) -> f32 {
    let d0 = c1[0] - c2[0];
    let d1 = c1[1] - c2[1];
    let d2 = c1[2] - c2[2];
    let d3 = c1[3] - c2[3];
    d0 * d0 + d1 * d1 + d2 * d2 + d3 * d3
}

#[inline]
pub(in crate::tools) fn coverage_u8_from_dist(dist: f32, de_in: f32, de_out: f32) -> u8 {
    if dist <= de_in {
        255
    } else if dist >= de_out {
        0
    } else {
        let t = (de_out - dist) / (de_out - de_in).max(1e-5);
        (t * 255.0 + 0.5) as u8
    }
}

pub(in crate::tools) const WAND_CHAIN_STEP_RATIO: f32 = 0.5;

pub(in crate::tools) fn wand_thresholds(tolerance: f64) -> (f32, f32, f32, f32) {
    let t = tolerance.clamp(0.0, 1.0) as f32;
    let de_max = 0.005 + 0.35 * t + 0.85 * t * t;
    let sigma_aa = (0.20 * de_max).max(0.025);
    let de_in = (de_max - sigma_aa).max(0.0);
    let de_out = de_max + sigma_aa;
    (de_max, de_in, de_out, de_max * de_max)
}

pub(in crate::tools) fn magic_wand_scanline(
    raw: &[u8],
    w: usize,
    h: usize,
    seed_x: usize,
    seed_y: usize,
    tolerance: f64,
    contiguous: bool,
) -> (Vec<u8>, [i32; 4]) {
    let lut = srgb_u8_to_linear_lut();
    let (de_max, de_in, de_out, de_max_sq) = wand_thresholds(tolerance);
    let de_out_sq = de_out * de_out;
    let de_in_sq_safe = if de_in > 0.0 {
        f32::from_bits((de_in * de_in).to_bits().saturating_sub(1))
    } else {
        0.0
    };
    let de_step = WAND_CHAIN_STEP_RATIO * de_max;
    let de_step_sq = de_step * de_step;

    let seed_off = (seed_y * w + seed_x) * 4;
    let c_seed = rgba_to_oklaba_with_lut(
        lut,
        raw[seed_off],
        raw[seed_off + 1],
        raw[seed_off + 2],
        raw[seed_off + 3],
    );

    let mut mask = vec![0u8; w * h];
    let (mut min_x, mut min_y) = (w as i32, h as i32);
    let (mut max_x, mut max_y) = (-1i32, -1i32);
    macro_rules! put {
        ($x:expr, $y:expr, $cov:expr) => {{
            let _i = ($y) * w + ($x);
            if $cov > mask[_i] {
                mask[_i] = $cov;
            }
            let _x = ($x) as i32;
            let _y = ($y) as i32;
            if _x < min_x {
                min_x = _x;
            }
            if _x > max_x {
                max_x = _x;
            }
            if _y < min_y {
                min_y = _y;
            }
            if _y > max_y {
                max_y = _y;
            }
        }};
    }

    let cov_from_sq = |d_sq: f32| -> u8 {
        if d_sq <= de_in_sq_safe {
            255
        } else {
            coverage_u8_from_dist(d_sq.sqrt(), de_in, de_out)
        }
    };

    if !contiguous {
        let mut last_rgba = [0u8; 4];
        let mut last_cov = 0u8;
        let mut has_last = false;
        for y in 0..h {
            let row_px = y * w;
            let mut p = row_px * 4;
            for x in 0..w {
                let rgba = [raw[p], raw[p + 1], raw[p + 2], raw[p + 3]];
                p += 4;
                let cov = if has_last && rgba == last_rgba {
                    last_cov
                } else {
                    let c = rgba_to_oklaba_with_lut(lut, rgba[0], rgba[1], rgba[2], rgba[3]);
                    let d_sq = oklaba_dist_sq(c, c_seed);
                    let v = if d_sq <= de_max_sq && d_sq <= de_step_sq {
                        cov_from_sq(d_sq).max(1)
                    } else if d_sq < de_out_sq {
                        cov_from_sq(d_sq)
                    } else {
                        0
                    };
                    last_rgba = rgba;
                    last_cov = v;
                    has_last = true;
                    v
                };
                if cov > 0 {
                    mask[row_px + x] = cov;
                    let ix = x as i32;
                    let iy = y as i32;
                    if ix < min_x {
                        min_x = ix;
                    }
                    if ix > max_x {
                        max_x = ix;
                    }
                    if iy < min_y {
                        min_y = iy;
                    }
                    if iy > max_y {
                        max_y = iy;
                    }
                }
            }
        }
    } else {
        let lab_at = |x: usize, y: usize| -> [f32; 4] {
            let p = (y * w + x) * 4;
            rgba_to_oklaba_with_lut(lut, raw[p], raw[p + 1], raw[p + 2], raw[p + 3])
        };

        let eval_px = |x: usize, y: usize, c_ref: [f32; 4]| -> (bool, u8, [f32; 4]) {
            let p = (y * w + x) * 4;
            let c = rgba_to_oklaba_with_lut(lut, raw[p], raw[p + 1], raw[p + 2], raw[p + 3]);
            let d_sq = oklaba_dist_sq(c, c_seed);
            if d_sq <= de_max_sq && oklaba_dist_sq(c, c_ref) <= de_step_sq {
                (true, cov_from_sq(d_sq).max(1), c)
            } else if d_sq < de_out_sq {
                (false, cov_from_sq(d_sq), c)
            } else {
                (false, 0, c)
            }
        };

        let mut visited = vec![0u8; w * h];
        let mut row_labs = vec![[0f32; 4]; w];
        let mut stack: Vec<(usize, usize)> = Vec::with_capacity(256);
        visited[seed_y * w + seed_x] = 1;
        stack.push((seed_y, seed_x));
        put!(seed_x, seed_y, 255);

        while let Some((y, sx)) = stack.pop() {
            let c_sx = lab_at(sx, y);
            row_labs[sx] = c_sx;
            let row_off = y * w;

            let mut xl = sx;
            let mut c_parent = c_sx;
            while xl > 0 {
                let nx = xl - 1;
                let idx = row_off + nx;
                if visited[idx] != 0 {
                    break;
                }
                let (is_core, cov, c) = eval_px(nx, y, c_parent);
                if cov > 0 {
                    put!(nx, y, cov);
                }
                if is_core {
                    visited[idx] = 1;
                    row_labs[nx] = c;
                    c_parent = c;
                    xl = nx;
                } else {
                    visited[idx] = 2;
                    break;
                }
            }
            let mut xr = sx;
            c_parent = c_sx;
            while xr + 1 < w {
                let nx = xr + 1;
                let idx = row_off + nx;
                if visited[idx] != 0 {
                    break;
                }
                let (is_core, cov, c) = eval_px(nx, y, c_parent);
                if cov > 0 {
                    put!(nx, y, cov);
                }
                if is_core {
                    visited[idx] = 1;
                    row_labs[nx] = c;
                    c_parent = c;
                    xr = nx;
                } else {
                    visited[idx] = 2;
                    break;
                }
            }
            for ny in [y.wrapping_sub(1), y + 1] {
                if ny >= h {
                    continue;
                }
                let nrow_off = ny * w;
                let mut x = xl.saturating_sub(1);
                let end = (xr + 1).min(w - 1);
                while x <= end {
                    let idx = nrow_off + x;
                    if visited[idx] != 0 {
                        x += 1;
                        continue;
                    }
                    let (is_core, cov, c_first) = eval_px(x, ny, row_labs[x.clamp(xl, xr)]);
                    if cov > 0 {
                        put!(x, ny, cov);
                    }
                    if !is_core {
                        visited[idx] = 2;
                        x += 1;
                        continue;
                    }
                    let run_l = x;
                    let mut c_run = c_first;
                    let mut x2 = x + 1;
                    while x2 <= end {
                        let idx2 = nrow_off + x2;
                        if visited[idx2] != 0 {
                            break;
                        }
                        let (c2, cov2, c_next) = eval_px(x2, ny, c_run);
                        if cov2 > 0 {
                            put!(x2, ny, cov2);
                        }
                        if !c2 {
                            visited[idx2] = 2;
                            x2 += 1;
                            break;
                        }
                        c_run = c_next;
                        x2 += 1;
                    }
                    visited[nrow_off + run_l] = 1;
                    stack.push((ny, run_l));
                    x = x2;
                }
            }
        }
    }

    if max_x < min_x {
        return (mask, [0, 0, 0, 0]);
    }
    let bbox = [min_x, min_y, max_x - min_x + 1, max_y - min_y + 1];
    (mask, bbox)
}

pub(in crate::tools) fn pinhole_close(mask: &mut [u8], w: usize, h: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let n = w * h;
    let mut visited = vec![false; n];
    let mut stack: Vec<usize> = Vec::with_capacity((w + h) * 2);

    let push_bg = |idx: usize, visited: &mut [bool], stack: &mut Vec<usize>| {
        if !visited[idx] && mask[idx] == 0 {
            visited[idx] = true;
            stack.push(idx);
        }
    };
    let last_row = (h - 1) * w;
    for x in 0..w {
        push_bg(x, &mut visited, &mut stack);
        push_bg(last_row + x, &mut visited, &mut stack);
    }
    for y in 0..h {
        let row = y * w;
        push_bg(row, &mut visited, &mut stack);
        push_bg(row + w - 1, &mut visited, &mut stack);
    }
    while let Some(idx) = stack.pop() {
        let x = idx % w;
        let y = idx / w;
        if x > 0 {
            let nidx = idx - 1;
            if !visited[nidx] && mask[nidx] == 0 {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if x + 1 < w {
            let nidx = idx + 1;
            if !visited[nidx] && mask[nidx] == 0 {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if y > 0 {
            let nidx = idx - w;
            if !visited[nidx] && mask[nidx] == 0 {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if y + 1 < h {
            let nidx = idx + w;
            if !visited[nidx] && mask[nidx] == 0 {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
    }

    let mut comp: Vec<usize> = Vec::with_capacity(16);
    for idx in 0..n {
        if mask[idx] > 0 || visited[idx] {
            continue;
        }
        comp.clear();
        stack.clear();
        visited[idx] = true;
        stack.push(idx);
        while let Some(cidx) = stack.pop() {
            comp.push(cidx);
            let cx = cidx % w;
            let cy = cidx / w;
            if cx > 0 {
                let nidx = cidx - 1;
                if mask[nidx] == 0 && !visited[nidx] {
                    visited[nidx] = true;
                    stack.push(nidx);
                }
            }
            if cx + 1 < w {
                let nidx = cidx + 1;
                if mask[nidx] == 0 && !visited[nidx] {
                    visited[nidx] = true;
                    stack.push(nidx);
                }
            }
            if cy > 0 {
                let nidx = cidx - w;
                if mask[nidx] == 0 && !visited[nidx] {
                    visited[nidx] = true;
                    stack.push(nidx);
                }
            }
            if cy + 1 < h {
                let nidx = cidx + w;
                if mask[nidx] == 0 && !visited[nidx] {
                    visited[nidx] = true;
                    stack.push(nidx);
                }
            }
        }
        if comp.len() <= 8 {
            for &cidx in &comp {
                mask[cidx] = 255;
            }
        }
    }
}

pub(in crate::tools) fn bilinear_sample_u8(data: &[u8], w: usize, h: usize, x: f32, y: f32) -> u8 {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let at = |ix: i32, iy: i32| -> f32 {
        let cx = ix.clamp(0, w as i32 - 1) as usize;
        let cy = iy.clamp(0, h as i32 - 1) as usize;
        data[cy * w + cx] as f32
    };
    let v = at(x0, y0) * (1.0 - fx) * (1.0 - fy)
        + at(x0 + 1, y0) * fx * (1.0 - fy)
        + at(x0, y0 + 1) * (1.0 - fx) * fy
        + at(x0 + 1, y0 + 1) * fx * fy;
    v.round().clamp(0.0, 255.0) as u8
}

pub(in crate::tools) fn separable_gaussian_blur_u8(
    data: &[u8],
    w: usize,
    h: usize,
    sigma: f32,
) -> Vec<u8> {
    if sigma <= 0.0 || w == 0 || h == 0 {
        return data.to_vec();
    }
    let radius = (sigma * 3.0).ceil() as i32;
    let r = radius as usize;
    let mut kernel = Vec::with_capacity(2 * r + 1);
    let mut sum = 0f32;
    for i in -radius..=radius {
        let v = (-(i as f32) * (i as f32) / (2.0 * sigma * sigma)).exp();
        kernel.push(v);
        sum += v;
    }
    for v in kernel.iter_mut() {
        *v /= sum;
    }

    let mut tmp = vec![0f32; w * h];
    let left_end = r.min(w);
    let right_start = w.saturating_sub(r).max(left_end);
    let w_max = w as i32 - 1;
    for y in 0..h {
        let row = &data[y * w..(y + 1) * w];
        let dst = &mut tmp[y * w..(y + 1) * w];
        for (x, slot) in dst.iter_mut().enumerate().take(left_end) {
            let mut acc = 0f32;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sx = (x as i32 + ki as i32 - radius).clamp(0, w_max) as usize;
                acc += kv * row[sx] as f32;
            }
            *slot = acc;
        }
        for x in left_end..right_start {
            let mut acc = 0f32;
            let win = &row[x - r..x + r + 1];
            for (&kv, &pv) in kernel.iter().zip(win.iter()) {
                acc += kv * pv as f32;
            }
            dst[x] = acc;
        }
        for (x, slot) in dst.iter_mut().enumerate().skip(right_start) {
            let mut acc = 0f32;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sx = (x as i32 + ki as i32 - radius).clamp(0, w_max) as usize;
                acc += kv * row[sx] as f32;
            }
            *slot = acc;
        }
    }

    let mut out = vec![0u8; w * h];
    let mut acc_row = vec![0f32; w];
    let h_max = h as i32 - 1;
    for y in 0..h {
        acc_row.fill(0.0);
        for (ki, &kv) in kernel.iter().enumerate() {
            let sy = (y as i32 + ki as i32 - radius).clamp(0, h_max) as usize;
            let src_row = &tmp[sy * w..(sy + 1) * w];
            for (a, &v) in acc_row.iter_mut().zip(src_row.iter()) {
                *a += kv * v;
            }
        }
        let dst_row = &mut out[y * w..(y + 1) * w];
        for (d, &a) in dst_row.iter_mut().zip(acc_row.iter()) {
            *d = a.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

pub(in crate::tools) fn refine_mask_edges(
    raw: &[u8],
    w: usize,
    h: usize,
    mask: &mut [u8],
    bbox: [i32; 4],
) {
    const R: i32 = 6;
    let bx0 = (bbox[0] - R - 2).max(0) as usize;
    let by0 = (bbox[1] - R - 2).max(0) as usize;
    let bx1 = (bbox[0] + bbox[2] + R + 2).min(w as i32) as usize;
    let by1 = (bbox[1] + bbox[3] + R + 2).min(h as i32) as usize;
    if bx1 <= bx0 + 2 || by1 <= by0 + 2 {
        return;
    }
    let rw = bx1 - bx0;
    let rh = by1 - by0;
    let rn = rw * rh;

    let mut sub = vec![0u8; rn];
    for y in 0..rh {
        let src_off = (by0 + y) * w + bx0;
        sub[y * rw..(y + 1) * rw].copy_from_slice(&mask[src_off..src_off + rw]);
    }

    let mut band = vec![false; rn];
    let mut has_band = false;
    for y in 0..rh {
        let row = &sub[y * rw..(y + 1) * rw];
        for (x, &v) in row.iter().enumerate() {
            if v > 0 && v < 255 {
                has_band = true;
                let y0 = y.saturating_sub(2);
                let y1 = (y + 2).min(rh - 1);
                let x0 = x.saturating_sub(2);
                let x1 = (x + 2).min(rw - 1);
                for ny in y0..=y1 {
                    let brow = &mut band[ny * rw..];
                    brow[x0..=x1].fill(true);
                }
            }
        }
    }
    if !has_band {
        return;
    }

    let mut band_coords: Vec<(usize, usize)> = Vec::new();
    for y in 0..rh {
        let brow = &band[y * rw..(y + 1) * rw];
        for (x, &in_band) in brow.iter().enumerate() {
            if in_band {
                band_coords.push((x, y));
            }
        }
    }

    let lut = srgb_u8_to_linear_lut();
    // Valid alpha is in [0.0, 1.0]; negative sentinel marks uncomputed entries.
    let mut lab_cache = vec![[-1.0f32; 4]; rn];
    let mut grad_cache = vec![-1.0f32; rn];

    let mut get_lab = |lx: usize, ly: usize| -> [f32; 4] {
        let idx = ly * rw + lx;
        let cached = lab_cache[idx];
        if cached[3] >= 0.0 {
            return cached;
        }
        let p = ((by0 + ly) * w + (bx0 + lx)) * 4;
        let v = rgba_to_oklaba_with_lut(lut, raw[p], raw[p + 1], raw[p + 2], raw[p + 3]);
        lab_cache[idx] = v;
        v
    };

    let mut snap_weights = [0f32; 13];
    for (i, slot) in snap_weights.iter_mut().enumerate() {
        let t = i as f32 - R as f32;
        *slot = (-t * t / 18.0).exp();
    }

    let m_at = |lx: i32, ly: i32| -> f32 {
        let cx = lx.clamp(0, rw as i32 - 1) as usize;
        let cy = ly.clamp(0, rh as i32 - 1) as usize;
        sub[cy * rw + cx] as f32 / 255.0
    };
    let mut snapped = sub.clone();
    for &(x, y) in &band_coords {
        let lx = x as i32;
        let ly = y as i32;
        let dx = m_at(lx + 1, ly) - m_at(lx - 1, ly);
        let dy = m_at(lx, ly + 1) - m_at(lx, ly - 1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-6 {
            continue;
        }
        let (nx, ny) = (-dx / len, -dy / len);
        let mut best_t = 0f32;
        let mut best_g = 0f32;
        for (ti, &sw) in snap_weights.iter().enumerate() {
            let t = ti as f32 - R as f32;
            let sx = (x as f32 + t * nx).round() as i32;
            let sy = (y as f32 + t * ny).round() as i32;
            let cx = sx.clamp(0, rw as i32 - 1) as usize;
            let cy = sy.clamp(0, rh as i32 - 1) as usize;
            let gv = if cx == 0 || cy == 0 || cx + 1 == rw || cy + 1 == rh {
                0.0
            } else {
                let gidx = cy * rw + cx;
                let cached = grad_cache[gidx];
                if cached >= 0.0 {
                    cached
                } else {
                    let cl = get_lab(cx - 1, cy);
                    let cr = get_lab(cx + 1, cy);
                    let cu = get_lab(cx, cy - 1);
                    let cd = get_lab(cx, cy + 1);
                    let mut g = 0f32;
                    for k in 0..4 {
                        g += (cr[k] - cl[k]).abs() + (cd[k] - cu[k]).abs();
                    }
                    let val = g * 0.25;
                    grad_cache[gidx] = val;
                    val
                }
            };
            let g = gv * sw;
            if g > best_g {
                best_g = g;
                best_t = t;
            }
        }
        if best_g > 0.08 && best_t.abs() > 0.5 {
            snapped[y * rw + x] =
                bilinear_sample_u8(&sub, rw, rh, x as f32 - best_t * nx, y as f32 - best_t * ny);
        }
    }

    let mut ws_table = [[0f32; 5]; 5];
    for dy in -2i32..=2 {
        for dx in -2i32..=2 {
            ws_table[(dy + 2) as usize][(dx + 2) as usize] =
                (-((dx * dx + dy * dy) as f32) / 4.5).exp();
        }
    }

    let mut src = snapped;
    let mut cur = src.clone();
    for iter in 0..2 {
        if iter == 1 {
            std::mem::swap(&mut src, &mut cur);
        }
        for &(x, y) in &band_coords {
            let cp = get_lab(x, y);
            let mut num = 0f32;
            let mut den = 0f32;
            let dy_min = -(y.min(2) as i32);
            let dy_max = (rh - 1 - y).min(2) as i32;
            let dx_min = -(x.min(2) as i32);
            let dx_max = (rw - 1 - x).min(2) as i32;
            for dy in dy_min..=dy_max {
                let ny = (y as i32 + dy) as usize;
                let ws_row = &ws_table[(dy + 2) as usize];
                let src_row = &src[ny * rw..];
                for dx in dx_min..=dx_max {
                    let nx = (x as i32 + dx) as usize;
                    let ws = ws_row[(dx + 2) as usize];
                    let cq = get_lab(nx, ny);
                    let mut dc2 = 0f32;
                    for k in 0..4 {
                        let d = cq[k] - cp[k];
                        dc2 += d * d;
                    }
                    let wc = (-dc2 / 0.0072).exp();
                    let wt = ws * wc;
                    num += wt * src_row[nx] as f32;
                    den += wt;
                }
            }
            cur[y * rw + x] = (num / den.max(1e-6)).round().clamp(0.0, 255.0) as u8;
        }
    }

    for y in 0..rh {
        let dst_off = (by0 + y) * w + bx0;
        mask[dst_off..dst_off + rw].copy_from_slice(&cur[y * rw..(y + 1) * rw]);
    }
}

pub(in crate::tools) fn quick_mask_preview(
    raw: &[u8],
    w: usize,
    _h: usize,
    mask: &[u8],
    bbox: [i32; 4],
) -> Option<Vec<u8>> {
    let (bx, by, bw, bh) = (bbox[0], bbox[1], bbox[2], bbox[3]);
    if bw <= 0 || bh <= 0 {
        return None;
    }
    let scale = 384.0 / (bw.max(bh) as f32);
    let tw = ((bw as f32 * scale).round() as usize).max(1);
    let th = ((bh as f32 * scale).round() as usize).max(1);
    let mut thumb = vec![0u8; tw * th * 4];
    let cov_at = |tx: usize, ty: usize| -> f32 {
        let sx = ((tx as f32 / scale).floor() as i32).clamp(0, bw - 1) as usize;
        let sy = ((ty as f32 / scale).floor() as i32).clamp(0, bh - 1) as usize;
        mask[sy * (bw as usize) + sx] as f32 / 255.0
    };
    let src_at = |tx: usize, ty: usize| -> [u8; 4] {
        let sx = ((tx as f32 / scale).floor() as i32).clamp(0, bw - 1) as usize;
        let sy = ((ty as f32 / scale).floor() as i32).clamp(0, bh - 1) as usize;
        let p = ((by as usize + sy) * w + (bx as usize + sx)) * 4;
        [raw[p], raw[p + 1], raw[p + 2], raw[p + 3]]
    };
    for ty in 0..th {
        for tx in 0..tw {
            let c = cov_at(tx, ty);
            let s = src_at(tx, ty);
            let mut edge = false;
            for (dx, dy) in [(1i32, 0i32), (0, 1)] {
                let nx = (tx as i32 + dx).clamp(0, tw as i32 - 1) as usize;
                let ny = (ty as i32 + dy).clamp(0, th as i32 - 1) as usize;
                let nc = cov_at(nx, ny);
                if (c >= 0.5) != (nc >= 0.5) {
                    edge = true;
                    break;
                }
            }
            let o = (ty * tw + tx) * 4;
            if edge {
                thumb[o..o + 4].copy_from_slice(&[0, 255, 255, 255]);
            } else if c >= 0.5 {
                thumb[o..o + 4].copy_from_slice(&[s[0], s[1], s[2], 255]);
            } else {
                let r = (s[0] as f32 * 0.45 * 0.6 + 255.0 * 0.4) as u8;
                let g = (s[1] as f32 * 0.45 * 0.6) as u8;
                let b = (s[2] as f32 * 0.45 * 0.6 + 255.0 * 0.4) as u8;
                thumb[o..o + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
    }
    yanshi_render::png::encode_png(tw as u32, th as u32, &thumb)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::tools) fn commit_bitmap_selection(
    ctx: &mut ToolContext<'_>,
    selection_id: &str,
    mask: &mut [u8],
    rw: usize,
    rh: usize,
    feather: f64,
    mode: &str,
    invert: bool,
    refined_edges: bool,
) -> Result<(i32, i32, i32, i32, String, usize, u64)> {
    let mut tb = [rw as i32, rh as i32, -1i32, -1i32];
    for y in 0..rh {
        for x in 0..rw {
            if mask[y * rw + x] > 0 {
                let (ix, iy) = (x as i32, y as i32);
                tb[0] = tb[0].min(ix);
                tb[1] = tb[1].min(iy);
                tb[2] = tb[2].max(ix);
                tb[3] = tb[3].max(iy);
            }
        }
    }
    let (mut bx, mut by, mut bw, mut bh) = if tb[2] < tb[0] {
        (0, 0, 0, 0)
    } else {
        (tb[0], tb[1], tb[2] - tb[0] + 1, tb[3] - tb[1] + 1)
    };

    let feather_baked = feather > 0.0;
    if feather_baked && bw > 0 {
        let pad = feather.ceil() as i32;
        let ex0 = (bx - pad).max(0);
        let ey0 = (by - pad).max(0);
        let ex1 = (bx + bw + pad).min(rw as i32);
        let ey1 = (by + bh + pad).min(rh as i32);
        let (ew, eh) = ((ex1 - ex0) as usize, (ey1 - ey0) as usize);
        let mut expanded = vec![0u8; ew * eh];
        for y in 0..eh {
            let src_off = ((ey0 as usize) + y) * rw + (ex0 as usize);
            expanded[y * ew..(y + 1) * ew].copy_from_slice(&mask[src_off..src_off + ew]);
        }
        let blurred = separable_gaussian_blur_u8(&expanded, ew, eh, (feather / 2.0) as f32);
        for y in 0..eh {
            let dst_off = ((ey0 as usize) + y) * rw + (ex0 as usize);
            mask[dst_off..dst_off + ew].copy_from_slice(&blurred[y * ew..(y + 1) * ew]);
        }
        bx = ex0;
        by = ey0;
        bw = ex1 - ex0;
        bh = ey1 - ey0;
    }

    let (blob_str, png_len) = if bw > 0 && bh > 0 {
        let mut cropped = vec![0u8; (bw * bh) as usize];
        for y in 0..bh as usize {
            let src_off = ((by as usize) + y) * rw + (bx as usize);
            cropped[y * (bw as usize)..(y + 1) * (bw as usize)]
                .copy_from_slice(&mask[src_off..src_off + (bw as usize)]);
        }
        let png =
            yanshi_render::png::encode_png_l8(bw as u32, bh as u32, &cropped).ok_or_else(|| {
                crate::tools::err_detail!(
                    InvalidArgument,
                    "内存 PNG 编码失败（尺寸或缓冲长度不合法）"
                )
            })?;
        let png_len = png.len();
        let blob_hash = ctx.workspace.store().put(&png)?;
        let blob_str = blob_hash.to_string();
        yanshi_render::selection::register_bitmap_mask(
            blob_str.clone(),
            Arc::new(yanshi_render::selection::DecodedBitmapMask {
                width: bw as u32,
                height: bh as u32,
                data: cropped,
            }),
        );
        (blob_str, png_len)
    } else {
        (String::new(), 0)
    };

    if mode != "new" {
        let state = document_state(ctx)?;
        if let Some(existing) = state.selections.get(selection_id) {
            let old_json = existing.shape.clone();
            let new_json = json!({
                "kind": "bitmap",
                "bbox": [bx, by, bw, bh],
                "blob": blob_str,
                "feather_baked": feather_baked,
            });
            match merge_selection_shapes(ctx, &old_json, &new_json, mode)? {
                Some((mb, mblob, mlen)) => {
                    let merged_shape = json!({
                        "kind": "bitmap",
                        "bbox": mb,
                        "blob": mblob,
                        "feather_baked": feather_baked,
                    });
                    let payload = json!({
                        "selection_id": selection_id,
                        "shape": merged_shape,
                        "feather": 0.0,
                        "mode": mode,
                        "invert": invert,
                        "refined_edges": refined_edges,
                        "blobs": [mblob],
                        "refs": { "blobs": [mblob] },
                        "merged_from": mode,
                        "merged_bytes": mlen,
                    });
                    let _result = ctx.commit(AtomKind::CreateSelection, payload)?;
                    return Ok((mb[0], mb[1], mb[2], mb[3], mblob, mlen, _result.seq));
                }
                None => {
                    return Err(crate::tools::err_detail!(InvalidArgument, format!("mode={mode} 的合并结果是**空选区**（旧选区与新智能掩膜没有重叠）⇒ 没有可提交的选区。若你要的是清空，请用 delete_selection。" )))
                }
            }
        }
    }

    let payload = json!({
        "selection_id": selection_id,
        "shape": {
            "kind": "bitmap",
            "bbox": [bx, by, bw, bh],
            "blob": blob_str,
            "feather_baked": feather_baked,
        },
        "feather": 0.0,
        "mode": mode,
        "invert": invert,
        "refined_edges": refined_edges,
        "blobs": [blob_str],
        "refs": { "blobs": [blob_str] },
    });
    let _result = ctx.commit(AtomKind::CreateSelection, payload)?;
    Ok((bx, by, bw, bh, blob_str, png_len, _result.seq))
}

pub(in crate::tools) fn write_smart_select(
    ctx: &mut ToolContext<'_>,
    args: &Value,
) -> Result<Value> {
    let selection_id = optional_str(args, "selection_id").unwrap_or_else(|| {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("sel_wand_{n}")
    });
    let mut seeds: Vec<(f64, f64)> = Vec::new();
    if let Some(pair) = args.get("seed").and_then(Value::as_array) {
        if let (Some(x), Some(y)) = (
            pair.first().and_then(Value::as_f64),
            pair.get(1).and_then(Value::as_f64),
        ) {
            seeds.push((x, y));
        }
    }
    if let Some(list) = args.get("seeds").and_then(Value::as_array) {
        for item in list {
            if let Some(pair) = item.as_array() {
                if let (Some(x), Some(y)) = (
                    pair.first().and_then(Value::as_f64),
                    pair.get(1).and_then(Value::as_f64),
                ) {
                    seeds.push((x, y));
                }
            }
        }
    }
    if seeds.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "smart_select 需要 seed: [x, y]（或 seeds: [[x, y], ...]）".to_owned()
        ));
    }
    let tolerance = args.get("tolerance").and_then(Value::as_f64).unwrap_or(0.2);
    if !(0.0..=1.0).contains(&tolerance) {
        crate::tools::bail_invalid!("tolerance 必须在 [0, 1] 内，得到 {tolerance}");
    }
    let contiguous = args
        .get("contiguous")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let refine_edges = args
        .get("refine_edges")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let layer_id = optional_str(args, "layer_id");
    if let Some(layer_id) = layer_id.as_deref() {
        require_smart_layer_alive(ctx, layer_id)?;
    }
    let mode = optional_str(args, "mode").unwrap_or_else(|| "new".to_owned());
    if !["new", "add", "subtract", "intersect"].contains(&mode.as_str()) {
        crate::tools::bail_invalid!("mode 必须是 new/add/subtract/intersect，得到 {mode}");
    }
    let feather = args.get("feather").and_then(Value::as_f64).unwrap_or(0.0);
    if !(0.0..=512.0).contains(&feather) || !feather.is_finite() {
        crate::tools::bail_invalid!("feather 必须在 [0, 512] 内，得到 {feather}");
    }
    let want_preview = args
        .get("preview")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let state = document_state(ctx)?;
    let (canvas_w, canvas_h) = (state.width as usize, state.height as usize);
    if canvas_w == 0 || canvas_h == 0 {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "画布尺寸为 0，无法选取".to_owned()
        ));
    }
    for (sx, sy) in &seeds {
        if !(0.0 <= *sx && *sx < canvas_w as f64 && 0.0 <= *sy && *sy < canvas_h as f64) {
            crate::tools::bail_invalid!(
                "seed [{sx}, {sy}] 不在画布 [0, 0, {canvas_w}, {canvas_h}] 内"
            );
        }
    }
    let region = Bbox::new(0.0, 0.0, canvas_w as f64, canvas_h as f64);
    let (rw, rh, raw) = match &layer_id {
        Some(lid) => ctx
            .workspace
            .render_region_raw_layer(&ctx.doc_id, region, lid)?,
        None => ctx.workspace.render_region_raw(&ctx.doc_id, region)?,
    };
    let (rw, rh) = (rw as usize, rh as usize);
    if raw.len() < rw * rh * 4 {
        return Err(crate::tools::err_detail!(
            Degraded,
            format!(
                "render_region_raw 返回字节不足：{rw}×{rh} 需要 {}，实际 {}",
                rw * rh * 4,
                raw.len()
            )
        ));
    }
    let (s0x, s0y) = (seeds[0].0.floor() as usize, seeds[0].1.floor() as usize);
    let s0p = (s0y.min(rh - 1) * rw + s0x.min(rw - 1)) * 4;
    let seed_rgba = [raw[s0p], raw[s0p + 1], raw[s0p + 2], raw[s0p + 3]];

    let mut mask = vec![0u8; rw * rh];
    let mut union_bbox = [0i32, 0i32, 0i32, 0i32];
    let mut any = false;
    for (sx, sy) in &seeds {
        let ix = (sx.floor() as usize).min(rw - 1);
        let iy = (sy.floor() as usize).min(rh - 1);
        let (m, b) = magic_wand_scanline(&raw, rw, rh, ix, iy, tolerance, contiguous);
        if b[2] > 0 && b[3] > 0 {
            for (dst, src) in mask.iter_mut().zip(m.iter()) {
                if *src > *dst {
                    *dst = *src;
                }
            }
            if !any {
                union_bbox = b;
                any = true;
            } else {
                union_bbox[0] = union_bbox[0].min(b[0]);
                union_bbox[1] = union_bbox[1].min(b[1]);
                let x1 = (union_bbox[0] + union_bbox[2]).max(b[0] + b[2]);
                let y1 = (union_bbox[1] + union_bbox[3]).max(b[1] + b[3]);
                union_bbox[2] = x1 - union_bbox[0];
                union_bbox[3] = y1 - union_bbox[1];
            }
        }
    }
    pinhole_close(&mut mask, rw, rh);

    if refine_edges && any {
        refine_mask_edges(&raw, rw, rh, &mut mask, union_bbox);
    }

    let (bx, by, bw, bh, _blob_str, png_len, atom_seq) = commit_bitmap_selection(
        ctx,
        &selection_id,
        &mut mask,
        rw,
        rh,
        feather,
        &mode,
        false,
        refine_edges,
    )?;

    let mut selected_area = 0f64;
    for &v in &mask {
        selected_area += f64::from(v) / 255.0;
    }
    let bbox_area = (bw.max(0) * bh.max(0)) as f64;
    let bbox_fill_ratio = if bbox_area > 0.0 {
        selected_area / bbox_area
    } else {
        0.0
    };
    let canvas_coverage_ratio = selected_area / (canvas_w * canvas_h) as f64;
    let (de_max, _, _, _) = wand_thresholds(tolerance);
    let mut diagnostic_warning: Option<String> = None;
    if !any {
        diagnostic_warning = Some(
            "选区面积为 0：种子点颜色在容差内无连通区域，可能 tolerance 过低或点中了孤立像素"
                .to_owned(),
        );
    } else if canvas_coverage_ratio > 0.85 {
        diagnostic_warning = Some(
            "选区覆盖了超过 85% 的画布，可能发生了边缘漏出（leak），建议降低 tolerance 或检查线稿缺口".to_owned(),
        );
    } else if selected_area < 16.0 {
        diagnostic_warning = Some(
            "选区面积不足 16 像素，可能点中了孤立噪点或 tolerance 过低，建议调高 tolerance 至 0.20~0.35".to_owned(),
        );
    }

    let mut preview_blob: Option<String> = None;
    if want_preview && bw > 0 && bh > 0 {
        if let Some(png) = quick_mask_preview(&raw, rw, rh, &mask, [bx, by, bw, bh]) {
            if let Ok(hash) = ctx.workspace.store().put(&png) {
                preview_blob = Some(hash.to_string());
            }
        }
    }

    Ok(json!({
        "ok": true,
        "selection_id": selection_id,
        "bbox": [bx, by, bw, bh],
        "selected_area_px": selected_area,
        "bbox_fill_ratio": bbox_fill_ratio,
        "canvas_coverage_ratio": canvas_coverage_ratio,
        "seed_color_rgba": seed_rgba,
        "effective_delta_e": de_max,
        "chain_step_delta_e": WAND_CHAIN_STEP_RATIO * de_max,
        "refined_edges": refine_edges,
        "blob_bytes": png_len,
        "diagnostic_warning": diagnostic_warning,
        "preview_blob": preview_blob,
        "atom_seq": atom_seq,
    }))
}
