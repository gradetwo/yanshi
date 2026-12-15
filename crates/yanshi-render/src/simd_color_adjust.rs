#[allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// AVX2+FMA 8-pixel SoA sRGB & color-grading row kernels
// ---------------------------------------------------------------------------

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn transpose4_sse_shared(
    p0: std::arch::x86_64::__m128,
    p1: std::arch::x86_64::__m128,
    p2: std::arch::x86_64::__m128,
    p3: std::arch::x86_64::__m128,
) -> (
    std::arch::x86_64::__m128,
    std::arch::x86_64::__m128,
    std::arch::x86_64::__m128,
    std::arch::x86_64::__m128,
) {
    use std::arch::x86_64::*;
    let t0 = _mm_unpacklo_ps(p0, p1);
    let t1 = _mm_unpacklo_ps(p2, p3);
    let t2 = _mm_unpackhi_ps(p0, p1);
    let t3 = _mm_unpackhi_ps(p2, p3);
    (
        _mm_movelh_ps(t0, t1),
        _mm_movehl_ps(t1, t0),
        _mm_movelh_ps(t2, t3),
        _mm_movehl_ps(t3, t2),
    )
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
pub(super) unsafe fn load_soa8_avx2(
    ptr: *const f32,
) -> (
    std::arch::x86_64::__m256,
    std::arch::x86_64::__m256,
    std::arch::x86_64::__m256,
    std::arch::x86_64::__m256,
) {
    use std::arch::x86_64::*;
    let (r0, g0, b0, a0) = transpose4_sse_shared(
        _mm_loadu_ps(ptr),
        _mm_loadu_ps(ptr.add(4)),
        _mm_loadu_ps(ptr.add(8)),
        _mm_loadu_ps(ptr.add(12)),
    );
    let (r1, g1, b1, a1) = transpose4_sse_shared(
        _mm_loadu_ps(ptr.add(16)),
        _mm_loadu_ps(ptr.add(20)),
        _mm_loadu_ps(ptr.add(24)),
        _mm_loadu_ps(ptr.add(28)),
    );
    (
        _mm256_insertf128_ps(_mm256_castps128_ps256(r0), r1, 1),
        _mm256_insertf128_ps(_mm256_castps128_ps256(g0), g1, 1),
        _mm256_insertf128_ps(_mm256_castps128_ps256(b0), b1, 1),
        _mm256_insertf128_ps(_mm256_castps128_ps256(a0), a1, 1),
    )
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
pub(super) unsafe fn store_soa8_avx2(
    ptr: *mut f32,
    r: std::arch::x86_64::__m256,
    g: std::arch::x86_64::__m256,
    b: std::arch::x86_64::__m256,
    a: std::arch::x86_64::__m256,
) {
    use std::arch::x86_64::*;
    let (p0, p1, p2, p3) = transpose4_sse_shared(
        _mm256_castps256_ps128(r),
        _mm256_castps256_ps128(g),
        _mm256_castps256_ps128(b),
        _mm256_castps256_ps128(a),
    );
    _mm_storeu_ps(ptr, p0);
    _mm_storeu_ps(ptr.add(4), p1);
    _mm_storeu_ps(ptr.add(8), p2);
    _mm_storeu_ps(ptr.add(12), p3);
    let (p4, p5, p6, p7) = transpose4_sse_shared(
        _mm256_extractf128_ps(r, 1),
        _mm256_extractf128_ps(g, 1),
        _mm256_extractf128_ps(b, 1),
        _mm256_extractf128_ps(a, 1),
    );
    _mm_storeu_ps(ptr.add(16), p4);
    _mm_storeu_ps(ptr.add(20), p5);
    _mm_storeu_ps(ptr.add(24), p6);
    _mm_storeu_ps(ptr.add(28), p7);
}

/// 8-lane AVX2+FMA sRGB encode for inputs guaranteed in `[0, 1]`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn srgb_encode_unit_avx2(v: std::arch::x86_64::__m256) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let lin = _mm256_mul_ps(v, _mm256_set1_ps(12.92));
    let sv = _mm256_sqrt_ps(v);
    let t = _mm256_sqrt_ps(sv);
    // Estrin's scheme: t^2 = sv, t^4 = v — cuts 7-FMA serial chain to 3-level parallel tree.
    let q0 = _mm256_fmadd_ps(
        _mm256_set1_ps(0.125_506_09),
        t,
        _mm256_set1_ps(-0.058_581_68),
    );
    let q1 = _mm256_fmadd_ps(_mm256_set1_ps(-1.120_849_3), t, _mm256_set1_ps(1.450_242));
    let q2 = _mm256_fmadd_ps(_mm256_set1_ps(-0.833_786_55), t, _mm256_set1_ps(1.146_515));
    let q3 = _mm256_fmadd_ps(
        _mm256_set1_ps(-0.067_992_26),
        t,
        _mm256_set1_ps(0.358_946_38),
    );
    let r0 = _mm256_fmadd_ps(q1, sv, q0);
    let r1 = _mm256_fmadd_ps(q3, sv, q2);
    let p = _mm256_fmadd_ps(r1, v, r0);
    let le_lin = _mm256_cmp_ps::<_CMP_LE_OQ>(v, _mm256_set1_ps(0.003_130_8));
    let res = _mm256_blendv_ps(p, lin, le_lin);
    let v_one = _mm256_set1_ps(1.0);
    let eq_one = _mm256_cmp_ps::<_CMP_EQ_OQ>(v, v_one);
    _mm256_blendv_ps(res, v_one, eq_one)
}

/// 8-lane AVX2+FMA sRGB decode for inputs guaranteed in `[0, 1]`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn srgb_decode_unit_avx2(v: std::arch::x86_64::__m256) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let lin = _mm256_mul_ps(v, _mm256_set1_ps(1.0 / 12.92));
    let u = _mm256_mul_ps(
        _mm256_add_ps(v, _mm256_set1_ps(0.055)),
        _mm256_set1_ps(1.0 / 1.055),
    );
    let su = _mm256_sqrt_ps(u);
    let t = _mm256_sqrt_ps(su);
    // Estrin's scheme: t^2 = su, t^4 = u.
    let q0 = _mm256_fmadd_ps(
        _mm256_set1_ps(0.256_027_37),
        t,
        _mm256_set1_ps(-0.014_267_676_5),
    );
    let q1 = _mm256_fmadd_ps(
        _mm256_set1_ps(-0.386_835_16),
        t,
        _mm256_set1_ps(1.024_366_9),
    );
    let q2 = _mm256_fmadd_ps(
        _mm256_set1_ps(-0.027_101_511),
        t,
        _mm256_set1_ps(0.147_810_01),
    );
    let r0 = _mm256_fmadd_ps(q1, su, q0);
    let p = _mm256_fmadd_ps(q2, u, r0);
    let poly = _mm256_mul_ps(_mm256_mul_ps(u, u), p);
    let le_lin = _mm256_cmp_ps::<_CMP_LE_OQ>(v, _mm256_set1_ps(0.040_45));
    let res = _mm256_blendv_ps(poly, lin, le_lin);
    let v_one = _mm256_set1_ps(1.0);
    let eq_one = _mm256_cmp_ps::<_CMP_EQ_OQ>(v, v_one);
    _mm256_blendv_ps(res, v_one, eq_one)
}

#[cfg(target_arch = "x86_64")]
#[cold]
#[inline(never)]
#[target_feature(enable = "avx2")]
unsafe fn patch_oob_srgb_encode_avx2(
    v: std::arch::x86_64::__m256,
    res: std::arch::x86_64::__m256,
    mut oob_mask: u32,
) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let mut vin = [0.0f32; 8];
    let mut vout = [0.0f32; 8];
    _mm256_storeu_ps(vin.as_mut_ptr(), v);
    _mm256_storeu_ps(vout.as_mut_ptr(), res);
    while oob_mask != 0 {
        let idx = oob_mask.trailing_zeros() as usize;
        vout[idx] = crate::color::srgb_encode_extended_fast(vin[idx]);
        oob_mask &= oob_mask - 1;
    }
    _mm256_loadu_ps(vout.as_ptr())
}

#[cfg(target_arch = "x86_64")]
#[cold]
#[inline(never)]
#[target_feature(enable = "avx2")]
unsafe fn patch_oob_srgb_decode_avx2(
    v: std::arch::x86_64::__m256,
    res: std::arch::x86_64::__m256,
    mut oob_mask: u32,
) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let mut vin = [0.0f32; 8];
    let mut vout = [0.0f32; 8];
    _mm256_storeu_ps(vin.as_mut_ptr(), v);
    _mm256_storeu_ps(vout.as_mut_ptr(), res);
    while oob_mask != 0 {
        let idx = oob_mask.trailing_zeros() as usize;
        vout[idx] = crate::color::srgb_decode_extended_fast(vin[idx]);
        oob_mask &= oob_mask - 1;
    }
    _mm256_loadu_ps(vout.as_ptr())
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline(never)]
unsafe fn srgb_encode_extended_slow_avx2(
    v: std::arch::x86_64::__m256,
) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let sign_mask = _mm256_set1_ps(-0.0);
    let sign = _mm256_and_ps(v, sign_mask);
    let av = _mm256_andnot_ps(sign_mask, v);
    let v_one = _mm256_set1_ps(1.0);
    let v_max = _mm256_set1_ps(2.5);
    let in_ext = _mm256_cmp_ps::<_CMP_LE_OQ>(av, v_max);
    let mask = _mm256_movemask_ps(in_ext) as u32;

    let unit_val = srgb_encode_unit_avx2(_mm256_min_ps(av, v_one));
    let hi_in = _mm256_min_ps(_mm256_max_ps(av, v_one), v_max);
    let t = _mm256_sqrt_ps(_mm256_sqrt_ps(hi_in));
    let mut p = _mm256_set1_ps(-0.006_786_888);
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(0.054_752_186));
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(-0.216_148_53));
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(0.973_905_6));
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(0.273_893_54));
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(-0.079_615_92));

    let gt_one = _mm256_cmp_ps::<_CMP_GT_OQ>(av, v_one);
    let mag = _mm256_blendv_ps(unit_val, p, gt_one);
    let res = _mm256_or_ps(mag, sign);
    if mask == 0xFF {
        res
    } else {
        patch_oob_srgb_encode_avx2(v, res, (!mask) & 0xFF)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline(never)]
unsafe fn srgb_decode_extended_slow_avx2(
    v: std::arch::x86_64::__m256,
) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let sign_mask = _mm256_set1_ps(-0.0);
    let sign = _mm256_and_ps(v, sign_mask);
    let av = _mm256_andnot_ps(sign_mask, v);
    let v_one = _mm256_set1_ps(1.0);
    let v_max = _mm256_set1_ps(2.5);
    let in_ext = _mm256_cmp_ps::<_CMP_LE_OQ>(av, v_max);
    let mask = _mm256_movemask_ps(in_ext) as u32;

    let unit_val = srgb_decode_unit_avx2(_mm256_min_ps(av, v_one));
    let hi_in = _mm256_min_ps(_mm256_max_ps(av, v_one), v_max);
    let u = _mm256_mul_ps(
        _mm256_add_ps(hi_in, _mm256_set1_ps(0.055)),
        _mm256_set1_ps(1.0 / 1.055),
    );
    let t = _mm256_sqrt_ps(_mm256_sqrt_ps(u));
    let mut p = _mm256_set1_ps(-0.007_251_787);
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(0.057_761_11));
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(-0.222_415_12));
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(0.873_190_16));
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(0.326_079_64));
    p = _mm256_fmadd_ps(p, t, _mm256_set1_ps(-0.027_364_016));
    let hi_val = _mm256_mul_ps(_mm256_mul_ps(u, u), p);

    let gt_one = _mm256_cmp_ps::<_CMP_GT_OQ>(av, v_one);
    let mag = _mm256_blendv_ps(unit_val, hi_val, gt_one);
    let res = _mm256_or_ps(mag, sign);
    if mask == 0xFF {
        res
    } else {
        patch_oob_srgb_decode_avx2(v, res, (!mask) & 0xFF)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn srgb_encode_extended_avx2(v: std::arch::x86_64::__m256) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let in_range = _mm256_and_ps(
        _mm256_cmp_ps::<_CMP_GE_OQ>(v, v_zero),
        _mm256_cmp_ps::<_CMP_LE_OQ>(v, v_one),
    );
    if _mm256_movemask_ps(in_range) == 0xFF {
        srgb_encode_unit_avx2(v)
    } else {
        srgb_encode_extended_slow_avx2(v)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn srgb_decode_extended_avx2(v: std::arch::x86_64::__m256) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let in_range = _mm256_and_ps(
        _mm256_cmp_ps::<_CMP_GE_OQ>(v, v_zero),
        _mm256_cmp_ps::<_CMP_LE_OQ>(v, v_one),
    );
    if _mm256_movemask_ps(in_range) == 0xFF {
        srgb_decode_unit_avx2(v)
    } else {
        srgb_decode_extended_slow_avx2(v)
    }
}

/// Shadows/highlights adjustment across a premultiplied RGBA f32 slice.
pub fn shadows_highlights_row(pixels: &mut [f32], shadows: f32, highlights: f32) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                shadows_highlights_row_avx2(pixels, shadows, highlights);
            }
            return;
        }
    }
    shadows_highlights_row_scalar(pixels, shadows, highlights);
}

#[inline]
pub(super) fn shadows_highlights_pixel_scalar(color: &mut [f32; 3], shadows: f32, highlights: f32) {
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    let toward = |amount: f32, weight: f32, value: f32| -> f32 {
        let room = if amount >= 0.0 { 1.0 - value } else { value };
        amount * weight * room * 0.5
    };
    let mut display = srgb_encode_rgb_fast([
        color[0].clamp(0.0, 1.0),
        color[1].clamp(0.0, 1.0),
        color[2].clamp(0.0, 1.0),
    ]);
    let luma = (LUMA[0] * display[0] + LUMA[1] * display[1] + LUMA[2] * display[2]).clamp(0.0, 1.0);
    let shadow_weight = (1.0 - luma) * (1.0 - luma);
    let highlight_weight = luma * luma;
    let target_luma =
        (luma + toward(shadows, shadow_weight, luma) + toward(highlights, highlight_weight, luma))
            .clamp(0.0, 1.0);
    if luma > 0.0 {
        let ratio = target_luma / luma;
        let knee_gap = if ratio <= 1.5 {
            ratio
        } else {
            let excess = ratio - 1.5;
            1.5 + (excess * 0.7) / (excess + 0.7)
        };
        let magenta = (display[0] - display[1]).min(display[2] - display[1]);
        let gap = if knee_gap <= 1.0 || magenta <= 0.0 {
            knee_gap
        } else {
            let x = magenta * 200.0;
            1.0 + (knee_gap - 1.0) / (1.0 + x * x)
        };
        display[0] = (target_luma + (display[0] - luma) * gap).clamp(0.0, 1.0);
        display[1] = (target_luma + (display[1] - luma) * gap).clamp(0.0, 1.0);
        display[2] = (target_luma + (display[2] - luma) * gap).clamp(0.0, 1.0);
    } else {
        for value in display.iter_mut() {
            let current = *value;
            let mut next = current + toward(shadows, shadow_weight, current);
            next += toward(highlights, highlight_weight, current);
            *value = next.clamp(0.0, 1.0);
        }
    }
    *color = srgb_decode_rgb_fast(display);
}

pub(super) fn shadows_highlights_row_scalar(pixels: &mut [f32], shadows: f32, highlights: f32) {
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        if alpha == 1.0 {
            let mut color = [p[0], p[1], p[2]];
            shadows_highlights_pixel_scalar(&mut color, shadows, highlights);
            p[0] = color[0];
            p[1] = color[1];
            p[2] = color[2];
        } else {
            let inv_a = 1.0 / alpha;
            let mut color = [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a];
            shadows_highlights_pixel_scalar(&mut color, shadows, highlights);
            p[0] = color[0] * alpha;
            p[1] = color[1] * alpha;
            p[2] = color[2] * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn shadows_highlights_row_avx2(pixels: &mut [f32], shadows: f32, highlights: f32) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_lr = _mm256_set1_ps(0.2126);
    let v_lg = _mm256_set1_ps(0.7152);
    let v_lb = _mm256_set1_ps(0.0722);
    let v_sh_half = _mm256_set1_ps(shadows * 0.5);
    let v_hi_half = _mm256_set1_ps(highlights * 0.5);
    let sh_pos = shadows >= 0.0;
    let hi_pos = highlights >= 0.0;
    let v_knee_r0 = _mm256_set1_ps(1.5);
    let v_knee_span = _mm256_set1_ps(0.7);
    let v_mag_inv = _mm256_set1_ps(200.0);

    for ci in 0..chunks {
        let p = ptr.add(ci * 32);
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(p);
        let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
        let active_mask = _mm256_movemask_ps(active);
        if active_mask == 0 {
            continue;
        }
        let eq_one = _mm256_cmp_ps::<_CMP_EQ_OQ>(a, v_one);
        let all_opaque = _mm256_movemask_ps(eq_one) == 0xFF;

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

        let cr = _mm256_min_ps(_mm256_max_ps(sr, v_zero), v_one);
        let cg = _mm256_min_ps(_mm256_max_ps(sg, v_zero), v_one);
        let cb = _mm256_min_ps(_mm256_max_ps(sb, v_zero), v_one);

        let d0 = srgb_encode_unit_avx2(cr);
        let d1 = srgb_encode_unit_avx2(cg);
        let d2 = srgb_encode_unit_avx2(cb);

        let luma_raw =
            _mm256_fmadd_ps(v_lb, d2, _mm256_fmadd_ps(v_lg, d1, _mm256_mul_ps(v_lr, d0)));
        let luma = _mm256_min_ps(_mm256_max_ps(luma_raw, v_zero), v_one);
        let inv_luma = _mm256_sub_ps(v_one, luma);
        let sw = _mm256_mul_ps(inv_luma, inv_luma);
        let hw = _mm256_mul_ps(luma, luma);

        let sh_room = if sh_pos { inv_luma } else { luma };
        let hi_room = if hi_pos { inv_luma } else { luma };
        let t_luma = _mm256_fmadd_ps(
            _mm256_mul_ps(v_hi_half, hw),
            hi_room,
            _mm256_fmadd_ps(_mm256_mul_ps(v_sh_half, sw), sh_room, luma),
        );
        let target_luma = _mm256_min_ps(_mm256_max_ps(t_luma, v_zero), v_one);

        let luma_pos = _mm256_cmp_ps::<_CMP_GT_OQ>(luma, v_zero);
        let safe_luma = _mm256_blendv_ps(v_one, luma, luma_pos);
        let ratio = _mm256_div_ps(target_luma, safe_luma);

        let over_knee = _mm256_cmp_ps::<_CMP_GT_OQ>(ratio, v_knee_r0);
        let knee_gap = if _mm256_movemask_ps(over_knee) != 0 {
            let excess = _mm256_max_ps(_mm256_sub_ps(ratio, v_knee_r0), v_zero);
            let knee = _mm256_add_ps(
                v_knee_r0,
                _mm256_div_ps(
                    _mm256_mul_ps(excess, v_knee_span),
                    _mm256_add_ps(excess, v_knee_span),
                ),
            );
            _mm256_blendv_ps(ratio, knee, over_knee)
        } else {
            ratio
        };

        let gap_gt_one = _mm256_cmp_ps::<_CMP_GT_OQ>(knee_gap, v_one);
        let magenta = _mm256_min_ps(_mm256_sub_ps(d0, d1), _mm256_sub_ps(d2, d1));
        let need_mag = _mm256_and_ps(gap_gt_one, _mm256_cmp_ps::<_CMP_GT_OQ>(magenta, v_zero));
        let gap = if _mm256_movemask_ps(need_mag) != 0 {
            let m_pos = _mm256_max_ps(magenta, v_zero);
            let mx = _mm256_mul_ps(m_pos, v_mag_inv);
            let mag_factor = _mm256_div_ps(v_one, _mm256_fmadd_ps(mx, mx, v_one));
            let mag_gap = _mm256_fmadd_ps(_mm256_sub_ps(knee_gap, v_one), mag_factor, v_one);
            _mm256_blendv_ps(knee_gap, mag_gap, need_mag)
        } else {
            knee_gap
        };

        let mut o0 = _mm256_min_ps(
            _mm256_max_ps(
                _mm256_fmadd_ps(_mm256_sub_ps(d0, luma), gap, target_luma),
                v_zero,
            ),
            v_one,
        );
        let mut o1 = _mm256_min_ps(
            _mm256_max_ps(
                _mm256_fmadd_ps(_mm256_sub_ps(d1, luma), gap, target_luma),
                v_zero,
            ),
            v_one,
        );
        let mut o2 = _mm256_min_ps(
            _mm256_max_ps(
                _mm256_fmadd_ps(_mm256_sub_ps(d2, luma), gap, target_luma),
                v_zero,
            ),
            v_one,
        );

        if _mm256_movemask_ps(luma_pos) != 0xFF {
            let sw_sh = _mm256_mul_ps(v_sh_half, sw);
            let hw_hi = _mm256_mul_ps(v_hi_half, hw);
            let z_adj = |d: __m256| -> __m256 {
                let r_s = if sh_pos { _mm256_sub_ps(v_one, d) } else { d };
                let r_h = if hi_pos { _mm256_sub_ps(v_one, d) } else { d };
                let next = _mm256_fmadd_ps(hw_hi, r_h, _mm256_fmadd_ps(sw_sh, r_s, d));
                _mm256_min_ps(_mm256_max_ps(next, v_zero), v_one)
            };
            o0 = _mm256_blendv_ps(z_adj(d0), o0, luma_pos);
            o1 = _mm256_blendv_ps(z_adj(d1), o1, luma_pos);
            o2 = _mm256_blendv_ps(z_adj(d2), o2, luma_pos);
        }

        let lr = srgb_decode_unit_avx2(o0);
        let lg = srgb_decode_unit_avx2(o1);
        let lb = srgb_decode_unit_avx2(o2);

        let (fr, fg, fb) = if all_opaque {
            (lr, lg, lb)
        } else {
            let pr = _mm256_mul_ps(lr, a);
            let pg = _mm256_mul_ps(lg, a);
            let pb = _mm256_mul_ps(lb, a);
            (
                _mm256_blendv_ps(orig_r, pr, active),
                _mm256_blendv_ps(orig_g, pg, active),
                _mm256_blendv_ps(orig_b, pb, active),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let tail = chunks * 32;
    if tail < pixels.len() {
        shadows_highlights_row_scalar(&mut pixels[tail..], shadows, highlights);
    }
}

/// Color balance adjustment across a premultiplied RGBA f32 slice.
pub fn color_balance_row(
    pixels: &mut [f32],
    shadows: [f32; 3],
    midtones: [f32; 3],
    highlights: [f32; 3],
) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                color_balance_row_avx2(pixels, shadows, midtones, highlights);
            }
            return;
        }
    }
    color_balance_row_scalar(pixels, shadows, midtones, highlights);
}

pub(super) fn color_balance_row_scalar(
    pixels: &mut [f32],
    shadows: [f32; 3],
    midtones: [f32; 3],
    highlights: [f32; 3],
) {
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let inv_a = if alpha == 1.0 { 1.0 } else { 1.0 / alpha };
        let color = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let [d0, d1, d2] = srgb_encode_rgb_fast(color);
        let luma = (LUMA[0] * d0 + LUMA[1] * d1 + LUMA[2] * d2).clamp(0.0, 1.0);
        let inv_luma = 1.0 - luma;
        let sw = inv_luma * inv_luma;
        let hw = luma * luma;
        let mw = (1.0 - sw - hw).max(0.0);
        let out = srgb_decode_rgb_fast([
            d0 + shadows[0] * sw + midtones[0] * mw + highlights[0] * hw,
            d1 + shadows[1] * sw + midtones[1] * mw + highlights[1] * hw,
            d2 + shadows[2] * sw + midtones[2] * mw + highlights[2] * hw,
        ]);
        if alpha == 1.0 {
            p[0] = out[0];
            p[1] = out[1];
            p[2] = out[2];
        } else {
            p[0] = out[0] * alpha;
            p[1] = out[1] * alpha;
            p[2] = out[2] * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn color_balance_row_avx2(
    pixels: &mut [f32],
    shadows: [f32; 3],
    midtones: [f32; 3],
    highlights: [f32; 3],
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
    let s0 = _mm256_set1_ps(shadows[0]);
    let s1 = _mm256_set1_ps(shadows[1]);
    let s2 = _mm256_set1_ps(shadows[2]);
    let m0 = _mm256_set1_ps(midtones[0]);
    let m1 = _mm256_set1_ps(midtones[1]);
    let m2 = _mm256_set1_ps(midtones[2]);
    let h0 = _mm256_set1_ps(highlights[0]);
    let h1 = _mm256_set1_ps(highlights[1]);
    let h2 = _mm256_set1_ps(highlights[2]);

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

        let d0 = srgb_encode_extended_avx2(sr);
        let d1 = srgb_encode_extended_avx2(sg);
        let d2 = srgb_encode_extended_avx2(sb);

        let luma_raw =
            _mm256_fmadd_ps(v_lb, d2, _mm256_fmadd_ps(v_lg, d1, _mm256_mul_ps(v_lr, d0)));
        let luma = _mm256_min_ps(_mm256_max_ps(luma_raw, v_zero), v_one);
        let inv_luma = _mm256_sub_ps(v_one, luma);
        let sw = _mm256_mul_ps(inv_luma, inv_luma);
        let hw = _mm256_mul_ps(luma, luma);
        let mw = _mm256_max_ps(_mm256_sub_ps(_mm256_sub_ps(v_one, sw), hw), v_zero);

        let o0 = _mm256_fmadd_ps(h0, hw, _mm256_fmadd_ps(m0, mw, _mm256_fmadd_ps(s0, sw, d0)));
        let o1 = _mm256_fmadd_ps(h1, hw, _mm256_fmadd_ps(m1, mw, _mm256_fmadd_ps(s1, sw, d1)));
        let o2 = _mm256_fmadd_ps(h2, hw, _mm256_fmadd_ps(m2, mw, _mm256_fmadd_ps(s2, sw, d2)));

        let lr = srgb_decode_extended_avx2(o0);
        let lg = srgb_decode_extended_avx2(o1);
        let lb = srgb_decode_extended_avx2(o2);

        let (fr, fg, fb) = if all_opaque {
            (lr, lg, lb)
        } else {
            (
                _mm256_blendv_ps(orig_r, _mm256_mul_ps(lr, a), active),
                _mm256_blendv_ps(orig_g, _mm256_mul_ps(lg, a), active),
                _mm256_blendv_ps(orig_b, _mm256_mul_ps(lb, a), active),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let tail = chunks * 32;
    if tail < pixels.len() {
        color_balance_row_scalar(&mut pixels[tail..], shadows, midtones, highlights);
    }
}

/// Split toning adjustment across a premultiplied RGBA f32 slice.
pub fn split_toning_row(pixels: &mut [f32], shadows: [f32; 3], highlights: [f32; 3], lo: f32) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                split_toning_row_avx2(pixels, shadows, highlights, lo);
            }
            return;
        }
    }
    split_toning_row_scalar(pixels, shadows, highlights, lo);
}

pub(super) fn split_toning_row_scalar(
    pixels: &mut [f32],
    shadows: [f32; 3],
    highlights: [f32; 3],
    lo: f32,
) {
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let orig = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            let inv_a = 1.0 / alpha;
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let orig_luma = LUMA[0] * orig[0] + LUMA[1] * orig[1] + LUMA[2] * orig[2];
        let [d0, d1, d2] = srgb_encode_rgb_fast(orig);
        let y = LUMA[0] * d0 + LUMA[1] * d1 + LUMA[2] * d2;
        let t = ((y - lo) * 2.0).clamp(0.0, 1.0);
        let hw = t * t * (3.0 - 2.0 * t);
        let sw = 1.0 - hw;
        let lin = srgb_decode_rgb_fast([
            d0 + shadows[0] * sw + highlights[0] * hw,
            d1 + shadows[1] * sw + highlights[1] * hw,
            d2 + shadows[2] * sw + highlights[2] * hw,
        ]);
        let new_luma = LUMA[0] * lin[0] + LUMA[1] * lin[1] + LUMA[2] * lin[2];
        let scale = if new_luma > 1e-6 {
            orig_luma / new_luma
        } else {
            1.0
        };
        let r = (lin[0] * scale).clamp(0.0, 1.0);
        let g = (lin[1] * scale).clamp(0.0, 1.0);
        let b = (lin[2] * scale).clamp(0.0, 1.0);
        if alpha == 1.0 {
            p[0] = r;
            p[1] = g;
            p[2] = b;
        } else {
            p[0] = r * alpha;
            p[1] = g * alpha;
            p[2] = b * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn split_toning_row_avx2(
    pixels: &mut [f32],
    shadows: [f32; 3],
    highlights: [f32; 3],
    lo: f32,
) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_three = _mm256_set1_ps(3.0);
    let v_eps = _mm256_set1_ps(1e-6);
    let v_lo = _mm256_set1_ps(lo);
    let v_lr = _mm256_set1_ps(0.2126);
    let v_lg = _mm256_set1_ps(0.7152);
    let v_lb = _mm256_set1_ps(0.0722);
    let s0 = _mm256_set1_ps(shadows[0]);
    let s1 = _mm256_set1_ps(shadows[1]);
    let s2 = _mm256_set1_ps(shadows[2]);
    let h0 = _mm256_set1_ps(highlights[0]);
    let h1 = _mm256_set1_ps(highlights[1]);
    let h2 = _mm256_set1_ps(highlights[2]);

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

        let orig_luma =
            _mm256_fmadd_ps(v_lb, sb, _mm256_fmadd_ps(v_lg, sg, _mm256_mul_ps(v_lr, sr)));
        let d0 = srgb_encode_extended_avx2(sr);
        let d1 = srgb_encode_extended_avx2(sg);
        let d2 = srgb_encode_extended_avx2(sb);

        let y = _mm256_fmadd_ps(v_lb, d2, _mm256_fmadd_ps(v_lg, d1, _mm256_mul_ps(v_lr, d0)));
        let t = _mm256_min_ps(
            _mm256_max_ps(_mm256_mul_ps(_mm256_sub_ps(y, v_lo), v_two), v_zero),
            v_one,
        );
        let hw = _mm256_mul_ps(_mm256_mul_ps(t, t), _mm256_fnmadd_ps(v_two, t, v_three));
        let sw = _mm256_sub_ps(v_one, hw);

        let o0 = _mm256_fmadd_ps(h0, hw, _mm256_fmadd_ps(s0, sw, d0));
        let o1 = _mm256_fmadd_ps(h1, hw, _mm256_fmadd_ps(s1, sw, d1));
        let o2 = _mm256_fmadd_ps(h2, hw, _mm256_fmadd_ps(s2, sw, d2));

        let lr = srgb_decode_extended_avx2(o0);
        let lg = srgb_decode_extended_avx2(o1);
        let lb = srgb_decode_extended_avx2(o2);

        let new_luma =
            _mm256_fmadd_ps(v_lb, lb, _mm256_fmadd_ps(v_lg, lg, _mm256_mul_ps(v_lr, lr)));
        let gt_eps = _mm256_cmp_ps::<_CMP_GT_OQ>(new_luma, v_eps);
        let safe_nl = _mm256_blendv_ps(v_one, new_luma, gt_eps);
        let scale = _mm256_blendv_ps(v_one, _mm256_div_ps(orig_luma, safe_nl), gt_eps);

        let rr = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(lr, scale), v_zero), v_one);
        let rg = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(lg, scale), v_zero), v_one);
        let rb = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(lb, scale), v_zero), v_one);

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
        split_toning_row_scalar(&mut pixels[tail..], shadows, highlights, lo);
    }
}

/// Selective color adjustment across a premultiplied RGBA f32 slice.
pub fn selective_color_row(
    pixels: &mut [f32],
    ranges: &[[f32; 4]; 9],
    active_mask: u16,
    srgb_to_pp: &[[f32; 3]; 3],
    pp_to_srgb: &[[f32; 3]; 3],
) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                selective_color_row_avx2(pixels, ranges, active_mask, srgb_to_pp, pp_to_srgb);
            }
            return;
        }
    }
    selective_color_row_scalar(pixels, ranges, active_mask, srgb_to_pp, pp_to_srgb);
}

#[inline]
pub(super) fn mat3_mul_scalar(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

pub(super) fn selective_color_row_scalar(
    pixels: &mut [f32],
    ranges: &[[f32; 4]; 9],
    active_mask: u16,
    srgb_to_pp: &[[f32; 3]; 3],
    pp_to_srgb: &[[f32; 3]; 3],
) {
    const WHITES_FLOOR: f32 = 0.20;
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let color = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            let inv_a = 1.0 / alpha;
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let pp = mat3_mul_scalar(srgb_to_pp, color);
        let d = srgb_encode_rgb_fast(pp);

        let max = d[0].max(d[1]).max(d[2]);
        let min = d[0].min(d[1]).min(d[2]);
        let span = max - min;
        let lightness = (max + min) * 0.5;
        let blacks = ((0.375 - lightness) * 8.0).clamp(0.0, 1.0);
        let whites = ((lightness - 0.625) * 8.0).clamp(0.0, 1.0);
        let neutrals = 1.0 - blacks - whites;
        let q = (span * 12.5).clamp(0.0, 1.0);
        let w6 = whites * (1.0 - q).max(WHITES_FLOOR);
        let w7 = neutrals * (1.0 - q);
        let w8 = blacks * (1.0 - q);
        let hue_share = (1.0 - w6 - w7 - w8).max(0.0);

        let (mut o0, mut o1, mut o2, mut o3) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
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
            continue;
        }
        let k = 1.0 - max;
        let mut cmyk = if k >= 1.0 {
            [0.0, 0.0, 0.0, 1.0]
        } else {
            let inv_denom = 1.0 / (1.0 - k);
            [
                (max - d[0]) * inv_denom,
                (max - d[1]) * inv_denom,
                (max - d[2]) * inv_denom,
                k,
            ]
        };
        let offsets = [o0, o1, o2, o3];
        for i in 0..4 {
            let off = offsets[i];
            if off != 0.0 {
                let v = cmyk[i];
                let room = if off >= 0.0 { 1.0 - v } else { v };
                cmyk[i] = (v + off * room).clamp(0.0, 1.0);
            }
        }
        let keep = 1.0 - cmyk[3];
        let out = [
            (1.0 - cmyk[0]) * keep,
            (1.0 - cmyk[1]) * keep,
            (1.0 - cmyk[2]) * keep,
        ];
        if out != d {
            let pp_out = srgb_decode_rgb_fast(out);
            let res = mat3_mul_scalar(pp_to_srgb, pp_out);
            if alpha == 1.0 {
                p[0] = res[0];
                p[1] = res[1];
                p[2] = res[2];
            } else {
                p[0] = res[0] * alpha;
                p[1] = res[1] * alpha;
                p[2] = res[2] * alpha;
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn selective_color_row_avx2(
    pixels: &mut [f32],
    ranges: &[[f32; 4]; 9],
    active_mask: u16,
    srgb_to_pp: &[[f32; 3]; 3],
    pp_to_srgb: &[[f32; 3]; 3],
) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let v_0375 = _mm256_set1_ps(0.375);
    let v_0625 = _mm256_set1_ps(0.625);
    let v_8 = _mm256_set1_ps(8.0);
    let v_12_5 = _mm256_set1_ps(12.5);
    let v_wfloor = _mm256_set1_ps(0.20);
    let v_eps = _mm256_set1_ps(1e-6);

    let m00 = _mm256_set1_ps(srgb_to_pp[0][0]);
    let m01 = _mm256_set1_ps(srgb_to_pp[0][1]);
    let m02 = _mm256_set1_ps(srgb_to_pp[0][2]);
    let m10 = _mm256_set1_ps(srgb_to_pp[1][0]);
    let m11 = _mm256_set1_ps(srgb_to_pp[1][1]);
    let m12 = _mm256_set1_ps(srgb_to_pp[1][2]);
    let m20 = _mm256_set1_ps(srgb_to_pp[2][0]);
    let m21 = _mm256_set1_ps(srgb_to_pp[2][1]);
    let m22 = _mm256_set1_ps(srgb_to_pp[2][2]);

    let i00 = _mm256_set1_ps(pp_to_srgb[0][0]);
    let i01 = _mm256_set1_ps(pp_to_srgb[0][1]);
    let i02 = _mm256_set1_ps(pp_to_srgb[0][2]);
    let i10 = _mm256_set1_ps(pp_to_srgb[1][0]);
    let i11 = _mm256_set1_ps(pp_to_srgb[1][1]);
    let i12 = _mm256_set1_ps(pp_to_srgb[1][2]);
    let i20 = _mm256_set1_ps(pp_to_srgb[2][0]);
    let i21 = _mm256_set1_ps(pp_to_srgb[2][1]);
    let i22 = _mm256_set1_ps(pp_to_srgb[2][2]);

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

        let pp0 = _mm256_fmadd_ps(m02, sb, _mm256_fmadd_ps(m01, sg, _mm256_mul_ps(m00, sr)));
        let pp1 = _mm256_fmadd_ps(m12, sb, _mm256_fmadd_ps(m11, sg, _mm256_mul_ps(m10, sr)));
        let pp2 = _mm256_fmadd_ps(m22, sb, _mm256_fmadd_ps(m21, sg, _mm256_mul_ps(m20, sr)));

        let in_r0 = _mm256_and_ps(
            _mm256_cmp_ps::<_CMP_GE_OQ>(pp0, v_zero),
            _mm256_cmp_ps::<_CMP_LE_OQ>(pp0, v_one),
        );
        let in_r1 = _mm256_and_ps(
            _mm256_cmp_ps::<_CMP_GE_OQ>(pp1, v_zero),
            _mm256_cmp_ps::<_CMP_LE_OQ>(pp1, v_one),
        );
        let in_r2 = _mm256_and_ps(
            _mm256_cmp_ps::<_CMP_GE_OQ>(pp2, v_zero),
            _mm256_cmp_ps::<_CMP_LE_OQ>(pp2, v_one),
        );
        let (d0, d1, d2) =
            if _mm256_movemask_ps(_mm256_and_ps(_mm256_and_ps(in_r0, in_r1), in_r2)) == 0xFF {
                (
                    srgb_encode_unit_avx2(pp0),
                    srgb_encode_unit_avx2(pp1),
                    srgb_encode_unit_avx2(pp2),
                )
            } else {
                (
                    srgb_encode_extended_avx2(pp0),
                    srgb_encode_extended_avx2(pp1),
                    srgb_encode_extended_avx2(pp2),
                )
            };

        let vmax = _mm256_max_ps(_mm256_max_ps(d0, d1), d2);
        let vmin = _mm256_min_ps(_mm256_min_ps(d0, d1), d2);
        let span = _mm256_sub_ps(vmax, vmin);
        let lightness = _mm256_mul_ps(_mm256_add_ps(vmax, vmin), v_half);
        let blacks = _mm256_min_ps(
            _mm256_max_ps(_mm256_mul_ps(_mm256_sub_ps(v_0375, lightness), v_8), v_zero),
            v_one,
        );
        let whites = _mm256_min_ps(
            _mm256_max_ps(_mm256_mul_ps(_mm256_sub_ps(lightness, v_0625), v_8), v_zero),
            v_one,
        );
        let neutrals = _mm256_sub_ps(_mm256_sub_ps(v_one, blacks), whites);
        let q = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(span, v_12_5), v_zero), v_one);
        let one_m_q = _mm256_sub_ps(v_one, q);
        let w6 = _mm256_mul_ps(whites, _mm256_max_ps(one_m_q, v_wfloor));
        let w7 = _mm256_mul_ps(neutrals, one_m_q);
        let w8 = _mm256_mul_ps(blacks, one_m_q);
        let hue_share = _mm256_max_ps(
            _mm256_sub_ps(_mm256_sub_ps(_mm256_sub_ps(v_one, w6), w7), w8),
            v_zero,
        );

        let mut o0 = v_zero;
        let mut o1 = v_zero;
        let mut o2 = v_zero;
        let mut o3 = v_zero;

        if (active_mask & 0x3f) != 0 {
            let hue_active = _mm256_and_ps(
                _mm256_cmp_ps::<_CMP_GT_OQ>(span, v_eps),
                _mm256_cmp_ps::<_CMP_GT_OQ>(hue_share, v_zero),
            );
            if _mm256_movemask_ps(hue_active) != 0 {
                let med = _mm256_sub_ps(
                    _mm256_sub_ps(_mm256_add_ps(_mm256_add_ps(d0, d1), d2), vmax),
                    vmin,
                );
                let safe_span = _mm256_blendv_ps(v_one, span, hue_active);
                let inv_span = _mm256_and_ps(_mm256_div_ps(hue_share, safe_span), hue_active);
                let wp = _mm256_mul_ps(_mm256_sub_ps(vmax, med), inv_span);
                let wd = _mm256_mul_ps(_mm256_sub_ps(med, vmin), inv_span);

                let is_r_max = _mm256_cmp_ps::<_CMP_EQ_OQ>(d0, vmax);
                let is_g_max = _mm256_andnot_ps(is_r_max, _mm256_cmp_ps::<_CMP_EQ_OQ>(d1, vmax));
                let is_b_max = _mm256_andnot_ps(_mm256_or_ps(is_r_max, is_g_max), hue_active);

                if (active_mask & (1 << 0)) != 0 {
                    let w = _mm256_and_ps(wp, is_r_max);
                    let r = &ranges[0];
                    o0 = _mm256_fmadd_ps(_mm256_set1_ps(r[0]), w, o0);
                    o1 = _mm256_fmadd_ps(_mm256_set1_ps(r[1]), w, o1);
                    o2 = _mm256_fmadd_ps(_mm256_set1_ps(r[2]), w, o2);
                    o3 = _mm256_fmadd_ps(_mm256_set1_ps(r[3]), w, o3);
                }
                if (active_mask & (1 << 2)) != 0 {
                    let w = _mm256_and_ps(wp, is_g_max);
                    let r = &ranges[2];
                    o0 = _mm256_fmadd_ps(_mm256_set1_ps(r[0]), w, o0);
                    o1 = _mm256_fmadd_ps(_mm256_set1_ps(r[1]), w, o1);
                    o2 = _mm256_fmadd_ps(_mm256_set1_ps(r[2]), w, o2);
                    o3 = _mm256_fmadd_ps(_mm256_set1_ps(r[3]), w, o3);
                }
                if (active_mask & (1 << 4)) != 0 {
                    let w = _mm256_and_ps(wp, is_b_max);
                    let r = &ranges[4];
                    o0 = _mm256_fmadd_ps(_mm256_set1_ps(r[0]), w, o0);
                    o1 = _mm256_fmadd_ps(_mm256_set1_ps(r[1]), w, o1);
                    o2 = _mm256_fmadd_ps(_mm256_set1_ps(r[2]), w, o2);
                    o3 = _mm256_fmadd_ps(_mm256_set1_ps(r[3]), w, o3);
                }

                let is_b_min = _mm256_cmp_ps::<_CMP_EQ_OQ>(d2, vmin);
                let is_r_min = _mm256_andnot_ps(is_b_min, _mm256_cmp_ps::<_CMP_EQ_OQ>(d0, vmin));
                let is_g_min = _mm256_andnot_ps(_mm256_or_ps(is_b_min, is_r_min), hue_active);

                if (active_mask & (1 << 1)) != 0 {
                    let w = _mm256_and_ps(wd, is_b_min);
                    let r = &ranges[1];
                    o0 = _mm256_fmadd_ps(_mm256_set1_ps(r[0]), w, o0);
                    o1 = _mm256_fmadd_ps(_mm256_set1_ps(r[1]), w, o1);
                    o2 = _mm256_fmadd_ps(_mm256_set1_ps(r[2]), w, o2);
                    o3 = _mm256_fmadd_ps(_mm256_set1_ps(r[3]), w, o3);
                }
                if (active_mask & (1 << 3)) != 0 {
                    let w = _mm256_and_ps(wd, is_r_min);
                    let r = &ranges[3];
                    o0 = _mm256_fmadd_ps(_mm256_set1_ps(r[0]), w, o0);
                    o1 = _mm256_fmadd_ps(_mm256_set1_ps(r[1]), w, o1);
                    o2 = _mm256_fmadd_ps(_mm256_set1_ps(r[2]), w, o2);
                    o3 = _mm256_fmadd_ps(_mm256_set1_ps(r[3]), w, o3);
                }
                if (active_mask & (1 << 5)) != 0 {
                    let w = _mm256_and_ps(wd, is_g_min);
                    let r = &ranges[5];
                    o0 = _mm256_fmadd_ps(_mm256_set1_ps(r[0]), w, o0);
                    o1 = _mm256_fmadd_ps(_mm256_set1_ps(r[1]), w, o1);
                    o2 = _mm256_fmadd_ps(_mm256_set1_ps(r[2]), w, o2);
                    o3 = _mm256_fmadd_ps(_mm256_set1_ps(r[3]), w, o3);
                }
            }
        }
        if (active_mask & (1 << 6)) != 0 {
            let r = &ranges[6];
            o0 = _mm256_fmadd_ps(_mm256_set1_ps(r[0]), w6, o0);
            o1 = _mm256_fmadd_ps(_mm256_set1_ps(r[1]), w6, o1);
            o2 = _mm256_fmadd_ps(_mm256_set1_ps(r[2]), w6, o2);
            o3 = _mm256_fmadd_ps(_mm256_set1_ps(r[3]), w6, o3);
        }
        if (active_mask & (1 << 7)) != 0 {
            let r = &ranges[7];
            o0 = _mm256_fmadd_ps(_mm256_set1_ps(r[0]), w7, o0);
            o1 = _mm256_fmadd_ps(_mm256_set1_ps(r[1]), w7, o1);
            o2 = _mm256_fmadd_ps(_mm256_set1_ps(r[2]), w7, o2);
            o3 = _mm256_fmadd_ps(_mm256_set1_ps(r[3]), w7, o3);
        }
        if (active_mask & (1 << 8)) != 0 {
            let r = &ranges[8];
            o0 = _mm256_fmadd_ps(_mm256_set1_ps(r[0]), w8, o0);
            o1 = _mm256_fmadd_ps(_mm256_set1_ps(r[1]), w8, o1);
            o2 = _mm256_fmadd_ps(_mm256_set1_ps(r[2]), w8, o2);
            o3 = _mm256_fmadd_ps(_mm256_set1_ps(r[3]), w8, o3);
        }

        let any_off = _mm256_or_ps(
            _mm256_or_ps(
                _mm256_cmp_ps::<_CMP_NEQ_OQ>(o0, v_zero),
                _mm256_cmp_ps::<_CMP_NEQ_OQ>(o1, v_zero),
            ),
            _mm256_or_ps(
                _mm256_cmp_ps::<_CMP_NEQ_OQ>(o2, v_zero),
                _mm256_cmp_ps::<_CMP_NEQ_OQ>(o3, v_zero),
            ),
        );
        if _mm256_movemask_ps(any_off) == 0 {
            continue;
        }

        let k_raw = _mm256_sub_ps(v_one, vmax);
        let k_lt_one = _mm256_cmp_ps::<_CMP_LT_OQ>(k_raw, v_one);
        let denom = _mm256_sub_ps(v_one, k_raw);
        let safe_denom = _mm256_blendv_ps(v_one, denom, k_lt_one);
        let inv_denom = _mm256_div_ps(v_one, safe_denom);

        let c0 = _mm256_and_ps(_mm256_mul_ps(_mm256_sub_ps(vmax, d0), inv_denom), k_lt_one);
        let c1 = _mm256_and_ps(_mm256_mul_ps(_mm256_sub_ps(vmax, d1), inv_denom), k_lt_one);
        let c2 = _mm256_and_ps(_mm256_mul_ps(_mm256_sub_ps(vmax, d2), inv_denom), k_lt_one);
        let c3 = _mm256_blendv_ps(v_one, k_raw, k_lt_one);

        let apply_cmyk = |v: __m256, off: __m256| -> __m256 {
            let room = _mm256_blendv_ps(
                v,
                _mm256_sub_ps(v_one, v),
                _mm256_cmp_ps::<_CMP_GE_OQ>(off, v_zero),
            );
            _mm256_min_ps(_mm256_max_ps(_mm256_fmadd_ps(off, room, v), v_zero), v_one)
        };
        let nc0 = apply_cmyk(c0, o0);
        let nc1 = apply_cmyk(c1, o1);
        let nc2 = apply_cmyk(c2, o2);
        let nc3 = apply_cmyk(c3, o3);

        let keep = _mm256_sub_ps(v_one, nc3);
        let out0 = _mm256_mul_ps(_mm256_sub_ps(v_one, nc0), keep);
        let out1 = _mm256_mul_ps(_mm256_sub_ps(v_one, nc1), keep);
        let out2 = _mm256_mul_ps(_mm256_sub_ps(v_one, nc2), keep);

        let changed = _mm256_and_ps(
            any_off,
            _mm256_or_ps(
                _mm256_or_ps(
                    _mm256_cmp_ps::<_CMP_NEQ_OQ>(out0, d0),
                    _mm256_cmp_ps::<_CMP_NEQ_OQ>(out1, d1),
                ),
                _mm256_cmp_ps::<_CMP_NEQ_OQ>(out2, d2),
            ),
        );
        if _mm256_movemask_ps(changed) == 0 {
            continue;
        }

        // nc0..nc3 are clamped to [0, 1], so out0..out2 are guaranteed in [0, 1].
        let ppo0 = srgb_decode_unit_avx2(out0);
        let ppo1 = srgb_decode_unit_avx2(out1);
        let ppo2 = srgb_decode_unit_avx2(out2);

        let lr = _mm256_fmadd_ps(
            i02,
            ppo2,
            _mm256_fmadd_ps(i01, ppo1, _mm256_mul_ps(i00, ppo0)),
        );
        let lg = _mm256_fmadd_ps(
            i12,
            ppo2,
            _mm256_fmadd_ps(i11, ppo1, _mm256_mul_ps(i10, ppo0)),
        );
        let lb = _mm256_fmadd_ps(
            i22,
            ppo2,
            _mm256_fmadd_ps(i21, ppo1, _mm256_mul_ps(i20, ppo0)),
        );

        let write_mask = _mm256_and_ps(active, changed);
        let (fr, fg, fb) = if all_opaque {
            (
                _mm256_blendv_ps(orig_r, lr, write_mask),
                _mm256_blendv_ps(orig_g, lg, write_mask),
                _mm256_blendv_ps(orig_b, lb, write_mask),
            )
        } else {
            (
                _mm256_blendv_ps(orig_r, _mm256_mul_ps(lr, a), write_mask),
                _mm256_blendv_ps(orig_g, _mm256_mul_ps(lg, a), write_mask),
                _mm256_blendv_ps(orig_b, _mm256_mul_ps(lb, a), write_mask),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let tail = chunks * 32;
    if tail < pixels.len() {
        selective_color_row_scalar(
            &mut pixels[tail..],
            ranges,
            active_mask,
            srgb_to_pp,
            pp_to_srgb,
        );
    }
}

/// Extract sRGB Rec.709 display luma from a premultiplied RGBA f32 slice into `dst`.
pub fn extract_srgb_luma_row(src: &[f32], dst: &mut [f32]) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                extract_srgb_luma_row_avx2(src, dst);
            }
            return;
        }
    }
    extract_srgb_luma_row_scalar(src, dst);
}

pub(super) fn extract_srgb_luma_row_scalar(src: &[f32], dst: &mut [f32]) {
    for (px, slot) in src.chunks_exact(4).zip(dst.iter_mut()) {
        let a = px[3];
        if a == 1.0 {
            let d = srgb_encode_rgb_fast([px[0], px[1], px[2]]);
            *slot = 0.2126 * d[0] + 0.7152 * d[1] + 0.0722 * d[2];
        } else if a > 0.0 {
            let inv_a = 1.0 / a;
            let d = srgb_encode_rgb_fast([px[0] * inv_a, px[1] * inv_a, px[2] * inv_a]);
            *slot = 0.2126 * d[0] + 0.7152 * d[1] + 0.0722 * d[2];
        } else {
            *slot = 0.0;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn extract_srgb_luma_row_avx2(src: &[f32], dst: &mut [f32]) {
    use std::arch::x86_64::*;
    let n_px = (src.len() / 4).min(dst.len());
    let chunks = n_px / 8;
    let sptr = src.as_ptr();
    let dptr = dst.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_lr = _mm256_set1_ps(0.2126);
    let v_lg = _mm256_set1_ps(0.7152);
    let v_lb = _mm256_set1_ps(0.0722);

    for ci in 0..chunks {
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(sptr.add(ci * 32));
        let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
        if _mm256_movemask_ps(active) == 0 {
            _mm256_storeu_ps(dptr.add(ci * 8), v_zero);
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
        let d0 = srgb_encode_extended_avx2(sr);
        let d1 = srgb_encode_extended_avx2(sg);
        let d2 = srgb_encode_extended_avx2(sb);
        let luma = _mm256_fmadd_ps(v_lb, d2, _mm256_fmadd_ps(v_lg, d1, _mm256_mul_ps(v_lr, d0)));
        let out = if all_opaque {
            luma
        } else {
            _mm256_and_ps(luma, active)
        };
        _mm256_storeu_ps(dptr.add(ci * 8), out);
    }

    let done = chunks * 8;
    if done < n_px {
        extract_srgb_luma_row_scalar(&src[done * 4..n_px * 4], &mut dst[done..n_px]);
    }
}

/// Guided filter stage 1: copy `y` into `mean_i` and `y * y` into `mean_ii`.
pub fn guided_init_sq_slice(y: &[f32], mean_i: &mut [f32], mean_ii: &mut [f32]) {
    let n = y.len().min(mean_i.len()).min(mean_ii.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            unsafe {
                guided_init_sq_slice_avx2(&y[..n], &mut mean_i[..n], &mut mean_ii[..n]);
            }
            return;
        }
    }
    for i in 0..n {
        let v = y[i];
        mean_i[i] = v;
        mean_ii[i] = v * v;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn guided_init_sq_slice_avx2(y: &[f32], mean_i: &mut [f32], mean_ii: &mut [f32]) {
    use std::arch::x86_64::*;
    let n = y.len();
    let mut i = 0usize;
    let yp = y.as_ptr();
    let ip = mean_i.as_mut_ptr();
    let iip = mean_ii.as_mut_ptr();
    while i + 8 <= n {
        let v = _mm256_loadu_ps(yp.add(i));
        _mm256_storeu_ps(ip.add(i), v);
        _mm256_storeu_ps(iip.add(i), _mm256_mul_ps(v, v));
        i += 8;
    }
    while i < n {
        let v = *yp.add(i);
        *ip.add(i) = v;
        *iip.add(i) = v * v;
        i += 1;
    }
}

/// Guided filter stage 2: in-place `a = var / (var + eps)` into `mean_ii`, `b = m * (1 - a)` into `mean_i`.
pub fn guided_ab_slice(mean_i: &mut [f32], mean_ii: &mut [f32], epsilon: f32) {
    let n = mean_i.len().min(mean_ii.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                guided_ab_slice_avx2(&mut mean_i[..n], &mut mean_ii[..n], epsilon);
            }
            return;
        }
    }
    for i in 0..n {
        let m = mean_i[i];
        let var = (mean_ii[i] - m * m).max(0.0);
        let a_val = var / (var + epsilon);
        mean_ii[i] = a_val;
        mean_i[i] = m * (1.0 - a_val);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn guided_ab_slice_avx2(mean_i: &mut [f32], mean_ii: &mut [f32], epsilon: f32) {
    use std::arch::x86_64::*;
    let n = mean_i.len();
    let mut i = 0usize;
    let ip = mean_i.as_mut_ptr();
    let iip = mean_ii.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_eps = _mm256_set1_ps(epsilon);
    while i + 8 <= n {
        let m = _mm256_loadu_ps(ip.add(i));
        let mii = _mm256_loadu_ps(iip.add(i));
        let var = _mm256_max_ps(_mm256_fnmadd_ps(m, m, mii), v_zero);
        let a_val = _mm256_div_ps(var, _mm256_add_ps(var, v_eps));
        let b_val = _mm256_mul_ps(m, _mm256_sub_ps(v_one, a_val));
        _mm256_storeu_ps(iip.add(i), a_val);
        _mm256_storeu_ps(ip.add(i), b_val);
        i += 8;
    }
    while i < n {
        let m = *ip.add(i);
        let var = (*iip.add(i) - m * m).max(0.0);
        let a_val = var / (var + epsilon);
        *iip.add(i) = a_val;
        *ip.add(i) = m * (1.0 - a_val);
        i += 1;
    }
}

/// Guided filter stage 3: `y = y + (a * y + b - y) * blend` (or `a * y + b` when `blend == 1.0`).
pub fn guided_apply_slice(y: &mut [f32], mean_a: &[f32], mean_b: &[f32], blend: f32) {
    let n = y.len().min(mean_a.len()).min(mean_b.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                guided_apply_slice_avx2(&mut y[..n], &mean_a[..n], &mean_b[..n], blend);
            }
            return;
        }
    }
    if blend >= 1.0 {
        for i in 0..n {
            y[i] = mean_a[i] * y[i] + mean_b[i];
        }
    } else {
        for i in 0..n {
            let cur = y[i];
            let q = mean_a[i] * cur + mean_b[i];
            y[i] = cur + (q - cur) * blend;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn guided_apply_slice_avx2(y: &mut [f32], mean_a: &[f32], mean_b: &[f32], blend: f32) {
    use std::arch::x86_64::*;
    let n = y.len();
    let mut i = 0usize;
    let yp = y.as_mut_ptr();
    let ap = mean_a.as_ptr();
    let bp = mean_b.as_ptr();
    if blend >= 1.0 {
        while i + 8 <= n {
            let cur = _mm256_loadu_ps(yp.add(i));
            let a = _mm256_loadu_ps(ap.add(i));
            let b = _mm256_loadu_ps(bp.add(i));
            _mm256_storeu_ps(yp.add(i), _mm256_fmadd_ps(a, cur, b));
            i += 8;
        }
        while i < n {
            *yp.add(i) = *ap.add(i) * *yp.add(i) + *bp.add(i);
            i += 1;
        }
    } else {
        let vb = _mm256_set1_ps(blend);
        while i + 8 <= n {
            let cur = _mm256_loadu_ps(yp.add(i));
            let a = _mm256_loadu_ps(ap.add(i));
            let b = _mm256_loadu_ps(bp.add(i));
            let q = _mm256_fmadd_ps(a, cur, b);
            _mm256_storeu_ps(yp.add(i), _mm256_fmadd_ps(_mm256_sub_ps(q, cur), vb, cur));
            i += 8;
        }
        while i < n {
            let cur = *yp.add(i);
            let q = *ap.add(i) * cur + *bp.add(i);
            *yp.add(i) = cur + (q - cur) * blend;
            i += 1;
        }
    }
}

/// Brightness/contrast adjustment across a premultiplied RGBA f32 slice.
pub fn brightness_contrast_row(pixels: &mut [f32], brightness: f32, contrast: f32) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                brightness_contrast_row_avx2(pixels, brightness, contrast);
            }
            return;
        }
    }
    brightness_contrast_row_scalar(pixels, brightness, contrast);
}

pub(super) fn brightness_contrast_row_scalar(pixels: &mut [f32], brightness: f32, contrast: f32) {
    let b_shift = brightness * 0.5 - 0.5;
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let c = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            let inv_a = 1.0 / alpha;
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let lum_in = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let d = srgb_encode_rgb_fast(c);
        let [r_out, g_out, b_out] = srgb_decode_rgb_fast([
            (d[0] + b_shift) * contrast + 0.5,
            (d[1] + b_shift) * contrast + 0.5,
            (d[2] + b_shift) * contrast + 0.5,
        ]);
        let [rr, rg, rb] = if lum_in > 0.0 {
            let lum_out = 0.2126 * r_out + 0.7152 * g_out + 0.0722 * b_out;
            let ratio = (lum_out / lum_in).max(0.0);
            [c[0] * ratio, c[1] * ratio, c[2] * ratio]
        } else {
            [r_out, g_out, b_out]
        };
        if alpha == 1.0 {
            p[0] = rr;
            p[1] = rg;
            p[2] = rb;
        } else {
            p[0] = rr * alpha;
            p[1] = rg * alpha;
            p[2] = rb * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn brightness_contrast_row_avx2(pixels: &mut [f32], brightness: f32, contrast: f32) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let v_bshift = _mm256_set1_ps(brightness * 0.5 - 0.5);
    let v_contrast = _mm256_set1_ps(contrast);
    let v_lr = _mm256_set1_ps(0.2126);
    let v_lg = _mm256_set1_ps(0.7152);
    let v_lb = _mm256_set1_ps(0.0722);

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

        let lum_in = _mm256_fmadd_ps(v_lb, sb, _mm256_fmadd_ps(v_lg, sg, _mm256_mul_ps(v_lr, sr)));
        let d0 = srgb_encode_extended_avx2(sr);
        let d1 = srgb_encode_extended_avx2(sg);
        let d2 = srgb_encode_extended_avx2(sb);

        let s0 = _mm256_fmadd_ps(_mm256_add_ps(d0, v_bshift), v_contrast, v_half);
        let s1 = _mm256_fmadd_ps(_mm256_add_ps(d1, v_bshift), v_contrast, v_half);
        let s2 = _mm256_fmadd_ps(_mm256_add_ps(d2, v_bshift), v_contrast, v_half);

        let r_out = srgb_decode_extended_avx2(s0);
        let g_out = srgb_decode_extended_avx2(s1);
        let b_out = srgb_decode_extended_avx2(s2);

        let lum_out = _mm256_fmadd_ps(
            v_lb,
            b_out,
            _mm256_fmadd_ps(v_lg, g_out, _mm256_mul_ps(v_lr, r_out)),
        );
        let has_lum = _mm256_cmp_ps::<_CMP_GT_OQ>(lum_in, v_zero);
        let safe_lum = _mm256_blendv_ps(v_one, lum_in, has_lum);
        let ratio = _mm256_max_ps(_mm256_div_ps(lum_out, safe_lum), v_zero);

        let rr = _mm256_blendv_ps(r_out, _mm256_mul_ps(sr, ratio), has_lum);
        let rg = _mm256_blendv_ps(g_out, _mm256_mul_ps(sg, ratio), has_lum);
        let rb = _mm256_blendv_ps(b_out, _mm256_mul_ps(sb, ratio), has_lum);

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
        brightness_contrast_row_scalar(&mut pixels[tail..], brightness, contrast);
    }
}

#[inline(always)]
pub(super) fn hsl_decompose_scalar(color: [f32; 3]) -> (f32, f32, f32) {
    let [r, g, b] = color;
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

#[inline(always)]
pub(super) fn hsl_compose_scalar(h: f32, s: f32, l: f32) -> [f32; 3] {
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

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn hsl_decompose_avx2(
    r: std::arch::x86_64::__m256,
    g: std::arch::x86_64::__m256,
    b: std::arch::x86_64::__m256,
) -> (
    std::arch::x86_64::__m256,
    std::arch::x86_64::__m256,
    std::arch::x86_64::__m256,
) {
    use std::arch::x86_64::*;
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let v_two = _mm256_set1_ps(2.0);
    let v_four = _mm256_set1_ps(4.0);
    let v_six = _mm256_set1_ps(6.0);
    let v_inv6 = _mm256_set1_ps(1.0 / 6.0);
    let v_sign = _mm256_set1_ps(-0.0);

    let vmax = _mm256_max_ps(_mm256_max_ps(r, g), b);
    let vmin = _mm256_min_ps(_mm256_min_ps(r, g), b);
    let chroma = _mm256_sub_ps(vmax, vmin);
    let l = _mm256_mul_ps(_mm256_add_ps(vmax, vmin), v_half);

    let has_chroma = _mm256_cmp_ps::<_CMP_GT_OQ>(chroma, v_zero);
    let safe_chroma = _mm256_blendv_ps(v_one, chroma, has_chroma);
    let inv_c = _mm256_div_ps(v_one, safe_chroma);

    let is_r = _mm256_cmp_ps::<_CMP_EQ_OQ>(vmax, r);
    let is_g = _mm256_andnot_ps(is_r, _mm256_cmp_ps::<_CMP_EQ_OQ>(vmax, g));

    let seg_r_raw = _mm256_mul_ps(_mm256_sub_ps(g, b), inv_c);
    let seg_r = _mm256_blendv_ps(
        seg_r_raw,
        _mm256_add_ps(seg_r_raw, v_six),
        _mm256_cmp_ps::<_CMP_LT_OQ>(seg_r_raw, v_zero),
    );
    let seg_g = _mm256_fmadd_ps(_mm256_sub_ps(b, r), inv_c, v_two);
    let seg_b = _mm256_fmadd_ps(_mm256_sub_ps(r, g), inv_c, v_four);
    let seg = _mm256_blendv_ps(_mm256_blendv_ps(seg_b, seg_g, is_g), seg_r, is_r);
    let h = _mm256_and_ps(_mm256_mul_ps(seg, v_inv6), has_chroma);

    let abs_2l_m1 = _mm256_andnot_ps(v_sign, _mm256_fmsub_ps(v_two, l, v_one));
    let denom = _mm256_sub_ps(v_one, abs_2l_m1);
    let valid_l = _mm256_and_ps(
        _mm256_cmp_ps::<_CMP_GT_OQ>(l, v_zero),
        _mm256_cmp_ps::<_CMP_LT_OQ>(l, v_one),
    );
    let safe_denom = _mm256_blendv_ps(v_one, denom, valid_l);
    let s = _mm256_and_ps(_mm256_div_ps(chroma, safe_denom), valid_l);
    (h, s, l)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn hsl_compose_avx2(
    h: std::arch::x86_64::__m256,
    s: std::arch::x86_64::__m256,
    l: std::arch::x86_64::__m256,
) -> (
    std::arch::x86_64::__m256,
    std::arch::x86_64::__m256,
    std::arch::x86_64::__m256,
) {
    use std::arch::x86_64::*;
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let v_two = _mm256_set1_ps(2.0);
    let v_six = _mm256_set1_ps(6.0);
    let v_sign = _mm256_set1_ps(-0.0);

    let abs_2l_m1 = _mm256_andnot_ps(v_sign, _mm256_fmsub_ps(v_two, l, v_one));
    let c = _mm256_mul_ps(_mm256_sub_ps(v_one, abs_2l_m1), s);
    let h6 = _mm256_mul_ps(h, v_six);
    let sec_f = _mm256_floor_ps(h6);
    let sec_i = _mm256_cvttps_epi32(sec_f);
    let f = _mm256_sub_ps(h6, sec_f);
    let odd_mask = _mm256_castsi256_ps(_mm256_slli_epi32(sec_i, 31));
    let x = _mm256_mul_ps(c, _mm256_blendv_ps(f, _mm256_sub_ps(v_one, f), odd_mask));
    let m = _mm256_fnmadd_ps(c, v_half, l);

    let s0 = _mm256_castsi256_ps(_mm256_cmpeq_epi32(sec_i, _mm256_setzero_si256()));
    let s1 = _mm256_castsi256_ps(_mm256_cmpeq_epi32(sec_i, _mm256_set1_epi32(1)));
    let s2 = _mm256_castsi256_ps(_mm256_cmpeq_epi32(sec_i, _mm256_set1_epi32(2)));
    let s3 = _mm256_castsi256_ps(_mm256_cmpeq_epi32(sec_i, _mm256_set1_epi32(3)));
    let s4 = _mm256_castsi256_ps(_mm256_cmpeq_epi32(sec_i, _mm256_set1_epi32(4)));
    let s5 = _mm256_castsi256_ps(_mm256_cmpgt_epi32(sec_i, _mm256_set1_epi32(4)));

    let r1 = _mm256_blendv_ps(
        _mm256_blendv_ps(v_zero, x, _mm256_or_ps(s1, s4)),
        c,
        _mm256_or_ps(s0, s5),
    );
    let g1 = _mm256_blendv_ps(
        _mm256_blendv_ps(v_zero, x, _mm256_or_ps(s0, s3)),
        c,
        _mm256_or_ps(s1, s2),
    );
    let b1 = _mm256_blendv_ps(
        _mm256_blendv_ps(v_zero, x, _mm256_or_ps(s2, s5)),
        c,
        _mm256_or_ps(s3, s4),
    );

    let r = _mm256_min_ps(_mm256_max_ps(_mm256_add_ps(r1, m), v_zero), v_one);
    let g = _mm256_min_ps(_mm256_max_ps(_mm256_add_ps(g1, m), v_zero), v_one);
    let b = _mm256_min_ps(_mm256_max_ps(_mm256_add_ps(b1, m), v_zero), v_one);
    (r, g, b)
}

/// Linear-space HSL adjustment across a premultiplied RGBA f32 slice.
pub fn hsl_row(pixels: &mut [f32], hue_shift: f32, saturation: f32, lightness: f32) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                hsl_row_avx2(pixels, hue_shift, saturation, lightness);
            }
            return;
        }
    }
    hsl_row_scalar(pixels, hue_shift, saturation, lightness);
}

pub(super) fn hsl_row_scalar(pixels: &mut [f32], hue_shift: f32, saturation: f32, lightness: f32) {
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let color = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            let inv_a = 1.0 / alpha;
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let (h, s, l) = hsl_decompose_scalar(color);
        let l_out = (l + lightness).clamp(0.0, 1.0);
        let out = if s == 0.0 || saturation == 0.0 {
            [l_out, l_out, l_out]
        } else {
            let mut h_new = h + hue_shift;
            h_new -= h_new.floor();
            let s_out = (s * saturation).clamp(0.0, 1.0);
            hsl_compose_scalar(h_new, s_out, l_out)
        };
        if alpha == 1.0 {
            p[0] = out[0];
            p[1] = out[1];
            p[2] = out[2];
        } else {
            p[0] = out[0] * alpha;
            p[1] = out[1] * alpha;
            p[2] = out[2] * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn hsl_row_avx2(pixels: &mut [f32], hue_shift: f32, saturation: f32, lightness: f32) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_hshift = _mm256_set1_ps(hue_shift);
    let v_sat = _mm256_set1_ps(saturation);
    let v_light = _mm256_set1_ps(lightness);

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

        let (h, s, l) = hsl_decompose_avx2(sr, sg, sb);
        let l_out = _mm256_min_ps(_mm256_max_ps(_mm256_add_ps(l, v_light), v_zero), v_one);
        let h_raw = _mm256_add_ps(h, v_hshift);
        let h_new = _mm256_sub_ps(h_raw, _mm256_floor_ps(h_raw));
        let s_out = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(s, v_sat), v_zero), v_one);
        let (rr, rg, rb) = hsl_compose_avx2(h_new, s_out, l_out);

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
        hsl_row_scalar(&mut pixels[tail..], hue_shift, saturation, lightness);
    }
}

/// Per-range display-space HSL adjustment across a premultiplied RGBA f32 slice.
pub fn hsl_with_ranges_row(
    pixels: &mut [f32],
    hue_shift: f32,
    saturation: f32,
    lightness: f32,
    clamped: &[[f32; 3]; 8],
) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                hsl_with_ranges_row_avx2(pixels, hue_shift, saturation, lightness, clamped);
            }
            return;
        }
    }
    hsl_with_ranges_row_scalar(pixels, hue_shift, saturation, lightness, clamped);
}

#[inline(always)]
pub(super) fn hsl_range_pair_bounded_scalar(h: f32) -> (usize, usize, f32) {
    if h < 180.0 {
        if h < 60.0 {
            if h < 30.0 {
                (0, 1, h * (1.0 / 30.0))
            } else {
                (1, 2, (h - 30.0) * (1.0 / 30.0))
            }
        } else if h < 120.0 {
            (2, 3, (h - 60.0) * (1.0 / 60.0))
        } else {
            (3, 4, (h - 120.0) * (1.0 / 60.0))
        }
    } else if h < 280.0 {
        if h < 240.0 {
            (4, 5, (h - 180.0) * (1.0 / 60.0))
        } else {
            (5, 6, (h - 240.0) * (1.0 / 40.0))
        }
    } else if h < 315.0 {
        (6, 7, (h - 280.0) * (1.0 / 35.0))
    } else {
        (7, 0, (h - 315.0) * (1.0 / 45.0))
    }
}

pub(super) fn hsl_with_ranges_row_scalar(
    pixels: &mut [f32],
    hue_shift: f32,
    saturation: f32,
    lightness: f32,
    clamped: &[[f32; 3]; 8],
) {
    let global_identity = hue_shift == 0.0 && saturation == 1.0 && lightness == 0.0;
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let color = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            let inv_a = 1.0 / alpha;
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let enc = srgb_encode_rgb_fast(color);
        let (h, s, l) = hsl_decompose_scalar(enc);
        let (lo, hi, w1) = hsl_range_pair_bounded_scalar((h * 360.0).clamp(0.0, 359.99997));
        let w0 = 1.0 - w1;
        let c0 = clamped[lo];
        let c1 = clamped[hi];
        let range_hue_turn = w0 * c0[0] + w1 * c1[0];
        let range_sat_delta = w0 * c0[1] + w1 * c1[1];
        let range_light = w0 * c0[2] + w1 * c1[2];
        if global_identity && range_hue_turn == 0.0 && range_sat_delta == 0.0 && range_light == 0.0
        {
            continue;
        }
        let mut h_new = h + hue_shift + range_hue_turn;
        h_new -= h_new.floor();
        let s_new = (s * saturation * (1.0 + range_sat_delta)).clamp(0.0, 1.0);
        let l_new = (l + lightness + range_light).clamp(0.0, 1.0);
        let composed = hsl_compose_scalar(h_new, s_new, l_new);
        let out = srgb_decode_rgb_fast(composed);
        if alpha == 1.0 {
            p[0] = out[0];
            p[1] = out[1];
            p[2] = out[2];
        } else {
            p[0] = out[0] * alpha;
            p[1] = out[1] * alpha;
            p[2] = out[2] * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn hsl_with_ranges_row_avx2(
    pixels: &mut [f32],
    hue_shift: f32,
    saturation: f32,
    lightness: f32,
    clamped: &[[f32; 3]; 8],
) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();
    let global_identity = hue_shift == 0.0 && saturation == 1.0 && lightness == 0.0;

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_360 = _mm256_set1_ps(360.0);
    let v_max_deg = _mm256_set1_ps(359.99997);
    let v_hshift = _mm256_set1_ps(hue_shift);
    let v_sat = _mm256_set1_ps(saturation);
    let v_light = _mm256_set1_ps(lightness);

    let v_t1 = _mm256_set1_ps(30.0);
    let v_t2 = _mm256_set1_ps(60.0);
    let v_t3 = _mm256_set1_ps(120.0);
    let v_t4 = _mm256_set1_ps(180.0);
    let v_t5 = _mm256_set1_ps(240.0);
    let v_t6 = _mm256_set1_ps(280.0);
    let v_t7 = _mm256_set1_ps(315.0);
    let v_i1 = _mm256_set1_epi32(1);
    let v_i7 = _mm256_set1_epi32(7);

    let v_knots = _mm256_setr_ps(0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 280.0, 315.0);
    let v_inv_spans = _mm256_setr_ps(
        1.0 / 30.0,
        1.0 / 30.0,
        1.0 / 60.0,
        1.0 / 60.0,
        1.0 / 60.0,
        1.0 / 40.0,
        1.0 / 35.0,
        1.0 / 45.0,
    );
    let v_ch = _mm256_setr_ps(
        clamped[0][0],
        clamped[1][0],
        clamped[2][0],
        clamped[3][0],
        clamped[4][0],
        clamped[5][0],
        clamped[6][0],
        clamped[7][0],
    );
    let v_cs = _mm256_setr_ps(
        clamped[0][1],
        clamped[1][1],
        clamped[2][1],
        clamped[3][1],
        clamped[4][1],
        clamped[5][1],
        clamped[6][1],
        clamped[7][1],
    );
    let v_cl = _mm256_setr_ps(
        clamped[0][2],
        clamped[1][2],
        clamped[2][2],
        clamped[3][2],
        clamped[4][2],
        clamped[5][2],
        clamped[6][2],
        clamped[7][2],
    );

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

        let e0 = srgb_encode_extended_avx2(sr);
        let e1 = srgb_encode_extended_avx2(sg);
        let e2 = srgb_encode_extended_avx2(sb);

        let (h, s, l) = hsl_decompose_avx2(e0, e1, e2);
        let h_deg = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(h, v_360), v_zero), v_max_deg);

        let mut lo = _mm256_setzero_si256();
        lo = _mm256_sub_epi32(
            lo,
            _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t1)),
        );
        lo = _mm256_sub_epi32(
            lo,
            _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t2)),
        );
        lo = _mm256_sub_epi32(
            lo,
            _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t3)),
        );
        lo = _mm256_sub_epi32(
            lo,
            _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t4)),
        );
        lo = _mm256_sub_epi32(
            lo,
            _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t5)),
        );
        lo = _mm256_sub_epi32(
            lo,
            _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t6)),
        );
        lo = _mm256_sub_epi32(
            lo,
            _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t7)),
        );
        let hi = _mm256_and_si256(_mm256_add_epi32(lo, v_i1), v_i7);

        let base_h = _mm256_permutevar8x32_ps(v_knots, lo);
        let inv_span = _mm256_permutevar8x32_ps(v_inv_spans, lo);
        let w1 = _mm256_mul_ps(_mm256_sub_ps(h_deg, base_h), inv_span);
        let w0 = _mm256_sub_ps(v_one, w1);

        let r_h = _mm256_fmadd_ps(
            w1,
            _mm256_permutevar8x32_ps(v_ch, hi),
            _mm256_mul_ps(w0, _mm256_permutevar8x32_ps(v_ch, lo)),
        );
        let r_s = _mm256_fmadd_ps(
            w1,
            _mm256_permutevar8x32_ps(v_cs, hi),
            _mm256_mul_ps(w0, _mm256_permutevar8x32_ps(v_cs, lo)),
        );
        let r_l = _mm256_fmadd_ps(
            w1,
            _mm256_permutevar8x32_ps(v_cl, hi),
            _mm256_mul_ps(w0, _mm256_permutevar8x32_ps(v_cl, lo)),
        );

        let write_mask = if global_identity {
            let touched = _mm256_or_ps(
                _mm256_or_ps(
                    _mm256_cmp_ps::<_CMP_NEQ_OQ>(r_h, v_zero),
                    _mm256_cmp_ps::<_CMP_NEQ_OQ>(r_s, v_zero),
                ),
                _mm256_cmp_ps::<_CMP_NEQ_OQ>(r_l, v_zero),
            );
            let wm = _mm256_and_ps(active, touched);
            if _mm256_movemask_ps(wm) == 0 {
                continue;
            }
            wm
        } else {
            active
        };

        let h_raw = _mm256_add_ps(_mm256_add_ps(h, v_hshift), r_h);
        let h_new = _mm256_sub_ps(h_raw, _mm256_floor_ps(h_raw));
        let s_new = _mm256_min_ps(
            _mm256_max_ps(
                _mm256_mul_ps(_mm256_mul_ps(s, v_sat), _mm256_add_ps(v_one, r_s)),
                v_zero,
            ),
            v_one,
        );
        let l_new = _mm256_min_ps(
            _mm256_max_ps(_mm256_add_ps(_mm256_add_ps(l, v_light), r_l), v_zero),
            v_one,
        );

        let (cr, cg, cb) = hsl_compose_avx2(h_new, s_new, l_new);
        let lr = srgb_decode_unit_avx2(cr);
        let lg = srgb_decode_unit_avx2(cg);
        let lb = srgb_decode_unit_avx2(cb);

        let (fr, fg, fb) = if all_opaque {
            if global_identity {
                (
                    _mm256_blendv_ps(orig_r, lr, write_mask),
                    _mm256_blendv_ps(orig_g, lg, write_mask),
                    _mm256_blendv_ps(orig_b, lb, write_mask),
                )
            } else {
                (lr, lg, lb)
            }
        } else {
            (
                _mm256_blendv_ps(orig_r, _mm256_mul_ps(lr, a), write_mask),
                _mm256_blendv_ps(orig_g, _mm256_mul_ps(lg, a), write_mask),
                _mm256_blendv_ps(orig_b, _mm256_mul_ps(lb, a), write_mask),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let tail = chunks * 32;
    if tail < pixels.len() {
        hsl_with_ranges_row_scalar(
            &mut pixels[tail..],
            hue_shift,
            saturation,
            lightness,
            clamped,
        );
    }
}

/// Trilinear 3D color LUT application across a premultiplied RGBA f32 slice.
pub fn color_lut_row(pixels: &mut [f32], table: &[f32], size: usize) {
    if size < 2 || table.len() < size * size * size * 3 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection, and `table.len() >= size^3 * 3`.
            unsafe {
                color_lut_row_fma(pixels, table, size);
            }
            return;
        }
    }
    color_lut_row_scalar(pixels, table, size);
}

pub(super) fn color_lut_row_scalar(pixels: &mut [f32], table: &[f32], size: usize) {
    let scale = (size - 1) as f32;
    let max_lo = size - 2;
    let y_stride = size * 3;
    let z_stride = size * size * 3;
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let color = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            let inv_a = 1.0 / alpha;
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let pr = color[0].clamp(0.0, 1.0) * scale;
        let pg = color[1].clamp(0.0, 1.0) * scale;
        let pb = color[2].clamp(0.0, 1.0) * scale;
        let r0 = (pr as usize).min(max_lo);
        let g0 = (pg as usize).min(max_lo);
        let b0 = (pb as usize).min(max_lo);
        let fr = pr - r0 as f32;
        let fg = pg - g0 as f32;
        let fb = pb - b0 as f32;
        let i000 = b0 * z_stride + g0 * y_stride + r0 * 3;
        let out = lut_trilinear_sample(table, i000, y_stride, z_stride, fr, fg, fb);
        if alpha == 1.0 {
            p[0] = out[0];
            p[1] = out[1];
            p[2] = out[2];
        } else {
            p[0] = out[0] * alpha;
            p[1] = out[1] * alpha;
            p[2] = out[2] * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn color_lut_row_fma(pixels: &mut [f32], table: &[f32], size: usize) {
    use std::arch::x86_64::*;
    let scale = (size - 1) as f32;
    let max_lo = (size - 2) as i32;
    let y_stride = size * 3;
    let z_stride = size * size * 3;
    let tptr = table.as_ptr();

    let v_zero_256 = _mm256_setzero_ps();
    let v_one_256 = _mm256_set1_ps(1.0);
    let v_scale_256 = _mm256_set1_ps(scale);
    let v_max_lo_256 = _mm256_set1_epi32(max_lo);

    let v_zero = _mm_setzero_ps();
    let v_one = _mm_set1_ps(1.0);
    let v_scale = _mm_set1_ps(scale);
    let v_max_lo = _mm_set1_epi32(max_lo);

    let n_px = pixels.len() / 4;
    let pptr = pixels.as_mut_ptr();
    let mut i = 0usize;

    // 2-pixel 256-bit AVX2+FMA fast path: halves trilinear FMA/clamp work & doubles load ILP.
    while i + 2 <= n_px {
        let p = pptr.add(i * 4);
        let a0 = *p.add(3);
        let a1 = *p.add(7);
        if a0 == 1.0 && a1 == 1.0 {
            let pix = _mm256_loadu_ps(p);
            let clamped = _mm256_min_ps(_mm256_max_ps(pix, v_zero_256), v_one_256);
            let pos = _mm256_mul_ps(clamped, v_scale_256);
            let idx_i = _mm256_min_epi32(_mm256_cvttps_epi32(pos), v_max_lo_256);
            let frac = _mm256_sub_ps(pos, _mm256_cvtepi32_ps(idx_i));

            let mut idx_arr = [0i32; 8];
            _mm256_storeu_si256(idx_arr.as_mut_ptr() as *mut __m256i, idx_i);

            let i000_a = idx_arr[2] as usize * z_stride
                + idx_arr[1] as usize * y_stride
                + idx_arr[0] as usize * 3;
            let i010_a = i000_a + y_stride;
            let i001_a = i000_a + z_stride;
            let i011_a = i001_a + y_stride;

            let i000_b = idx_arr[6] as usize * z_stride
                + idx_arr[5] as usize * y_stride
                + idx_arr[4] as usize * 3;
            let i010_b = i000_b + y_stride;
            let i001_b = i000_b + z_stride;
            let i011_b = i001_b + y_stride;

            let v000 = _mm256_set_m128(
                _mm_loadu_ps(tptr.add(i000_b)),
                _mm_loadu_ps(tptr.add(i000_a)),
            );
            let v100 = _mm256_set_m128(
                _mm_loadu_ps(tptr.add(i000_b + 3)),
                _mm_loadu_ps(tptr.add(i000_a + 3)),
            );
            let v010 = _mm256_set_m128(
                _mm_loadu_ps(tptr.add(i010_b)),
                _mm_loadu_ps(tptr.add(i010_a)),
            );
            let v110 = _mm256_set_m128(
                _mm_loadu_ps(tptr.add(i010_b + 3)),
                _mm_loadu_ps(tptr.add(i010_a + 3)),
            );
            let v001 = _mm256_set_m128(
                _mm_loadu_ps(tptr.add(i001_b)),
                _mm_loadu_ps(tptr.add(i001_a)),
            );
            let v101 = _mm256_set_m128(
                _mm_loadu_ps(tptr.add(i001_b + 3)),
                _mm_loadu_ps(tptr.add(i001_a + 3)),
            );
            let v011 = _mm256_set_m128(
                _mm_loadu_ps(tptr.add(i011_b)),
                _mm_loadu_ps(tptr.add(i011_a)),
            );
            let v111_a = _mm_castsi128_ps(_mm_srli_si128::<4>(_mm_castps_si128(_mm_loadu_ps(
                tptr.add(i011_a + 2),
            ))));
            let v111_b = _mm_castsi128_ps(_mm_srli_si128::<4>(_mm_castps_si128(_mm_loadu_ps(
                tptr.add(i011_b + 2),
            ))));
            let v111 = _mm256_set_m128(v111_b, v111_a);

            let fr = _mm256_shuffle_ps::<0x00>(frac, frac);
            let fg = _mm256_shuffle_ps::<0x55>(frac, frac);
            let fb = _mm256_shuffle_ps::<0xAA>(frac, frac);

            let c00 = _mm256_fmadd_ps(_mm256_sub_ps(v100, v000), fr, v000);
            let c10 = _mm256_fmadd_ps(_mm256_sub_ps(v110, v010), fr, v010);
            let c01 = _mm256_fmadd_ps(_mm256_sub_ps(v101, v001), fr, v001);
            let c11 = _mm256_fmadd_ps(_mm256_sub_ps(v111, v011), fr, v011);

            let c0 = _mm256_fmadd_ps(_mm256_sub_ps(c10, c00), fg, c00);
            let c1 = _mm256_fmadd_ps(_mm256_sub_ps(c11, c01), fg, c01);

            let res = _mm256_min_ps(
                _mm256_max_ps(_mm256_fmadd_ps(_mm256_sub_ps(c1, c0), fb, c0), v_zero_256),
                v_one_256,
            );
            let out = _mm256_blend_ps::<0b1000_1000>(res, pix);
            _mm256_storeu_ps(p, out);
            i += 2;
            continue;
        }
        // Fallback for non-opaque pair: process 1 pixel at a time.
        for k in 0..2 {
            let pk = pptr.add((i + k) * 4);
            let alpha = *pk.add(3);
            if alpha <= 0.0 {
                continue;
            }
            let pix = _mm_loadu_ps(pk);
            let straight = if alpha == 1.0 {
                pix
            } else {
                _mm_mul_ps(pix, _mm_set1_ps(1.0 / alpha))
            };
            let clamped = _mm_min_ps(_mm_max_ps(straight, v_zero), v_one);
            let pos = _mm_mul_ps(clamped, v_scale);
            let idx_i = _mm_min_epi32(_mm_cvttps_epi32(pos), v_max_lo);
            let frac = _mm_sub_ps(pos, _mm_cvtepi32_ps(idx_i));

            let r0 = _mm_cvtsi128_si32(idx_i) as usize;
            let g0 = _mm_extract_epi32::<1>(idx_i) as usize;
            let b0 = _mm_extract_epi32::<2>(idx_i) as usize;

            let fr = _mm_shuffle_ps::<0x00>(frac, frac);
            let fg = _mm_shuffle_ps::<0x55>(frac, frac);
            let fb = _mm_shuffle_ps::<0xAA>(frac, frac);

            let i000 = b0 * z_stride + g0 * y_stride + r0 * 3;
            let i010 = i000 + y_stride;
            let i001 = i000 + z_stride;
            let i011 = i001 + y_stride;

            let v000 = _mm_loadu_ps(tptr.add(i000));
            let v100 = _mm_loadu_ps(tptr.add(i000 + 3));
            let v010 = _mm_loadu_ps(tptr.add(i010));
            let v110 = _mm_loadu_ps(tptr.add(i010 + 3));
            let v001 = _mm_loadu_ps(tptr.add(i001));
            let v101 = _mm_loadu_ps(tptr.add(i001 + 3));
            let v011 = _mm_loadu_ps(tptr.add(i011));
            let v111 = _mm_castsi128_ps(_mm_srli_si128::<4>(_mm_castps_si128(_mm_loadu_ps(
                tptr.add(i011 + 2),
            ))));

            let c00 = _mm_fmadd_ps(_mm_sub_ps(v100, v000), fr, v000);
            let c10 = _mm_fmadd_ps(_mm_sub_ps(v110, v010), fr, v010);
            let c01 = _mm_fmadd_ps(_mm_sub_ps(v101, v001), fr, v001);
            let c11 = _mm_fmadd_ps(_mm_sub_ps(v111, v011), fr, v011);

            let c0 = _mm_fmadd_ps(_mm_sub_ps(c10, c00), fg, c00);
            let c1 = _mm_fmadd_ps(_mm_sub_ps(c11, c01), fg, c01);

            let res = _mm_min_ps(
                _mm_max_ps(_mm_fmadd_ps(_mm_sub_ps(c1, c0), fb, c0), v_zero),
                v_one,
            );
            let out_rgb = if alpha == 1.0 {
                res
            } else {
                _mm_mul_ps(res, _mm_set1_ps(alpha))
            };
            let out = _mm_blend_ps::<0b1000>(out_rgb, pix);
            _mm_storeu_ps(pk, out);
        }
        i += 2;
    }

    if i < n_px {
        color_lut_row_scalar(&mut pixels[i * 4..], table, size);
    }
}

/// Fused premultiplied RGBA -> sqrt(linear) -> YCbCr planar encode for `denoise`.
pub fn denoise_rgba_to_ycbcr_row(
    src: &[f32],
    y_dst: &mut [f32],
    cb_dst: &mut [f32],
    cr_dst: &mut [f32],
) {
    let n = (src.len() / 4)
        .min(y_dst.len())
        .min(cb_dst.len())
        .min(cr_dst.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                denoise_rgba_to_ycbcr_row_avx2(
                    &src[..n * 4],
                    &mut y_dst[..n],
                    &mut cb_dst[..n],
                    &mut cr_dst[..n],
                );
            }
            return;
        }
    }
    denoise_rgba_to_ycbcr_row_scalar(
        &src[..n * 4],
        &mut y_dst[..n],
        &mut cb_dst[..n],
        &mut cr_dst[..n],
    );
}

pub(super) fn denoise_rgba_to_ycbcr_row_scalar(
    src: &[f32],
    y_dst: &mut [f32],
    cb_dst: &mut [f32],
    cr_dst: &mut [f32],
) {
    const INV_0886: f32 = 0.5 / 0.886;
    const INV_0701: f32 = 0.5 / 0.701;
    for (((pix, yo), cbo), cro) in src
        .chunks_exact(4)
        .zip(y_dst.iter_mut())
        .zip(cb_dst.iter_mut())
        .zip(cr_dst.iter_mut())
    {
        let a = pix[3];
        if a > 0.0 {
            let (r, g, b) = if a == 1.0 {
                (
                    pix[0].max(0.0).sqrt(),
                    pix[1].max(0.0).sqrt(),
                    pix[2].max(0.0).sqrt(),
                )
            } else {
                let inv_a = 1.0 / a;
                (
                    (pix[0] * inv_a).max(0.0).sqrt(),
                    (pix[1] * inv_a).max(0.0).sqrt(),
                    (pix[2] * inv_a).max(0.0).sqrt(),
                )
            };
            let yy = 0.299 * r + 0.587 * g + 0.114 * b;
            *yo = yy;
            *cbo = (b - yy) * INV_0886 + 0.5;
            *cro = (r - yy) * INV_0701 + 0.5;
        } else {
            *yo = 0.0;
            *cbo = 0.5;
            *cro = 0.5;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn denoise_rgba_to_ycbcr_row_avx2(
    src: &[f32],
    y_dst: &mut [f32],
    cb_dst: &mut [f32],
    cr_dst: &mut [f32],
) {
    use std::arch::x86_64::*;
    let n = y_dst.len();
    let chunks = n / 8;
    let sptr = src.as_ptr();
    let yp = y_dst.as_mut_ptr();
    let cbp = cb_dst.as_mut_ptr();
    let crp = cr_dst.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let v_kr = _mm256_set1_ps(0.299);
    let v_kg = _mm256_set1_ps(0.587);
    let v_kb = _mm256_set1_ps(0.114);
    let v_inv_cb = _mm256_set1_ps(0.5 / 0.886);
    let v_inv_cr = _mm256_set1_ps(0.5 / 0.701);

    for ci in 0..chunks {
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(sptr.add(ci * 32));
        let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
        if _mm256_movemask_ps(active) == 0 {
            _mm256_storeu_ps(yp.add(ci * 8), v_zero);
            _mm256_storeu_ps(cbp.add(ci * 8), v_half);
            _mm256_storeu_ps(crp.add(ci * 8), v_half);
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
        let rr = _mm256_sqrt_ps(_mm256_max_ps(sr, v_zero));
        let gg = _mm256_sqrt_ps(_mm256_max_ps(sg, v_zero));
        let bb = _mm256_sqrt_ps(_mm256_max_ps(sb, v_zero));
        let yy = _mm256_fmadd_ps(v_kb, bb, _mm256_fmadd_ps(v_kg, gg, _mm256_mul_ps(v_kr, rr)));
        let cbo = _mm256_fmadd_ps(_mm256_sub_ps(bb, yy), v_inv_cb, v_half);
        let cro = _mm256_fmadd_ps(_mm256_sub_ps(rr, yy), v_inv_cr, v_half);

        if all_opaque {
            _mm256_storeu_ps(yp.add(ci * 8), yy);
            _mm256_storeu_ps(cbp.add(ci * 8), cbo);
            _mm256_storeu_ps(crp.add(ci * 8), cro);
        } else {
            _mm256_storeu_ps(yp.add(ci * 8), _mm256_and_ps(yy, active));
            _mm256_storeu_ps(cbp.add(ci * 8), _mm256_blendv_ps(v_half, cbo, active));
            _mm256_storeu_ps(crp.add(ci * 8), _mm256_blendv_ps(v_half, cro, active));
        }
    }

    let done = chunks * 8;
    if done < n {
        denoise_rgba_to_ycbcr_row_scalar(
            &src[done * 4..],
            &mut y_dst[done..],
            &mut cb_dst[done..],
            &mut cr_dst[done..],
        );
    }
}

/// Fused YCbCr planar -> square -> premultiplied linear RGBA decode for `denoise`.
pub fn denoise_ycbcr_to_rgba_row(y_src: &[f32], cb_src: &[f32], cr_src: &[f32], dst: &mut [f32]) {
    let n = (dst.len() / 4)
        .min(y_src.len())
        .min(cb_src.len())
        .min(cr_src.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                denoise_ycbcr_to_rgba_row_avx2(
                    &y_src[..n],
                    &cb_src[..n],
                    &cr_src[..n],
                    &mut dst[..n * 4],
                );
            }
            return;
        }
    }
    denoise_ycbcr_to_rgba_row_scalar(&y_src[..n], &cb_src[..n], &cr_src[..n], &mut dst[..n * 4]);
}

pub(super) fn denoise_ycbcr_to_rgba_row_scalar(
    y_src: &[f32],
    cb_src: &[f32],
    cr_src: &[f32],
    dst: &mut [f32],
) {
    for (i, px) in dst.chunks_exact_mut(4).enumerate() {
        let yy = y_src[i];
        let cbd = cb_src[i] - 0.5;
        let crd = cr_src[i] - 0.5;
        let rr = (yy + 1.402 * crd).max(0.0);
        let gg = (yy - 0.344136 * cbd - 0.714136 * crd).max(0.0);
        let bb = (yy + 1.772 * cbd).max(0.0);
        let a = px[3];
        if a == 1.0 {
            px[0] = (rr * rr).min(1.0);
            px[1] = (gg * gg).min(1.0);
            px[2] = (bb * bb).min(1.0);
        } else {
            px[0] = (rr * rr * a).clamp(0.0, a);
            px[1] = (gg * gg * a).clamp(0.0, a);
            px[2] = (bb * bb * a).clamp(0.0, a);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn denoise_ycbcr_to_rgba_row_avx2(
    y_src: &[f32],
    cb_src: &[f32],
    cr_src: &[f32],
    dst: &mut [f32],
) {
    use std::arch::x86_64::*;
    let n = y_src.len();
    let chunks = n / 8;
    let yp = y_src.as_ptr();
    let cbp = cb_src.as_ptr();
    let crp = cr_src.as_ptr();
    let dptr = dst.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let v_1402 = _mm256_set1_ps(1.402);
    let v_0344 = _mm256_set1_ps(0.344136);
    let v_0714 = _mm256_set1_ps(0.714136);
    let v_1772 = _mm256_set1_ps(1.772);

    for ci in 0..chunks {
        let p = dptr.add(ci * 32);
        let (_, _, _, a) = load_soa8_avx2(p);
        let yy = _mm256_loadu_ps(yp.add(ci * 8));
        let cbd = _mm256_sub_ps(_mm256_loadu_ps(cbp.add(ci * 8)), v_half);
        let crd = _mm256_sub_ps(_mm256_loadu_ps(crp.add(ci * 8)), v_half);

        let rr = _mm256_max_ps(_mm256_fmadd_ps(v_1402, crd, yy), v_zero);
        let gg = _mm256_max_ps(
            _mm256_fnmadd_ps(v_0714, crd, _mm256_fnmadd_ps(v_0344, cbd, yy)),
            v_zero,
        );
        let bb = _mm256_max_ps(_mm256_fmadd_ps(v_1772, cbd, yy), v_zero);

        let r2 = _mm256_mul_ps(rr, rr);
        let g2 = _mm256_mul_ps(gg, gg);
        let b2 = _mm256_mul_ps(bb, bb);

        let all_opaque = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_EQ_OQ>(a, v_one)) == 0xFF;
        let (fr, fg, fb) = if all_opaque {
            (
                _mm256_min_ps(r2, v_one),
                _mm256_min_ps(g2, v_one),
                _mm256_min_ps(b2, v_one),
            )
        } else {
            (
                _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(r2, a), v_zero), a),
                _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(g2, a), v_zero), a),
                _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(b2, a), v_zero), a),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let done = chunks * 8;
    if done < n {
        denoise_ycbcr_to_rgba_row_scalar(
            &y_src[done..],
            &cb_src[done..],
            &cr_src[done..],
            &mut dst[done * 4..],
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
pub(super) unsafe fn eval_lut_4097_avx2(
    lut: &[f32; 4097],
    v: std::arch::x86_64::__m256,
) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let clamped = _mm256_min_ps(_mm256_max_ps(v, v_zero), v_one);
    let scaled = _mm256_mul_ps(clamped, _mm256_set1_ps(4096.0));
    let idx = _mm256_min_epi32(_mm256_cvttps_epi32(scaled), _mm256_set1_epi32(4095));
    let frac = _mm256_sub_ps(scaled, _mm256_cvtepi32_ps(idx));
    let p = lut.as_ptr();
    let v0 = _mm256_i32gather_ps::<4>(p, idx);
    let v1 = _mm256_i32gather_ps::<4>(p.add(1), idx);
    _mm256_fmadd_ps(_mm256_sub_ps(v1, v0), frac, v0)
}

#[inline(always)]
pub(super) fn eval_lut_4097_scalar(lut: &[f32; 4097], v: f32) -> f32 {
    let scaled = v.clamp(0.0, 1.0) * 4096.0;
    let idx = (scaled as usize).min(4095);
    let frac = scaled - idx as f32;
    let a = lut[idx];
    a + (lut[idx + 1] - a) * frac
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn cbrt_pos_avx2(x: std::arch::x86_64::__m256) -> std::arch::x86_64::__m256 {
    use std::arch::x86_64::*;
    let bits = _mm256_castps_si256(x);
    let mul_c = _mm256_set1_epi32(0x5555_5556_u32 as i32);
    let even = _mm256_srli_epi64(_mm256_mul_epu32(bits, mul_c), 32);
    let odd = _mm256_mul_epu32(_mm256_srli_epi64(bits, 32), mul_c);
    let div3 = _mm256_blend_epi32::<0b1010_1010>(even, odd);
    let y0 = _mm256_castsi256_ps(_mm256_add_epi32(div3, _mm256_set1_epi32(0x2a51_7d47)));
    let y0_3 = _mm256_mul_ps(_mm256_mul_ps(y0, y0), y0);
    let v_two = _mm256_set1_ps(2.0);
    let num = _mm256_fmadd_ps(v_two, x, y0_3);
    let den = _mm256_fmadd_ps(v_two, y0_3, x);
    let y1 = _mm256_div_ps(_mm256_mul_ps(y0, num), den);
    let y1_2 = _mm256_mul_ps(y1, y1);
    _mm256_mul_ps(
        _mm256_fmadd_ps(v_two, y1, _mm256_div_ps(x, y1_2)),
        _mm256_set1_ps(1.0 / 3.0),
    )
}

/// CIE Lab L-channel curve across a premultiplied RGBA f32 slice.
pub fn curves_l_row(pixels: &mut [f32], lut: &[f32; 4097]) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                curves_l_row_avx2(pixels, lut);
            }
            return;
        }
    }
    curves_l_row_scalar(pixels, lut);
}

pub(super) fn curves_l_row_scalar(pixels: &mut [f32], lut: &[f32; 4097]) {
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let c = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            let inv_a = 1.0 / alpha;
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let lab = crate::color::linear_to_lab(c);
        let new_l = eval_lut_4097_scalar(lut, (lab[0] * 0.01).clamp(0.0, 1.0)) * 100.0;
        let back = crate::color::lab_to_linear([new_l, lab[1], lab[2]]);
        let r = back[0].clamp(0.0, 1.0);
        let g = back[1].clamp(0.0, 1.0);
        let b = back[2].clamp(0.0, 1.0);
        if alpha == 1.0 {
            p[0] = r;
            p[1] = g;
            p[2] = b;
        } else {
            p[0] = r * alpha;
            p[1] = g * alpha;
            p[2] = b * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn curves_l_row_avx2(pixels: &mut [f32], lut: &[f32; 4097]) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();

    const INV_XN: f32 = 1.0 / 0.95047;
    const INV_ZN: f32 = 1.0 / 1.08883;
    const LAB_OFFSET: f32 = 16.0 / 116.0;
    const INV_116: f32 = 1.0 / 116.0;
    const INV_7_787: f32 = 1.0 / 7.787;

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_eps = _mm256_set1_ps(0.008_856);
    let v_7_787 = _mm256_set1_ps(7.787);
    let v_inv_7_787 = _mm256_set1_ps(INV_7_787);
    let v_off = _mm256_set1_ps(LAB_OFFSET);
    let v_116 = _mm256_set1_ps(116.0);
    let v_16 = _mm256_set1_ps(16.0);
    let v_inv_116 = _mm256_set1_ps(INV_116);
    let v_001 = _mm256_set1_ps(0.01);
    let v_100 = _mm256_set1_ps(100.0);
    let v_xn = _mm256_set1_ps(0.95047);
    let v_zn = _mm256_set1_ps(1.08883);

    let m_xr = _mm256_set1_ps(0.4124 * INV_XN);
    let m_xg = _mm256_set1_ps(0.3576 * INV_XN);
    let m_xb = _mm256_set1_ps(0.1805 * INV_XN);
    let m_yr = _mm256_set1_ps(0.2126);
    let m_yg = _mm256_set1_ps(0.7152);
    let m_yb = _mm256_set1_ps(0.0722);
    let m_zr = _mm256_set1_ps(0.0193 * INV_ZN);
    let m_zg = _mm256_set1_ps(0.1192 * INV_ZN);
    let m_zb = _mm256_set1_ps(0.9505 * INV_ZN);

    let i_rx = _mm256_set1_ps(3.2406);
    let i_ry = _mm256_set1_ps(-1.5372);
    let i_rz = _mm256_set1_ps(-0.4986);
    let i_gx = _mm256_set1_ps(-0.9689);
    let i_gy = _mm256_set1_ps(1.8758);
    let i_gz = _mm256_set1_ps(0.0415);
    let i_bx = _mm256_set1_ps(0.0557);
    let i_by = _mm256_set1_ps(-0.2040);
    let i_bz = _mm256_set1_ps(1.0570);

    let lab_f = |t: __m256| -> __m256 {
        let gt = _mm256_cmp_ps::<_CMP_GT_OQ>(t, v_eps);
        let safe_t = _mm256_blendv_ps(v_one, t, gt);
        let c = cbrt_pos_avx2(safe_t);
        let lin = _mm256_fmadd_ps(v_7_787, t, v_off);
        _mm256_blendv_ps(lin, c, gt)
    };
    let lab_finv = |t: __m256| -> __m256 {
        let t3 = _mm256_mul_ps(_mm256_mul_ps(t, t), t);
        let gt = _mm256_cmp_ps::<_CMP_GT_OQ>(t3, v_eps);
        let lin = _mm256_mul_ps(_mm256_sub_ps(t, v_off), v_inv_7_787);
        _mm256_blendv_ps(lin, t3, gt)
    };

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

        let xn = _mm256_fmadd_ps(m_xb, sb, _mm256_fmadd_ps(m_xg, sg, _mm256_mul_ps(m_xr, sr)));
        let yn = _mm256_fmadd_ps(m_yb, sb, _mm256_fmadd_ps(m_yg, sg, _mm256_mul_ps(m_yr, sr)));
        let zn = _mm256_fmadd_ps(m_zb, sb, _mm256_fmadd_ps(m_zg, sg, _mm256_mul_ps(m_zr, sr)));

        let fx = lab_f(xn);
        let fy = lab_f(yn);
        let fz = lab_f(zn);

        let l_val = _mm256_fmsub_ps(v_116, fy, v_16);
        let new_l = _mm256_mul_ps(eval_lut_4097_avx2(lut, _mm256_mul_ps(l_val, v_001)), v_100);
        let fy_new = _mm256_mul_ps(_mm256_add_ps(new_l, v_16), v_inv_116);
        let delta_fy = _mm256_sub_ps(fy_new, fy);
        let fx_new = _mm256_add_ps(fx, delta_fy);
        let fz_new = _mm256_add_ps(fz, delta_fy);

        let x_out = _mm256_mul_ps(v_xn, lab_finv(fx_new));
        let y_out = lab_finv(fy_new);
        let z_out = _mm256_mul_ps(v_zn, lab_finv(fz_new));

        let rr = _mm256_min_ps(
            _mm256_max_ps(
                _mm256_fmadd_ps(
                    i_rz,
                    z_out,
                    _mm256_fmadd_ps(i_ry, y_out, _mm256_mul_ps(i_rx, x_out)),
                ),
                v_zero,
            ),
            v_one,
        );
        let rg = _mm256_min_ps(
            _mm256_max_ps(
                _mm256_fmadd_ps(
                    i_gz,
                    z_out,
                    _mm256_fmadd_ps(i_gy, y_out, _mm256_mul_ps(i_gx, x_out)),
                ),
                v_zero,
            ),
            v_one,
        );
        let rb = _mm256_min_ps(
            _mm256_max_ps(
                _mm256_fmadd_ps(
                    i_bz,
                    z_out,
                    _mm256_fmadd_ps(i_by, y_out, _mm256_mul_ps(i_bx, x_out)),
                ),
                v_zero,
            ),
            v_one,
        );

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
        curves_l_row_scalar(&mut pixels[tail..], lut);
    }
}

/// HSL hue (`is_hue == true`) or saturation (`is_hue == false`) curve across a premultiplied RGBA f32 slice.
pub fn curves_hs_row(pixels: &mut [f32], lut: &[f32; 4097], is_hue: bool) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                curves_hs_row_avx2(pixels, lut, is_hue);
            }
            return;
        }
    }
    curves_hs_row_scalar(pixels, lut, is_hue);
}

pub(super) fn curves_hs_row_scalar(pixels: &mut [f32], lut: &[f32; 4097], is_hue: bool) {
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let color = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            let inv_a = 1.0 / alpha;
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let (h, s, l) = hsl_decompose_scalar(color);
        let out = if is_hue {
            let mut h_new = eval_lut_4097_scalar(lut, h);
            h_new -= h_new.floor();
            hsl_compose_scalar(h_new, s, l)
        } else {
            hsl_compose_scalar(h, eval_lut_4097_scalar(lut, s), l)
        };
        if alpha == 1.0 {
            p[0] = out[0];
            p[1] = out[1];
            p[2] = out[2];
        } else {
            p[0] = out[0] * alpha;
            p[1] = out[1] * alpha;
            p[2] = out[2] * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn curves_hs_row_avx2(pixels: &mut [f32], lut: &[f32; 4097], is_hue: bool) {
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

        let (h, s, l) = hsl_decompose_avx2(sr, sg, sb);
        let (rr, rg, rb) = if is_hue {
            let h_raw = eval_lut_4097_avx2(lut, h);
            let h_new = _mm256_sub_ps(h_raw, _mm256_floor_ps(h_raw));
            hsl_compose_avx2(h_new, s, l)
        } else {
            let s_new = eval_lut_4097_avx2(lut, s);
            hsl_compose_avx2(h, s_new, l)
        };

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
        curves_hs_row_scalar(&mut pixels[tail..], lut, is_hue);
    }
}

/// Dark-channel transmission extraction for `dehaze`: `dst[i] = clamp(1 - min(r,g,b) * omega_over_air, 0, 1)`.
pub fn dehaze_extract_transmission_row(src: &[f32], dst: &mut [f32], omega_over_air: f32) {
    let n = (src.len() / 4).min(dst.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                dehaze_extract_transmission_row_avx2(&src[..n * 4], &mut dst[..n], omega_over_air);
            }
            return;
        }
    }
    dehaze_extract_transmission_row_scalar(&src[..n * 4], &mut dst[..n], omega_over_air);
}

pub(super) fn dehaze_extract_transmission_row_scalar(
    src: &[f32],
    dst: &mut [f32],
    omega_over_air: f32,
) {
    for (px, slot) in src.chunks_exact(4).zip(dst.iter_mut()) {
        let dark = px[0].min(px[1]).min(px[2]);
        *slot = (1.0 - dark * omega_over_air).clamp(0.0, 1.0);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dehaze_extract_transmission_row_avx2(src: &[f32], dst: &mut [f32], omega_over_air: f32) {
    use std::arch::x86_64::*;
    let n = dst.len();
    let chunks = n / 8;
    let sptr = src.as_ptr();
    let dptr = dst.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_woa = _mm256_set1_ps(omega_over_air);

    for ci in 0..chunks {
        let (r, g, b, _) = load_soa8_avx2(sptr.add(ci * 32));
        let dark = _mm256_min_ps(_mm256_min_ps(r, g), b);
        let t = _mm256_min_ps(
            _mm256_max_ps(_mm256_fnmadd_ps(dark, v_woa, v_one), v_zero),
            v_one,
        );
        _mm256_storeu_ps(dptr.add(ci * 8), t);
    }
    let done = chunks * 8;
    if done < n {
        dehaze_extract_transmission_row_scalar(&src[done * 4..], &mut dst[done..], omega_over_air);
    }
}

/// Apply blurred transmission map to recover dehazed RGBA pixels.
pub fn dehaze_apply_row(
    pixels: &mut [f32],
    trans: &[f32],
    air: [f32; 3],
    air_luma: f32,
    t_floor: f32,
) {
    let n = (pixels.len() / 4).min(trans.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                dehaze_apply_row_avx2(&mut pixels[..n * 4], &trans[..n], air, air_luma, t_floor);
            }
            return;
        }
    }
    dehaze_apply_row_scalar(&mut pixels[..n * 4], &trans[..n], air, air_luma, t_floor);
}

pub(super) fn dehaze_apply_row_scalar(
    pixels: &mut [f32],
    trans: &[f32],
    air: [f32; 3],
    air_luma: f32,
    t_floor: f32,
) {
    for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
        let alpha = px[3];
        if alpha <= 0.0 {
            continue;
        }
        let t = trans[i].clamp(0.0, 1.0).sqrt().clamp(t_floor, 1.0);
        let inv_t = 1.0 / t;
        let (s0, s1, s2) = if alpha == 1.0 {
            (px[0], px[1], px[2])
        } else {
            let inv_a = 1.0 / alpha;
            (px[0] * inv_a, px[1] * inv_a, px[2] * inv_a)
        };
        let lum_in = 0.2126 * s0 + 0.7152 * s1 + 0.0722 * s2;
        let lum_recovered = (lum_in - air_luma) * inv_t + air_luma;
        let mut recovered = [
            0.65 * ((s0 - air[0]) * inv_t + air[0]) + 0.35 * lum_recovered,
            0.65 * ((s1 - air[1]) * inv_t + air[1]) + 0.35 * lum_recovered,
            0.65 * ((s2 - air[2]) * inv_t + air[2]) + 0.35 * lum_recovered,
        ];
        let chroma_in = s0.max(s1).max(s2) - s0.min(s1).min(s2);
        if chroma_in <= 0.03 && t >= 0.5 {
            let lum_out = 0.2126 * recovered[0] + 0.7152 * recovered[1] + 0.0722 * recovered[2];
            if lum_out > 1e-6 {
                for value in recovered.iter_mut() {
                    if *value > 1e-6 {
                        let gain = (lum_out / *value).clamp(0.90, 1.10);
                        *value *= gain;
                    }
                }
            }
        }
        if alpha == 1.0 {
            px[0] = recovered[0].clamp(0.0, 1.0);
            px[1] = recovered[1].clamp(0.0, 1.0);
            px[2] = recovered[2].clamp(0.0, 1.0);
        } else {
            px[0] = recovered[0].clamp(0.0, 1.0) * alpha;
            px[1] = recovered[1].clamp(0.0, 1.0) * alpha;
            px[2] = recovered[2].clamp(0.0, 1.0) * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dehaze_apply_row_avx2(
    pixels: &mut [f32],
    trans: &[f32],
    air: [f32; 3],
    air_luma: f32,
    t_floor: f32,
) {
    use std::arch::x86_64::*;
    let n = trans.len();
    let chunks = n / 8;
    let pptr = pixels.as_mut_ptr();
    let tptr = trans.as_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let v_tfloor = _mm256_set1_ps(t_floor);
    let v_lr = _mm256_set1_ps(0.2126);
    let v_lg = _mm256_set1_ps(0.7152);
    let v_lb = _mm256_set1_ps(0.0722);
    let v_al = _mm256_set1_ps(air_luma);
    let v_a0 = _mm256_set1_ps(air[0]);
    let v_a1 = _mm256_set1_ps(air[1]);
    let v_a2 = _mm256_set1_ps(air[2]);
    let v_065 = _mm256_set1_ps(0.65);
    let v_035 = _mm256_set1_ps(0.35);
    let v_003 = _mm256_set1_ps(0.03);
    let v_eps = _mm256_set1_ps(1e-6);
    let v_090 = _mm256_set1_ps(0.90);
    let v_110 = _mm256_set1_ps(1.10);

    for ci in 0..chunks {
        let p = pptr.add(ci * 32);
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(p);
        let active = _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero);
        if _mm256_movemask_ps(active) == 0 {
            continue;
        }
        let all_opaque = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_EQ_OQ>(a, v_one)) == 0xFF;
        let (s0, s1, s2) = if all_opaque {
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

        let tr_raw = _mm256_min_ps(
            _mm256_max_ps(_mm256_loadu_ps(tptr.add(ci * 8)), v_zero),
            v_one,
        );
        let t = _mm256_min_ps(_mm256_max_ps(_mm256_sqrt_ps(tr_raw), v_tfloor), v_one);
        let inv_t = _mm256_div_ps(v_one, t);

        let lum_in = _mm256_fmadd_ps(v_lb, s2, _mm256_fmadd_ps(v_lg, s1, _mm256_mul_ps(v_lr, s0)));
        let lum_rec = _mm256_fmadd_ps(_mm256_sub_ps(lum_in, v_al), inv_t, v_al);
        let lum_term = _mm256_mul_ps(v_035, lum_rec);

        let mut r0 = _mm256_fmadd_ps(
            v_065,
            _mm256_fmadd_ps(_mm256_sub_ps(s0, v_a0), inv_t, v_a0),
            lum_term,
        );
        let mut r1 = _mm256_fmadd_ps(
            v_065,
            _mm256_fmadd_ps(_mm256_sub_ps(s1, v_a1), inv_t, v_a1),
            lum_term,
        );
        let mut r2 = _mm256_fmadd_ps(
            v_065,
            _mm256_fmadd_ps(_mm256_sub_ps(s2, v_a2), inv_t, v_a2),
            lum_term,
        );

        let vmax = _mm256_max_ps(_mm256_max_ps(s0, s1), s2);
        let vmin = _mm256_min_ps(_mm256_min_ps(s0, s1), s2);
        let neutral = _mm256_and_ps(
            _mm256_cmp_ps::<_CMP_LE_OQ>(_mm256_sub_ps(vmax, vmin), v_003),
            _mm256_cmp_ps::<_CMP_GE_OQ>(t, v_half),
        );
        if _mm256_movemask_ps(neutral) != 0 {
            let lum_out =
                _mm256_fmadd_ps(v_lb, r2, _mm256_fmadd_ps(v_lg, r1, _mm256_mul_ps(v_lr, r0)));
            let n_ok = _mm256_and_ps(neutral, _mm256_cmp_ps::<_CMP_GT_OQ>(lum_out, v_eps));
            let damp = |v: __m256| -> __m256 {
                let m = _mm256_and_ps(n_ok, _mm256_cmp_ps::<_CMP_GT_OQ>(v, v_eps));
                let safe_v = _mm256_blendv_ps(v_one, v, m);
                let gain =
                    _mm256_min_ps(_mm256_max_ps(_mm256_div_ps(lum_out, safe_v), v_090), v_110);
                _mm256_blendv_ps(v, _mm256_mul_ps(v, gain), m)
            };
            r0 = damp(r0);
            r1 = damp(r1);
            r2 = damp(r2);
        }

        let cr = _mm256_min_ps(_mm256_max_ps(r0, v_zero), v_one);
        let cg = _mm256_min_ps(_mm256_max_ps(r1, v_zero), v_one);
        let cb = _mm256_min_ps(_mm256_max_ps(r2, v_zero), v_one);

        let (fr, fg, fb) = if all_opaque {
            (cr, cg, cb)
        } else {
            (
                _mm256_blendv_ps(orig_r, _mm256_mul_ps(cr, a), active),
                _mm256_blendv_ps(orig_g, _mm256_mul_ps(cg, a), active),
                _mm256_blendv_ps(orig_b, _mm256_mul_ps(cb, a), active),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let done = chunks * 8;
    if done < n {
        dehaze_apply_row_scalar(
            &mut pixels[done * 4..],
            &trans[done..],
            air,
            air_luma,
            t_floor,
        );
    }
}

/// Apply 3x3 height-map relief lighting across interior pixels `x in 1..w-1` of a single row.
#[allow(clippy::too_many_arguments)]
pub fn relief_apply_row(
    row_u: &[f32],
    row_c: &[f32],
    row_d: &[f32],
    dst_mid: &mut [f32],
    half_gain: f32,
    lx: f32,
    ly: f32,
    strength: f32,
) {
    let inner = (dst_mid.len() / 4)
        .min(row_c.len().saturating_sub(2))
        .min(row_u.len().saturating_sub(2))
        .min(row_d.len().saturating_sub(2));
    if inner == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection, and `inner + 2 <= row_{u,c,d}.len()`.
            unsafe {
                relief_apply_row_avx2(
                    row_u,
                    row_c,
                    row_d,
                    &mut dst_mid[..inner * 4],
                    inner,
                    half_gain,
                    lx,
                    ly,
                    strength,
                );
            }
            return;
        }
    }
    relief_apply_row_scalar(
        row_u,
        row_c,
        row_d,
        &mut dst_mid[..inner * 4],
        inner,
        half_gain,
        lx,
        ly,
        strength,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn relief_apply_row_scalar(
    row_u: &[f32],
    row_c: &[f32],
    row_d: &[f32],
    dst_mid: &mut [f32],
    inner: usize,
    half_gain: f32,
    lx: f32,
    ly: f32,
    strength: f32,
) {
    for i in 0..inner {
        let h_here = row_c[i + 1];
        if h_here < 0.0 {
            continue;
        }
        let hl = if row_c[i] >= 0.0 { row_c[i] } else { h_here };
        let hr = if row_c[i + 2] >= 0.0 {
            row_c[i + 2]
        } else {
            h_here
        };
        let hu = if row_u[i + 1] >= 0.0 {
            row_u[i + 1]
        } else {
            h_here
        };
        let hd = if row_d[i + 1] >= 0.0 {
            row_d[i + 1]
        } else {
            h_here
        };
        let nx = -(hr - hl) * half_gain;
        let ny = -(hd - hu) * half_gain;
        let inv_norm = 1.0 / (nx * nx + ny * ny + 1.0).sqrt();
        let tilt = (nx * lx + ny * ly) * inv_norm;
        let factor = (1.0 + strength * tilt).clamp(0.0, 4.0);
        let px = &mut dst_mid[i * 4..i * 4 + 4];
        px[0] = (px[0] * factor).clamp(0.0, 1.0);
        px[1] = (px[1] * factor).clamp(0.0, 1.0);
        px[2] = (px[2] * factor).clamp(0.0, 1.0);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn relief_apply_row_avx2(
    row_u: &[f32],
    row_c: &[f32],
    row_d: &[f32],
    dst_mid: &mut [f32],
    inner: usize,
    half_gain: f32,
    lx: f32,
    ly: f32,
    strength: f32,
) {
    use std::arch::x86_64::*;
    let chunks = inner / 8;
    let ru = row_u.as_ptr();
    let rc = row_c.as_ptr();
    let rd = row_d.as_ptr();
    let dptr = dst_mid.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_four = _mm256_set1_ps(4.0);
    let v_hg = _mm256_set1_ps(half_gain);
    let v_lx = _mm256_set1_ps(lx);
    let v_ly = _mm256_set1_ps(ly);
    let v_str = _mm256_set1_ps(strength);

    for ci in 0..chunks {
        let x = ci * 8;
        let h_here = _mm256_loadu_ps(rc.add(x + 1));
        let active = _mm256_cmp_ps::<_CMP_GE_OQ>(h_here, v_zero);
        if _mm256_movemask_ps(active) == 0 {
            continue;
        }
        let hl_raw = _mm256_loadu_ps(rc.add(x));
        let hr_raw = _mm256_loadu_ps(rc.add(x + 2));
        let hu_raw = _mm256_loadu_ps(ru.add(x + 1));
        let hd_raw = _mm256_loadu_ps(rd.add(x + 1));

        let hl = _mm256_blendv_ps(h_here, hl_raw, _mm256_cmp_ps::<_CMP_GE_OQ>(hl_raw, v_zero));
        let hr = _mm256_blendv_ps(h_here, hr_raw, _mm256_cmp_ps::<_CMP_GE_OQ>(hr_raw, v_zero));
        let hu = _mm256_blendv_ps(h_here, hu_raw, _mm256_cmp_ps::<_CMP_GE_OQ>(hu_raw, v_zero));
        let hd = _mm256_blendv_ps(h_here, hd_raw, _mm256_cmp_ps::<_CMP_GE_OQ>(hd_raw, v_zero));

        let nx = _mm256_mul_ps(_mm256_sub_ps(hl, hr), v_hg);
        let ny = _mm256_mul_ps(_mm256_sub_ps(hu, hd), v_hg);
        let norm = _mm256_sqrt_ps(_mm256_fmadd_ps(ny, ny, _mm256_fmadd_ps(nx, nx, v_one)));
        let tilt = _mm256_div_ps(_mm256_fmadd_ps(ny, v_ly, _mm256_mul_ps(nx, v_lx)), norm);
        let factor = _mm256_min_ps(
            _mm256_max_ps(_mm256_fmadd_ps(v_str, tilt, v_one), v_zero),
            v_four,
        );

        let p = dptr.add(ci * 32);
        let (r, g, b, a) = load_soa8_avx2(p);
        let sr = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(r, factor), v_zero), v_one);
        let sg = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(g, factor), v_zero), v_one);
        let sb = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(b, factor), v_zero), v_one);
        let fr = _mm256_blendv_ps(r, sr, active);
        let fg = _mm256_blendv_ps(g, sg, active);
        let fb = _mm256_blendv_ps(b, sb, active);
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let done = chunks * 8;
    if done < inner {
        relief_apply_row_scalar(
            &row_u[done..],
            &row_c[done..],
            &row_d[done..],
            &mut dst_mid[done * 4..],
            inner - done,
            half_gain,
            lx,
            ly,
            strength,
        );
    }
}

/// Apply display-space radial vignette across a horizontal pixel span.
#[allow(clippy::too_many_arguments)]
pub fn vignette_span_row(
    pixels: &mut [f32],
    nx2: &[f32],
    ny2: f32,
    radius: f32,
    radius_sq: f32,
    inv_soft: f32,
    strength: f32,
) {
    let n = (pixels.len() / 4).min(nx2.len());
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                vignette_span_row_avx2(
                    &mut pixels[..n * 4],
                    &nx2[..n],
                    ny2,
                    radius,
                    radius_sq,
                    inv_soft,
                    strength,
                );
            }
            return;
        }
    }
    vignette_span_row_scalar(
        &mut pixels[..n * 4],
        &nx2[..n],
        ny2,
        radius,
        radius_sq,
        inv_soft,
        strength,
    );
}

pub(super) fn vignette_span_row_scalar(
    pixels: &mut [f32],
    nx2: &[f32],
    ny2: f32,
    radius: f32,
    radius_sq: f32,
    inv_soft: f32,
    strength: f32,
) {
    for (i, p) in pixels.chunks_exact_mut(4).enumerate() {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let d2 = nx2[i] + ny2;
        if d2 <= radius_sq {
            continue;
        }
        let t = ((d2.sqrt() - radius) * inv_soft).clamp(0.0, 1.0);
        let falloff = 1.0 - strength * (t * t * (3.0 - 2.0 * t));
        if falloff == 1.0 {
            continue;
        }
        if alpha == 1.0 {
            let d = srgb_encode_rgb_fast([p[0], p[1], p[2]]);
            let out = srgb_decode_rgb_fast([d[0] * falloff, d[1] * falloff, d[2] * falloff]);
            p[0] = out[0];
            p[1] = out[1];
            p[2] = out[2];
        } else {
            let inv_a = 1.0 / alpha;
            let d = srgb_encode_rgb_fast([p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]);
            let out = srgb_decode_rgb_fast([d[0] * falloff, d[1] * falloff, d[2] * falloff]);
            p[0] = out[0] * alpha;
            p[1] = out[1] * alpha;
            p[2] = out[2] * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn vignette_span_row_avx2(
    pixels: &mut [f32],
    nx2: &[f32],
    ny2: f32,
    radius: f32,
    radius_sq: f32,
    inv_soft: f32,
    strength: f32,
) {
    use std::arch::x86_64::*;
    let n = nx2.len();
    let chunks = n / 8;
    let pptr = pixels.as_mut_ptr();
    let xptr = nx2.as_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_three = _mm256_set1_ps(3.0);
    let v_ny2 = _mm256_set1_ps(ny2);
    let v_r = _mm256_set1_ps(radius);
    let v_r2 = _mm256_set1_ps(radius_sq);
    let v_inv_soft = _mm256_set1_ps(inv_soft);
    let v_str = _mm256_set1_ps(strength);

    for ci in 0..chunks {
        let d2 = _mm256_add_ps(_mm256_loadu_ps(xptr.add(ci * 8)), v_ny2);
        let outside = _mm256_cmp_ps::<_CMP_GT_OQ>(d2, v_r2);
        if _mm256_movemask_ps(outside) == 0 {
            continue;
        }
        let p = pptr.add(ci * 32);
        let (orig_r, orig_g, orig_b, a) = load_soa8_avx2(p);
        let active = _mm256_and_ps(outside, _mm256_cmp_ps::<_CMP_GT_OQ>(a, v_zero));
        if _mm256_movemask_ps(active) == 0 {
            continue;
        }
        let t = _mm256_min_ps(
            _mm256_max_ps(
                _mm256_mul_ps(_mm256_sub_ps(_mm256_sqrt_ps(d2), v_r), v_inv_soft),
                v_zero,
            ),
            v_one,
        );
        let smooth = _mm256_mul_ps(_mm256_mul_ps(t, t), _mm256_fnmadd_ps(v_two, t, v_three));
        let falloff = _mm256_fnmadd_ps(v_str, smooth, v_one);
        let write_mask = _mm256_and_ps(active, _mm256_cmp_ps::<_CMP_NEQ_OQ>(falloff, v_one));
        if _mm256_movemask_ps(write_mask) == 0 {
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

        let d0 = _mm256_mul_ps(srgb_encode_extended_avx2(sr), falloff);
        let d1 = _mm256_mul_ps(srgb_encode_extended_avx2(sg), falloff);
        let d2 = _mm256_mul_ps(srgb_encode_extended_avx2(sb), falloff);

        let lr = srgb_decode_extended_avx2(d0);
        let lg = srgb_decode_extended_avx2(d1);
        let lb = srgb_decode_extended_avx2(d2);

        let (fr, fg, fb) = if all_opaque {
            (
                _mm256_blendv_ps(orig_r, lr, write_mask),
                _mm256_blendv_ps(orig_g, lg, write_mask),
                _mm256_blendv_ps(orig_b, lb, write_mask),
            )
        } else {
            (
                _mm256_blendv_ps(orig_r, _mm256_mul_ps(lr, a), write_mask),
                _mm256_blendv_ps(orig_g, _mm256_mul_ps(lg, a), write_mask),
                _mm256_blendv_ps(orig_b, _mm256_mul_ps(lb, a), write_mask),
            )
        };
        store_soa8_avx2(p, fr, fg, fb, a);
    }

    let done = chunks * 8;
    if done < n {
        vignette_span_row_scalar(
            &mut pixels[done * 4..],
            &nx2[done..],
            ny2,
            radius,
            radius_sq,
            inv_soft,
            strength,
        );
    }
}

/// 8-range black-and-white conversion across a premultiplied RGBA f32 slice.
pub fn black_and_white_with_ranges_row(
    pixels: &mut [f32],
    weights: [f32; 3],
    tint: Option<[f32; 3]>,
    amount: f32,
    clamped: &[f32; 8],
) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2 and FMA verified by runtime feature detection.
            unsafe {
                black_and_white_with_ranges_row_avx2(pixels, weights, tint, amount, clamped);
            }
            return;
        }
    }
    black_and_white_with_ranges_row_scalar(pixels, weights, tint, amount, clamped);
}

pub(super) fn black_and_white_with_ranges_row_scalar(
    pixels: &mut [f32],
    weights: [f32; 3],
    tint: Option<[f32; 3]>,
    amount: f32,
    clamped: &[f32; 8],
) {
    let one_m_amt = 1.0 - amount;
    for p in pixels.chunks_exact_mut(4) {
        let alpha = p[3];
        if alpha <= 0.0 {
            continue;
        }
        let input = if alpha == 1.0 {
            [p[0], p[1], p[2]]
        } else {
            let inv_a = 1.0 / alpha;
            [p[0] * inv_a, p[1] * inv_a, p[2] * inv_a]
        };
        let mut gray = weights[0] * input[0] + weights[1] * input[1] + weights[2] * input[2];
        if input[0] != input[1] || input[1] != input[2] {
            let enc = srgb_encode_rgb_fast(input);
            let (h, s, _) = hsl_decompose_scalar(enc);
            if s > 0.0 {
                let (lo, hi, w1) = hsl_range_pair_bounded_scalar((h * 360.0).clamp(0.0, 359.99997));
                let band_mix = (1.0 - w1) * clamped[lo] + w1 * clamped[hi];
                gray *= 1.0 + s * (band_mix - 1.0);
            }
        }
        let bw = match tint {
            Some(t) => [
                (gray * t[0]).clamp(0.0, 1.0),
                (gray * t[1]).clamp(0.0, 1.0),
                (gray * t[2]).clamp(0.0, 1.0),
            ],
            None => {
                let g = gray.clamp(0.0, 1.0);
                [g, g, g]
            }
        };
        let rr = input[0] * one_m_amt + bw[0] * amount;
        let rg = input[1] * one_m_amt + bw[1] * amount;
        let rb = input[2] * one_m_amt + bw[2] * amount;
        if alpha == 1.0 {
            p[0] = rr;
            p[1] = rg;
            p[2] = rb;
        } else {
            p[0] = rr * alpha;
            p[1] = rg * alpha;
            p[2] = rb * alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn black_and_white_with_ranges_row_avx2(
    pixels: &mut [f32],
    weights: [f32; 3],
    tint: Option<[f32; 3]>,
    amount: f32,
    clamped: &[f32; 8],
) {
    use std::arch::x86_64::*;
    let n_px = pixels.len() / 4;
    let chunks = n_px / 8;
    let ptr = pixels.as_mut_ptr();

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_360 = _mm256_set1_ps(360.0);
    let v_max_deg = _mm256_set1_ps(359.99997);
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

    let v_t1 = _mm256_set1_ps(30.0);
    let v_t2 = _mm256_set1_ps(60.0);
    let v_t3 = _mm256_set1_ps(120.0);
    let v_t4 = _mm256_set1_ps(180.0);
    let v_t5 = _mm256_set1_ps(240.0);
    let v_t6 = _mm256_set1_ps(280.0);
    let v_t7 = _mm256_set1_ps(315.0);
    let v_i1 = _mm256_set1_epi32(1);
    let v_i7 = _mm256_set1_epi32(7);
    let v_knots = _mm256_setr_ps(0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 280.0, 315.0);
    let v_inv_spans = _mm256_setr_ps(
        1.0 / 30.0,
        1.0 / 30.0,
        1.0 / 60.0,
        1.0 / 60.0,
        1.0 / 60.0,
        1.0 / 40.0,
        1.0 / 35.0,
        1.0 / 45.0,
    );
    let v_cr = _mm256_setr_ps(
        clamped[0], clamped[1], clamped[2], clamped[3], clamped[4], clamped[5], clamped[6],
        clamped[7],
    );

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

        let mut gray = _mm256_add_ps(
            _mm256_add_ps(_mm256_mul_ps(v_w0, sr), _mm256_mul_ps(v_w1, sg)),
            _mm256_mul_ps(v_w2, sb),
        );
        let non_gray = _mm256_or_ps(
            _mm256_cmp_ps::<_CMP_NEQ_OQ>(sr, sg),
            _mm256_cmp_ps::<_CMP_NEQ_OQ>(sg, sb),
        );
        if _mm256_movemask_ps(non_gray) != 0 {
            let e0 = srgb_encode_extended_avx2(sr);
            let e1 = srgb_encode_extended_avx2(sg);
            let e2 = srgb_encode_extended_avx2(sb);
            let (h, s, _) = hsl_decompose_avx2(e0, e1, e2);
            let h_deg = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(h, v_360), v_zero), v_max_deg);

            let mut lo = _mm256_setzero_si256();
            lo = _mm256_sub_epi32(
                lo,
                _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t1)),
            );
            lo = _mm256_sub_epi32(
                lo,
                _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t2)),
            );
            lo = _mm256_sub_epi32(
                lo,
                _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t3)),
            );
            lo = _mm256_sub_epi32(
                lo,
                _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t4)),
            );
            lo = _mm256_sub_epi32(
                lo,
                _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t5)),
            );
            lo = _mm256_sub_epi32(
                lo,
                _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t6)),
            );
            lo = _mm256_sub_epi32(
                lo,
                _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(h_deg, v_t7)),
            );
            let hi = _mm256_and_si256(_mm256_add_epi32(lo, v_i1), v_i7);

            let base_h = _mm256_permutevar8x32_ps(v_knots, lo);
            let inv_span = _mm256_permutevar8x32_ps(v_inv_spans, lo);
            let w1 = _mm256_mul_ps(_mm256_sub_ps(h_deg, base_h), inv_span);
            let w0 = _mm256_sub_ps(v_one, w1);
            let band_mix = _mm256_fmadd_ps(
                w1,
                _mm256_permutevar8x32_ps(v_cr, hi),
                _mm256_mul_ps(w0, _mm256_permutevar8x32_ps(v_cr, lo)),
            );
            let scale = _mm256_fmadd_ps(s, _mm256_sub_ps(band_mix, v_one), v_one);
            let mod_gray = _mm256_mul_ps(gray, scale);
            let use_mod = _mm256_and_ps(non_gray, _mm256_cmp_ps::<_CMP_GT_OQ>(s, v_zero));
            gray = _mm256_blendv_ps(gray, mod_gray, use_mod);
        }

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
        black_and_white_with_ranges_row_scalar(&mut pixels[tail..], weights, tint, amount, clamped);
    }
}
