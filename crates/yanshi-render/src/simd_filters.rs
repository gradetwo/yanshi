#[allow(unused_imports)]
use super::simd_color_adjust::*;
#[allow(unused_imports)]
use super::*;

// =============================================================================
// Batch 14: levels, curves_rgb, gradient_map, black_and_white, edge_detect,
// guided_detail_apply, red_eye
// =============================================================================

/// 色阶行内核（`channel`: `0=r`, `1=g`, `2=b`, 其他=`rgb`）。
#[inline]
pub(crate) fn levels_row(
    pixels: &mut [f32],
    lut: &[f32; 4097],
    black_linear: f32,
    white_linear: f32,
    channel: u8,
) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            unsafe {
                levels_row_avx2(pixels, lut, black_linear, white_linear, channel);
            }
            return;
        }
    }
    levels_row_scalar(pixels, lut, black_linear, white_linear, channel);
}

pub(super) fn levels_row_scalar(
    pixels: &mut [f32],
    lut: &[f32; 4097],
    black_linear: f32,
    white_linear: f32,
    channel: u8,
) {
    let map = |v: f32| {
        if v <= black_linear {
            0.0
        } else if v >= white_linear {
            1.0
        } else {
            eval_lut_4097_scalar(lut, v)
        }
    };
    for p in pixels.chunks_exact_mut(4) {
        let a = p[3];
        if a <= 0.0 {
            continue;
        }
        if a == 1.0 {
            match channel {
                0 => p[0] = map(p[0]),
                1 => p[1] = map(p[1]),
                2 => p[2] = map(p[2]),
                _ => {
                    p[0] = map(p[0]);
                    p[1] = map(p[1]);
                    p[2] = map(p[2]);
                }
            }
        } else {
            let inv_a = 1.0 / a;
            match channel {
                0 => p[0] = map(p[0] * inv_a) * a,
                1 => p[1] = map(p[1] * inv_a) * a,
                2 => p[2] = map(p[2] * inv_a) * a,
                _ => {
                    p[0] = map(p[0] * inv_a) * a;
                    p[1] = map(p[1] * inv_a) * a;
                    p[2] = map(p[2] * inv_a) * a;
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn levels_row_avx2(
    pixels: &mut [f32],
    lut: &[f32; 4097],
    black_linear: f32,
    white_linear: f32,
    channel: u8,
) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_black = _mm256_set1_ps(black_linear);
    let v_white = _mm256_set1_ps(white_linear);

    for ci in 0..chunks {
        let p = ptr.add(ci * 32);
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(p);
        let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
        if _mm256_movemask_ps(active) == 0 {
            continue;
        }
        let all_opaque = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_EQ_OQ>(a, v_one)) == 0xFF;
        let (sr, sg, sb) = if all_opaque {
            (orig_r, orig_g, orig_b)
        } else {
            let safe_a = _mm256_blendv_ps(v_one, a, active);
            let inv_a = _mm256_div_ps(v_one, safe_a);
            (
                _mm256_mul_ps(orig_r, inv_a),
                _mm256_mul_ps(orig_g, inv_a),
                _mm256_mul_ps(orig_b, inv_a),
            )
        };

        let map_v = |v: __m256| -> __m256 {
            let m = eval_lut_4097_avx2(lut, v);
            let ge_w = _mm256_cmp_ps::<_CMP_GE_OQ>(v, v_white);
            let le_b = _mm256_cmp_ps::<_CMP_LE_OQ>(v, v_black);
            _mm256_blendv_ps(_mm256_blendv_ps(m, v_one, ge_w), v_zero, le_b)
        };

        let (nr, ng, nb) = match channel {
            0 => (map_v(sr), sg, sb),
            1 => (sr, map_v(sg), sb),
            2 => (sr, sg, map_v(sb)),
            _ => (map_v(sr), map_v(sg), map_v(sb)),
        };

        let (fr, fg, fb) = if all_opaque {
            (nr, ng, nb)
        } else {
            (
                _mm256_blendv_ps(orig_r, _mm256_mul_ps(nr, a), active),
                _mm256_blendv_ps(orig_g, _mm256_mul_ps(ng, a), active),
                _mm256_blendv_ps(orig_b, _mm256_mul_ps(nb, a), active),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let tail = chunks * 32;
    if tail < pixels.len() {
        levels_row_scalar(
            &mut pixels[tail..],
            lut,
            black_linear,
            white_linear,
            channel,
        );
    }
}

/// 曲线 RGB / 单通道行内核（`channel`: `0=r`, `1=g`, `2=b`, 其他=`rgb`）。
#[inline]
pub(crate) fn curves_rgb_row(pixels: &mut [f32], lut: &[f32; 4097], channel: u8) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            unsafe {
                curves_rgb_row_avx2(pixels, lut, channel);
            }
            return;
        }
    }
    curves_rgb_row_scalar(pixels, lut, channel);
}

pub(super) fn curves_rgb_row_scalar(pixels: &mut [f32], lut: &[f32; 4097], channel: u8) {
    for p in pixels.chunks_exact_mut(4) {
        let a = p[3];
        if a <= 0.0 {
            continue;
        }
        if a == 1.0 {
            match channel {
                0 => p[0] = eval_lut_4097_scalar(lut, p[0]),
                1 => p[1] = eval_lut_4097_scalar(lut, p[1]),
                2 => p[2] = eval_lut_4097_scalar(lut, p[2]),
                _ => {
                    p[0] = eval_lut_4097_scalar(lut, p[0]);
                    p[1] = eval_lut_4097_scalar(lut, p[1]);
                    p[2] = eval_lut_4097_scalar(lut, p[2]);
                }
            }
        } else {
            let inv_a = 1.0 / a;
            match channel {
                0 => p[0] = eval_lut_4097_scalar(lut, p[0] * inv_a) * a,
                1 => p[1] = eval_lut_4097_scalar(lut, p[1] * inv_a) * a,
                2 => p[2] = eval_lut_4097_scalar(lut, p[2] * inv_a) * a,
                _ => {
                    p[0] = eval_lut_4097_scalar(lut, p[0] * inv_a) * a;
                    p[1] = eval_lut_4097_scalar(lut, p[1] * inv_a) * a;
                    p[2] = eval_lut_4097_scalar(lut, p[2] * inv_a) * a;
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn curves_rgb_row_avx2(pixels: &mut [f32], lut: &[f32; 4097], channel: u8) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);

    for ci in 0..chunks {
        let p = ptr.add(ci * 32);
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(p);
        let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
        if _mm256_movemask_ps(active) == 0 {
            continue;
        }
        let all_opaque = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_EQ_OQ>(a, v_one)) == 0xFF;
        let (sr, sg, sb) = if all_opaque {
            (orig_r, orig_g, orig_b)
        } else {
            let safe_a = _mm256_blendv_ps(v_one, a, active);
            let inv_a = _mm256_div_ps(v_one, safe_a);
            (
                _mm256_mul_ps(orig_r, inv_a),
                _mm256_mul_ps(orig_g, inv_a),
                _mm256_mul_ps(orig_b, inv_a),
            )
        };

        let (nr, ng, nb) = match channel {
            0 => (eval_lut_4097_avx2(lut, sr), sg, sb),
            1 => (sr, eval_lut_4097_avx2(lut, sg), sb),
            2 => (sr, sg, eval_lut_4097_avx2(lut, sb)),
            _ => (
                eval_lut_4097_avx2(lut, sr),
                eval_lut_4097_avx2(lut, sg),
                eval_lut_4097_avx2(lut, sb),
            ),
        };

        let (fr, fg, fb) = if all_opaque {
            (nr, ng, nb)
        } else {
            (
                _mm256_blendv_ps(orig_r, _mm256_mul_ps(nr, a), active),
                _mm256_blendv_ps(orig_g, _mm256_mul_ps(ng, a), active),
                _mm256_blendv_ps(orig_b, _mm256_mul_ps(nb, a), active),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let tail = chunks * 32;
    if tail < pixels.len() {
        curves_rgb_row_scalar(&mut pixels[tail..], lut, channel);
    }
}

/// 渐变映射行内核（3 张 1025 项平坦通道 LUT + Rec.709 亮度查表插值）。
#[inline]
pub(crate) fn gradient_map_row(
    pixels: &mut [f32],
    lut_r: &[f32; 1025],
    lut_g: &[f32; 1025],
    lut_b: &[f32; 1025],
) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            unsafe {
                gradient_map_row_avx2(pixels, lut_r, lut_g, lut_b);
            }
            return;
        }
    }
    gradient_map_row_scalar(pixels, lut_r, lut_g, lut_b);
}

pub(super) fn gradient_map_row_scalar(
    pixels: &mut [f32],
    lut_r: &[f32; 1025],
    lut_g: &[f32; 1025],
    lut_b: &[f32; 1025],
) {
    for p in pixels.chunks_exact_mut(4) {
        let a = p[3];
        if a <= 0.0 {
            continue;
        }
        let (sr, sg, sb) = if a == 1.0 {
            (p[0], p[1], p[2])
        } else {
            let inv_a = 1.0 / a;
            (p[0] * inv_a, p[1] * inv_a, p[2] * inv_a)
        };
        let luma = (0.2126 * sr + 0.7152 * sg + 0.0722 * sb).clamp(0.0, 1.0);
        let scaled = luma * 1024.0;
        let idx = (scaled as usize).min(1023);
        let frac = scaled - idx as f32;
        let nr = lut_r[idx] + (lut_r[idx + 1] - lut_r[idx]) * frac;
        let ng = lut_g[idx] + (lut_g[idx + 1] - lut_g[idx]) * frac;
        let nb = lut_b[idx] + (lut_b[idx + 1] - lut_b[idx]) * frac;
        if a == 1.0 {
            p[0] = nr;
            p[1] = ng;
            p[2] = nb;
        } else {
            p[0] = nr * a;
            p[1] = ng * a;
            p[2] = nb * a;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn gradient_map_row_avx2(
    pixels: &mut [f32],
    lut_r: &[f32; 1025],
    lut_g: &[f32; 1025],
    lut_b: &[f32; 1025],
) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_lr = _mm256_set1_ps(0.2126);
    let v_lg = _mm256_set1_ps(0.7152);
    let v_lb = _mm256_set1_ps(0.0722);
    let v_1024 = _mm256_set1_ps(1024.0);
    let v_1023i = _mm256_set1_epi32(1023);
    let pr = lut_r.as_ptr();
    let pg = lut_g.as_ptr();
    let pb = lut_b.as_ptr();

    for ci in 0..chunks {
        let p = ptr.add(ci * 32);
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(p);
        let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
        if _mm256_movemask_ps(active) == 0 {
            continue;
        }
        let all_opaque = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_EQ_OQ>(a, v_one)) == 0xFF;
        let (sr, sg, sb) = if all_opaque {
            (orig_r, orig_g, orig_b)
        } else {
            let safe_a = _mm256_blendv_ps(v_one, a, active);
            let inv_a = _mm256_div_ps(v_one, safe_a);
            (
                _mm256_mul_ps(orig_r, inv_a),
                _mm256_mul_ps(orig_g, inv_a),
                _mm256_mul_ps(orig_b, inv_a),
            )
        };
        let luma = _mm256_min_ps(
            _mm256_max_ps(
                _mm256_fmadd_ps(v_lb, sb, _mm256_fmadd_ps(v_lg, sg, _mm256_mul_ps(v_lr, sr))),
                v_zero,
            ),
            v_one,
        );
        let scaled = _mm256_mul_ps(luma, v_1024);
        let idx = _mm256_min_epi32(_mm256_cvttps_epi32(scaled), v_1023i);
        let frac = _mm256_sub_ps(scaled, _mm256_cvtepi32_ps(idx));

        let r0 = _mm256_i32gather_ps::<4>(pr, idx);
        let r1 = _mm256_i32gather_ps::<4>(pr.add(1), idx);
        let nr = _mm256_fmadd_ps(_mm256_sub_ps(r1, r0), frac, r0);

        let g0 = _mm256_i32gather_ps::<4>(pg, idx);
        let g1 = _mm256_i32gather_ps::<4>(pg.add(1), idx);
        let ng = _mm256_fmadd_ps(_mm256_sub_ps(g1, g0), frac, g0);

        let b0 = _mm256_i32gather_ps::<4>(pb, idx);
        let b1 = _mm256_i32gather_ps::<4>(pb.add(1), idx);
        let nb = _mm256_fmadd_ps(_mm256_sub_ps(b1, b0), frac, b0);

        let (fr, fg, fb) = if all_opaque {
            (nr, ng, nb)
        } else {
            (
                _mm256_blendv_ps(orig_r, _mm256_mul_ps(nr, a), active),
                _mm256_blendv_ps(orig_g, _mm256_mul_ps(ng, a), active),
                _mm256_blendv_ps(orig_b, _mm256_mul_ps(nb, a), active),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let tail = chunks * 32;
    if tail < pixels.len() {
        gradient_map_row_scalar(&mut pixels[tail..], lut_r, lut_g, lut_b);
    }
}

/// 黑白转换（无色相区间）行内核。
#[inline]
pub(crate) fn black_and_white_row(
    pixels: &mut [f32],
    weights: [f32; 3],
    tint: Option<[f32; 3]>,
    amount: f32,
) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            unsafe {
                black_and_white_row_avx2(pixels, weights, tint, amount);
            }
            return;
        }
    }
    black_and_white_row_scalar(pixels, weights, tint, amount);
}

pub(super) fn black_and_white_row_scalar(
    pixels: &mut [f32],
    weights: [f32; 3],
    tint: Option<[f32; 3]>,
    amount: f32,
) {
    let one_m_amt = 1.0 - amount;
    for p in pixels.chunks_exact_mut(4) {
        let a = p[3];
        if a <= 0.0 {
            continue;
        }
        let (sr, sg, sb) = if a == 1.0 {
            (p[0], p[1], p[2])
        } else {
            let inv_a = 1.0 / a;
            (p[0] * inv_a, p[1] * inv_a, p[2] * inv_a)
        };
        let gray = weights[0] * sr + weights[1] * sg + weights[2] * sb;
        let (bwr, bwg, bwb) = match tint {
            Some(t) => (
                (gray * t[0]).clamp(0.0, 1.0),
                (gray * t[1]).clamp(0.0, 1.0),
                (gray * t[2]).clamp(0.0, 1.0),
            ),
            None => {
                let g = gray.clamp(0.0, 1.0);
                (g, g, g)
            }
        };
        let rr = sr * one_m_amt + bwr * amount;
        let rg = sg * one_m_amt + bwg * amount;
        let rb = sb * one_m_amt + bwb * amount;
        if a == 1.0 {
            p[0] = rr;
            p[1] = rg;
            p[2] = rb;
        } else {
            p[0] = rr * a;
            p[1] = rg * a;
            p[2] = rb * a;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn black_and_white_row_avx2(
    pixels: &mut [f32],
    weights: [f32; 3],
    tint: Option<[f32; 3]>,
    amount: f32,
) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_w0 = _mm256_set1_ps(weights[0]);
    let v_w1 = _mm256_set1_ps(weights[1]);
    let v_w2 = _mm256_set1_ps(weights[2]);
    let v_amt = _mm256_set1_ps(amount);
    let v_one_m_amt = _mm256_set1_ps(1.0 - amount);
    let has_tint = tint.is_some();
    let t_rgb = tint.unwrap_or([1.0, 1.0, 1.0]);
    let v_tr = _mm256_set1_ps(t_rgb[0]);
    let v_tg = _mm256_set1_ps(t_rgb[1]);
    let v_tb = _mm256_set1_ps(t_rgb[2]);

    for ci in 0..chunks {
        let p = ptr.add(ci * 32);
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(p);
        let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
        if _mm256_movemask_ps(active) == 0 {
            continue;
        }
        let all_opaque = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_EQ_OQ>(a, v_one)) == 0xFF;
        let (sr, sg, sb) = if all_opaque {
            (orig_r, orig_g, orig_b)
        } else {
            let safe_a = _mm256_blendv_ps(v_one, a, active);
            let inv_a = _mm256_div_ps(v_one, safe_a);
            (
                _mm256_mul_ps(orig_r, inv_a),
                _mm256_mul_ps(orig_g, inv_a),
                _mm256_mul_ps(orig_b, inv_a),
            )
        };

        let gray = _mm256_add_ps(
            _mm256_add_ps(_mm256_mul_ps(v_w0, sr), _mm256_mul_ps(v_w1, sg)),
            _mm256_mul_ps(v_w2, sb),
        );
        let (bwr, bwg, bwb) = if has_tint {
            (
                _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(gray, v_tr), v_zero), v_one),
                _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(gray, v_tg), v_zero), v_one),
                _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(gray, v_tb), v_zero), v_one),
            )
        } else {
            let g = _mm256_min_ps(_mm256_max_ps(gray, v_zero), v_one);
            (g, g, g)
        };
        let rr = _mm256_add_ps(_mm256_mul_ps(sr, v_one_m_amt), _mm256_mul_ps(bwr, v_amt));
        let rg = _mm256_add_ps(_mm256_mul_ps(sg, v_one_m_amt), _mm256_mul_ps(bwg, v_amt));
        let rb = _mm256_add_ps(_mm256_mul_ps(sb, v_one_m_amt), _mm256_mul_ps(bwb, v_amt));

        let (fr, fg, fb) = if all_opaque {
            (rr, rg, rb)
        } else {
            (
                _mm256_blendv_ps(orig_r, _mm256_mul_ps(rr, a), active),
                _mm256_blendv_ps(orig_g, _mm256_mul_ps(rg, a), active),
                _mm256_blendv_ps(orig_b, _mm256_mul_ps(rb, a), active),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let tail = chunks * 32;
    if tail < pixels.len() {
        black_and_white_row_scalar(&mut pixels[tail..], weights, tint, amount);
    }
}

/// 线性空间 Rec.709 亮度提取行内核（供 `edge_detect` 等消费）。
#[inline]
pub(crate) fn extract_linear_luma_row(src: &[f32], dst: &mut [f32]) {
    debug_assert_eq!(src.len(), dst.len() * 4);
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            unsafe {
                extract_linear_luma_row_avx2(src, dst);
            }
            return;
        }
    }
    extract_linear_luma_row_scalar(src, dst);
}

pub(super) fn extract_linear_luma_row_scalar(src: &[f32], dst: &mut [f32]) {
    for (p, out) in src.chunks_exact(4).zip(dst.iter_mut()) {
        let a = p[3];
        *out = if a == 1.0 {
            0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
        } else if a > 0.0 {
            (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]) / a
        } else {
            0.0
        };
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn extract_linear_luma_row_avx2(src: &[f32], dst: &mut [f32]) {
    use std::arch::x86_64::*;
    let n = dst.len();
    let chunks = n / 8;
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_lr = _mm256_set1_ps(0.2126);
    let v_lg = _mm256_set1_ps(0.7152);
    let v_lb = _mm256_set1_ps(0.0722);

    for ci in 0..chunks {
        let (r, g, b, a) = load_soa8_avx2(sp.add(ci * 32));
        let luma_pre = _mm256_fmadd_ps(v_lb, b, _mm256_fmadd_ps(v_lg, g, _mm256_mul_ps(v_lr, r)));
        let all_opaque = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_EQ_OQ>(a, v_one)) == 0xFF;
        let out = if all_opaque {
            luma_pre
        } else {
            let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
            let safe_a = _mm256_blendv_ps(v_one, a, active);
            _mm256_and_ps(_mm256_div_ps(luma_pre, safe_a), active)
        };
        _mm256_storeu_ps(dp.add(ci * 8), out);
    }

    let tail = chunks * 8;
    if tail < n {
        extract_linear_luma_row_scalar(&src[tail * 4..], &mut dst[tail..]);
    }
}

/// 边缘检测 3×3 Sobel 内部行内核（输入 `row_m/c/p` 长 `w`，输出 `dst_rgba` 对应内部 `1..w-1` 共 `(w-2)*4` 个 f32）。
#[inline]
pub(crate) fn edge_detect_sobel_row(
    row_m: &[f32],
    row_c: &[f32],
    row_p: &[f32],
    dst_rgba: &mut [f32],
    strength: f32,
) {
    let inner = dst_rgba.len() / 4;
    if inner == 0 {
        return;
    }
    debug_assert!(row_m.len() >= inner + 2);
    debug_assert!(row_c.len() >= inner + 2);
    debug_assert!(row_p.len() >= inner + 2);
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            unsafe {
                edge_detect_sobel_row_avx2(row_m, row_c, row_p, dst_rgba, strength);
            }
            return;
        }
    }
    edge_detect_sobel_row_scalar(row_m, row_c, row_p, dst_rgba, strength);
}

pub(super) fn edge_detect_sobel_row_scalar(
    row_m: &[f32],
    row_c: &[f32],
    row_p: &[f32],
    dst_rgba: &mut [f32],
    strength: f32,
) {
    let inner = dst_rgba.len() / 4;
    for i in 0..inner {
        let gx = -row_m[i] + row_m[i + 2] - 2.0 * row_c[i] + 2.0 * row_c[i + 2] - row_p[i]
            + row_p[i + 2];
        let gy = -row_m[i] - 2.0 * row_m[i + 1] - row_m[i + 2]
            + row_p[i]
            + 2.0 * row_p[i + 1]
            + row_p[i + 2];
        let base = i * 4;
        let v = ((gx * gx + gy * gy).sqrt() * strength).clamp(0.0, 1.0) * dst_rgba[base + 3];
        dst_rgba[base] = v;
        dst_rgba[base + 1] = v;
        dst_rgba[base + 2] = v;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn edge_detect_sobel_row_avx2(
    row_m: &[f32],
    row_c: &[f32],
    row_p: &[f32],
    dst_rgba: &mut [f32],
    strength: f32,
) {
    use std::arch::x86_64::*;
    let inner = dst_rgba.len() / 4;
    let chunks = inner / 8;
    let pm = row_m.as_ptr();
    let pc = row_c.as_ptr();
    let pp = row_p.as_ptr();
    let dp = dst_rgba.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_str = _mm256_set1_ps(strength);

    for ci in 0..chunks {
        let i = ci * 8;
        let tl = _mm256_loadu_ps(pm.add(i));
        let tc = _mm256_loadu_ps(pm.add(i + 1));
        let tr = _mm256_loadu_ps(pm.add(i + 2));
        let ml = _mm256_loadu_ps(pc.add(i));
        let mr = _mm256_loadu_ps(pc.add(i + 2));
        let bl = _mm256_loadu_ps(pp.add(i));
        let bc = _mm256_loadu_ps(pp.add(i + 1));
        let br = _mm256_loadu_ps(pp.add(i + 2));

        let gx = _mm256_add_ps(
            _mm256_add_ps(_mm256_sub_ps(tr, tl), _mm256_sub_ps(br, bl)),
            _mm256_mul_ps(v_two, _mm256_sub_ps(mr, ml)),
        );
        let gy = _mm256_add_ps(
            _mm256_add_ps(_mm256_sub_ps(bl, tl), _mm256_sub_ps(br, tr)),
            _mm256_mul_ps(v_two, _mm256_sub_ps(bc, tc)),
        );
        let mag = _mm256_sqrt_ps(_mm256_fmadd_ps(gy, gy, _mm256_mul_ps(gx, gx)));
        let clamped = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(mag, v_str), v_zero), v_one);

        let p = dp.add(ci * 32);
        let (_, _, _, a) = load_soa8_avx2(p);
        let v = _mm256_mul_ps(clamped, a);
        store_soa8_avx2(p, v, v, v, a);
    }

    let tail = chunks * 8;
    if tail < inner {
        edge_detect_sobel_row_scalar(
            &row_m[tail..],
            &row_c[tail..],
            &row_p[tail..],
            &mut dst_rgba[tail * 4..],
            strength,
        );
    }
}

/// 红眼消除行内核（绝大多数非红眼块直接零写入跳过）。
#[inline]
pub(crate) fn red_eye_row(pixels: &mut [f32], strength: f32, threshold: f32) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            unsafe {
                red_eye_row_avx2(pixels, strength, threshold);
            }
            return;
        }
    }
    red_eye_row_scalar(pixels, strength, threshold);
}

pub(super) fn red_eye_row_scalar(pixels: &mut [f32], strength: f32, threshold: f32) {
    let inv_threshold = 1.0 / threshold;
    for p in pixels.chunks_exact_mut(4) {
        let a = p[3];
        if a <= 0.0 {
            continue;
        }
        let (r, g, b) = if a == 1.0 {
            (p[0], p[1], p[2])
        } else {
            let inv_a = 1.0 / a;
            (p[0] * inv_a, p[1] * inv_a, p[2] * inv_a)
        };
        let denom = g + b + 1e-4;
        if r > threshold * denom {
            let redness = r / denom;
            let weight = ((redness - threshold) * inv_threshold).min(1.0);
            let nr = r + strength * weight * (g.max(b) - r);
            p[0] = if a == 1.0 { nr } else { nr * a };
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn red_eye_row_avx2(pixels: &mut [f32], strength: f32, threshold: f32) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_eps = _mm256_set1_ps(1e-4);
    let v_thr = _mm256_set1_ps(threshold);
    let v_inv_thr = _mm256_set1_ps(1.0 / threshold);
    let v_str = _mm256_set1_ps(strength);

    for ci in 0..chunks {
        let p = ptr.add(ci * 32);
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(p);
        let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
        if _mm256_movemask_ps(active) == 0 {
            continue;
        }
        let all_opaque = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_EQ_OQ>(a, v_one)) == 0xFF;
        let (sr, sg, sb) = if all_opaque {
            (orig_r, orig_g, orig_b)
        } else {
            let safe_a = _mm256_blendv_ps(v_one, a, active);
            let inv_a = _mm256_div_ps(v_one, safe_a);
            (
                _mm256_mul_ps(orig_r, inv_a),
                _mm256_mul_ps(orig_g, inv_a),
                _mm256_mul_ps(orig_b, inv_a),
            )
        };
        let denom = _mm256_add_ps(_mm256_add_ps(sg, sb), v_eps);
        let is_red = _mm256_and_ps(
            active,
            _mm256_cmp_ps::<_CMP_GT_OQ>(sr, _mm256_mul_ps(v_thr, denom)),
        );
        if _mm256_movemask_ps(is_red) == 0 {
            continue;
        }
        let redness = _mm256_div_ps(sr, denom);
        let weight = _mm256_min_ps(
            _mm256_mul_ps(_mm256_sub_ps(redness, v_thr), v_inv_thr),
            v_one,
        );
        let target = _mm256_max_ps(sg, sb);
        let nr = _mm256_fmadd_ps(_mm256_mul_ps(v_str, weight), _mm256_sub_ps(target, sr), sr);
        let nr_pre = if all_opaque { nr } else { _mm256_mul_ps(nr, a) };
        let fr = _mm256_blendv_ps(orig_r, nr_pre, is_red);
        store_soa8_avx2(p, fr, orig_g, orig_b, a);
    }

    let tail = chunks * 32;
    if tail < pixels.len() {
        red_eye_row_scalar(&mut pixels[tail..], strength, threshold);
    }
}

// =============================================================================
// Batch 15: box_blur_scalar_horiz_band (8-row AVX2), noise_sigma kernels
// =============================================================================

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn transpose8x8_ps(r: &mut [std::arch::x86_64::__m256; 8]) {
    use std::arch::x86_64::*;
    let t0 = _mm256_unpacklo_ps(r[0], r[1]);
    let t1 = _mm256_unpackhi_ps(r[0], r[1]);
    let t2 = _mm256_unpacklo_ps(r[2], r[3]);
    let t3 = _mm256_unpackhi_ps(r[2], r[3]);
    let t4 = _mm256_unpacklo_ps(r[4], r[5]);
    let t5 = _mm256_unpackhi_ps(r[4], r[5]);
    let t6 = _mm256_unpacklo_ps(r[6], r[7]);
    let t7 = _mm256_unpackhi_ps(r[6], r[7]);

    let s0 = _mm256_shuffle_ps::<0x44>(t0, t2);
    let s1 = _mm256_shuffle_ps::<0xEE>(t0, t2);
    let s2 = _mm256_shuffle_ps::<0x44>(t1, t3);
    let s3 = _mm256_shuffle_ps::<0xEE>(t1, t3);
    let s4 = _mm256_shuffle_ps::<0x44>(t4, t6);
    let s5 = _mm256_shuffle_ps::<0xEE>(t4, t6);
    let s6 = _mm256_shuffle_ps::<0x44>(t5, t7);
    let s7 = _mm256_shuffle_ps::<0xEE>(t5, t7);

    r[0] = _mm256_permute2f128_ps::<0x20>(s0, s4);
    r[1] = _mm256_permute2f128_ps::<0x20>(s1, s5);
    r[2] = _mm256_permute2f128_ps::<0x20>(s2, s6);
    r[3] = _mm256_permute2f128_ps::<0x20>(s3, s7);
    r[4] = _mm256_permute2f128_ps::<0x31>(s0, s4);
    r[5] = _mm256_permute2f128_ps::<0x31>(s1, s5);
    r[6] = _mm256_permute2f128_ps::<0x31>(s2, s6);
    r[7] = _mm256_permute2f128_ps::<0x31>(s3, s7);
}

/// 单通道水平滑窗方框模糊（非原地 `src -> dst`，8 行并进 AVX2 与标量逐位一致）。
#[inline]
pub(crate) fn box_blur_scalar_horiz_band_simd(
    src: &[f32],
    dst: &mut [f32],
    w: usize,
    r: i64,
    inv_window: f32,
) {
    debug_assert_eq!(src.len(), dst.len());
    if w == 0 || src.is_empty() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            unsafe {
                box_blur_scalar_horiz_band_avx2(src, dst, w, r, inv_window);
            }
            return;
        }
    }
    box_blur_scalar_horiz_band_scalar(src, dst, w, r, inv_window);
}

pub(super) fn box_blur_scalar_horiz_band_scalar(
    src: &[f32],
    dst: &mut [f32],
    w: usize,
    r: i64,
    inv_window: f32,
) {
    let w_max = w as i64 - 1;
    let ru = r as usize;
    let mid_end = w.saturating_sub(ru + 1);
    for (row, dst_row) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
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

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn box_blur_scalar_horiz_band_avx2(
    src: &[f32],
    dst: &mut [f32],
    w: usize,
    r: i64,
    inv_window: f32,
) {
    use std::arch::x86_64::*;
    let rows = src.len() / w;
    let ru = r as usize;
    let mid_end = w.saturating_sub(ru + 1);
    if rows < 8 || ru + 8 > mid_end {
        box_blur_scalar_horiz_band_scalar(src, dst, w, r, inv_window);
        return;
    }
    let w_max = w as i64 - 1;
    let v_inv = _mm256_set1_ps(inv_window);
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let row_blocks = rows / 8;

    #[inline(always)]
    unsafe fn load_col8(base: *const f32, w: usize, x: usize) -> __m256 {
        _mm256_setr_ps(
            *base.add(x),
            *base.add(w + x),
            *base.add(2 * w + x),
            *base.add(3 * w + x),
            *base.add(4 * w + x),
            *base.add(5 * w + x),
            *base.add(6 * w + x),
            *base.add(7 * w + x),
        )
    }

    #[inline(always)]
    unsafe fn store_col8(base: *mut f32, w: usize, x: usize, v: __m256) {
        let mut tmp = [0.0f32; 8];
        _mm256_storeu_ps(tmp.as_mut_ptr(), v);
        *base.add(x) = tmp[0];
        *base.add(w + x) = tmp[1];
        *base.add(2 * w + x) = tmp[2];
        *base.add(3 * w + x) = tmp[3];
        *base.add(4 * w + x) = tmp[4];
        *base.add(5 * w + x) = tmp[5];
        *base.add(6 * w + x) = tmp[6];
        *base.add(7 * w + x) = tmp[7];
    }

    for rb in 0..row_blocks {
        let sbase = sp.add(rb * 8 * w);
        let dbase = dp.add(rb * 8 * w);
        let mut acc = _mm256_setzero_ps();
        for offset in -r..=r {
            let sx = offset.clamp(0, w_max) as usize;
            acc = _mm256_add_ps(acc, load_col8(sbase, w, sx));
        }

        let col0 = load_col8(sbase, w, 0);
        for x in 0..ru {
            store_col8(dbase, w, x, _mm256_mul_ps(acc, v_inv));
            acc = _mm256_sub_ps(acc, col0);
            acc = _mm256_add_ps(acc, load_col8(sbase, w, (x + ru + 1).min(w - 1)));
        }

        let mut x = ru;
        while x + 8 <= mid_end {
            let lv_x = x - ru;
            let en_x = x + ru + 1;
            let mut lv = [
                _mm256_loadu_ps(sbase.add(lv_x)),
                _mm256_loadu_ps(sbase.add(w + lv_x)),
                _mm256_loadu_ps(sbase.add(2 * w + lv_x)),
                _mm256_loadu_ps(sbase.add(3 * w + lv_x)),
                _mm256_loadu_ps(sbase.add(4 * w + lv_x)),
                _mm256_loadu_ps(sbase.add(5 * w + lv_x)),
                _mm256_loadu_ps(sbase.add(6 * w + lv_x)),
                _mm256_loadu_ps(sbase.add(7 * w + lv_x)),
            ];
            let mut en = [
                _mm256_loadu_ps(sbase.add(en_x)),
                _mm256_loadu_ps(sbase.add(w + en_x)),
                _mm256_loadu_ps(sbase.add(2 * w + en_x)),
                _mm256_loadu_ps(sbase.add(3 * w + en_x)),
                _mm256_loadu_ps(sbase.add(4 * w + en_x)),
                _mm256_loadu_ps(sbase.add(5 * w + en_x)),
                _mm256_loadu_ps(sbase.add(6 * w + en_x)),
                _mm256_loadu_ps(sbase.add(7 * w + en_x)),
            ];
            transpose8x8_ps(&mut lv);
            transpose8x8_ps(&mut en);

            let mut out = [_mm256_setzero_ps(); 8];
            for j in 0..8 {
                out[j] = _mm256_mul_ps(acc, v_inv);
                acc = _mm256_sub_ps(acc, lv[j]);
                acc = _mm256_add_ps(acc, en[j]);
            }
            transpose8x8_ps(&mut out);

            _mm256_storeu_ps(dbase.add(x), out[0]);
            _mm256_storeu_ps(dbase.add(w + x), out[1]);
            _mm256_storeu_ps(dbase.add(2 * w + x), out[2]);
            _mm256_storeu_ps(dbase.add(3 * w + x), out[3]);
            _mm256_storeu_ps(dbase.add(4 * w + x), out[4]);
            _mm256_storeu_ps(dbase.add(5 * w + x), out[5]);
            _mm256_storeu_ps(dbase.add(6 * w + x), out[6]);
            _mm256_storeu_ps(dbase.add(7 * w + x), out[7]);
            x += 8;
        }

        while x < mid_end {
            store_col8(dbase, w, x, _mm256_mul_ps(acc, v_inv));
            acc = _mm256_sub_ps(acc, load_col8(sbase, w, x - ru));
            acc = _mm256_add_ps(acc, load_col8(sbase, w, x + ru + 1));
            x += 1;
        }

        let col_last = load_col8(sbase, w, w - 1);
        for x in mid_end..w {
            store_col8(dbase, w, x, _mm256_mul_ps(acc, v_inv));
            if (x as i64) < w_max {
                let lx = (x as i64 - r).clamp(0, w_max) as usize;
                acc = _mm256_sub_ps(acc, load_col8(sbase, w, lx));
                acc = _mm256_add_ps(acc, col_last);
            }
        }
    }

    let tail_rows_start = row_blocks * 8 * w;
    if tail_rows_start < src.len() {
        box_blur_scalar_horiz_band_scalar(
            &src[tail_rows_start..],
            &mut dst[tail_rows_start..],
            w,
            r,
            inv_window,
        );
    }
}

/// 噪声估计 RGBA8 → `luma` + `anscombe` 提取行内核。
#[inline]
pub(crate) fn noise_sigma_extract_row(pixels: &[u8], luma: &mut [f32], anscombe: &mut [f32]) {
    let n = luma.len().min(anscombe.len()).min(pixels.len() / 4);
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            unsafe {
                noise_sigma_extract_row_avx2(&pixels[..n * 4], &mut luma[..n], &mut anscombe[..n]);
            }
            return;
        }
    }
    noise_sigma_extract_row_scalar(&pixels[..n * 4], &mut luma[..n], &mut anscombe[..n]);
}

pub(super) fn noise_sigma_extract_row_scalar(
    pixels: &[u8],
    luma: &mut [f32],
    anscombe: &mut [f32],
) {
    let zero_ans = 2.0 * 0.375f32.sqrt();
    for ((p, l), a) in pixels
        .chunks_exact(4)
        .zip(luma.iter_mut())
        .zip(anscombe.iter_mut())
    {
        if p[3] != 0 {
            let v = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
            *l = v;
            *a = 2.0 * (v + 0.375).sqrt();
        } else {
            *l = 0.0;
            *a = zero_ans;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn noise_sigma_extract_row_avx2(pixels: &[u8], luma: &mut [f32], anscombe: &mut [f32]) {
    use std::arch::x86_64::*;
    let n = luma.len();
    let chunks = n / 8;
    let sp = pixels.as_ptr();
    let lp = luma.as_mut_ptr();
    let ap = anscombe.as_mut_ptr();
    let v_mask = _mm256_set1_epi32(0xFF);
    let v_lr = _mm256_set1_ps(0.299);
    let v_lg = _mm256_set1_ps(0.587);
    let v_lb = _mm256_set1_ps(0.114);
    let v_c = _mm256_set1_ps(0.375);
    let v_two = _mm256_set1_ps(2.0);
    let v_zero = _mm256_setzero_ps();
    let v_zero_i = _mm256_setzero_si256();

    for ci in 0..chunks {
        let px = _mm256_loadu_si256(sp.add(ci * 32) as *const __m256i);
        let r = _mm256_cvtepi32_ps(_mm256_and_si256(px, v_mask));
        let g = _mm256_cvtepi32_ps(_mm256_and_si256(_mm256_srli_epi32::<8>(px), v_mask));
        let b = _mm256_cvtepi32_ps(_mm256_and_si256(_mm256_srli_epi32::<16>(px), v_mask));
        let a_i = _mm256_srli_epi32::<24>(px);
        let is_zero = _mm256_castsi256_ps(_mm256_cmpeq_epi32(a_i, v_zero_i));
        let v_raw = _mm256_fmadd_ps(v_lb, b, _mm256_fmadd_ps(v_lg, g, _mm256_mul_ps(v_lr, r)));
        let v = _mm256_blendv_ps(v_raw, v_zero, is_zero);
        let ans = _mm256_mul_ps(v_two, _mm256_sqrt_ps(_mm256_add_ps(v, v_c)));
        _mm256_storeu_ps(lp.add(ci * 8), v);
        _mm256_storeu_ps(ap.add(ci * 8), ans);
    }

    let tail = chunks * 8;
    if tail < n {
        noise_sigma_extract_row_scalar(
            &pixels[tail * 4..],
            &mut luma[tail..],
            &mut anscombe[tail..],
        );
    }
}

/// 噪声估计 3-tap 差分与亮度三点和行内核：`diff = a0 - 2*a1 + a2`, `slope_sum = l0 + l1 + l2`。
#[inline]
#[allow(clippy::too_many_arguments)]
pub(crate) fn noise_sigma_diffs_slopes_row(
    a0: &[f32],
    a1: &[f32],
    a2: &[f32],
    l0: &[f32],
    l1: &[f32],
    l2: &[f32],
    diffs: &mut [f32],
    slope_sums: &mut [f32],
) {
    let n = diffs.len();
    debug_assert_eq!(slope_sums.len(), n);
    debug_assert!(a0.len() >= n && a1.len() >= n && a2.len() >= n);
    debug_assert!(l0.len() >= n && l1.len() >= n && l2.len() >= n);
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            unsafe {
                noise_sigma_diffs_slopes_row_avx2(a0, a1, a2, l0, l1, l2, diffs, slope_sums);
            }
            return;
        }
    }
    noise_sigma_diffs_slopes_row_scalar(a0, a1, a2, l0, l1, l2, diffs, slope_sums);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn noise_sigma_diffs_slopes_row_scalar(
    a0: &[f32],
    a1: &[f32],
    a2: &[f32],
    l0: &[f32],
    l1: &[f32],
    l2: &[f32],
    diffs: &mut [f32],
    slope_sums: &mut [f32],
) {
    for i in 0..diffs.len() {
        diffs[i] = a0[i] - 2.0 * a1[i] + a2[i];
        slope_sums[i] = l0[i] + l1[i] + l2[i];
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn noise_sigma_diffs_slopes_row_avx2(
    a0: &[f32],
    a1: &[f32],
    a2: &[f32],
    l0: &[f32],
    l1: &[f32],
    l2: &[f32],
    diffs: &mut [f32],
    slope_sums: &mut [f32],
) {
    use std::arch::x86_64::*;
    let n = diffs.len();
    let chunks = n / 8;
    let v_neg2 = _mm256_set1_ps(-2.0);
    let pa0 = a0.as_ptr();
    let pa1 = a1.as_ptr();
    let pa2 = a2.as_ptr();
    let pl0 = l0.as_ptr();
    let pl1 = l1.as_ptr();
    let pl2 = l2.as_ptr();
    let pd = diffs.as_mut_ptr();
    let ps = slope_sums.as_mut_ptr();

    for ci in 0..chunks {
        let off = ci * 8;
        let va0 = _mm256_loadu_ps(pa0.add(off));
        let va1 = _mm256_loadu_ps(pa1.add(off));
        let va2 = _mm256_loadu_ps(pa2.add(off));
        let d = _mm256_add_ps(_mm256_fmadd_ps(v_neg2, va1, va0), va2);
        _mm256_storeu_ps(pd.add(off), d);

        let vl0 = _mm256_loadu_ps(pl0.add(off));
        let vl1 = _mm256_loadu_ps(pl1.add(off));
        let vl2 = _mm256_loadu_ps(pl2.add(off));
        let s = _mm256_add_ps(_mm256_add_ps(vl0, vl1), vl2);
        _mm256_storeu_ps(ps.add(off), s);
    }

    let tail = chunks * 8;
    if tail < n {
        noise_sigma_diffs_slopes_row_scalar(
            &a0[tail..],
            &a1[tail..],
            &a2[tail..],
            &l0[tail..],
            &l1[tail..],
            &l2[tail..],
            &mut diffs[tail..],
            &mut slope_sums[tail..],
        );
    }
}

/// 原地 `data[i] = (data[i] - scalar).abs()`。
#[inline]
pub(crate) fn abs_sub_scalar_in_place(data: &mut [f32], scalar: f32) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            unsafe {
                abs_sub_scalar_in_place_avx2(data, scalar);
            }
            return;
        }
    }
    for v in data.iter_mut() {
        *v = (*v - scalar).abs();
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn abs_sub_scalar_in_place_avx2(data: &mut [f32], scalar: f32) {
    use std::arch::x86_64::*;
    let n = data.len();
    let chunks = n / 8;
    let dp = data.as_mut_ptr();
    let v_s = _mm256_set1_ps(scalar);
    let v_abs = _mm256_castsi256_ps(_mm256_set1_epi32(0x7FFF_FFFF_u32 as i32));
    for ci in 0..chunks {
        let p = dp.add(ci * 8);
        let v = _mm256_loadu_ps(p);
        let out = _mm256_and_ps(_mm256_sub_ps(v, v_s), v_abs);
        _mm256_storeu_ps(p, out);
    }
    for v in &mut data[chunks * 8..] {
        *v = (*v - scalar).abs();
    }
}

/// Register-accumulated symmetric horizontal convolution for interior pixels.
///
/// Computes `dst[base + i] = src[base + i] * kernel[radius] + sum_{k=1..=radius} (src[base + i - 4k] + src[base + i + 4k]) * kernel[radius - k]`
/// for `i in 0..inner_floats`, bitwise-identical to `scale_row` + `add_scaled_pair_row`.
#[inline]
pub fn convolve_horizontal_interior(
    dst: &mut [f32],
    src: &[f32],
    inner_start_f: usize,
    inner_floats: usize,
    kernel: &[f32],
    radius: usize,
) {
    if inner_floats == 0 {
        return;
    }
    debug_assert!(inner_start_f >= radius * 4);
    debug_assert!(inner_start_f + inner_floats + radius * 4 <= src.len());
    debug_assert!(inner_start_f + inner_floats <= dst.len());
    debug_assert!(kernel.len() > radius);
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && inner_floats >= 8 {
            // SAFETY: runtime AVX2 check passed; caller guarantees all shifted accesses are in bounds.
            unsafe {
                convolve_horizontal_interior_avx2(
                    dst,
                    src,
                    inner_start_f,
                    inner_floats,
                    kernel,
                    radius,
                );
            }
            return;
        }
    }
    convolve_horizontal_interior_scalar(dst, src, inner_start_f, inner_floats, kernel, radius);
}

pub(super) fn convolve_horizontal_interior_scalar(
    dst: &mut [f32],
    src: &[f32],
    inner_start_f: usize,
    inner_floats: usize,
    kernel: &[f32],
    radius: usize,
) {
    let center_w = kernel[radius];
    for i in 0..inner_floats {
        let idx = inner_start_f + i;
        let mut acc = src[idx] * center_w;
        for k in 1..=radius {
            let w = kernel[radius - k];
            let sh = k * 4;
            acc += (src[idx - sh] + src[idx + sh]) * w;
        }
        dst[idx] = acc;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn convolve_horizontal_interior_avx2(
    dst: &mut [f32],
    src: &[f32],
    inner_start_f: usize,
    inner_floats: usize,
    kernel: &[f32],
    radius: usize,
) {
    use std::arch::x86_64::*;
    let dp = dst.as_mut_ptr().add(inner_start_f);
    let sp = src.as_ptr().add(inner_start_f);
    let kp = kernel.as_ptr();
    let v_cw = _mm256_set1_ps(*kp.add(radius));
    let mut i = 0usize;
    while i + 32 <= inner_floats {
        let mut a0 = _mm256_mul_ps(_mm256_loadu_ps(sp.add(i)), v_cw);
        let mut a1 = _mm256_mul_ps(_mm256_loadu_ps(sp.add(i + 8)), v_cw);
        let mut a2 = _mm256_mul_ps(_mm256_loadu_ps(sp.add(i + 16)), v_cw);
        let mut a3 = _mm256_mul_ps(_mm256_loadu_ps(sp.add(i + 24)), v_cw);
        for k in 1..=radius {
            let vw = _mm256_set1_ps(*kp.add(radius - k));
            let sh = k * 4;
            let lp = sp.add(i).sub(sh);
            let rp = sp.add(i + sh);
            a0 = _mm256_add_ps(
                a0,
                _mm256_mul_ps(_mm256_add_ps(_mm256_loadu_ps(lp), _mm256_loadu_ps(rp)), vw),
            );
            a1 = _mm256_add_ps(
                a1,
                _mm256_mul_ps(
                    _mm256_add_ps(_mm256_loadu_ps(lp.add(8)), _mm256_loadu_ps(rp.add(8))),
                    vw,
                ),
            );
            a2 = _mm256_add_ps(
                a2,
                _mm256_mul_ps(
                    _mm256_add_ps(_mm256_loadu_ps(lp.add(16)), _mm256_loadu_ps(rp.add(16))),
                    vw,
                ),
            );
            a3 = _mm256_add_ps(
                a3,
                _mm256_mul_ps(
                    _mm256_add_ps(_mm256_loadu_ps(lp.add(24)), _mm256_loadu_ps(rp.add(24))),
                    vw,
                ),
            );
        }
        _mm256_storeu_ps(dp.add(i), a0);
        _mm256_storeu_ps(dp.add(i + 8), a1);
        _mm256_storeu_ps(dp.add(i + 16), a2);
        _mm256_storeu_ps(dp.add(i + 24), a3);
        i += 32;
    }
    while i + 8 <= inner_floats {
        let mut a0 = _mm256_mul_ps(_mm256_loadu_ps(sp.add(i)), v_cw);
        for k in 1..=radius {
            let vw = _mm256_set1_ps(*kp.add(radius - k));
            let sh = k * 4;
            let l0 = _mm256_loadu_ps(sp.add(i).sub(sh));
            let r0 = _mm256_loadu_ps(sp.add(i + sh));
            a0 = _mm256_add_ps(a0, _mm256_mul_ps(_mm256_add_ps(l0, r0), vw));
        }
        _mm256_storeu_ps(dp.add(i), a0);
        i += 8;
    }
    if i < inner_floats {
        convolve_horizontal_interior_scalar(
            dst,
            src,
            inner_start_f + i,
            inner_floats - i,
            kernel,
            radius,
        );
    }
}

/// Register-accumulated symmetric vertical convolution for one output row.
///
/// Bitwise-identical to `scale_row` + `add_scaled_pair_row` across `k = 1..=radius`.
#[inline]
pub fn convolve_vertical_row(
    dst: &mut [f32],
    snapshot: &[f32],
    row_len: usize,
    height: usize,
    y: usize,
    kernel: &[f32],
    radius: usize,
) {
    if row_len == 0 || height == 0 {
        return;
    }
    debug_assert_eq!(dst.len(), row_len);
    debug_assert!(height * row_len <= snapshot.len());
    debug_assert!(y < height);
    debug_assert!(kernel.len() > radius);
    let last_y = height as i64 - 1;
    let mut stack_top = [0usize; 256];
    let mut stack_bot = [0usize; 256];
    let mut heap_top;
    let mut heap_bot;
    let (top_offs, bot_offs): (&[usize], &[usize]) = if radius <= 256 {
        for k in 1..=radius {
            let ty = (y as i64 - k as i64).clamp(0, last_y) as usize;
            let by = (y as i64 + k as i64).clamp(0, last_y) as usize;
            stack_top[k - 1] = ty * row_len;
            stack_bot[k - 1] = by * row_len;
        }
        (&stack_top[..radius], &stack_bot[..radius])
    } else {
        heap_top = Vec::with_capacity(radius);
        heap_bot = Vec::with_capacity(radius);
        for k in 1..=radius {
            let ty = (y as i64 - k as i64).clamp(0, last_y) as usize;
            let by = (y as i64 + k as i64).clamp(0, last_y) as usize;
            heap_top.push(ty * row_len);
            heap_bot.push(by * row_len);
        }
        (&heap_top[..], &heap_bot[..])
    };
    let center_base = y * row_len;
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && row_len >= 8 {
            // SAFETY: runtime AVX2 check passed; all row offsets are clamped to `0..height`.
            unsafe {
                convolve_vertical_row_avx2(
                    dst,
                    snapshot,
                    center_base,
                    top_offs,
                    bot_offs,
                    kernel,
                    radius,
                );
            }
            return;
        }
    }
    convolve_vertical_row_scalar(
        dst,
        snapshot,
        center_base,
        top_offs,
        bot_offs,
        kernel,
        radius,
    );
}

pub(super) fn convolve_vertical_row_scalar(
    dst: &mut [f32],
    snapshot: &[f32],
    center_base: usize,
    top_offs: &[usize],
    bot_offs: &[usize],
    kernel: &[f32],
    radius: usize,
) {
    let center_w = kernel[radius];
    for (i, d) in dst.iter_mut().enumerate() {
        let mut acc = snapshot[center_base + i] * center_w;
        for k in 0..radius {
            let w = kernel[radius - 1 - k];
            acc += (snapshot[top_offs[k] + i] + snapshot[bot_offs[k] + i]) * w;
        }
        *d = acc;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn convolve_vertical_row_avx2(
    dst: &mut [f32],
    snapshot: &[f32],
    center_base: usize,
    top_offs: &[usize],
    bot_offs: &[usize],
    kernel: &[f32],
    radius: usize,
) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let dp = dst.as_mut_ptr();
    let sp = snapshot.as_ptr();
    let cp = sp.add(center_base);
    let kp = kernel.as_ptr();
    let tp = top_offs.as_ptr();
    let bp = bot_offs.as_ptr();
    let v_cw = _mm256_set1_ps(*kp.add(radius));
    let mut i = 0usize;
    while i + 32 <= len {
        let mut a0 = _mm256_mul_ps(_mm256_loadu_ps(cp.add(i)), v_cw);
        let mut a1 = _mm256_mul_ps(_mm256_loadu_ps(cp.add(i + 8)), v_cw);
        let mut a2 = _mm256_mul_ps(_mm256_loadu_ps(cp.add(i + 16)), v_cw);
        let mut a3 = _mm256_mul_ps(_mm256_loadu_ps(cp.add(i + 24)), v_cw);
        for k in 0..radius {
            let vw = _mm256_set1_ps(*kp.add(radius - 1 - k));
            let tr = sp.add(*tp.add(k) + i);
            let br = sp.add(*bp.add(k) + i);
            a0 = _mm256_add_ps(
                a0,
                _mm256_mul_ps(_mm256_add_ps(_mm256_loadu_ps(tr), _mm256_loadu_ps(br)), vw),
            );
            a1 = _mm256_add_ps(
                a1,
                _mm256_mul_ps(
                    _mm256_add_ps(_mm256_loadu_ps(tr.add(8)), _mm256_loadu_ps(br.add(8))),
                    vw,
                ),
            );
            a2 = _mm256_add_ps(
                a2,
                _mm256_mul_ps(
                    _mm256_add_ps(_mm256_loadu_ps(tr.add(16)), _mm256_loadu_ps(br.add(16))),
                    vw,
                ),
            );
            a3 = _mm256_add_ps(
                a3,
                _mm256_mul_ps(
                    _mm256_add_ps(_mm256_loadu_ps(tr.add(24)), _mm256_loadu_ps(br.add(24))),
                    vw,
                ),
            );
        }
        _mm256_storeu_ps(dp.add(i), a0);
        _mm256_storeu_ps(dp.add(i + 8), a1);
        _mm256_storeu_ps(dp.add(i + 16), a2);
        _mm256_storeu_ps(dp.add(i + 24), a3);
        i += 32;
    }
    while i + 8 <= len {
        let mut a0 = _mm256_mul_ps(_mm256_loadu_ps(cp.add(i)), v_cw);
        for k in 0..radius {
            let vw = _mm256_set1_ps(*kp.add(radius - 1 - k));
            let tr = sp.add(*tp.add(k) + i);
            let br = sp.add(*bp.add(k) + i);
            a0 = _mm256_add_ps(
                a0,
                _mm256_mul_ps(_mm256_add_ps(_mm256_loadu_ps(tr), _mm256_loadu_ps(br)), vw),
            );
        }
        _mm256_storeu_ps(dp.add(i), a0);
        i += 8;
    }
    if i < len {
        let center_w = *kp.add(radius);
        for j in i..len {
            let mut acc = *cp.add(j) * center_w;
            for k in 0..radius {
                let w = *kp.add(radius - 1 - k);
                acc += (*sp.add(*tp.add(k) + j) + *sp.add(*bp.add(k) + j)) * w;
            }
            *dp.add(j) = acc;
        }
    }
}

/// Row-level L1-tiled radial blur kernel (`samples <= 32`).
///
/// Precomputes the per-sample source row offsets once per row (since `sy_f` is
/// invariant across `x`) and streams each sample row sequentially into a 256-pixel
/// L1-resident accumulator strip, producing results bitwise-identical to
/// [`radial_blur_pixel`].
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn radial_blur_row(
    out_row: &mut [f32],
    src: &[f32],
    width: usize,
    height: usize,
    fy: f32,
    cx: f32,
    cy: f32,
    samples: usize,
    step_t: f32,
    inv_n: f32,
) {
    if width == 0 || height == 0 || samples == 0 {
        return;
    }
    debug_assert!(samples <= 32);
    let row_len = width * 4;
    debug_assert_eq!(out_row.len(), row_len);
    debug_assert!(height * row_len <= src.len());

    let max_x = (width - 1) as f32;
    let max_y = (height - 1) as f32;
    let max_x_hi = max_x + 0.5;
    let max_y_hi = max_y + 0.5;
    let max_t = ((samples - 1) as f32) * step_t;

    let dy = fy - cy;
    let dy_step = dy * step_t;
    let end_y = fy - dy * max_t;
    let y_safe = end_y >= 0.0 && end_y <= max_y;

    let mut row_offsets = [0usize; 32];
    let mut sy_f = fy + 0.5;
    if y_safe {
        for off in row_offsets.iter_mut().take(samples) {
            *off = (sy_f as usize) * row_len;
            sy_f -= dy_step;
        }
    } else {
        for off in row_offsets.iter_mut().take(samples) {
            *off = (sy_f.clamp(0.0, max_y_hi) as usize) * row_len;
            sy_f -= dy_step;
        }
    }

    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() {
            // SAFETY: runtime AVX2 check passed; `row_offsets[..samples]` are valid row starts.
            unsafe {
                radial_blur_row_avx2(
                    out_row,
                    src,
                    width,
                    &row_offsets[..samples],
                    cx,
                    step_t,
                    max_t,
                    max_x,
                    max_x_hi,
                    inv_n,
                );
            }
            return;
        }
    }
    radial_blur_row_scalar(
        out_row,
        src,
        width,
        &row_offsets[..samples],
        cx,
        step_t,
        max_t,
        max_x,
        max_x_hi,
        inv_n,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn radial_blur_row_scalar(
    out_row: &mut [f32],
    src: &[f32],
    width: usize,
    row_offsets: &[usize],
    cx: f32,
    step_t: f32,
    max_t: f32,
    max_x: f32,
    max_x_hi: f32,
    inv_n: f32,
) {
    const STRIP: usize = 256;
    let mut acc = [0.0f32; STRIP * 4];
    let mut sx_arr = [0.0f32; STRIP];
    let mut dx_arr = [0.0f32; STRIP];
    let mut x0 = 0usize;
    while x0 < width {
        let len = (width - x0).min(STRIP);
        acc[..len * 4].fill(0.0);
        for i in 0..len {
            let fx = (x0 + i) as f32;
            sx_arr[i] = fx + 0.5;
            dx_arr[i] = (fx - cx) * step_t;
        }
        let fx0 = x0 as f32;
        let fx1 = (x0 + len - 1) as f32;
        let e0 = fx0 - (fx0 - cx) * max_t;
        let e1 = fx1 - (fx1 - cx) * max_t;
        let strip_safe = e0 >= 0.0 && e0 <= max_x && e1 >= 0.0 && e1 <= max_x;
        for &roff in row_offsets {
            let srow = &src[roff..roff + width * 4];
            if strip_safe {
                for i in 0..len {
                    let sx = (sx_arr[i] as usize) * 4;
                    acc[i * 4] += srow[sx];
                    acc[i * 4 + 1] += srow[sx + 1];
                    acc[i * 4 + 2] += srow[sx + 2];
                    acc[i * 4 + 3] += srow[sx + 3];
                    sx_arr[i] -= dx_arr[i];
                }
            } else {
                for i in 0..len {
                    let sx = (sx_arr[i].clamp(0.0, max_x_hi) as usize) * 4;
                    acc[i * 4] += srow[sx];
                    acc[i * 4 + 1] += srow[sx + 1];
                    acc[i * 4 + 2] += srow[sx + 2];
                    acc[i * 4 + 3] += srow[sx + 3];
                    sx_arr[i] -= dx_arr[i];
                }
            }
        }
        let dst = &mut out_row[x0 * 4..(x0 + len) * 4];
        for (d, &a) in dst.iter_mut().zip(acc[..len * 4].iter()) {
            *d = a * inv_n;
        }
        x0 += len;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn radial_blur_row_avx2(
    out_row: &mut [f32],
    src: &[f32],
    width: usize,
    row_offsets: &[usize],
    cx: f32,
    step_t: f32,
    max_t: f32,
    max_x: f32,
    max_x_hi: f32,
    inv_n: f32,
) {
    use std::arch::x86_64::*;
    const STRIP: usize = 256;
    let mut acc = [0.0f32; STRIP * 4];
    let mut sx_arr = [0.0f32; STRIP];
    let mut dx_arr = [0.0f32; STRIP];
    let src_ptr = src.as_ptr();
    let out_ptr = out_row.as_mut_ptr();
    let v_zero = _mm_setzero_ps();
    let v_max_x_hi = _mm_set1_ps(max_x_hi);
    let v_inv_n = _mm256_set1_ps(inv_n);
    let v_cx = _mm256_set1_ps(cx);
    let v_step = _mm256_set1_ps(step_t);
    let v_half = _mm256_set1_ps(0.5);
    let v_ramp = _mm256_set_ps(7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0, 0.0);

    let mut x0 = 0usize;
    while x0 < width {
        let len = (width - x0).min(STRIP);
        acc[..len * 4].fill(0.0);

        let mut i = 0usize;
        while i + 8 <= len {
            let fx = _mm256_add_ps(_mm256_set1_ps((x0 + i) as f32), v_ramp);
            _mm256_storeu_ps(sx_arr.as_mut_ptr().add(i), _mm256_add_ps(fx, v_half));
            _mm256_storeu_ps(
                dx_arr.as_mut_ptr().add(i),
                _mm256_mul_ps(_mm256_sub_ps(fx, v_cx), v_step),
            );
            i += 8;
        }
        while i < len {
            let fx = (x0 + i) as f32;
            sx_arr[i] = fx + 0.5;
            dx_arr[i] = (fx - cx) * step_t;
            i += 1;
        }

        let fx0 = x0 as f32;
        let fx1 = (x0 + len - 1) as f32;
        let e0 = fx0 - (fx0 - cx) * max_t;
        let e1 = fx1 - (fx1 - cx) * max_t;
        let strip_safe = e0 >= 0.0 && e0 <= max_x && e1 >= 0.0 && e1 <= max_x;

        let ap = acc.as_mut_ptr();
        let sxp = sx_arr.as_mut_ptr();
        let dxp = dx_arr.as_ptr();
        let len4 = len & !3;

        for &roff in row_offsets {
            let srow = src_ptr.add(roff);
            if strip_safe {
                let mut j = 0usize;
                while j < len4 {
                    let vsx = _mm_loadu_ps(sxp.add(j));
                    let vdx = _mm_loadu_ps(dxp.add(j));
                    let vi = _mm_cvttps_epi32(vsx);
                    _mm_storeu_ps(sxp.add(j), _mm_sub_ps(vsx, vdx));

                    let i0 = (_mm_cvtsi128_si32(vi) as usize) * 4;
                    let i1 = (_mm_extract_epi32::<1>(vi) as usize) * 4;
                    let i2 = (_mm_extract_epi32::<2>(vi) as usize) * 4;
                    let i3 = (_mm_extract_epi32::<3>(vi) as usize) * 4;

                    let a0 = ap.add(j * 4);
                    _mm_storeu_ps(a0, _mm_add_ps(_mm_loadu_ps(a0), _mm_loadu_ps(srow.add(i0))));
                    _mm_storeu_ps(
                        a0.add(4),
                        _mm_add_ps(_mm_loadu_ps(a0.add(4)), _mm_loadu_ps(srow.add(i1))),
                    );
                    _mm_storeu_ps(
                        a0.add(8),
                        _mm_add_ps(_mm_loadu_ps(a0.add(8)), _mm_loadu_ps(srow.add(i2))),
                    );
                    _mm_storeu_ps(
                        a0.add(12),
                        _mm_add_ps(_mm_loadu_ps(a0.add(12)), _mm_loadu_ps(srow.add(i3))),
                    );
                    j += 4;
                }
                while j < len {
                    let idx = (*sxp.add(j) as usize) * 4;
                    let a0 = ap.add(j * 4);
                    _mm_storeu_ps(
                        a0,
                        _mm_add_ps(_mm_loadu_ps(a0), _mm_loadu_ps(srow.add(idx))),
                    );
                    *sxp.add(j) -= *dxp.add(j);
                    j += 1;
                }
            } else {
                let mut j = 0usize;
                while j < len4 {
                    let vsx = _mm_loadu_ps(sxp.add(j));
                    let vdx = _mm_loadu_ps(dxp.add(j));
                    let clamped = _mm_min_ps(_mm_max_ps(vsx, v_zero), v_max_x_hi);
                    let vi = _mm_cvttps_epi32(clamped);
                    _mm_storeu_ps(sxp.add(j), _mm_sub_ps(vsx, vdx));

                    let i0 = (_mm_cvtsi128_si32(vi) as usize) * 4;
                    let i1 = (_mm_extract_epi32::<1>(vi) as usize) * 4;
                    let i2 = (_mm_extract_epi32::<2>(vi) as usize) * 4;
                    let i3 = (_mm_extract_epi32::<3>(vi) as usize) * 4;

                    let a0 = ap.add(j * 4);
                    _mm_storeu_ps(a0, _mm_add_ps(_mm_loadu_ps(a0), _mm_loadu_ps(srow.add(i0))));
                    _mm_storeu_ps(
                        a0.add(4),
                        _mm_add_ps(_mm_loadu_ps(a0.add(4)), _mm_loadu_ps(srow.add(i1))),
                    );
                    _mm_storeu_ps(
                        a0.add(8),
                        _mm_add_ps(_mm_loadu_ps(a0.add(8)), _mm_loadu_ps(srow.add(i2))),
                    );
                    _mm_storeu_ps(
                        a0.add(12),
                        _mm_add_ps(_mm_loadu_ps(a0.add(12)), _mm_loadu_ps(srow.add(i3))),
                    );
                    j += 4;
                }
                while j < len {
                    let idx = ((*sxp.add(j)).clamp(0.0, max_x_hi) as usize) * 4;
                    let a0 = ap.add(j * 4);
                    _mm_storeu_ps(
                        a0,
                        _mm_add_ps(_mm_loadu_ps(a0), _mm_loadu_ps(srow.add(idx))),
                    );
                    *sxp.add(j) -= *dxp.add(j);
                    j += 1;
                }
            }
        }

        let total_f = len * 4;
        let dp = out_ptr.add(x0 * 4);
        let mut f = 0usize;
        while f + 8 <= total_f {
            let v = _mm256_mul_ps(_mm256_loadu_ps(ap.add(f)), v_inv_n);
            _mm256_storeu_ps(dp.add(f), v);
            f += 8;
        }
        while f < total_f {
            *dp.add(f) = *ap.add(f) * inv_n;
            f += 1;
        }
        x0 += len;
    }
}

/// Band-level AVX2+FMA geometric warp (perspective homography + radial lens
/// distortion + chromatic aberration TCA + vignette) with Catmull-Rom sampling.
///
/// Hoists all frame/lens invariants (`inv_wf`, `inv_hf`, `inv_scale`, `rmax`,
/// `inv_rmax`) out of the pixel loop and accelerates interior 4×4 Catmull-Rom
/// RGBA and single-channel taps with 256-bit AVX2+FMA.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn merged_geo_warp_band(
    band: &mut [f32],
    src_pixels: &[f32],
    wu: usize,
    hu: usize,
    y0: usize,
    hom: Option<[f32; 8]>,
    k1: f32,
    k2: f32,
    tca_r: f32,
    tca_b: f32,
    v1: f32,
    v2: f32,
    scale: f32,
    wf: f32,
    hf: f32,
    fox: f32,
    foy: f32,
) {
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && std::arch::is_x86_feature_detected!("fma") {
            // SAFETY: runtime AVX2+FMA check passed; all interior taps are bounds-checked.
            unsafe {
                merged_geo_warp_band_avx2(
                    band, src_pixels, wu, hu, y0, hom, k1, k2, tca_r, tca_b, v1, v2, scale, wf, hf,
                    fox, foy,
                );
            }
            return;
        }
    }
    merged_geo_warp_band_scalar(
        band, src_pixels, wu, hu, y0, hom, k1, k2, tca_r, tca_b, v1, v2, scale, wf, hf, fox, foy,
    );
}

#[inline(always)]
fn catmull_weights_inline(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

#[inline]
fn sample_catmull_rom_border_rgba(
    pixels: &[f32],
    w: usize,
    h: usize,
    xi: i64,
    yi: i64,
    wx: [f32; 4],
    wy: [f32; 4],
) -> [f32; 4] {
    let row_len = w * 4;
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

#[allow(clippy::too_many_arguments)]
#[inline]
fn sample_catmull_rom_border_ch(
    pixels: &[f32],
    w: usize,
    h: usize,
    xi: i64,
    yi: i64,
    wx: [f32; 4],
    wy: [f32; 4],
    ch: usize,
) -> f32 {
    let row_len = w * 4;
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

#[allow(clippy::too_many_arguments)]
pub(super) fn merged_geo_warp_band_scalar(
    band: &mut [f32],
    src_pixels: &[f32],
    wu: usize,
    hu: usize,
    y0: usize,
    hom: Option<[f32; 8]>,
    k1: f32,
    k2: f32,
    tca_r: f32,
    tca_b: f32,
    v1: f32,
    v2: f32,
    scale: f32,
    wf: f32,
    hf: f32,
    fox: f32,
    foy: f32,
) {
    let row_len = wu * 4;
    let max_x = (wu - 1) as f32;
    let max_y = (hu - 1) as f32;
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let rmax = (cx * cx + cy * cy).sqrt().max(1e-9);
    let inv_rmax = 1.0 / rmax;
    let inv_scale = 1.0 / scale;
    let unit_scale = scale == 1.0;
    let has_lens = k1 != 0.0 || k2 != 0.0;
    let has_vignette = v1 != 0.0 || v2 != 0.0;
    let tca_r_active = tca_r != 1.0;
    let tca_b_active = tca_b != 1.0;
    let w_lim = wu as i64 - 2;
    let h_lim = hu as i64 - 2;

    for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
        let dy = foy + (y0 + ry) as f32;
        let v_coord = if unit_scale {
            dy / hf
        } else {
            0.5 + (dy / hf - 0.5) * inv_scale
        };
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let dx = fox + x as f32;
            let (px_s, py_s) = match hom {
                Some([a, b, c, d, e, f, g, h]) => {
                    let u = if unit_scale {
                        dx / wf
                    } else {
                        0.5 + (dx / wf - 0.5) * inv_scale
                    };
                    let den = g * u + h * v_coord + 1.0;
                    if den.abs() < 1e-9 {
                        (u, v_coord)
                    } else {
                        (
                            (a * u + b * v_coord + c) / den,
                            (d * u + e * v_coord + f) / den,
                        )
                    }
                }
                None => {
                    if unit_scale {
                        (dx, dy)
                    } else {
                        (cx + (dx - cx) * inv_scale, cy + (dy - cy) * inv_scale)
                    }
                }
            };
            let nx = (px_s - cx) * inv_rmax;
            let ny = (py_s - cy) * inv_rmax;
            let r2 = nx * nx + ny * ny;
            let (gx, gy) = if has_lens {
                let fac = 1.0 + (k1 + k2 * r2) * r2;
                (cx + (nx * fac) * rmax, cy + (ny * fac) * rmax)
            } else {
                (px_s, py_s)
            };
            let lx = gx - fox;
            let ly = gy - foy;
            if lx < 0.0 || ly < 0.0 || lx > max_x || ly > max_y {
                px.copy_from_slice(&[0.0; 4]);
                continue;
            }
            let xi = lx.floor() as i64;
            let yi = ly.floor() as i64;
            let wx = catmull_weights_inline(lx - xi as f32);
            let wy = catmull_weights_inline(ly - yi as f32);
            let base = if xi >= 1 && xi < w_lim && yi >= 1 && yi < h_lim {
                let off = (yi as usize - 1) * row_len + (xi as usize - 1) * 4;
                sample_catmull_rom_interior(src_pixels, off, row_len, wx, wy)
            } else {
                sample_catmull_rom_border_rgba(src_pixels, wu, hu, xi, yi, wx, wy)
            };
            let r_val = if !tca_r_active {
                base[0]
            } else {
                let sx = cx + (gx - cx) * tca_r - fox;
                let sy = cy + (gy - cy) * tca_r - foy;
                if sx >= 0.0 && sy >= 0.0 && sx <= max_x && sy <= max_y {
                    let sxi = sx.floor() as i64;
                    let syi = sy.floor() as i64;
                    let swx = catmull_weights_inline(sx - sxi as f32);
                    let swy = catmull_weights_inline(sy - syi as f32);
                    if sxi >= 1 && sxi < w_lim && syi >= 1 && syi < h_lim {
                        let off = (syi as usize - 1) * row_len + (sxi as usize - 1) * 4;
                        sample_catmull_rom_channel_interior(src_pixels, off, row_len, swx, swy)
                    } else {
                        sample_catmull_rom_border_ch(src_pixels, wu, hu, sxi, syi, swx, swy, 0)
                    }
                } else {
                    0.0
                }
            };
            let b_val = if !tca_b_active {
                base[2]
            } else {
                let sx = cx + (gx - cx) * tca_b - fox;
                let sy = cy + (gy - cy) * tca_b - foy;
                if sx >= 0.0 && sy >= 0.0 && sx <= max_x && sy <= max_y {
                    let sxi = sx.floor() as i64;
                    let syi = sy.floor() as i64;
                    let swx = catmull_weights_inline(sx - sxi as f32);
                    let swy = catmull_weights_inline(sy - syi as f32);
                    if sxi >= 1 && sxi < w_lim && syi >= 1 && syi < h_lim {
                        let off = (syi as usize - 1) * row_len + (sxi as usize - 1) * 4 + 2;
                        sample_catmull_rom_channel_interior(src_pixels, off, row_len, swx, swy)
                    } else {
                        sample_catmull_rom_border_ch(src_pixels, wu, hu, sxi, syi, swx, swy, 2)
                    }
                } else {
                    0.0
                }
            };
            if has_vignette {
                let gain = 1.0 / (1.0 + (v1 + v2 * r2) * r2);
                px[0] = (r_val * gain).max(0.0);
                px[1] = (base[1] * gain).max(0.0);
                px[2] = (b_val * gain).max(0.0);
            } else {
                px[0] = r_val.max(0.0);
                px[1] = base[1].max(0.0);
                px[2] = b_val.max(0.0);
            }
            px[3] = base[3];
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn sample_catmull_rom_interior_avx2(
    src_ptr: *const f32,
    y0: usize,
    row_len: usize,
    wx: [f32; 4],
    wy: [f32; 4],
) -> [f32; 4] {
    use std::arch::x86_64::*;
    let p0 = src_ptr.add(y0);
    let p1 = p0.add(row_len);
    let p2 = p1.add(row_len);
    let p3 = p2.add(row_len);

    // wx01 = [wx0 x4, wx1 x4], wx23 = [wx2 x4, wx3 x4]
    let wx01 = _mm256_insertf128_ps::<1>(
        _mm256_castps128_ps256(_mm_set1_ps(wx[0])),
        _mm_set1_ps(wx[1]),
    );
    let wx23 = _mm256_insertf128_ps::<1>(
        _mm256_castps128_ps256(_mm_set1_ps(wx[2])),
        _mm_set1_ps(wx[3]),
    );

    let ab0 = _mm256_loadu_ps(p0);
    let cd0 = _mm256_loadu_ps(p0.add(8));
    let s0 = _mm256_fmadd_ps(wx01, ab0, _mm256_mul_ps(wx23, cd0));

    let ab1 = _mm256_loadu_ps(p1);
    let cd1 = _mm256_loadu_ps(p1.add(8));
    let s1 = _mm256_fmadd_ps(wx01, ab1, _mm256_mul_ps(wx23, cd1));

    let ab2 = _mm256_loadu_ps(p2);
    let cd2 = _mm256_loadu_ps(p2.add(8));
    let s2 = _mm256_fmadd_ps(wx01, ab2, _mm256_mul_ps(wx23, cd2));

    let ab3 = _mm256_loadu_ps(p3);
    let cd3 = _mm256_loadu_ps(p3.add(8));
    let s3 = _mm256_fmadd_ps(wx01, ab3, _mm256_mul_ps(wx23, cd3));

    let v256 = _mm256_fmadd_ps(
        _mm256_set1_ps(wy[0]),
        s0,
        _mm256_fmadd_ps(
            _mm256_set1_ps(wy[1]),
            s1,
            _mm256_fmadd_ps(
                _mm256_set1_ps(wy[2]),
                s2,
                _mm256_mul_ps(_mm256_set1_ps(wy[3]), s3),
            ),
        ),
    );
    let v = _mm_add_ps(
        _mm256_castps256_ps128(v256),
        _mm256_extractf128_ps::<1>(v256),
    );

    let p11 = _mm256_extractf128_ps::<1>(ab1);
    let p12 = _mm256_castps256_ps128(cd1);
    let p21 = _mm256_extractf128_ps::<1>(ab2);
    let p22 = _mm256_castps256_ps128(cd2);
    let lo = _mm_min_ps(_mm_min_ps(p11, p12), _mm_min_ps(p21, p22));
    let hi = _mm_max_ps(_mm_max_ps(p11, p12), _mm_max_ps(p21, p22));
    let clamped = _mm_max_ps(_mm_min_ps(_mm_max_ps(v, lo), hi), _mm_setzero_ps());
    let mut out = [0.0f32; 4];
    _mm_storeu_ps(out.as_mut_ptr(), clamped);
    out[3] = out[3].min(1.0);
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn sample_catmull_rom_channel_interior_avx2(
    src_ptr: *const f32,
    y0: usize,
    row_len: usize,
    wx: [f32; 4],
    wy: [f32; 4],
) -> f32 {
    let p0 = src_ptr.add(y0);
    let p1 = p0.add(row_len);
    let p2 = p1.add(row_len);
    let p3 = p2.add(row_len);

    let p11 = *p1.add(4);
    let p12 = *p1.add(8);
    let p21 = *p2.add(4);
    let p22 = *p2.add(8);

    let h0 = *p0 * wx[0] + *p0.add(4) * wx[1] + *p0.add(8) * wx[2] + *p0.add(12) * wx[3];
    let h1 = *p1 * wx[0] + p11 * wx[1] + p12 * wx[2] + *p1.add(12) * wx[3];
    let h2 = *p2 * wx[0] + p21 * wx[1] + p22 * wx[2] + *p2.add(12) * wx[3];
    let h3 = *p3 * wx[0] + *p3.add(4) * wx[1] + *p3.add(8) * wx[2] + *p3.add(12) * wx[3];

    let v = h0 * wy[0] + h1 * wy[1] + h2 * wy[2] + h3 * wy[3];
    let lo = p11.min(p12).min(p21).min(p22);
    let hi = p11.max(p12).max(p21).max(p22);
    v.clamp(lo, hi).max(0.0)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn merged_geo_warp_band_avx2(
    band: &mut [f32],
    src_pixels: &[f32],
    wu: usize,
    hu: usize,
    y0: usize,
    hom: Option<[f32; 8]>,
    k1: f32,
    k2: f32,
    tca_r: f32,
    tca_b: f32,
    v1: f32,
    v2: f32,
    scale: f32,
    wf: f32,
    hf: f32,
    fox: f32,
    foy: f32,
) {
    let src_ptr = src_pixels.as_ptr();
    let row_len = wu * 4;
    let max_x = (wu - 1) as f32;
    let max_y = (hu - 1) as f32;
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let rmax = (cx * cx + cy * cy).sqrt().max(1e-9);
    let inv_rmax = 1.0 / rmax;
    let inv_scale = 1.0 / scale;
    let unit_scale = scale == 1.0;
    let has_lens = k1 != 0.0 || k2 != 0.0;
    let has_vignette = v1 != 0.0 || v2 != 0.0;
    let tca_r_active = tca_r != 1.0;
    let tca_b_active = tca_b != 1.0;
    let any_tca = tca_r_active || tca_b_active;
    let w_lim = wu as i64 - 2;
    let h_lim = hu as i64 - 2;

    for (ry, row) in band.chunks_exact_mut(row_len).enumerate() {
        let dy = foy + (y0 + ry) as f32;
        let v_coord = if unit_scale {
            dy / hf
        } else {
            0.5 + (dy / hf - 0.5) * inv_scale
        };
        let py_no_hom = if unit_scale {
            dy
        } else {
            cy + (dy - cy) * inv_scale
        };
        let ny_no_hom = (py_no_hom - cy) * inv_rmax;
        let ny2_no_hom = ny_no_hom * ny_no_hom;

        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let dx = fox + x as f32;
            let (gx, gy, r2) = match hom {
                Some([a, b, c, d, e, f, g, h]) => {
                    let u = if unit_scale {
                        dx / wf
                    } else {
                        0.5 + (dx / wf - 0.5) * inv_scale
                    };
                    let den = g * u + h * v_coord + 1.0;
                    let (px_s, py_s) = if den.abs() < 1e-9 {
                        (u, v_coord)
                    } else {
                        (
                            (a * u + b * v_coord + c) / den,
                            (d * u + e * v_coord + f) / den,
                        )
                    };
                    let nx = (px_s - cx) * inv_rmax;
                    let ny = (py_s - cy) * inv_rmax;
                    let r2 = nx * nx + ny * ny;
                    if has_lens {
                        let fac = 1.0 + (k1 + k2 * r2) * r2;
                        (cx + (nx * fac) * rmax, cy + (ny * fac) * rmax, r2)
                    } else {
                        (px_s, py_s, r2)
                    }
                }
                None => {
                    let px_s = if unit_scale {
                        dx
                    } else {
                        cx + (dx - cx) * inv_scale
                    };
                    let nx = (px_s - cx) * inv_rmax;
                    let r2 = nx * nx + ny2_no_hom;
                    if has_lens {
                        let fac = 1.0 + (k1 + k2 * r2) * r2;
                        (cx + (nx * fac) * rmax, cy + (ny_no_hom * fac) * rmax, r2)
                    } else {
                        (px_s, py_no_hom, r2)
                    }
                }
            };

            let lx = gx - fox;
            let ly = gy - foy;
            if lx < 0.0 || ly < 0.0 || lx > max_x || ly > max_y {
                px.copy_from_slice(&[0.0; 4]);
                continue;
            }
            let xi = lx as usize;
            let yi = ly as usize;
            let wx = catmull_weights_inline(lx - xi as f32);
            let wy = catmull_weights_inline(ly - yi as f32);
            let base = if xi >= 1 && (xi as i64) < w_lim && yi >= 1 && (yi as i64) < h_lim {
                let off = (yi - 1) * row_len + (xi - 1) * 4;
                sample_catmull_rom_interior_avx2(src_ptr, off, row_len, wx, wy)
            } else {
                sample_catmull_rom_border_rgba(src_pixels, wu, hu, xi as i64, yi as i64, wx, wy)
            };

            if !any_tca {
                if has_vignette {
                    let gain = 1.0 / (1.0 + (v1 + v2 * r2) * r2);
                    px[0] = (base[0] * gain).max(0.0);
                    px[1] = (base[1] * gain).max(0.0);
                    px[2] = (base[2] * gain).max(0.0);
                } else {
                    px[0] = base[0].max(0.0);
                    px[1] = base[1].max(0.0);
                    px[2] = base[2].max(0.0);
                }
                px[3] = base[3];
                continue;
            }

            let r_val = if !tca_r_active {
                base[0]
            } else {
                let sx = cx + (gx - cx) * tca_r - fox;
                let sy = cy + (gy - cy) * tca_r - foy;
                if sx >= 0.0 && sy >= 0.0 && sx <= max_x && sy <= max_y {
                    let sxi = sx as usize;
                    let syi = sy as usize;
                    let swx = catmull_weights_inline(sx - sxi as f32);
                    let swy = catmull_weights_inline(sy - syi as f32);
                    if sxi >= 1 && (sxi as i64) < w_lim && syi >= 1 && (syi as i64) < h_lim {
                        let off = (syi - 1) * row_len + (sxi - 1) * 4;
                        sample_catmull_rom_channel_interior_avx2(src_ptr, off, row_len, swx, swy)
                    } else {
                        sample_catmull_rom_border_ch(
                            src_pixels, wu, hu, sxi as i64, syi as i64, swx, swy, 0,
                        )
                    }
                } else {
                    0.0
                }
            };
            let b_val = if !tca_b_active {
                base[2]
            } else {
                let sx = cx + (gx - cx) * tca_b - fox;
                let sy = cy + (gy - cy) * tca_b - foy;
                if sx >= 0.0 && sy >= 0.0 && sx <= max_x && sy <= max_y {
                    let sxi = sx as usize;
                    let syi = sy as usize;
                    let swx = catmull_weights_inline(sx - sxi as f32);
                    let swy = catmull_weights_inline(sy - syi as f32);
                    if sxi >= 1 && (sxi as i64) < w_lim && syi >= 1 && (syi as i64) < h_lim {
                        let off = (syi - 1) * row_len + (sxi - 1) * 4 + 2;
                        sample_catmull_rom_channel_interior_avx2(src_ptr, off, row_len, swx, swy)
                    } else {
                        sample_catmull_rom_border_ch(
                            src_pixels, wu, hu, sxi as i64, syi as i64, swx, swy, 2,
                        )
                    }
                } else {
                    0.0
                }
            };
            if has_vignette {
                let gain = 1.0 / (1.0 + (v1 + v2 * r2) * r2);
                px[0] = (r_val * gain).max(0.0);
                px[1] = (base[1] * gain).max(0.0);
                px[2] = (b_val * gain).max(0.0);
            } else {
                px[0] = r_val.max(0.0);
                px[1] = base[1].max(0.0);
                px[2] = b_val.max(0.0);
            }
            px[3] = base[3];
        }
    }
}

/// 4-row-interleaved SSE2 sliding-window horizontal box blur for interior RGBA pixels.
///
/// Holds 4 independent `__m128` accumulators across 4 rows simultaneously to hide the
/// 4-cycle `addps` loop-carried latency chain. Bitwise-identical to calling
/// [`blur_horizontal_interior`] on each of the 4 rows.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn blur_horizontal_4rows_interior(
    src0: &[f32],
    src1: &[f32],
    src2: &[f32],
    src3: &[f32],
    dst0: &mut [f32],
    dst1: &mut [f32],
    dst2: &mut [f32],
    dst3: &mut [f32],
    acc0: &mut [f32; 4],
    acc1: &mut [f32; 4],
    acc2: &mut [f32; 4],
    acc3: &mut [f32; 4],
    inner_start: usize,
    inner_end: usize,
    r: usize,
    inv_window: f32,
) {
    if inner_start >= inner_end {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        debug_assert!(inner_start >= r);
        debug_assert!((inner_end + r) * 4 <= src0.len());
        debug_assert!((inner_end + r) * 4 <= src1.len());
        debug_assert!((inner_end + r) * 4 <= src2.len());
        debug_assert!((inner_end + r) * 4 <= src3.len());
        debug_assert!(inner_end * 4 <= dst0.len());
        debug_assert!(inner_end * 4 <= dst1.len());
        debug_assert!(inner_end * 4 <= dst2.len());
        debug_assert!(inner_end * 4 <= dst3.len());
        // SAFETY: SSE2 is baseline on x86_64; caller guarantees interior bounds.
        unsafe {
            let s0 = src0.as_ptr();
            let s1 = src1.as_ptr();
            let s2 = src2.as_ptr();
            let s3 = src3.as_ptr();
            let d0 = dst0.as_mut_ptr();
            let d1 = dst1.as_mut_ptr();
            let d2 = dst2.as_mut_ptr();
            let d3 = dst3.as_mut_ptr();
            let mut a0 = _mm_loadu_ps(acc0.as_ptr());
            let mut a1 = _mm_loadu_ps(acc1.as_ptr());
            let mut a2 = _mm_loadu_ps(acc2.as_ptr());
            let mut a3 = _mm_loadu_ps(acc3.as_ptr());
            let v_inv = _mm_set1_ps(inv_window);
            let mut x = inner_start;
            while x < inner_end {
                let dst_off = x * 4;
                let leave_off = (x - r) * 4;
                let enter_off = (x + r + 1) * 4;
                _mm_storeu_ps(d0.add(dst_off), _mm_mul_ps(a0, v_inv));
                _mm_storeu_ps(d1.add(dst_off), _mm_mul_ps(a1, v_inv));
                _mm_storeu_ps(d2.add(dst_off), _mm_mul_ps(a2, v_inv));
                _mm_storeu_ps(d3.add(dst_off), _mm_mul_ps(a3, v_inv));
                a0 = _mm_add_ps(
                    a0,
                    _mm_sub_ps(
                        _mm_loadu_ps(s0.add(enter_off)),
                        _mm_loadu_ps(s0.add(leave_off)),
                    ),
                );
                a1 = _mm_add_ps(
                    a1,
                    _mm_sub_ps(
                        _mm_loadu_ps(s1.add(enter_off)),
                        _mm_loadu_ps(s1.add(leave_off)),
                    ),
                );
                a2 = _mm_add_ps(
                    a2,
                    _mm_sub_ps(
                        _mm_loadu_ps(s2.add(enter_off)),
                        _mm_loadu_ps(s2.add(leave_off)),
                    ),
                );
                a3 = _mm_add_ps(
                    a3,
                    _mm_sub_ps(
                        _mm_loadu_ps(s3.add(enter_off)),
                        _mm_loadu_ps(s3.add(leave_off)),
                    ),
                );
                x += 1;
            }
            _mm_storeu_ps(acc0.as_mut_ptr(), a0);
            _mm_storeu_ps(acc1.as_mut_ptr(), a1);
            _mm_storeu_ps(acc2.as_mut_ptr(), a2);
            _mm_storeu_ps(acc3.as_mut_ptr(), a3);
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        blur_horizontal_interior(src0, dst0, acc0, inner_start, inner_end, r, inv_window);
        blur_horizontal_interior(src1, dst1, acc1, inner_start, inner_end, r, inv_window);
        blur_horizontal_interior(src2, dst2, acc2, inner_start, inner_end, r, inv_window);
        blur_horizontal_interior(src3, dst3, acc3, inner_start, inner_end, r, inv_window);
    }
}

/// High-pass blend row: `dst[rgb] = (0.5 + (dst[rgb] - low[rgb])).clamp(0, 1)` on opaque
/// pixels (AVX2 2-pixel fast path), exact unpremultiplied fallback on translucent pixels.
#[inline]
pub fn high_pass_blend_row(dst: &mut [f32], low: &[f32]) {
    debug_assert_eq!(dst.len(), low.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; `dst` and `low` have equal lengths.
            unsafe { high_pass_blend_row_avx2(dst, low) };
            return;
        }
    }
    high_pass_blend_row_scalar(dst, low);
}

#[inline]
pub(super) fn high_pass_blend_row_scalar(dst: &mut [f32], low: &[f32]) {
    for (d, l) in dst.chunks_exact_mut(4).zip(low.chunks_exact(4)) {
        let a = d[3];
        if a <= 0.0 {
            continue;
        }
        let low_a = l[3];
        if a == 1.0 && low_a == 1.0 {
            d[0] = (0.5 + (d[0] - l[0])).clamp(0.0, 1.0);
            d[1] = (0.5 + (d[1] - l[1])).clamp(0.0, 1.0);
            d[2] = (0.5 + (d[2] - l[2])).clamp(0.0, 1.0);
        } else {
            let inv_a = 1.0 / a;
            let inv_la = 1.0 / low_a.max(1e-6);
            d[0] = (0.5 + (d[0] * inv_a - l[0] * inv_la)).clamp(0.0, 1.0) * a;
            d[1] = (0.5 + (d[1] * inv_a - l[1] * inv_la)).clamp(0.0, 1.0) * a;
            d[2] = (0.5 + (d[2] * inv_a - l[2] * inv_la)).clamp(0.0, 1.0) * a;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn high_pass_blend_row_avx2(dst: &mut [f32], low: &[f32]) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let dp = dst.as_mut_ptr();
    let lp = low.as_ptr();
    let v_half = _mm256_set1_ps(0.5);
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let mut i = 0usize;
    while i + 8 <= len {
        let a0 = *dp.add(i + 3);
        let a1 = *dp.add(i + 7);
        let la0 = *lp.add(i + 3);
        let la1 = *lp.add(i + 7);
        if a0 == 1.0 && a1 == 1.0 && la0 == 1.0 && la1 == 1.0 {
            let vd = _mm256_loadu_ps(dp.add(i));
            let vl = _mm256_loadu_ps(lp.add(i));
            let res = _mm256_min_ps(
                _mm256_max_ps(_mm256_add_ps(v_half, _mm256_sub_ps(vd, vl)), v_zero),
                v_one,
            );
            let blended = _mm256_blend_ps::<0x88>(res, v_one);
            _mm256_storeu_ps(dp.add(i), blended);
        } else {
            high_pass_blend_row_scalar(&mut dst[i..i + 8], &low[i..i + 8]);
        }
        i += 8;
    }
    if i < len {
        high_pass_blend_row_scalar(&mut dst[i..], &low[i..]);
    }
}

/// Register-accumulated interior row sum + scale for `motion_blur`.
///
/// Accumulates `source[off + i]` for all `off in sample_offsets`, multiplies by `scale`
/// in YMM registers, and writes `dst` once (eliminating `N` read-modify-write passes).
/// Bitwise-identical to `dst.fill(0.0)` + repeated `add_row` + `scale_in_place`.
#[inline]
pub fn motion_blur_row_interior(
    dst: &mut [f32],
    source: &[f32],
    sample_offsets: &[usize],
    scale: f32,
) {
    let len = dst.len();
    if len == 0 || sample_offsets.is_empty() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && len >= 8 {
            // SAFETY: runtime AVX2 check passed; caller guarantees `off + len <= source.len()`.
            unsafe { motion_blur_row_interior_avx2(dst, source, sample_offsets, scale) };
            return;
        }
    }
    motion_blur_row_interior_scalar(dst, source, sample_offsets, scale);
}

pub(super) fn motion_blur_row_interior_scalar(
    dst: &mut [f32],
    source: &[f32],
    sample_offsets: &[usize],
    scale: f32,
) {
    for (i, d) in dst.iter_mut().enumerate() {
        let mut acc = 0.0f32;
        for &off in sample_offsets {
            acc += source[off + i];
        }
        *d = acc * scale;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn motion_blur_row_interior_avx2(
    dst: &mut [f32],
    source: &[f32],
    sample_offsets: &[usize],
    scale: f32,
) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let dp = dst.as_mut_ptr();
    let sp = source.as_ptr();
    let v_scale = _mm256_set1_ps(scale);
    let mut i = 0usize;
    while i + 32 <= len {
        let mut a0 = _mm256_setzero_ps();
        let mut a1 = _mm256_setzero_ps();
        let mut a2 = _mm256_setzero_ps();
        let mut a3 = _mm256_setzero_ps();
        for &off in sample_offsets {
            let p = sp.add(off + i);
            a0 = _mm256_add_ps(a0, _mm256_loadu_ps(p));
            a1 = _mm256_add_ps(a1, _mm256_loadu_ps(p.add(8)));
            a2 = _mm256_add_ps(a2, _mm256_loadu_ps(p.add(16)));
            a3 = _mm256_add_ps(a3, _mm256_loadu_ps(p.add(24)));
        }
        _mm256_storeu_ps(dp.add(i), _mm256_mul_ps(a0, v_scale));
        _mm256_storeu_ps(dp.add(i + 8), _mm256_mul_ps(a1, v_scale));
        _mm256_storeu_ps(dp.add(i + 16), _mm256_mul_ps(a2, v_scale));
        _mm256_storeu_ps(dp.add(i + 24), _mm256_mul_ps(a3, v_scale));
        i += 32;
    }
    while i + 8 <= len {
        let mut a0 = _mm256_setzero_ps();
        for &off in sample_offsets {
            a0 = _mm256_add_ps(a0, _mm256_loadu_ps(sp.add(off + i)));
        }
        _mm256_storeu_ps(dp.add(i), _mm256_mul_ps(a0, v_scale));
        i += 8;
    }
    if i < len {
        for j in i..len {
            let mut acc = 0.0f32;
            for &off in sample_offsets {
                acc += *sp.add(off + j);
            }
            *dp.add(j) = acc * scale;
        }
    }
}

/// PNG Up filter (type 2): `line[i] = line[i].wrapping_add(previous[i])`.
pub fn unfilter_png_up_row(line: &mut [u8], previous: &[u8]) {
    let n = line.len().min(previous.len());
    #[cfg(target_arch = "x86_64")]
    if has_avx2() && n >= 32 {
        // SAFETY: AVX2 verified by `has_avx2()`, and `n <= line.len().min(previous.len())`.
        unsafe {
            unfilter_png_up_row_avx2(&mut line[..n], &previous[..n]);
        }
        return;
    }
    for i in 0..n {
        line[i] = line[i].wrapping_add(previous[i]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn unfilter_png_up_row_avx2(line: &mut [u8], previous: &[u8]) {
    use std::arch::x86_64::*;
    let n = line.len();
    let dst = line.as_mut_ptr();
    let src = previous.as_ptr();
    let mut i = 0usize;
    while i + 32 <= n {
        let a = _mm256_loadu_si256(dst.add(i) as *const __m256i);
        let b = _mm256_loadu_si256(src.add(i) as *const __m256i);
        _mm256_storeu_si256(dst.add(i) as *mut __m256i, _mm256_add_epi8(a, b));
        i += 32;
    }
    while i < n {
        *dst.add(i) = (*dst.add(i)).wrapping_add(*src.add(i));
        i += 1;
    }
}

/// PNG Sub filter (type 1) for 4-byte (RGBA8) pixels.
pub fn unfilter_png_sub4_row(line: &mut [u8]) {
    if line.len() < 8 {
        for i in 4..line.len() {
            line[i] = line[i].wrapping_add(line[i - 4]);
        }
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: SSE2 is baseline on x86_64; bounds checked by loop condition.
        unsafe {
            unfilter_png_sub4_row_sse2(line);
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    for i in 4..line.len() {
        line[i] = line[i].wrapping_add(line[i - 4]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn unfilter_png_sub4_row_sse2(line: &mut [u8]) {
    use std::arch::x86_64::*;
    let n = line.len();
    let ptr = line.as_mut_ptr();
    let mut prev = _mm_cvtsi32_si128(std::ptr::read_unaligned(ptr as *const i32));
    let mut i = 4usize;
    while i + 4 <= n {
        let cur = _mm_cvtsi32_si128(std::ptr::read_unaligned(ptr.add(i) as *const i32));
        prev = _mm_add_epi8(cur, prev);
        std::ptr::write_unaligned(ptr.add(i) as *mut i32, _mm_cvtsi128_si32(prev));
        i += 4;
    }
    while i < n {
        *ptr.add(i) = (*ptr.add(i)).wrapping_add(*ptr.add(i - 4));
        i += 1;
    }
}

/// PNG Average filter (type 3) for 4-byte (RGBA8) pixels (with non-empty `previous` row).
pub fn unfilter_png_avg4_row(line: &mut [u8], previous: &[u8]) {
    let n = line.len().min(previous.len());
    if n < 4 {
        for i in 0..n {
            line[i] = line[i].wrapping_add(previous[i] >> 1);
        }
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: SSE2 is baseline on x86_64; `n <= line.len().min(previous.len())`.
        unsafe {
            unfilter_png_avg4_row_sse2(&mut line[..n], &previous[..n]);
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        for i in 0..4 {
            line[i] = line[i].wrapping_add(previous[i] >> 1);
        }
        for i in 4..n {
            let pred = ((u16::from(line[i - 4]) + u16::from(previous[i])) >> 1) as u8;
            line[i] = line[i].wrapping_add(pred);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn unfilter_png_avg4_row_sse2(line: &mut [u8], previous: &[u8]) {
    use std::arch::x86_64::*;
    let n = line.len();
    let dst = line.as_mut_ptr();
    let src = previous.as_ptr();
    let zero = _mm_setzero_si128();
    // First pixel (a = 0): pred = b >> 1.
    let b0 = _mm_unpacklo_epi8(
        _mm_cvtsi32_si128(std::ptr::read_unaligned(src as *const i32)),
        zero,
    );
    let p0 = _mm_packus_epi16(_mm_srli_epi16::<1>(b0), zero);
    let x0 = _mm_cvtsi32_si128(std::ptr::read_unaligned(dst as *const i32));
    let mut a_px = _mm_add_epi8(x0, p0);
    std::ptr::write_unaligned(dst as *mut i32, _mm_cvtsi128_si32(a_px));

    let mut i = 4usize;
    while i + 4 <= n {
        let a16 = _mm_unpacklo_epi8(a_px, zero);
        let b16 = _mm_unpacklo_epi8(
            _mm_cvtsi32_si128(std::ptr::read_unaligned(src.add(i) as *const i32)),
            zero,
        );
        let pred = _mm_packus_epi16(_mm_srli_epi16::<1>(_mm_add_epi16(a16, b16)), zero);
        let x = _mm_cvtsi32_si128(std::ptr::read_unaligned(dst.add(i) as *const i32));
        a_px = _mm_add_epi8(x, pred);
        std::ptr::write_unaligned(dst.add(i) as *mut i32, _mm_cvtsi128_si32(a_px));
        i += 4;
    }
    while i < n {
        let pred = ((u16::from(*dst.add(i - 4)) + u16::from(*src.add(i))) >> 1) as u8;
        *dst.add(i) = (*dst.add(i)).wrapping_add(pred);
        i += 1;
    }
}

/// PNG Paeth filter (type 4) for 4-byte (RGBA8) pixels (with non-empty `previous` row).
pub fn unfilter_png_paeth4_row(line: &mut [u8], previous: &[u8]) {
    let n = line.len().min(previous.len());
    if n < 4 {
        for i in 0..n {
            line[i] = line[i].wrapping_add(previous[i]);
        }
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("ssse3") {
        // SAFETY: SSSE3 verified at runtime; `n <= line.len().min(previous.len())`.
        unsafe {
            unfilter_png_paeth4_row_ssse3(&mut line[..n], &previous[..n]);
        }
        return;
    }
    unfilter_png_paeth4_row_scalar(&mut line[..n], &previous[..n]);
}

pub(super) fn unfilter_png_paeth4_row_scalar(line: &mut [u8], previous: &[u8]) {
    let n = line.len();
    for i in 0..4 {
        line[i] = line[i].wrapping_add(previous[i]);
    }
    for i in 4..n {
        let a = line[i - 4];
        let b = previous[i];
        let c = previous[i - 4];
        let p = i32::from(a) + i32::from(b) - i32::from(c);
        let pa = (p - i32::from(a)).abs();
        let pb = (p - i32::from(b)).abs();
        let pc = (p - i32::from(c)).abs();
        let predictor = if pa <= pb && pa <= pc {
            a
        } else if pb <= pc {
            b
        } else {
            c
        };
        line[i] = line[i].wrapping_add(predictor);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn unfilter_png_paeth4_row_ssse3(line: &mut [u8], previous: &[u8]) {
    use std::arch::x86_64::*;
    let n = line.len();
    let dst = line.as_mut_ptr();
    let src = previous.as_ptr();
    let zero = _mm_setzero_si128();

    // First pixel (a = 0, c = 0): predictor is `b = previous[0..4]`.
    let b0_px = _mm_cvtsi32_si128(std::ptr::read_unaligned(src as *const i32));
    let x0_px = _mm_cvtsi32_si128(std::ptr::read_unaligned(dst as *const i32));
    let mut a_px = _mm_add_epi8(x0_px, b0_px);
    std::ptr::write_unaligned(dst as *mut i32, _mm_cvtsi128_si32(a_px));

    let mut a = _mm_unpacklo_epi8(a_px, zero);
    let mut c = _mm_unpacklo_epi8(b0_px, zero);

    let mut i = 4usize;
    while i + 4 <= n {
        let b_px = _mm_cvtsi32_si128(std::ptr::read_unaligned(src.add(i) as *const i32));
        let b = _mm_unpacklo_epi8(b_px, zero);

        // pa = |b - c|, pb = |a - c|, pc = |(b - c) + (a - c)|
        let d_bc = _mm_sub_epi16(b, c);
        let d_ac = _mm_sub_epi16(a, c);
        let pa = _mm_abs_epi16(d_bc);
        let pb = _mm_abs_epi16(d_ac);
        let pc = _mm_abs_epi16(_mm_add_epi16(d_bc, d_ac));

        // pa <= pb && pa <= pc  <=>  !(pa > pb) && !(pa > pc)
        let pa_gt_pb = _mm_cmpgt_epi16(pa, pb);
        let pa_gt_pc = _mm_cmpgt_epi16(pa, pc);
        let use_a = _mm_andnot_si128(_mm_or_si128(pa_gt_pb, pa_gt_pc), _mm_set1_epi16(-1));

        // else if pb <= pc  <=>  !(pb > pc)
        let pb_gt_pc = _mm_cmpgt_epi16(pb, pc);
        let b_or_c = _mm_or_si128(_mm_andnot_si128(pb_gt_pc, b), _mm_and_si128(pb_gt_pc, c));
        let pred16 = _mm_or_si128(_mm_and_si128(use_a, a), _mm_andnot_si128(use_a, b_or_c));

        let pred_px = _mm_packus_epi16(pred16, zero);
        let x_px = _mm_cvtsi32_si128(std::ptr::read_unaligned(dst.add(i) as *const i32));
        a_px = _mm_add_epi8(x_px, pred_px);
        std::ptr::write_unaligned(dst.add(i) as *mut i32, _mm_cvtsi128_si32(a_px));

        a = _mm_unpacklo_epi8(a_px, zero);
        c = b;
        i += 4;
    }
    while i < n {
        let aa = *dst.add(i - 4);
        let bb = *src.add(i);
        let cc = *src.add(i - 4);
        let p = i32::from(aa) + i32::from(bb) - i32::from(cc);
        let pa = (p - i32::from(aa)).abs();
        let pb = (p - i32::from(bb)).abs();
        let pc = (p - i32::from(cc)).abs();
        let pred = if pa <= pb && pa <= pc {
            aa
        } else if pb <= pc {
            bb
        } else {
            cc
        };
        *dst.add(i) = (*dst.add(i)).wrapping_add(pred);
        i += 1;
    }
}

/// Clarity 滤镜中间调加权混合行内核（`dst = (dst + weight * (dst - low)).clamp(0, max_c)`）。
#[inline]
pub(crate) fn clarity_blend_row(dst: &mut [f32], low: &[f32], amount: f32) {
    debug_assert_eq!(dst.len(), low.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                clarity_blend_row_avx2(dst, low, amount);
            }
            return;
        }
    }
    clarity_blend_row_scalar(dst, low, amount);
}

pub(super) fn clarity_blend_row_scalar(dst: &mut [f32], low: &[f32], amount: f32) {
    for (d, l) in dst.chunks_exact_mut(4).zip(low.chunks_exact(4)) {
        let max_c = d[3].max(0.0);
        let luma = (0.2126 * d[0] + 0.7152 * d[1] + 0.0722 * d[2]).clamp(0.0, 1.0);
        let centered = 2.0 * luma - 1.0;
        let weight = amount * (1.0 - centered * centered).clamp(0.0, 1.0);
        d[0] = (d[0] + weight * (d[0] - l[0])).clamp(0.0, max_c);
        d[1] = (d[1] + weight * (d[1] - l[1])).clamp(0.0, max_c);
        d[2] = (d[2] + weight * (d[2] - l[2])).clamp(0.0, max_c);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn clarity_blend_row_avx2(dst: &mut [f32], low: &[f32], amount: f32) {
    use std::arch::x86_64::*;
    let n_px = dst.len().min(low.len()) / 4;
    let chunks = n_px / 8;
    let dp = dst.as_mut_ptr();
    let lp = low.as_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_amt = _mm256_set1_ps(amount);
    let v_lr = _mm256_set1_ps(0.2126);
    let v_lg = _mm256_set1_ps(0.7152);
    let v_lb = _mm256_set1_ps(0.0722);

    for ci in 0..chunks {
        let off = ci * 32;
        let (dr, dg, db, da) = load_soa8_avx2(dp.add(off));
        let (lr, lg, lb, _) = load_soa8_avx2(lp.add(off));
        let max_c = _mm256_max_ps(da, v_zero);
        let luma_raw =
            _mm256_fmadd_ps(v_lb, db, _mm256_fmadd_ps(v_lg, dg, _mm256_mul_ps(v_lr, dr)));
        let luma = _mm256_min_ps(_mm256_max_ps(luma_raw, v_zero), v_one);
        let centered = _mm256_fmsub_ps(v_two, luma, v_one);
        let mid = _mm256_min_ps(
            _mm256_max_ps(_mm256_fnmadd_ps(centered, centered, v_one), v_zero),
            v_one,
        );
        let weight = _mm256_mul_ps(v_amt, mid);
        let nr = _mm256_min_ps(
            _mm256_max_ps(_mm256_fmadd_ps(weight, _mm256_sub_ps(dr, lr), dr), v_zero),
            max_c,
        );
        let ng = _mm256_min_ps(
            _mm256_max_ps(_mm256_fmadd_ps(weight, _mm256_sub_ps(dg, lg), dg), v_zero),
            max_c,
        );
        let nb = _mm256_min_ps(
            _mm256_max_ps(_mm256_fmadd_ps(weight, _mm256_sub_ps(db, lb), db), v_zero),
            max_c,
        );
        store_soa8_avx2(dp.add(off), nr, ng, nb, da);
    }

    let tail = chunks * 8;
    if tail < n_px {
        clarity_blend_row_scalar(
            &mut dst[tail * 4..n_px * 4],
            &low[tail * 4..n_px * 4],
            amount,
        );
    }
}

/// 融合导向滤波系数 `(mean_a, mean_b)` 的细节增强（Clarity / Texture）最终缩放行内核。
#[inline]
pub(crate) fn guided_detail_apply_ab_row(
    pixels: &mut [f32],
    luma: &[f32],
    mean_a: &[f32],
    mean_b: &[f32],
    amount: f32,
    midtone_weighted: bool,
) {
    debug_assert_eq!(pixels.len(), luma.len() * 4);
    debug_assert_eq!(luma.len(), mean_a.len());
    debug_assert_eq!(luma.len(), mean_b.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                guided_detail_apply_ab_row_avx2(
                    pixels,
                    luma,
                    mean_a,
                    mean_b,
                    amount,
                    midtone_weighted,
                );
            }
            return;
        }
    }
    guided_detail_apply_ab_row_scalar(pixels, luma, mean_a, mean_b, amount, midtone_weighted);
}

pub(super) fn guided_detail_apply_ab_row_scalar(
    pixels: &mut [f32],
    luma: &[f32],
    mean_a: &[f32],
    mean_b: &[f32],
    amount: f32,
    midtone_weighted: bool,
) {
    for (((px, &l), &ma), &mb) in pixels
        .chunks_exact_mut(4)
        .zip(luma.iter())
        .zip(mean_a.iter())
        .zip(mean_b.iter())
    {
        let alpha = px[3];
        if alpha <= 0.0 || l <= 0.0 {
            continue;
        }
        let b = ma * l + mb;
        let weight = if midtone_weighted {
            let centered = 2.0 * l.clamp(0.0, 1.0) - 1.0;
            (1.0 - centered * centered).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let new_luma = l + amount * (l - b) * weight;
        let scale = (new_luma / l).max(0.0);
        if (scale - 1.0).abs() <= 1e-6 {
            continue;
        }
        px[0] *= scale;
        px[1] *= scale;
        px[2] *= scale;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn guided_detail_apply_ab_row_avx2(
    pixels: &mut [f32],
    luma: &[f32],
    mean_a: &[f32],
    mean_b: &[f32],
    amount: f32,
    midtone_weighted: bool,
) {
    use std::arch::x86_64::*;
    let n = luma.len();
    let chunks = n / 8;
    let pp = pixels.as_mut_ptr();
    let lp = luma.as_ptr();
    let ap = mean_a.as_ptr();
    let bp = mean_b.as_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_amt = _mm256_set1_ps(amount);
    let v_eps = _mm256_set1_ps(1e-6);
    let v_abs_mask = _mm256_castsi256_ps(_mm256_set1_epi32(0x7FFF_FFFF_u32 as i32));

    for ci in 0..chunks {
        let p = pp.add(ci * 32);
        let (r, g, b, a) = load_soa8_avx2(p);
        let l = _mm256_loadu_ps(lp.add(ci * 8));
        let active = _mm256_and_ps(
            _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero),
            _mm256_cmp_ps::<_CMP_GT_OQ>(l, v_zero),
        );
        if _mm256_movemask_ps(active) == 0 {
            continue;
        }
        let ma = _mm256_loadu_ps(ap.add(ci * 8));
        let mb = _mm256_loadu_ps(bp.add(ci * 8));
        let bv = _mm256_fmadd_ps(ma, l, mb);
        let weight = if midtone_weighted {
            let cl = _mm256_min_ps(_mm256_max_ps(l, v_zero), v_one);
            let centered = _mm256_fmsub_ps(v_two, cl, v_one);
            _mm256_min_ps(
                _mm256_max_ps(_mm256_fnmadd_ps(centered, centered, v_one), v_zero),
                v_one,
            )
        } else {
            v_one
        };
        let new_luma = _mm256_fmadd_ps(_mm256_mul_ps(v_amt, _mm256_sub_ps(l, bv)), weight, l);
        let safe_l = _mm256_blendv_ps(v_one, l, active);
        let scale = _mm256_max_ps(_mm256_div_ps(new_luma, safe_l), v_zero);
        let diff = _mm256_and_ps(_mm256_sub_ps(scale, v_one), v_abs_mask);
        let changed = _mm256_and_ps(active, _mm256_cmp_ps::<_CMP_GT_OQ>(diff, v_eps));
        if _mm256_movemask_ps(changed) == 0 {
            continue;
        }
        let s = _mm256_blendv_ps(v_one, scale, changed);
        store_soa8_avx2(
            p,
            _mm256_mul_ps(r, s),
            _mm256_mul_ps(g, s),
            _mm256_mul_ps(b, s),
            a,
        );
    }

    let tail = chunks * 8;
    if tail < n {
        guided_detail_apply_ab_row_scalar(
            &mut pixels[tail * 4..],
            &luma[tail..],
            &mean_a[tail..],
            &mean_b[tail..],
            amount,
            midtone_weighted,
        );
    }
}

/// 浮雕高度图提取行内核（Alpha 或 RGB 均值，透明像素输出 `-1.0`）。
#[inline]
pub(crate) fn relief_extract_heights_row(src: &[f32], dst: &mut [f32], is_alpha_height: bool) {
    debug_assert_eq!(src.len(), dst.len() * 4);
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            unsafe {
                relief_extract_heights_row_avx2(src, dst, is_alpha_height);
            }
            return;
        }
    }
    relief_extract_heights_row_scalar(src, dst, is_alpha_height);
}

pub(super) fn relief_extract_heights_row_scalar(
    src: &[f32],
    dst: &mut [f32],
    is_alpha_height: bool,
) {
    if is_alpha_height {
        for (p, out) in src.chunks_exact(4).zip(dst.iter_mut()) {
            let a = p[3];
            *out = if a > 0.0 { a.clamp(0.0, 1.0) } else { -1.0 };
        }
    } else {
        for (p, out) in src.chunks_exact(4).zip(dst.iter_mut()) {
            *out = if p[3] > 0.0 {
                ((p[0] + p[1] + p[2]) * (1.0 / 3.0)).clamp(0.0, 1.0)
            } else {
                -1.0
            };
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn relief_extract_heights_row_avx2(src: &[f32], dst: &mut [f32], is_alpha_height: bool) {
    use std::arch::x86_64::*;
    let n_px = (src.len() / 4).min(dst.len());
    let chunks = n_px / 8;
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_neg1 = _mm256_set1_ps(-1.0);
    let v_third = _mm256_set1_ps(1.0 / 3.0);

    if is_alpha_height {
        for ci in 0..chunks {
            let (_, _, _, a) = load_soa8_avx2(sp.add(ci * 32));
            let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
            let clamped = _mm256_min_ps(_mm256_max_ps(a, v_zero), v_one);
            let out = _mm256_blendv_ps(v_neg1, clamped, active);
            _mm256_storeu_ps(dp.add(ci * 8), out);
        }
    } else {
        for ci in 0..chunks {
            let (r, g, b, a) = load_soa8_avx2(sp.add(ci * 32));
            let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
            let sum = _mm256_add_ps(_mm256_add_ps(r, g), b);
            let avg = _mm256_mul_ps(sum, v_third);
            let clamped = _mm256_min_ps(_mm256_max_ps(avg, v_zero), v_one);
            let out = _mm256_blendv_ps(v_neg1, clamped, active);
            _mm256_storeu_ps(dp.add(ci * 8), out);
        }
    }

    let tail = chunks * 8;
    if tail < n_px {
        relief_extract_heights_row_scalar(
            &src[tail * 4..n_px * 4],
            &mut dst[tail..n_px],
            is_alpha_height,
        );
    }
}

/// 逐位等价的 `f64` 前缀和差分转 `f32`（`dst[i] = ((hi[i] - lo[i]) * inv) as f32`）。
#[inline]
pub(crate) fn box_blur_diff_f64_to_f32(hi: &[f64], lo: &[f64], dst: &mut [f32], inv: f64) {
    let n = hi.len().min(lo.len()).min(dst.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            unsafe {
                box_blur_diff_f64_to_f32_avx2(&hi[..n], &lo[..n], &mut dst[..n], inv);
            }
            return;
        }
    }
    for i in 0..n {
        dst[i] = ((hi[i] - lo[i]) * inv) as f32;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn box_blur_diff_f64_to_f32_avx2(hi: &[f64], lo: &[f64], dst: &mut [f32], inv: f64) {
    use std::arch::x86_64::*;
    let n = dst.len();
    let hp = hi.as_ptr();
    let lp = lo.as_ptr();
    let dp = dst.as_mut_ptr();
    let v_inv = _mm256_set1_pd(inv);
    let mut i = 0usize;
    while i + 8 <= n {
        let d0 = _mm256_mul_pd(
            _mm256_sub_pd(_mm256_loadu_pd(hp.add(i)), _mm256_loadu_pd(lp.add(i))),
            v_inv,
        );
        let d1 = _mm256_mul_pd(
            _mm256_sub_pd(
                _mm256_loadu_pd(hp.add(i + 4)),
                _mm256_loadu_pd(lp.add(i + 4)),
            ),
            v_inv,
        );
        _mm_storeu_ps(dp.add(i), _mm256_cvtpd_ps(d0));
        _mm_storeu_ps(dp.add(i + 4), _mm256_cvtpd_ps(d1));
        i += 8;
    }
    while i + 4 <= n {
        let d0 = _mm256_mul_pd(
            _mm256_sub_pd(_mm256_loadu_pd(hp.add(i)), _mm256_loadu_pd(lp.add(i))),
            v_inv,
        );
        _mm_storeu_ps(dp.add(i), _mm256_cvtpd_ps(d0));
        i += 4;
    }
    while i < n {
        *dp.add(i) = ((*hp.add(i) - *lp.add(i)) * inv) as f32;
        i += 1;
    }
}

/// 逐位等价的 `f64` 垂直前缀和累加（`cur[i] = prev[i] + f64::from(src[i])`）。
#[inline]
pub(crate) fn box_blur_vert_accum_f64(prev: &[f64], src: &[f32], cur: &mut [f64]) {
    let n = prev.len().min(src.len()).min(cur.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            unsafe {
                box_blur_vert_accum_f64_avx2(&prev[..n], &src[..n], &mut cur[..n]);
            }
            return;
        }
    }
    for i in 0..n {
        cur[i] = prev[i] + f64::from(src[i]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn box_blur_vert_accum_f64_avx2(prev: &[f64], src: &[f32], cur: &mut [f64]) {
    use std::arch::x86_64::*;
    let n = cur.len();
    let pp = prev.as_ptr();
    let sp = src.as_ptr();
    let cp = cur.as_mut_ptr();
    let mut i = 0usize;
    while i + 8 <= n {
        let s0 = _mm256_cvtps_pd(_mm_loadu_ps(sp.add(i)));
        let s1 = _mm256_cvtps_pd(_mm_loadu_ps(sp.add(i + 4)));
        _mm256_storeu_pd(cp.add(i), _mm256_add_pd(_mm256_loadu_pd(pp.add(i)), s0));
        _mm256_storeu_pd(
            cp.add(i + 4),
            _mm256_add_pd(_mm256_loadu_pd(pp.add(i + 4)), s1),
        );
        i += 8;
    }
    while i + 4 <= n {
        let s0 = _mm256_cvtps_pd(_mm_loadu_ps(sp.add(i)));
        _mm256_storeu_pd(cp.add(i), _mm256_add_pd(_mm256_loadu_pd(pp.add(i)), s0));
        i += 4;
    }
    while i < n {
        *cp.add(i) = *pp.add(i) + f64::from(*sp.add(i));
        i += 1;
    }
}

/// 平面 8-bit 通道交织为 RGBA8（`a = None` 时自动填充 `255`）。
#[inline]
pub(crate) fn planar_rgba8_interleave(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: Option<&[u8]>,
    dst: &mut [u8],
) {
    let n = r.len().min(g.len()).min(b.len()).min(dst.len() / 4);
    let n = if let Some(alpha) = a {
        n.min(alpha.len())
    } else {
        n
    };
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("sse2") {
            // SAFETY: SSE2 verified by runtime feature detection.
            unsafe {
                planar_rgba8_interleave_sse2(
                    &r[..n],
                    &g[..n],
                    &b[..n],
                    a.map(|s| &s[..n]),
                    &mut dst[..n * 4],
                );
            }
            return;
        }
    }
    planar_rgba8_interleave_scalar(
        &r[..n],
        &g[..n],
        &b[..n],
        a.map(|s| &s[..n]),
        &mut dst[..n * 4],
    );
}

pub(super) fn planar_rgba8_interleave_scalar(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: Option<&[u8]>,
    dst: &mut [u8],
) {
    if let Some(alpha) = a {
        for i in 0..r.len() {
            let o = i * 4;
            dst[o] = r[i];
            dst[o + 1] = g[i];
            dst[o + 2] = b[i];
            dst[o + 3] = alpha[i];
        }
    } else {
        for i in 0..r.len() {
            let o = i * 4;
            dst[o] = r[i];
            dst[o + 1] = g[i];
            dst[o + 2] = b[i];
            dst[o + 3] = 255;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn planar_rgba8_interleave_sse2(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: Option<&[u8]>,
    dst: &mut [u8],
) {
    use std::arch::x86_64::*;
    let n = r.len();
    let rp = r.as_ptr();
    let gp = g.as_ptr();
    let bp = b.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0usize;

    if let Some(alpha) = a {
        let ap = alpha.as_ptr();
        while i + 16 <= n {
            let vr = _mm_loadu_si128(rp.add(i) as *const __m128i);
            let vg = _mm_loadu_si128(gp.add(i) as *const __m128i);
            let vb = _mm_loadu_si128(bp.add(i) as *const __m128i);
            let va = _mm_loadu_si128(ap.add(i) as *const __m128i);
            let rg_lo = _mm_unpacklo_epi8(vr, vg);
            let rg_hi = _mm_unpackhi_epi8(vr, vg);
            let ba_lo = _mm_unpacklo_epi8(vb, va);
            let ba_hi = _mm_unpackhi_epi8(vb, va);
            let out0 = _mm_unpacklo_epi16(rg_lo, ba_lo);
            let out1 = _mm_unpackhi_epi16(rg_lo, ba_lo);
            let out2 = _mm_unpacklo_epi16(rg_hi, ba_hi);
            let out3 = _mm_unpackhi_epi16(rg_hi, ba_hi);
            let d = dp.add(i * 4);
            _mm_storeu_si128(d as *mut __m128i, out0);
            _mm_storeu_si128(d.add(16) as *mut __m128i, out1);
            _mm_storeu_si128(d.add(32) as *mut __m128i, out2);
            _mm_storeu_si128(d.add(48) as *mut __m128i, out3);
            i += 16;
        }
    } else {
        let va = _mm_set1_epi8(-1i8);
        while i + 16 <= n {
            let vr = _mm_loadu_si128(rp.add(i) as *const __m128i);
            let vg = _mm_loadu_si128(gp.add(i) as *const __m128i);
            let vb = _mm_loadu_si128(bp.add(i) as *const __m128i);
            let rg_lo = _mm_unpacklo_epi8(vr, vg);
            let rg_hi = _mm_unpackhi_epi8(vr, vg);
            let ba_lo = _mm_unpacklo_epi8(vb, va);
            let ba_hi = _mm_unpackhi_epi8(vb, va);
            let out0 = _mm_unpacklo_epi16(rg_lo, ba_lo);
            let out1 = _mm_unpackhi_epi16(rg_lo, ba_lo);
            let out2 = _mm_unpacklo_epi16(rg_hi, ba_hi);
            let out3 = _mm_unpackhi_epi16(rg_hi, ba_hi);
            let d = dp.add(i * 4);
            _mm_storeu_si128(d as *mut __m128i, out0);
            _mm_storeu_si128(d.add(16) as *mut __m128i, out1);
            _mm_storeu_si128(d.add(32) as *mut __m128i, out2);
            _mm_storeu_si128(d.add(48) as *mut __m128i, out3);
            i += 16;
        }
    }

    if i < n {
        planar_rgba8_interleave_scalar(
            &r[i..],
            &g[i..],
            &b[i..],
            a.map(|s| &s[i..]),
            &mut dst[i * 4..],
        );
    }
}

/// RGBA8 交织缓冲拆分到独立平面（`r`, `g`, `b`, 可选 `a`），SSSE3 16 像素/步。
#[inline]
pub(crate) fn rgba8_deinterleave_planes(
    rgba: &[u8],
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    a: Option<&mut [u8]>,
) {
    let n = (rgba.len() / 4).min(r.len()).min(g.len()).min(b.len());
    let n = if let Some(ref alpha) = a {
        n.min(alpha.len())
    } else {
        n
    };
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("ssse3") {
            // SAFETY: SSSE3 verified by runtime feature detection.
            unsafe {
                rgba8_deinterleave_planes_ssse3(
                    &rgba[..n * 4],
                    &mut r[..n],
                    &mut g[..n],
                    &mut b[..n],
                    a.map(|s| &mut s[..n]),
                );
            }
            return;
        }
    }
    rgba8_deinterleave_planes_scalar(
        &rgba[..n * 4],
        &mut r[..n],
        &mut g[..n],
        &mut b[..n],
        a.map(|s| &mut s[..n]),
    );
}

pub(super) fn rgba8_deinterleave_planes_scalar(
    rgba: &[u8],
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    a: Option<&mut [u8]>,
) {
    let n = r.len();
    if let Some(alpha) = a {
        for i in 0..n {
            let o = i * 4;
            r[i] = rgba[o];
            g[i] = rgba[o + 1];
            b[i] = rgba[o + 2];
            alpha[i] = rgba[o + 3];
        }
    } else {
        for i in 0..n {
            let o = i * 4;
            r[i] = rgba[o];
            g[i] = rgba[o + 1];
            b[i] = rgba[o + 2];
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn rgba8_deinterleave_planes_ssse3(
    rgba: &[u8],
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    a: Option<&mut [u8]>,
) {
    use std::arch::x86_64::*;
    let n = r.len();
    let sp = rgba.as_ptr();
    let rp = r.as_mut_ptr();
    let gp = g.as_mut_ptr();
    let bp = b.as_mut_ptr();
    // Group each 16-byte chunk (4 RGBA pixels) as [R0..R3, G0..G3, B0..B3, A0..A3].
    let shuf = _mm_setr_epi8(0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15);
    let mut i = 0usize;

    if let Some(alpha) = a {
        let ap = alpha.as_mut_ptr();
        while i + 16 <= n {
            let p = sp.add(i * 4);
            let q0 = _mm_shuffle_epi8(_mm_loadu_si128(p as *const __m128i), shuf);
            let q1 = _mm_shuffle_epi8(_mm_loadu_si128(p.add(16) as *const __m128i), shuf);
            let q2 = _mm_shuffle_epi8(_mm_loadu_si128(p.add(32) as *const __m128i), shuf);
            let q3 = _mm_shuffle_epi8(_mm_loadu_si128(p.add(48) as *const __m128i), shuf);
            let rg01 = _mm_unpacklo_epi32(q0, q1);
            let rg23 = _mm_unpacklo_epi32(q2, q3);
            let ba01 = _mm_unpackhi_epi32(q0, q1);
            let ba23 = _mm_unpackhi_epi32(q2, q3);
            let vr = _mm_unpacklo_epi64(rg01, rg23);
            let vg = _mm_unpackhi_epi64(rg01, rg23);
            let vb = _mm_unpacklo_epi64(ba01, ba23);
            let va = _mm_unpackhi_epi64(ba01, ba23);
            _mm_storeu_si128(rp.add(i) as *mut __m128i, vr);
            _mm_storeu_si128(gp.add(i) as *mut __m128i, vg);
            _mm_storeu_si128(bp.add(i) as *mut __m128i, vb);
            _mm_storeu_si128(ap.add(i) as *mut __m128i, va);
            i += 16;
        }
        if i < n {
            rgba8_deinterleave_planes_scalar(
                &rgba[i * 4..],
                &mut r[i..],
                &mut g[i..],
                &mut b[i..],
                Some(&mut alpha[i..]),
            );
        }
    } else {
        while i + 16 <= n {
            let p = sp.add(i * 4);
            let q0 = _mm_shuffle_epi8(_mm_loadu_si128(p as *const __m128i), shuf);
            let q1 = _mm_shuffle_epi8(_mm_loadu_si128(p.add(16) as *const __m128i), shuf);
            let q2 = _mm_shuffle_epi8(_mm_loadu_si128(p.add(32) as *const __m128i), shuf);
            let q3 = _mm_shuffle_epi8(_mm_loadu_si128(p.add(48) as *const __m128i), shuf);
            let rg01 = _mm_unpacklo_epi32(q0, q1);
            let rg23 = _mm_unpacklo_epi32(q2, q3);
            let ba01 = _mm_unpackhi_epi32(q0, q1);
            let ba23 = _mm_unpackhi_epi32(q2, q3);
            let vr = _mm_unpacklo_epi64(rg01, rg23);
            let vg = _mm_unpackhi_epi64(rg01, rg23);
            let vb = _mm_unpacklo_epi64(ba01, ba23);
            _mm_storeu_si128(rp.add(i) as *mut __m128i, vr);
            _mm_storeu_si128(gp.add(i) as *mut __m128i, vg);
            _mm_storeu_si128(bp.add(i) as *mut __m128i, vb);
            i += 16;
        }
        if i < n {
            rgba8_deinterleave_planes_scalar(
                &rgba[i * 4..],
                &mut r[i..],
                &mut g[i..],
                &mut b[i..],
                None,
            );
        }
    }
}

/// RGB24 扩展为 RGBA8（alpha 固定填 `255`），SSSE3 16 像素/步。
#[inline]
pub(crate) fn rgb24_to_rgba8(src: &[u8], dst: &mut [u8]) {
    let n = (src.len() / 3).min(dst.len() / 4);
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("ssse3") {
            // SAFETY: SSSE3 verified by runtime feature detection.
            unsafe {
                rgb24_to_rgba8_ssse3(&src[..n * 3], &mut dst[..n * 4]);
            }
            return;
        }
    }
    rgb24_to_rgba8_scalar(&src[..n * 3], &mut dst[..n * 4]);
}

pub(super) fn rgb24_to_rgba8_scalar(src: &[u8], dst: &mut [u8]) {
    for (s, d) in src.chunks_exact(3).zip(dst.chunks_exact_mut(4)) {
        d[0] = s[0];
        d[1] = s[1];
        d[2] = s[2];
        d[3] = 255;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn rgb24_to_rgba8_ssse3(src: &[u8], dst: &mut [u8]) {
    use std::arch::x86_64::*;
    let n = dst.len() / 4;
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let shuf = _mm_setr_epi8(0, 1, 2, -1, 3, 4, 5, -1, 6, 7, 8, -1, 9, 10, 11, -1);
    let alpha = _mm_set1_epi32(0xFF00_0000_u32 as i32);
    let mut i = 0usize;
    // Read 16 bytes at sp + i*3 safely while i + 16 <= n (last read ends at (i+12)*3 + 16 = (i+16)*3 + 4;
    // guard with i + 18 <= n so every 16-byte load stays strictly in-bounds).
    while i + 18 <= n {
        let s = sp.add(i * 3);
        let d = dp.add(i * 4);
        let v0 = _mm_or_si128(
            _mm_shuffle_epi8(_mm_loadu_si128(s as *const __m128i), shuf),
            alpha,
        );
        let v1 = _mm_or_si128(
            _mm_shuffle_epi8(_mm_loadu_si128(s.add(12) as *const __m128i), shuf),
            alpha,
        );
        let v2 = _mm_or_si128(
            _mm_shuffle_epi8(_mm_loadu_si128(s.add(24) as *const __m128i), shuf),
            alpha,
        );
        let v3 = _mm_or_si128(
            _mm_shuffle_epi8(_mm_loadu_si128(s.add(36) as *const __m128i), shuf),
            alpha,
        );
        _mm_storeu_si128(d as *mut __m128i, v0);
        _mm_storeu_si128(d.add(16) as *mut __m128i, v1);
        _mm_storeu_si128(d.add(32) as *mut __m128i, v2);
        _mm_storeu_si128(d.add(48) as *mut __m128i, v3);
        i += 16;
    }
    if i < n {
        rgb24_to_rgba8_scalar(&src[i * 3..], &mut dst[i * 4..]);
    }
}

/// 灰度 L8 扩展为 RGBA8（`[g, g, g, 255]`），SSE2 16 像素/步。
#[inline]
pub(crate) fn l8_to_rgba8(src: &[u8], dst: &mut [u8]) {
    planar_rgba8_interleave(src, src, src, None, dst);
}

/// 对 premultiplied RGBA f32 切片求和（4 通道累加），AVX2 2 像素/步。
#[inline]
pub(crate) fn sum_rgba_f32_slice(slice: &[f32]) -> [f32; 4] {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            return unsafe { sum_rgba_f32_slice_avx2(slice) };
        }
    }
    sum_rgba_f32_slice_scalar(slice)
}

pub(super) fn sum_rgba_f32_slice_scalar(slice: &[f32]) -> [f32; 4] {
    let mut acc = [0.0f32; 4];
    for px in slice.chunks_exact(4) {
        acc[0] += px[0];
        acc[1] += px[1];
        acc[2] += px[2];
        acc[3] += px[3];
    }
    acc
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn sum_rgba_f32_slice_avx2(slice: &[f32]) -> [f32; 4] {
    use std::arch::x86_64::*;
    let n = slice.len() / 4;
    let p = slice.as_ptr();
    let mut acc0 = _mm256_setzero_ps();
    let mut acc1 = _mm256_setzero_ps();
    let mut i = 0usize;
    while i + 4 <= n {
        acc0 = _mm256_add_ps(acc0, _mm256_loadu_ps(p.add(i * 4)));
        acc1 = _mm256_add_ps(acc1, _mm256_loadu_ps(p.add((i + 2) * 4)));
        i += 4;
    }
    while i + 2 <= n {
        acc0 = _mm256_add_ps(acc0, _mm256_loadu_ps(p.add(i * 4)));
        i += 2;
    }
    let sum256 = _mm256_add_ps(acc0, acc1);
    let lo = _mm256_castps256_ps128(sum256);
    let hi = _mm256_extractf128_ps::<1>(sum256);
    let mut sum128 = _mm_add_ps(lo, hi);
    if i < n {
        sum128 = _mm_add_ps(sum128, _mm_loadu_ps(p.add(i * 4)));
    }
    let mut out = [0.0f32; 4];
    _mm_storeu_ps(out.as_mut_ptr(), sum128);
    out
}

/// 3×3 拉普拉斯微对比度行求和：`sum_{x=1..w-1} |prev[x] + curr[x-1] + curr[x+1] + next[x] - 4*curr[x]|`。
#[inline]
pub(crate) fn micro_contrast_row_sum(row_prev: &[f32], row_curr: &[f32], row_next: &[f32]) -> f64 {
    let w = row_curr.len().min(row_prev.len()).min(row_next.len());
    if w < 3 {
        return 0.0;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection; w >= 3 checked above.
            return unsafe { micro_contrast_row_sum_avx2(row_prev, row_curr, row_next, w) };
        }
    }
    micro_contrast_row_sum_scalar(row_prev, row_curr, row_next, w)
}

pub(super) fn micro_contrast_row_sum_scalar(
    row_prev: &[f32],
    row_curr: &[f32],
    row_next: &[f32],
    w: usize,
) -> f64 {
    let mut sum = 0.0f64;
    for x in 1..w - 1 {
        let lap = row_prev[x] + row_curr[x - 1] + row_curr[x + 1] + row_next[x] - 4.0 * row_curr[x];
        sum += f64::from(lap.abs());
    }
    sum
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn micro_contrast_row_sum_avx2(
    row_prev: &[f32],
    row_curr: &[f32],
    row_next: &[f32],
    w: usize,
) -> f64 {
    use std::arch::x86_64::*;
    let p_prev = row_prev.as_ptr();
    let p_curr = row_curr.as_ptr();
    let p_next = row_next.as_ptr();
    let v_four = _mm256_set1_ps(4.0);
    let sign_mask = _mm256_set1_ps(-0.0);
    let mut acc0 = _mm256_setzero_pd();
    let mut acc1 = _mm256_setzero_pd();
    let end = w - 1;
    let mut x = 1usize;
    while x + 8 <= end {
        let vp = _mm256_loadu_ps(p_prev.add(x));
        let vl = _mm256_loadu_ps(p_curr.add(x - 1));
        let vc = _mm256_loadu_ps(p_curr.add(x));
        let vr = _mm256_loadu_ps(p_curr.add(x + 1));
        let vn = _mm256_loadu_ps(p_next.add(x));
        let nb = _mm256_add_ps(_mm256_add_ps(vp, vl), _mm256_add_ps(vr, vn));
        let lap = _mm256_sub_ps(nb, _mm256_mul_ps(v_four, vc));
        let abs_lap = _mm256_andnot_ps(sign_mask, lap);
        let lo = _mm256_cvtps_pd(_mm256_castps256_ps128(abs_lap));
        let hi = _mm256_cvtps_pd(_mm256_extractf128_ps::<1>(abs_lap));
        acc0 = _mm256_add_pd(acc0, lo);
        acc1 = _mm256_add_pd(acc1, hi);
        x += 8;
    }
    let total = _mm256_add_pd(acc0, acc1);
    let mut tmp = [0.0f64; 4];
    _mm256_storeu_pd(tmp.as_mut_ptr(), total);
    let mut sum = (tmp[0] + tmp[1]) + (tmp[2] + tmp[3]);
    while x < end {
        let lap = *p_prev.add(x) + *p_curr.add(x - 1) + *p_curr.add(x + 1) + *p_next.add(x)
            - 4.0 * *p_curr.add(x);
        sum += f64::from(lap.abs());
        x += 1;
    }
    sum
}

/// 2D 积分图单行累加：`dst[x] = prev[x] + prefix_sum(src[0..=x])`（`f32 -> f64`）。
#[inline]
pub(crate) fn sat_accum_row_f32_to_f64(src: &[f32], prev: &[f64], dst: &mut [f64]) {
    let w = src.len().min(prev.len()).min(dst.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            unsafe { sat_accum_row_f32_to_f64_avx2(src, prev, dst, w) };
            return;
        }
    }
    sat_accum_row_f32_to_f64_scalar(src, prev, dst, w);
}

pub(super) fn sat_accum_row_f32_to_f64_scalar(
    src: &[f32],
    prev: &[f64],
    dst: &mut [f64],
    w: usize,
) {
    let mut row_acc = 0.0f64;
    for x in 0..w {
        row_acc += f64::from(src[x]);
        dst[x] = prev[x] + row_acc;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn sat_accum_row_f32_to_f64_avx2(src: &[f32], prev: &[f64], dst: &mut [f64], w: usize) {
    use std::arch::x86_64::*;
    let ps = src.as_ptr();
    let pp = prev.as_ptr();
    let pd = dst.as_mut_ptr();
    let zero = _mm256_setzero_pd();
    let mut carry = _mm256_setzero_pd();
    let mut x = 0usize;
    while x + 4 <= w {
        // v = [a, b, c, d]
        let v = _mm256_cvtps_pd(_mm_loadu_ps(ps.add(x)));
        // shift within 128-bit lanes: [0, a, 0, c]
        let s1 = _mm256_unpacklo_pd(zero, v);
        // t1 = [a, a+b, c, c+d]
        let t1 = _mm256_add_pd(v, s1);
        // broadcast lane 1 (a+b) into upper 128-bit lane: [0, 0, a+b, a+b]
        let lo128 = _mm256_castpd256_pd128(t1);
        let ab = _mm_unpackhi_pd(lo128, lo128);
        let s2 = _mm256_insertf128_pd::<1>(zero, ab);
        // local_prefix = [a, a+b, a+b+c, a+b+c+d]
        let local_prefix = _mm256_add_pd(t1, s2);
        let row_prefix = _mm256_add_pd(carry, local_prefix);
        let out = _mm256_add_pd(_mm256_loadu_pd(pp.add(x)), row_prefix);
        _mm256_storeu_pd(pd.add(x), out);
        // broadcast lane 3 of row_prefix as next carry
        let hi128 = _mm256_extractf128_pd::<1>(row_prefix);
        let sum_all = _mm_unpackhi_pd(hi128, hi128);
        carry = _mm256_insertf128_pd::<1>(_mm256_castpd128_pd256(sum_all), sum_all);
        x += 4;
    }
    let mut row_acc = _mm_cvtsd_f64(_mm256_castpd256_pd128(carry));
    while x < w {
        row_acc += f64::from(*ps.add(x));
        *pd.add(x) = *pp.add(x) + row_acc;
        x += 1;
    }
}

/// 高频能量比单行累加（半径 1 与半径 4 积分图差分平方和），AVX2+FMA 4 像素/步。
#[inline]
pub(crate) fn hf_ratio_row_energies(
    luma_row: &[f32],
    r1_top: &[f64],
    r1_bot: &[f64],
    r4_top: &[f64],
    r4_bot: &[f64],
) -> (f64, f64) {
    let w = luma_row.len();
    if w < 9 {
        return (0.0, 0.0);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2+FMA verified; caller guarantees r*_top/bot have length >= w + 1.
            if r1_top.len() > w && r1_bot.len() > w && r4_top.len() > w && r4_bot.len() > w {
                return unsafe {
                    hf_ratio_row_energies_avx2(luma_row, r1_top, r1_bot, r4_top, r4_bot, w)
                };
            }
        }
    }
    hf_ratio_row_energies_scalar(luma_row, r1_top, r1_bot, r4_top, r4_bot, w)
}

pub(super) fn hf_ratio_row_energies_scalar(
    luma_row: &[f32],
    r1_top: &[f64],
    r1_bot: &[f64],
    r4_top: &[f64],
    r4_bot: &[f64],
    w: usize,
) -> (f64, f64) {
    let inv_9 = 1.0 / 9.0;
    let inv_81 = 1.0 / 81.0;
    let mut e1 = 0.0f64;
    let mut e4 = 0.0f64;
    for x in 4..w - 4 {
        let center = f64::from(luma_row[x]);
        let mean1 = (r1_bot[x + 2] - r1_top[x + 2] - r1_bot[x - 1] + r1_top[x - 1]) * inv_9;
        let mean4 = (r4_bot[x + 5] - r4_top[x + 5] - r4_bot[x - 4] + r4_top[x - 4]) * inv_81;
        let hp1 = center - mean1;
        let hp4 = center - mean4;
        e1 += hp1 * hp1;
        e4 += hp4 * hp4;
    }
    (e1, e4)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn hf_ratio_row_energies_avx2(
    luma_row: &[f32],
    r1_top: &[f64],
    r1_bot: &[f64],
    r4_top: &[f64],
    r4_bot: &[f64],
    w: usize,
) -> (f64, f64) {
    use std::arch::x86_64::*;
    let pl = luma_row.as_ptr();
    let p1t = r1_top.as_ptr();
    let p1b = r1_bot.as_ptr();
    let p4t = r4_top.as_ptr();
    let p4b = r4_bot.as_ptr();
    let inv_9 = _mm256_set1_pd(1.0 / 9.0);
    let inv_81 = _mm256_set1_pd(1.0 / 81.0);
    let mut acc1 = _mm256_setzero_pd();
    let mut acc4 = _mm256_setzero_pd();
    let end = w - 4;
    let mut x = 4usize;
    while x + 4 <= end {
        let center = _mm256_cvtps_pd(_mm_loadu_ps(pl.add(x)));
        let s1 = _mm256_add_pd(
            _mm256_sub_pd(
                _mm256_sub_pd(
                    _mm256_loadu_pd(p1b.add(x + 2)),
                    _mm256_loadu_pd(p1t.add(x + 2)),
                ),
                _mm256_loadu_pd(p1b.add(x - 1)),
            ),
            _mm256_loadu_pd(p1t.add(x - 1)),
        );
        let mean1 = _mm256_mul_pd(s1, inv_9);
        let hp1 = _mm256_sub_pd(center, mean1);
        acc1 = _mm256_fmadd_pd(hp1, hp1, acc1);

        let s4 = _mm256_add_pd(
            _mm256_sub_pd(
                _mm256_sub_pd(
                    _mm256_loadu_pd(p4b.add(x + 5)),
                    _mm256_loadu_pd(p4t.add(x + 5)),
                ),
                _mm256_loadu_pd(p4b.add(x - 4)),
            ),
            _mm256_loadu_pd(p4t.add(x - 4)),
        );
        let mean4 = _mm256_mul_pd(s4, inv_81);
        let hp4 = _mm256_sub_pd(center, mean4);
        acc4 = _mm256_fmadd_pd(hp4, hp4, acc4);
        x += 4;
    }
    let mut t1 = [0.0f64; 4];
    let mut t4 = [0.0f64; 4];
    _mm256_storeu_pd(t1.as_mut_ptr(), acc1);
    _mm256_storeu_pd(t4.as_mut_ptr(), acc4);
    let mut e1 = (t1[0] + t1[1]) + (t1[2] + t1[3]);
    let mut e4 = (t4[0] + t4[1]) + (t4[2] + t4[3]);
    let inv_9_s = 1.0 / 9.0;
    let inv_81_s = 1.0 / 81.0;
    while x < end {
        let center = f64::from(*pl.add(x));
        let mean1 =
            (*p1b.add(x + 2) - *p1t.add(x + 2) - *p1b.add(x - 1) + *p1t.add(x - 1)) * inv_9_s;
        let mean4 =
            (*p4b.add(x + 5) - *p4t.add(x + 5) - *p4b.add(x - 4) + *p4t.add(x - 4)) * inv_81_s;
        let hp1 = center - mean1;
        let hp4 = center - mean4;
        e1 += hp1 * hp1;
        e4 += hp4 * hp4;
        x += 1;
    }
    (e1, e4)
}
