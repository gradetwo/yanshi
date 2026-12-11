#![allow(unsafe_code)]
//! Runtime-dispatched SIMD kernels (x86_64 AVX2 / F16C) with portable scalar fallbacks.

use crate::blend::{blend_pixel, BlendMode};
use crate::color::{
    composite_over_linear_u8lut, linear_premul_to_u8x4_u8lut, LinearRgba, SRGB_ENCODE_LUT_SIZE,
};

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn has_avx2() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| std::arch::is_x86_feature_detected!("avx2"))
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn has_f16c() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        std::arch::is_x86_feature_detected!("avx") && std::arch::is_x86_feature_detected!("f16c")
    })
}

/// Premultiplied source-over compositing for a contiguous row of RGBA `f32` pixels:
#[inline]
pub fn composite_normal_row(dst: &mut [f32], src: &[f32], factor: f32) {
    debug_assert_eq!(dst.len(), src.len());
    debug_assert_eq!(dst.len() % 4, 0);
    if factor <= 0.0 || dst.is_empty() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slices have identical lengths and valid alignment for unaligned loads/stores.
            unsafe { composite_normal_row_avx2(dst, src, factor) };
            return;
        }
    }
    composite_normal_row_scalar(dst, src, factor);
}

#[inline]
fn composite_normal_row_scalar(dst: &mut [f32], src: &[f32], factor: f32) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let sa = s[3] * factor;
        if sa <= 0.0 {
            continue;
        }
        let inv = 1.0 - sa;
        d[0] = s[0] * factor + d[0] * inv;
        d[1] = s[1] * factor + d[1] * inv;
        d[2] = s[2] * factor + d[2] * inv;
        d[3] = sa + d[3] * inv;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn composite_normal_row_avx2(dst: &mut [f32], src: &[f32], factor: f32) {
    use std::arch::x86_64::*;

    let len = dst.len();
    let v_factor = _mm256_set1_ps(factor);
    let v_one = _mm256_set1_ps(1.0);
    let v_zero = _mm256_setzero_ps();
    let mut i = 0usize;

    while i + 8 <= len {
        let s_raw = _mm256_loadu_ps(src.as_ptr().add(i));
        let s = _mm256_mul_ps(s_raw, v_factor);
        let sa = _mm256_permute_ps(s, 0xFF);
        let gt_zero = _mm256_cmp_ps(sa, v_zero, _CMP_GT_OQ);
        if _mm256_movemask_ps(gt_zero) != 0 {
            let d = _mm256_loadu_ps(dst.as_ptr().add(i));
            let inv = _mm256_sub_ps(v_one, sa);
            let blended = _mm256_add_ps(s, _mm256_mul_ps(d, inv));
            let out = _mm256_blendv_ps(d, blended, gt_zero);
            _mm256_storeu_ps(dst.as_mut_ptr().add(i), out);
        }
        i += 8;
    }
    if i < len {
        composite_normal_row_scalar(&mut dst[i..], &src[i..], factor);
    }
}

/// Premultiplied source-over stroke dab row blending:
#[inline]
pub fn blend_stroke_row(dst: &mut [f32], mask_row: &[f32], cr: f32, cg: f32, cb: f32, ca: f32) {
    debug_assert_eq!(dst.len(), mask_row.len() * 4);
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && mask_row.len() >= 2 {
            // SAFETY: runtime AVX2 check passed; slice lengths verified by debug_assert and loop bounds.
            unsafe { blend_stroke_row_avx2(dst, mask_row, cr, cg, cb, ca) };
            return;
        }
    }
    blend_stroke_row_scalar(dst, mask_row, cr, cg, cb, ca);
}

#[inline]
fn blend_stroke_row_scalar(dst: &mut [f32], mask_row: &[f32], cr: f32, cg: f32, cb: f32, ca: f32) {
    for (&cov, d) in mask_row.iter().zip(dst.chunks_exact_mut(4)) {
        if cov > 0.0 {
            let a = ca * cov;
            let inv = 1.0 - a;
            d[0] = cr * a + d[0] * inv;
            d[1] = cg * a + d[1] * inv;
            d[2] = cb * a + d[2] * inv;
            d[3] = a + d[3] * inv;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blend_stroke_row_avx2(
    dst: &mut [f32],
    mask_row: &[f32],
    cr: f32,
    cg: f32,
    cb: f32,
    ca: f32,
) {
    use std::arch::x86_64::*;

    let n = mask_row.len();
    let v_color = _mm256_set_ps(1.0, cb, cg, cr, 1.0, cb, cg, cr);
    let v_one = _mm256_set1_ps(1.0);
    let mut i = 0usize;

    while i + 2 <= n {
        let c0 = *mask_row.get_unchecked(i);
        let c1 = *mask_row.get_unchecked(i + 1);
        if c0 > 0.0 && c1 > 0.0 {
            let a0 = ca * c0;
            let a1 = ca * c1;
            let v_a = _mm256_set_ps(a1, a1, a1, a1, a0, a0, a0, a0);
            let v_inv = _mm256_sub_ps(v_one, v_a);
            let src = _mm256_mul_ps(v_color, v_a);
            let ptr = dst.as_mut_ptr().add(i * 4);
            let d = _mm256_loadu_ps(ptr);
            let out = _mm256_add_ps(src, _mm256_mul_ps(d, v_inv));
            _mm256_storeu_ps(ptr, out);
        } else {
            if c0 > 0.0 {
                let a = ca * c0;
                let inv = 1.0 - a;
                let base = i * 4;
                dst[base] = cr * a + dst[base] * inv;
                dst[base + 1] = cg * a + dst[base + 1] * inv;
                dst[base + 2] = cb * a + dst[base + 2] * inv;
                dst[base + 3] = a + dst[base + 3] * inv;
            }
            if c1 > 0.0 {
                let a = ca * c1;
                let inv = 1.0 - a;
                let base = (i + 1) * 4;
                dst[base] = cr * a + dst[base] * inv;
                dst[base + 1] = cg * a + dst[base + 1] * inv;
                dst[base + 2] = cb * a + dst[base + 2] * inv;
                dst[base + 3] = a + dst[base + 3] * inv;
            }
        }
        i += 2;
    }
    if i < n {
        blend_stroke_row_scalar(&mut dst[i * 4..], &mask_row[i..], cr, cg, cb, ca);
    }
}

/// Quantize a row of linear `f32` RGBA pixels to IEEE-754 f16 precision and encode to sRGB `u8`.
pub fn encode_quantized_row_simd(
    src: &[f32],
    dst: &mut [u8],
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    bg_linear: Option<LinearRgba>,
    bg_bytes: [u8; 4],
) {
    debug_assert_eq!(src.len(), dst.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_f16c() && src.len() >= 8 {
            // SAFETY: runtime AVX + F16C check passed.
            unsafe { encode_quantized_row_f16c(src, dst, table, bg_linear, bg_bytes) };
            return;
        }
    }
    encode_quantized_row_scalar(src, dst, table, bg_linear, bg_bytes);
}

#[inline]
fn encode_quantized_row_scalar(
    src: &[f32],
    dst: &mut [u8],
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    bg_linear: Option<LinearRgba>,
    bg_bytes: [u8; 4],
) {
    if let Some(bg) = bg_linear {
        for (sp, dp) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            let bytes = if sp[3] == 0.0 && sp[0] == 0.0 && sp[1] == 0.0 && sp[2] == 0.0 {
                bg_bytes
            } else {
                let pixel = [
                    crate::half::quantize_f16(sp[0]),
                    crate::half::quantize_f16(sp[1]),
                    crate::half::quantize_f16(sp[2]),
                    crate::half::quantize_f16(sp[3]),
                ];
                composite_over_linear_u8lut(table, pixel, bg)
            };
            dp.copy_from_slice(&bytes);
        }
    } else {
        for (sp, dp) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            if sp[3] <= 0.0 {
                dp.copy_from_slice(&[0, 0, 0, 0]);
            } else {
                let pixel = [
                    crate::half::quantize_f16(sp[0]),
                    crate::half::quantize_f16(sp[1]),
                    crate::half::quantize_f16(sp[2]),
                    crate::half::quantize_f16(sp[3]),
                ];
                dp.copy_from_slice(&linear_premul_to_u8x4_u8lut(table, pixel));
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx", enable = "f16c")]
unsafe fn encode_quantized_row_f16c(
    src: &[f32],
    dst: &mut [u8],
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    bg_linear: Option<LinearRgba>,
    bg_bytes: [u8; 4],
) {
    use std::arch::x86_64::*;

    let len = src.len();
    let mut i = 0usize;
    let mut qbuf = [0.0f32; 8];
    let mut has_prev = false;
    let mut v_prev = _mm256_setzero_ps();
    let mut prev_u64 = 0u64;
    let bg_u32 = u32::from_ne_bytes(bg_bytes);
    let bg_u64 = (bg_u32 as u64) | ((bg_u32 as u64) << 32);

    if let Some(bg) = bg_linear {
        while i + 8 <= len {
            let v = _mm256_loadu_ps(src.as_ptr().add(i));
            if has_prev && _mm256_movemask_ps(_mm256_cmp_ps(v, v_prev, _CMP_EQ_OQ)) == 0xFF {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, prev_u64);
                i += 8;
                continue;
            }
            let sp = &src[i..i + 8];
            let p0 = [sp[0], sp[1], sp[2], sp[3]];
            let p1 = [sp[4], sp[5], sp[6], sp[7]];
            let p0_zero = p0[3] == 0.0 && p0[0] == 0.0 && p0[1] == 0.0 && p0[2] == 0.0;
            let p1_zero = p1[3] == 0.0 && p1[0] == 0.0 && p1[1] == 0.0 && p1[2] == 0.0;
            if p0_zero && p1_zero {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, bg_u64);
                v_prev = _mm256_setzero_ps();
                prev_u64 = bg_u64;
                has_prev = true;
            } else {
                let h = _mm256_cvtps_ph(v, _MM_FROUND_TO_NEAREST_INT);
                let q = _mm256_cvtph_ps(h);
                _mm256_storeu_ps(qbuf.as_mut_ptr(), q);
                let b0 = if p0_zero {
                    bg_bytes
                } else {
                    composite_over_linear_u8lut(table, [qbuf[0], qbuf[1], qbuf[2], qbuf[3]], bg)
                };
                let b1 = if p1_zero {
                    bg_bytes
                } else if p1 == p0 {
                    b0
                } else {
                    composite_over_linear_u8lut(table, [qbuf[4], qbuf[5], qbuf[6], qbuf[7]], bg)
                };
                dst[i..i + 4].copy_from_slice(&b0);
                dst[i + 4..i + 8].copy_from_slice(&b1);
                v_prev = _mm256_set_ps(p1[3], p1[2], p1[1], p1[0], p1[3], p1[2], p1[1], p1[0]);
                let b1_u32 = u32::from_ne_bytes(b1);
                prev_u64 = (b1_u32 as u64) | ((b1_u32 as u64) << 32);
                has_prev = true;
            }
            i += 8;
        }
    } else {
        while i + 8 <= len {
            let sp = &src[i..i + 8];
            let p0_zero = sp[3] <= 0.0;
            let p1_zero = sp[7] <= 0.0;
            if p0_zero && p1_zero {
                dst[i..i + 8].fill(0);
            } else {
                let v = _mm256_loadu_ps(src.as_ptr().add(i));
                let h = _mm256_cvtps_ph(v, _MM_FROUND_TO_NEAREST_INT);
                let q = _mm256_cvtph_ps(h);
                _mm256_storeu_ps(qbuf.as_mut_ptr(), q);
                let b0 = if p0_zero {
                    [0, 0, 0, 0]
                } else {
                    linear_premul_to_u8x4_u8lut(table, [qbuf[0], qbuf[1], qbuf[2], qbuf[3]])
                };
                let b1 = if p1_zero {
                    [0, 0, 0, 0]
                } else {
                    linear_premul_to_u8x4_u8lut(table, [qbuf[4], qbuf[5], qbuf[6], qbuf[7]])
                };
                dst[i..i + 4].copy_from_slice(&b0);
                dst[i + 4..i + 8].copy_from_slice(&b1);
            }
            i += 8;
        }
    }

    if i < len {
        encode_quantized_row_scalar(&src[i..], &mut dst[i..], table, bg_linear, bg_bytes);
    }
}

/// Contiguous row multiply-accumulate: `dst[i] += src[i] * weight`.
#[inline]
pub fn add_scaled_row(dst: &mut [f32], src: &[f32], weight: f32) {
    debug_assert_eq!(dst.len(), src.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slices have identical lengths.
            unsafe { add_scaled_row_avx2(dst, src, weight) };
            return;
        }
    }
    add_scaled_row_scalar(dst, src, weight);
}

#[inline]
fn add_scaled_row_scalar(dst: &mut [f32], src: &[f32], weight: f32) {
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d += s * weight;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn add_scaled_row_avx2(dst: &mut [f32], src: &[f32], weight: f32) {
    use std::arch::x86_64::*;

    let len = dst.len();
    let vw = _mm256_set1_ps(weight);
    let mut i = 0usize;
    while i + 16 <= len {
        let s0 = _mm256_loadu_ps(src.as_ptr().add(i));
        let s1 = _mm256_loadu_ps(src.as_ptr().add(i + 8));
        let d0 = _mm256_loadu_ps(dst.as_ptr().add(i));
        let d1 = _mm256_loadu_ps(dst.as_ptr().add(i + 8));
        _mm256_storeu_ps(
            dst.as_mut_ptr().add(i),
            _mm256_add_ps(d0, _mm256_mul_ps(s0, vw)),
        );
        _mm256_storeu_ps(
            dst.as_mut_ptr().add(i + 8),
            _mm256_add_ps(d1, _mm256_mul_ps(s1, vw)),
        );
        i += 16;
    }
    while i + 8 <= len {
        let s0 = _mm256_loadu_ps(src.as_ptr().add(i));
        let d0 = _mm256_loadu_ps(dst.as_ptr().add(i));
        _mm256_storeu_ps(
            dst.as_mut_ptr().add(i),
            _mm256_add_ps(d0, _mm256_mul_ps(s0, vw)),
        );
        i += 8;
    }
    if i < len {
        add_scaled_row_scalar(&mut dst[i..], &src[i..], weight);
    }
}

/// Contiguous row scale: `dst[i] = src[i] * weight`.
#[inline]
pub fn scale_row(dst: &mut [f32], src: &[f32], weight: f32) {
    debug_assert_eq!(dst.len(), src.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slices have identical lengths.
            unsafe { scale_row_avx2(dst, src, weight) };
            return;
        }
    }
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d = s * weight;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn scale_row_avx2(dst: &mut [f32], src: &[f32], weight: f32) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let vw = _mm256_set1_ps(weight);
    let mut i = 0usize;
    while i + 16 <= len {
        let s0 = _mm256_loadu_ps(src.as_ptr().add(i));
        let s1 = _mm256_loadu_ps(src.as_ptr().add(i + 8));
        _mm256_storeu_ps(dst.as_mut_ptr().add(i), _mm256_mul_ps(s0, vw));
        _mm256_storeu_ps(dst.as_mut_ptr().add(i + 8), _mm256_mul_ps(s1, vw));
        i += 16;
    }
    while i + 8 <= len {
        let s0 = _mm256_loadu_ps(src.as_ptr().add(i));
        _mm256_storeu_ps(dst.as_mut_ptr().add(i), _mm256_mul_ps(s0, vw));
        i += 8;
    }
    for (d, &s) in dst[i..].iter_mut().zip(src[i..].iter()) {
        *d = s * weight;
    }
}

/// Contiguous symmetric pair multiply-accumulate: `dst[i] += (a[i] + b[i]) * weight`.
#[inline]
pub fn add_scaled_pair_row(dst: &mut [f32], a: &[f32], b: &[f32], weight: f32) {
    debug_assert_eq!(dst.len(), a.len());
    debug_assert_eq!(dst.len(), b.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slices have identical lengths.
            unsafe { add_scaled_pair_row_avx2(dst, a, b, weight) };
            return;
        }
    }
    for ((d, &va), &vb) in dst.iter_mut().zip(a.iter()).zip(b.iter()) {
        *d += (va + vb) * weight;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn add_scaled_pair_row_avx2(dst: &mut [f32], a: &[f32], b: &[f32], weight: f32) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let vw = _mm256_set1_ps(weight);
    let mut i = 0usize;
    while i + 16 <= len {
        let a0 = _mm256_loadu_ps(a.as_ptr().add(i));
        let b0 = _mm256_loadu_ps(b.as_ptr().add(i));
        let d0 = _mm256_loadu_ps(dst.as_ptr().add(i));
        let a1 = _mm256_loadu_ps(a.as_ptr().add(i + 8));
        let b1 = _mm256_loadu_ps(b.as_ptr().add(i + 8));
        let d1 = _mm256_loadu_ps(dst.as_ptr().add(i + 8));
        _mm256_storeu_ps(
            dst.as_mut_ptr().add(i),
            _mm256_add_ps(d0, _mm256_mul_ps(_mm256_add_ps(a0, b0), vw)),
        );
        _mm256_storeu_ps(
            dst.as_mut_ptr().add(i + 8),
            _mm256_add_ps(d1, _mm256_mul_ps(_mm256_add_ps(a1, b1), vw)),
        );
        i += 16;
    }
    while i + 8 <= len {
        let a0 = _mm256_loadu_ps(a.as_ptr().add(i));
        let b0 = _mm256_loadu_ps(b.as_ptr().add(i));
        let d0 = _mm256_loadu_ps(dst.as_ptr().add(i));
        _mm256_storeu_ps(
            dst.as_mut_ptr().add(i),
            _mm256_add_ps(d0, _mm256_mul_ps(_mm256_add_ps(a0, b0), vw)),
        );
        i += 8;
    }
    for ((d, &va), &vb) in dst[i..].iter_mut().zip(a[i..].iter()).zip(b[i..].iter()) {
        *d += (va + vb) * weight;
    }
}

/// Contiguous row accumulate: `acc[i] += src[i]`.
#[inline]
pub fn add_row(acc: &mut [f32], src: &[f32]) {
    debug_assert_eq!(acc.len(), src.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && acc.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slices have identical lengths.
            unsafe { add_row_avx2(acc, src) };
            return;
        }
    }
    for (a, &s) in acc.iter_mut().zip(src.iter()) {
        *a += s;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn add_row_avx2(acc: &mut [f32], src: &[f32]) {
    use std::arch::x86_64::*;
    let len = acc.len();
    let mut i = 0usize;
    while i + 16 <= len {
        let a0 = _mm256_loadu_ps(acc.as_ptr().add(i));
        let s0 = _mm256_loadu_ps(src.as_ptr().add(i));
        let a1 = _mm256_loadu_ps(acc.as_ptr().add(i + 8));
        let s1 = _mm256_loadu_ps(src.as_ptr().add(i + 8));
        _mm256_storeu_ps(acc.as_mut_ptr().add(i), _mm256_add_ps(a0, s0));
        _mm256_storeu_ps(acc.as_mut_ptr().add(i + 8), _mm256_add_ps(a1, s1));
        i += 16;
    }
    while i + 8 <= len {
        let a0 = _mm256_loadu_ps(acc.as_ptr().add(i));
        let s0 = _mm256_loadu_ps(src.as_ptr().add(i));
        _mm256_storeu_ps(acc.as_mut_ptr().add(i), _mm256_add_ps(a0, s0));
        i += 8;
    }
    for (a, &s) in acc[i..].iter_mut().zip(src[i..].iter()) {
        *a += s;
    }
}

/// Contiguous sliding-window update: `acc[i] += enter[i] - leave[i]`.
#[inline]
pub fn slide_acc_row(acc: &mut [f32], enter: &[f32], leave: &[f32]) {
    debug_assert_eq!(acc.len(), enter.len());
    debug_assert_eq!(acc.len(), leave.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && acc.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slices have identical lengths.
            unsafe { slide_acc_row_avx2(acc, enter, leave) };
            return;
        }
    }
    for ((a, &e), &l) in acc.iter_mut().zip(enter.iter()).zip(leave.iter()) {
        *a += e - l;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn slide_acc_row_avx2(acc: &mut [f32], enter: &[f32], leave: &[f32]) {
    use std::arch::x86_64::*;
    let len = acc.len();
    let mut i = 0usize;
    while i + 16 <= len {
        let a0 = _mm256_loadu_ps(acc.as_ptr().add(i));
        let e0 = _mm256_loadu_ps(enter.as_ptr().add(i));
        let l0 = _mm256_loadu_ps(leave.as_ptr().add(i));
        let a1 = _mm256_loadu_ps(acc.as_ptr().add(i + 8));
        let e1 = _mm256_loadu_ps(enter.as_ptr().add(i + 8));
        let l1 = _mm256_loadu_ps(leave.as_ptr().add(i + 8));
        _mm256_storeu_ps(
            acc.as_mut_ptr().add(i),
            _mm256_add_ps(a0, _mm256_sub_ps(e0, l0)),
        );
        _mm256_storeu_ps(
            acc.as_mut_ptr().add(i + 8),
            _mm256_add_ps(a1, _mm256_sub_ps(e1, l1)),
        );
        i += 16;
    }
    while i + 8 <= len {
        let a0 = _mm256_loadu_ps(acc.as_ptr().add(i));
        let e0 = _mm256_loadu_ps(enter.as_ptr().add(i));
        let l0 = _mm256_loadu_ps(leave.as_ptr().add(i));
        _mm256_storeu_ps(
            acc.as_mut_ptr().add(i),
            _mm256_add_ps(a0, _mm256_sub_ps(e0, l0)),
        );
        i += 8;
    }
    for ((a, &e), &l) in acc[i..]
        .iter_mut()
        .zip(enter[i..].iter())
        .zip(leave[i..].iter())
    {
        *a += e - l;
    }
}

/// Contiguous unsharp-mask pass on premultiplied RGBA f32 pixels:
/// `dst[c] = (dst[c] + amount * (dst[c] - low[c])).clamp(0.0, dst[3].max(0.0))` for RGB; alpha preserved.
#[inline]
pub fn sharpen_mix_row(dst: &mut [f32], low: &[f32], amount: f32) {
    debug_assert_eq!(dst.len(), low.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slices have identical lengths.
            unsafe { sharpen_mix_row_avx2(dst, low, amount) };
            return;
        }
    }
    sharpen_mix_row_scalar(dst, low, amount);
}

#[inline]
fn sharpen_mix_row_scalar(dst: &mut [f32], low: &[f32], amount: f32) {
    for (d, l) in dst.chunks_exact_mut(4).zip(low.chunks_exact(4)) {
        let max_c = d[3].max(0.0);
        d[0] = (d[0] + amount * (d[0] - l[0])).clamp(0.0, max_c);
        d[1] = (d[1] + amount * (d[1] - l[1])).clamp(0.0, max_c);
        d[2] = (d[2] + amount * (d[2] - l[2])).clamp(0.0, max_c);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn sharpen_mix_row_avx2(dst: &mut [f32], low: &[f32], amount: f32) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let vamt = _mm256_set1_ps(amount);
    let vzero = _mm256_setzero_ps();
    // Mask selecting lanes 0,1,2 and 4,5,6 (RGB) while keeping lanes 3,7 (alpha) from original dst.
    let rgb_mask = _mm256_castsi256_ps(_mm256_setr_epi32(-1, -1, -1, 0, -1, -1, -1, 0));
    let mut i = 0usize;
    while i + 8 <= len {
        let d = _mm256_loadu_ps(dst.as_ptr().add(i));
        let l = _mm256_loadu_ps(low.as_ptr().add(i));
        // Broadcast each pixel's alpha (lane 3 -> 0..3, lane 7 -> 4..7)
        let alpha = _mm256_permute_ps(d, 0xFF);
        let max_c = _mm256_max_ps(alpha, vzero);
        let sharp = _mm256_add_ps(d, _mm256_mul_ps(vamt, _mm256_sub_ps(d, l)));
        let clamped = _mm256_min_ps(_mm256_max_ps(sharp, vzero), max_c);
        let out = _mm256_blendv_ps(d, clamped, rgb_mask);
        _mm256_storeu_ps(dst.as_mut_ptr().add(i), out);
        i += 8;
    }
    if i < len {
        sharpen_mix_row_scalar(&mut dst[i..], &low[i..], amount);
    }
}

/// Convert a slice of `f32` values into IEEE-754 binary16 bit patterns (`u16`).
#[inline]
pub fn f32_slice_to_f16_bits_into(src: &[f32], dst: &mut [u16]) {
    debug_assert_eq!(src.len(), dst.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_f16c() && src.len() >= 8 {
            // SAFETY: runtime AVX + F16C check passed; `dst.len() == src.len()`.
            unsafe { f32_slice_to_f16_bits_f16c(src, dst) };
            return;
        }
    }
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d = crate::half::f32_to_f16_bits(s);
    }
}

/// Convert a slice of `f32` values into IEEE-754 binary16 bit patterns (`u16`).
pub fn f32_slice_to_f16_bits(src: &[f32]) -> Vec<u16> {
    let mut out = vec![0u16; src.len()];
    f32_slice_to_f16_bits_into(src, &mut out);
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx", enable = "f16c")]
unsafe fn f32_slice_to_f16_bits_f16c(src: &[f32], dst: &mut [u16]) {
    use std::arch::x86_64::*;

    let len = src.len();
    let mut i = 0usize;
    while i + 8 <= len {
        let v = _mm256_loadu_ps(src.as_ptr().add(i));
        let h = _mm256_cvtps_ph(v, _MM_FROUND_TO_NEAREST_INT);
        _mm_storeu_si128(dst.as_mut_ptr().add(i) as *mut __m128i, h);
        i += 8;
    }
    while i < len {
        *dst.get_unchecked_mut(i) = crate::half::f32_to_f16_bits(*src.get_unchecked(i));
        i += 1;
    }
}

/// Fill a slice of `f32` RGBA pixels with a constant 4-channel pixel using AVX2 stores.
#[inline]
pub fn fill_rgba_f32(pixels: &mut [f32], pixel: LinearRgba) {
    debug_assert_eq!(pixels.len() % 4, 0);
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && pixels.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; `pixels.len()` is a multiple of 4.
            unsafe { fill_rgba_f32_avx2(pixels, pixel) };
            return;
        }
    }
    for chunk in pixels.chunks_exact_mut(4) {
        chunk.copy_from_slice(&pixel);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn fill_rgba_f32_avx2(pixels: &mut [f32], pixel: LinearRgba) {
    use std::arch::x86_64::*;

    let v = _mm256_set_ps(
        pixel[3], pixel[2], pixel[1], pixel[0], pixel[3], pixel[2], pixel[1], pixel[0],
    );
    let len = pixels.len();
    let ptr = pixels.as_mut_ptr();
    let mut i = 0usize;
    while i + 32 <= len {
        _mm256_storeu_ps(ptr.add(i), v);
        _mm256_storeu_ps(ptr.add(i + 8), v);
        _mm256_storeu_ps(ptr.add(i + 16), v);
        _mm256_storeu_ps(ptr.add(i + 24), v);
        i += 32;
    }
    while i + 8 <= len {
        _mm256_storeu_ps(ptr.add(i), v);
        i += 8;
    }
    if i + 4 <= len {
        pixels[i..i + 4].copy_from_slice(&pixel);
    }
}

#[derive(Clone, Copy)]
enum FastBlendOp {
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Add,
    Subtract,
    Difference,
    Exclusion,
    HardLight,
    LinearLight,
    PinLight,
}

/// Premultiplied compositing for a contiguous row of RGBA `f32` pixels under any [`BlendMode`].
///
/// Uses division-free AVX2 kernels for the 8 algebraic separable modes (`Multiply`, `Screen`,
/// `Darken`, `Lighten`, `Add`, `Subtract`, `Difference`, `Exclusion`), delegates `Normal` to
/// [`composite_normal_row`], and uses a tight slice loop with `sa <= 0` fast-skip for the rest.
#[inline]
pub fn composite_blend_row(dst: &mut [f32], src: &[f32], factor: f32, mode: BlendMode) {
    debug_assert_eq!(dst.len(), src.len());
    debug_assert_eq!(dst.len() % 4, 0);
    if factor <= 0.0 || dst.is_empty() {
        return;
    }
    let fast_op = match mode {
        BlendMode::Normal => {
            composite_normal_row(dst, src, factor);
            return;
        }
        BlendMode::Multiply => Some(FastBlendOp::Multiply),
        BlendMode::Screen => Some(FastBlendOp::Screen),
        BlendMode::Overlay => Some(FastBlendOp::Overlay),
        BlendMode::Darken => Some(FastBlendOp::Darken),
        BlendMode::Lighten => Some(FastBlendOp::Lighten),
        BlendMode::Add => Some(FastBlendOp::Add),
        BlendMode::Subtract => Some(FastBlendOp::Subtract),
        BlendMode::Difference => Some(FastBlendOp::Difference),
        BlendMode::Exclusion => Some(FastBlendOp::Exclusion),
        BlendMode::HardLight => Some(FastBlendOp::HardLight),
        BlendMode::LinearLight => Some(FastBlendOp::LinearLight),
        BlendMode::PinLight => Some(FastBlendOp::PinLight),
        _ => None,
    };
    if let Some(op) = fast_op {
        #[cfg(target_arch = "x86_64")]
        {
            if has_avx2() && dst.len() >= 8 {
                // SAFETY: runtime AVX2 check passed; slices have identical lengths and valid alignment for unaligned loads/stores.
                unsafe { composite_fast_blend_row_avx2(dst, src, factor, op) };
                return;
            }
        }
        composite_fast_blend_row_scalar(dst, src, factor, op);
        return;
    }
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let sa = s[3] * factor;
        if sa <= 0.0 {
            continue;
        }
        let scaled = [s[0] * factor, s[1] * factor, s[2] * factor, sa];
        let ba = d[3];
        if ba <= 0.0 {
            d.copy_from_slice(&scaled);
            continue;
        }
        let out = blend_pixel(mode, scaled, [d[0], d[1], d[2], ba]);
        d.copy_from_slice(&out);
    }
}

#[inline]
fn composite_fast_blend_row_scalar(dst: &mut [f32], src: &[f32], factor: f32, op: FastBlendOp) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let sr = s[0] * factor;
        let sg = s[1] * factor;
        let sb = s[2] * factor;
        let sa_raw = s[3] * factor;
        let sa = sa_raw.clamp(0.0, 1.0);
        if sa <= 0.0 {
            continue;
        }
        let ba = d[3].clamp(0.0, 1.0);
        if ba <= 0.0 {
            d[0] = sr;
            d[1] = sg;
            d[2] = sb;
            d[3] = sa_raw;
            continue;
        }
        let inv_sa = 1.0 - sa;
        let inv_ba = 1.0 - ba;
        let src_c = [sr, sg, sb];
        for ch in 0..3 {
            let s_c = src_c[ch];
            let b_c = d[ch];
            let sc = s_c.clamp(0.0, sa);
            let bc = b_c.clamp(0.0, ba);
            let mid = match op {
                FastBlendOp::Multiply => bc * sc,
                FastBlendOp::Screen => sa * bc + ba * sc - bc * sc,
                FastBlendOp::Overlay => {
                    if 2.0 * bc <= ba {
                        2.0 * bc * sc
                    } else {
                        sa * ba - 2.0 * (ba - bc) * (sa - sc)
                    }
                }
                FastBlendOp::Darken => (sa * bc).min(ba * sc),
                FastBlendOp::Lighten => (sa * bc).max(ba * sc),
                FastBlendOp::Add => (sa * bc + ba * sc).min(sa * ba),
                FastBlendOp::Subtract => (sa * bc - ba * sc).max(0.0),
                FastBlendOp::Difference => (sa * bc - ba * sc).abs(),
                FastBlendOp::Exclusion => sa * bc + ba * sc - 2.0 * bc * sc,
                FastBlendOp::HardLight => {
                    if 2.0 * sc <= sa {
                        2.0 * bc * sc
                    } else {
                        sa * ba - 2.0 * (ba - bc) * (sa - sc)
                    }
                }
                FastBlendOp::LinearLight => (bc * sa + 2.0 * sc * ba - sa * ba).clamp(0.0, sa * ba),
                FastBlendOp::PinLight => {
                    if 2.0 * sc <= sa {
                        (bc * sa).min(2.0 * sc * ba)
                    } else {
                        (bc * sa).max(2.0 * sc * ba - sa * ba)
                    }
                }
            };
            d[ch] = inv_ba * s_c + inv_sa * b_c + mid;
        }
        d[3] = sa + ba * inv_sa;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn composite_fast_blend_row_avx2(
    dst: &mut [f32],
    src: &[f32],
    factor: f32,
    op: FastBlendOp,
) {
    use std::arch::x86_64::*;

    let len = dst.len();
    let v_factor = _mm256_set1_ps(factor);
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_abs_mask = _mm256_castsi256_ps(_mm256_set1_epi32(0x7FFF_FFFFu32 as i32));
    let mut i = 0usize;

    while i + 8 <= len {
        let s_raw = _mm256_mul_ps(_mm256_loadu_ps(src.as_ptr().add(i)), v_factor);
        let sa_raw = _mm256_permute_ps(s_raw, 0xFF);
        let sa = _mm256_min_ps(_mm256_max_ps(sa_raw, v_zero), v_one);
        let sa_gt_zero = _mm256_cmp_ps(sa, v_zero, _CMP_GT_OQ);
        if _mm256_movemask_ps(sa_gt_zero) != 0 {
            let d = _mm256_loadu_ps(dst.as_ptr().add(i));
            let ba_raw = _mm256_permute_ps(d, 0xFF);
            let ba = _mm256_min_ps(_mm256_max_ps(ba_raw, v_zero), v_one);
            let ba_gt_zero = _mm256_cmp_ps(ba, v_zero, _CMP_GT_OQ);

            let inv_sa = _mm256_sub_ps(v_one, sa);
            let inv_ba = _mm256_sub_ps(v_one, ba);
            let sc = _mm256_min_ps(_mm256_max_ps(s_raw, v_zero), sa);
            let bc = _mm256_min_ps(_mm256_max_ps(d, v_zero), ba);

            let mid = match op {
                FastBlendOp::Multiply => _mm256_mul_ps(bc, sc),
                FastBlendOp::Screen => {
                    let t1 = _mm256_mul_ps(sa, bc);
                    let t2 = _mm256_mul_ps(ba, sc);
                    let t3 = _mm256_mul_ps(bc, sc);
                    _mm256_sub_ps(_mm256_add_ps(t1, t2), t3)
                }
                FastBlendOp::Overlay => {
                    let lo = _mm256_mul_ps(v_two, _mm256_mul_ps(bc, sc));
                    let hi = _mm256_sub_ps(
                        _mm256_mul_ps(sa, ba),
                        _mm256_mul_ps(
                            v_two,
                            _mm256_mul_ps(_mm256_sub_ps(ba, bc), _mm256_sub_ps(sa, sc)),
                        ),
                    );
                    let mask = _mm256_cmp_ps(_mm256_mul_ps(v_two, bc), ba, _CMP_LE_OQ);
                    _mm256_blendv_ps(hi, lo, mask)
                }
                FastBlendOp::Darken => _mm256_min_ps(_mm256_mul_ps(sa, bc), _mm256_mul_ps(ba, sc)),
                FastBlendOp::Lighten => _mm256_max_ps(_mm256_mul_ps(sa, bc), _mm256_mul_ps(ba, sc)),
                FastBlendOp::Add => _mm256_min_ps(
                    _mm256_add_ps(_mm256_mul_ps(sa, bc), _mm256_mul_ps(ba, sc)),
                    _mm256_mul_ps(sa, ba),
                ),
                FastBlendOp::Subtract => _mm256_max_ps(
                    _mm256_sub_ps(_mm256_mul_ps(sa, bc), _mm256_mul_ps(ba, sc)),
                    v_zero,
                ),
                FastBlendOp::Difference => _mm256_and_ps(
                    _mm256_sub_ps(_mm256_mul_ps(sa, bc), _mm256_mul_ps(ba, sc)),
                    v_abs_mask,
                ),
                FastBlendOp::Exclusion => {
                    let t1 = _mm256_mul_ps(sa, bc);
                    let t2 = _mm256_mul_ps(ba, sc);
                    let t3 = _mm256_mul_ps(v_two, _mm256_mul_ps(bc, sc));
                    _mm256_sub_ps(_mm256_add_ps(t1, t2), t3)
                }
                FastBlendOp::HardLight => {
                    let lo = _mm256_mul_ps(v_two, _mm256_mul_ps(bc, sc));
                    let hi = _mm256_sub_ps(
                        _mm256_mul_ps(sa, ba),
                        _mm256_mul_ps(
                            v_two,
                            _mm256_mul_ps(_mm256_sub_ps(ba, bc), _mm256_sub_ps(sa, sc)),
                        ),
                    );
                    let mask = _mm256_cmp_ps(_mm256_mul_ps(v_two, sc), sa, _CMP_LE_OQ);
                    _mm256_blendv_ps(hi, lo, mask)
                }
                FastBlendOp::LinearLight => {
                    let saba = _mm256_mul_ps(sa, ba);
                    let val = _mm256_sub_ps(
                        _mm256_add_ps(
                            _mm256_mul_ps(bc, sa),
                            _mm256_mul_ps(v_two, _mm256_mul_ps(sc, ba)),
                        ),
                        saba,
                    );
                    _mm256_min_ps(_mm256_max_ps(val, v_zero), saba)
                }
                FastBlendOp::PinLight => {
                    let bcsa = _mm256_mul_ps(bc, sa);
                    let two_scba = _mm256_mul_ps(v_two, _mm256_mul_ps(sc, ba));
                    let lo = _mm256_min_ps(bcsa, two_scba);
                    let hi = _mm256_max_ps(bcsa, _mm256_sub_ps(two_scba, _mm256_mul_ps(sa, ba)));
                    let mask = _mm256_cmp_ps(_mm256_mul_ps(v_two, sc), sa, _CMP_LE_OQ);
                    _mm256_blendv_ps(hi, lo, mask)
                }
            };

            let rgb = _mm256_add_ps(
                _mm256_add_ps(_mm256_mul_ps(inv_ba, s_raw), _mm256_mul_ps(inv_sa, d)),
                mid,
            );
            let out_a = _mm256_add_ps(sa, _mm256_mul_ps(ba, inv_sa));
            // Lanes 3 and 7 are alpha (mask 0b1000_1000 = 0x88).
            let blended = _mm256_blend_ps::<0x88>(rgb, out_a);
            // If ba <= 0, result is s_raw verbatim (matches blend_pixel).
            let with_ba = _mm256_blendv_ps(s_raw, blended, ba_gt_zero);
            // If sa <= 0, keep d verbatim.
            let out = _mm256_blendv_ps(d, with_ba, sa_gt_zero);
            _mm256_storeu_ps(dst.as_mut_ptr().add(i), out);
        }
        i += 8;
    }
    if i < len {
        composite_fast_blend_row_scalar(&mut dst[i..], &src[i..], factor, op);
    }
}

/// In-place contiguous slice scale: `dst[i] *= weight`.
#[inline]
pub fn scale_in_place(dst: &mut [f32], weight: f32) {
    if dst.is_empty() || weight == 1.0 {
        return;
    }
    if weight == 0.0 {
        dst.fill(0.0);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 8 {
            // SAFETY: runtime AVX2 check passed.
            unsafe { scale_in_place_avx2(dst, weight) };
            return;
        }
    }
    for v in dst.iter_mut() {
        *v *= weight;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn scale_in_place_avx2(dst: &mut [f32], weight: f32) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let vw = _mm256_set1_ps(weight);
    let ptr = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 16 <= len {
        let a0 = _mm256_loadu_ps(ptr.add(i));
        let a1 = _mm256_loadu_ps(ptr.add(i + 8));
        _mm256_storeu_ps(ptr.add(i), _mm256_mul_ps(a0, vw));
        _mm256_storeu_ps(ptr.add(i + 8), _mm256_mul_ps(a1, vw));
        i += 16;
    }
    while i + 8 <= len {
        let a0 = _mm256_loadu_ps(ptr.add(i));
        _mm256_storeu_ps(ptr.add(i), _mm256_mul_ps(a0, vw));
        i += 8;
    }
    for v in &mut dst[i..] {
        *v *= weight;
    }
}

/// Premultiplied RGBA row mask multiply: for each pixel, `dst[0..4] *= mask[3]`.
#[inline]
pub fn multiply_alpha_row(dst: &mut [f32], mask: &[f32]) {
    debug_assert_eq!(dst.len(), mask.len());
    debug_assert_eq!(dst.len() % 4, 0);
    if dst.is_empty() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slices have identical lengths.
            unsafe { multiply_alpha_row_avx2(dst, mask) };
            return;
        }
    }
    multiply_alpha_row_scalar(dst, mask);
}

#[inline]
fn multiply_alpha_row_scalar(dst: &mut [f32], mask: &[f32]) {
    for (d, m) in dst.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
        let a = m[3];
        d[0] *= a;
        d[1] *= a;
        d[2] *= a;
        d[3] *= a;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn multiply_alpha_row_avx2(dst: &mut [f32], mask: &[f32]) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let dptr = dst.as_mut_ptr();
    let mptr = mask.as_ptr();
    let mut i = 0usize;
    while i + 16 <= len {
        let m0 = _mm256_loadu_ps(mptr.add(i));
        let m1 = _mm256_loadu_ps(mptr.add(i + 8));
        let a0 = _mm256_permute_ps(m0, 0xFF);
        let a1 = _mm256_permute_ps(m1, 0xFF);
        let d0 = _mm256_loadu_ps(dptr.add(i));
        let d1 = _mm256_loadu_ps(dptr.add(i + 8));
        _mm256_storeu_ps(dptr.add(i), _mm256_mul_ps(d0, a0));
        _mm256_storeu_ps(dptr.add(i + 8), _mm256_mul_ps(d1, a1));
        i += 16;
    }
    while i + 8 <= len {
        let m0 = _mm256_loadu_ps(mptr.add(i));
        let a0 = _mm256_permute_ps(m0, 0xFF);
        let d0 = _mm256_loadu_ps(dptr.add(i));
        _mm256_storeu_ps(dptr.add(i), _mm256_mul_ps(d0, a0));
        i += 8;
    }
    if i < len {
        multiply_alpha_row_scalar(&mut dst[i..], &mask[i..]);
    }
}

/// Zero RGB channels while preserving alpha across an RGBA `f32` slice.
#[inline]
pub fn keep_alpha_only_slice(dst: &mut [f32]) {
    debug_assert_eq!(dst.len() % 4, 0);
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 8 {
            // SAFETY: runtime AVX2 check passed.
            unsafe { keep_alpha_only_slice_avx2(dst) };
            return;
        }
    }
    for chunk in dst.chunks_exact_mut(4) {
        chunk[0] = 0.0;
        chunk[1] = 0.0;
        chunk[2] = 0.0;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn keep_alpha_only_slice_avx2(dst: &mut [f32]) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let ptr = dst.as_mut_ptr();
    let zero = _mm256_setzero_ps();
    let mut i = 0usize;
    while i + 16 <= len {
        let d0 = _mm256_loadu_ps(ptr.add(i));
        let d1 = _mm256_loadu_ps(ptr.add(i + 8));
        _mm256_storeu_ps(ptr.add(i), _mm256_blend_ps::<0x88>(zero, d0));
        _mm256_storeu_ps(ptr.add(i + 8), _mm256_blend_ps::<0x88>(zero, d1));
        i += 16;
    }
    while i + 8 <= len {
        let d0 = _mm256_loadu_ps(ptr.add(i));
        _mm256_storeu_ps(ptr.add(i), _mm256_blend_ps::<0x88>(zero, d0));
        i += 8;
    }
    for chunk in dst[i..].chunks_exact_mut(4) {
        chunk[0] = 0.0;
        chunk[1] = 0.0;
        chunk[2] = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composite_normal_row_matches_scalar_bitwise() {
        let src: Vec<f32> = (0..68).map(|i| (i as f32 * 0.013) % 1.0).collect();
        let mut dst_simd: Vec<f32> = (0..68).map(|i| ((i * 7) as f32 * 0.011) % 1.0).collect();
        let mut dst_scalar = dst_simd.clone();
        composite_normal_row(&mut dst_simd, &src, 0.75);
        composite_normal_row_scalar(&mut dst_scalar, &src, 0.75);
        assert_eq!(dst_simd, dst_scalar);
    }

    #[test]
    fn blend_stroke_row_matches_scalar_bitwise() {
        let mask: Vec<f32> = (0..19)
            .map(|i| if i % 4 == 0 { 0.0 } else { (i as f32) / 20.0 })
            .collect();
        let mut dst_simd: Vec<f32> = (0..19 * 4).map(|i| (i as f32 * 0.017) % 1.0).collect();
        let mut dst_scalar = dst_simd.clone();
        blend_stroke_row(&mut dst_simd, &mask, 0.2, 0.5, 0.8, 0.65);
        blend_stroke_row_scalar(&mut dst_scalar, &mask, 0.2, 0.5, 0.8, 0.65);
        assert_eq!(dst_simd, dst_scalar);
    }

    #[test]
    fn encode_quantized_row_simd_matches_scalar_bitwise() {
        let table = crate::color::srgb_encode_u8_table();
        let bg = crate::color::background_linear_premul([255, 255, 255, 255]);
        let bg_bytes = linear_premul_to_u8x4_u8lut(table, bg);
        let src: Vec<f32> = (0..68).map(|i| (i as f32 * 0.019) % 1.0).collect();
        let mut dst_simd = vec![0u8; 68];
        let mut dst_scalar = vec![0u8; 68];
        encode_quantized_row_simd(&src, &mut dst_simd, table, Some(bg), bg_bytes);
        encode_quantized_row_scalar(&src, &mut dst_scalar, table, Some(bg), bg_bytes);
        assert_eq!(dst_simd, dst_scalar);
    }

    #[test]
    fn f32_slice_to_f16_bits_matches_scalar_bitwise() {
        let src: Vec<f32> = (0..131).map(|i| (i as f32 - 65.0) * 0.03125).collect();
        let simd = f32_slice_to_f16_bits(&src);
        let scalar: Vec<u16> = src
            .iter()
            .map(|&v| crate::half::f32_to_f16_bits(v))
            .collect();
        assert_eq!(simd, scalar);
    }

    #[test]
    fn composite_blend_row_matches_blend_pixel_all_20_modes() {
        // Odd pixel count (19) exercises AVX2 loop + scalar tail, zero alpha, full alpha,
        // fractional alpha, and out-of-gamut/HDR channels.
        let mut src = Vec::with_capacity(19 * 4);
        let mut dst_init = Vec::with_capacity(19 * 4);
        for i in 0..19usize {
            let sa = match i % 5 {
                0 => 0.0,
                1 => 1.0,
                _ => (i as f32 * 0.17) % 1.0,
            };
            let ba = match i % 4 {
                0 => 0.0,
                1 => 1.0,
                _ => (i as f32 * 0.23 + 0.1) % 1.0,
            };
            let hdr_boost = if i == 17 { 1.35 } else { 1.0 };
            src.extend_from_slice(&[
                ((i as f32 * 0.13) % 1.0) * sa * hdr_boost,
                ((i as f32 * 0.29) % 1.0) * sa,
                ((i as f32 * 0.41) % 1.0) * sa,
                sa,
            ]);
            dst_init.extend_from_slice(&[
                ((i as f32 * 0.31) % 1.0) * ba,
                ((i as f32 * 0.19) % 1.0) * ba * hdr_boost,
                ((i as f32 * 0.37) % 1.0) * ba,
                ba,
            ]);
        }
        for &mode in &BlendMode::ALL {
            for &factor in &[0.0f32, 0.65, 1.0] {
                let mut got = dst_init.clone();
                composite_blend_row(&mut got, &src, factor, mode);
                let mut expected = dst_init.clone();
                for (d, s) in expected.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    let scaled = [s[0] * factor, s[1] * factor, s[2] * factor, s[3] * factor];
                    let out = blend_pixel(mode, scaled, [d[0], d[1], d[2], d[3]]);
                    d.copy_from_slice(&out);
                }
                for (idx, (&a, &b)) in got.iter().zip(expected.iter()).enumerate() {
                    assert!(
                        (a - b).abs() < 1e-5,
                        "mode={mode:?} factor={factor} idx={idx}: got={a} expected={b}"
                    );
                }
            }
        }
    }

    #[test]
    fn alpha_and_scale_simd_kernels_match_scalar_bitwise() {
        let mask: Vec<f32> = (0..19 * 4).map(|i| (i as f32 * 0.013) % 1.0).collect();
        let init: Vec<f32> = (0..19 * 4)
            .map(|i| ((i * 5) as f32 * 0.017) % 1.0)
            .collect();

        let mut got_mul = init.clone();
        let mut exp_mul = init.clone();
        multiply_alpha_row(&mut got_mul, &mask);
        multiply_alpha_row_scalar(&mut exp_mul, &mask);
        assert_eq!(got_mul, exp_mul);

        let mut got_scale = init.clone();
        let mut exp_scale = init.clone();
        scale_in_place(&mut got_scale, 0.375);
        for v in &mut exp_scale {
            *v *= 0.375;
        }
        assert_eq!(got_scale, exp_scale);

        let mut got_alpha = init.clone();
        let mut exp_alpha = init;
        keep_alpha_only_slice(&mut got_alpha);
        for c in exp_alpha.chunks_exact_mut(4) {
            c[0] = 0.0;
            c[1] = 0.0;
            c[2] = 0.0;
        }
        assert_eq!(got_alpha, exp_alpha);
    }
}
