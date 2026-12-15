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
fn has_avx2_fma() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
    })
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

/// In-place premultiplied source-over against a uniform background color:
/// `pixels[i] = pixels[i] * factor + bg * (1 - pixels[i].a * factor)` for `sa > 0`, else `bg`.
/// Bitwise identical to filling a backdrop with `bg` and calling `composite_normal_row`.
#[inline]
pub fn composite_over_uniform_bg_in_place(pixels: &mut [f32], bg: [f32; 4], factor: f32) {
    debug_assert_eq!(pixels.len() % 4, 0);
    if pixels.is_empty() {
        return;
    }
    if factor <= 0.0 {
        for px in pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&bg);
        }
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && pixels.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slice length is a multiple of 4 and loop bounds hold.
            unsafe { composite_over_uniform_bg_in_place_avx2(pixels, bg, factor) };
            return;
        }
    }
    composite_over_uniform_bg_in_place_scalar(pixels, bg, factor);
}

#[inline]
fn composite_over_uniform_bg_in_place_scalar(pixels: &mut [f32], bg: [f32; 4], factor: f32) {
    for px in pixels.chunks_exact_mut(4) {
        let sa = px[3] * factor;
        if sa <= 0.0 {
            px.copy_from_slice(&bg);
            continue;
        }
        let inv = 1.0 - sa;
        px[0] = px[0] * factor + bg[0] * inv;
        px[1] = px[1] * factor + bg[1] * inv;
        px[2] = px[2] * factor + bg[2] * inv;
        px[3] = sa + bg[3] * inv;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn composite_over_uniform_bg_in_place_avx2(pixels: &mut [f32], bg: [f32; 4], factor: f32) {
    use std::arch::x86_64::*;

    let len = pixels.len();
    let v_bg = _mm256_set_ps(bg[3], bg[2], bg[1], bg[0], bg[3], bg[2], bg[1], bg[0]);
    let v_factor = _mm256_set1_ps(factor);
    let v_one = _mm256_set1_ps(1.0);
    let v_zero = _mm256_setzero_ps();
    let ptr = pixels.as_mut_ptr();
    let mut i = 0usize;

    while i + 8 <= len {
        let s_raw = _mm256_loadu_ps(ptr.add(i));
        let s = _mm256_mul_ps(s_raw, v_factor);
        let sa = _mm256_permute_ps(s, 0xFF);
        let gt_zero = _mm256_cmp_ps(sa, v_zero, _CMP_GT_OQ);
        let out = if _mm256_movemask_ps(gt_zero) == 0 {
            v_bg
        } else {
            let inv = _mm256_sub_ps(v_one, sa);
            let blended = _mm256_add_ps(s, _mm256_mul_ps(v_bg, inv));
            _mm256_blendv_ps(v_bg, blended, gt_zero)
        };
        _mm256_storeu_ps(ptr.add(i), out);
        i += 8;
    }
    if i < len {
        composite_over_uniform_bg_in_place_scalar(&mut pixels[i..], bg, factor);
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

/// Premultiplied source-over stroke dab rectangle blending:
/// hoists `has_avx2()` and color constants once across all overlapping rows of a dab.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn blend_stroke_rect(
    pixels: &mut [f32],
    buf_stride_px: usize,
    lx_start: usize,
    ly_start: usize,
    rows: usize,
    cols: usize,
    mask: &[f32],
    mask_stride: usize,
    mx_start: usize,
    my_start: usize,
    color: [f32; 4],
) {
    if rows == 0 || cols == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && cols >= 2 {
            // SAFETY: runtime AVX2 check passed; slice bounds are guaranteed by caller and loop bounds.
            unsafe {
                blend_stroke_rect_avx2(
                    pixels,
                    buf_stride_px,
                    lx_start,
                    ly_start,
                    rows,
                    cols,
                    mask,
                    mask_stride,
                    mx_start,
                    my_start,
                    color,
                );
            }
            return;
        }
    }
    let [cr, cg, cb, ca] = color;
    for r in 0..rows {
        let m_off = (my_start + r) * mask_stride + mx_start;
        let d_off = ((ly_start + r) * buf_stride_px + lx_start) * 4;
        blend_stroke_row_scalar(
            &mut pixels[d_off..d_off + cols * 4],
            &mask[m_off..m_off + cols],
            cr,
            cg,
            cb,
            ca,
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn blend_stroke_rect_avx2(
    pixels: &mut [f32],
    buf_stride_px: usize,
    lx_start: usize,
    ly_start: usize,
    rows: usize,
    cols: usize,
    mask: &[f32],
    mask_stride: usize,
    mx_start: usize,
    my_start: usize,
    color: [f32; 4],
) {
    use std::arch::x86_64::*;

    let [cr, cg, cb, ca] = color;
    let v_color = _mm256_set_ps(1.0, cb, cg, cr, 1.0, cb, cg, cr);
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_solid_a = _mm256_set1_ps(ca);
    let v_solid_inv = _mm256_sub_ps(v_one, v_solid_a);
    let v_solid_src = _mm256_mul_ps(v_color, v_solid_a);
    let dst_row_stride = buf_stride_px * 4;

    for r in 0..rows {
        let mask_row = &mask[(my_start + r) * mask_stride + mx_start..][..cols];
        let dst = &mut pixels[(ly_start + r) * dst_row_stride + lx_start * 4..][..cols * 4];
        let m_ptr = mask_row.as_ptr();
        let d_ptr = dst.as_mut_ptr();
        let mut i = 0usize;
        while i + 8 <= cols {
            let v_cov = _mm256_loadu_ps(m_ptr.add(i));
            let pos_bits = _mm256_movemask_ps(_mm256_cmp_ps(v_cov, v_zero, _CMP_GT_OQ));
            if pos_bits != 0 {
                if _mm256_movemask_ps(_mm256_cmp_ps(v_cov, v_one, _CMP_EQ_OQ)) == 0xff {
                    let base = d_ptr.add(i * 4);
                    let d0 = _mm256_loadu_ps(base);
                    let d1 = _mm256_loadu_ps(base.add(8));
                    let d2 = _mm256_loadu_ps(base.add(16));
                    let d3 = _mm256_loadu_ps(base.add(24));
                    _mm256_storeu_ps(
                        base,
                        _mm256_add_ps(v_solid_src, _mm256_mul_ps(d0, v_solid_inv)),
                    );
                    _mm256_storeu_ps(
                        base.add(8),
                        _mm256_add_ps(v_solid_src, _mm256_mul_ps(d1, v_solid_inv)),
                    );
                    _mm256_storeu_ps(
                        base.add(16),
                        _mm256_add_ps(v_solid_src, _mm256_mul_ps(d2, v_solid_inv)),
                    );
                    _mm256_storeu_ps(
                        base.add(24),
                        _mm256_add_ps(v_solid_src, _mm256_mul_ps(d3, v_solid_inv)),
                    );
                } else {
                    for p in 0..4 {
                        if ((pos_bits >> (p * 2)) & 0b11) != 0 {
                            let idx = i + p * 2;
                            let a0 = ca * *m_ptr.add(idx);
                            let a1 = ca * *m_ptr.add(idx + 1);
                            let v_a = _mm256_set_ps(a1, a1, a1, a1, a0, a0, a0, a0);
                            let v_inv = _mm256_sub_ps(v_one, v_a);
                            let src = _mm256_mul_ps(v_color, v_a);
                            let ptr = d_ptr.add(idx * 4);
                            let d = _mm256_loadu_ps(ptr);
                            _mm256_storeu_ps(ptr, _mm256_add_ps(src, _mm256_mul_ps(d, v_inv)));
                        }
                    }
                }
            }
            i += 8;
        }
        while i + 2 <= cols {
            let c0 = *m_ptr.add(i);
            let c1 = *m_ptr.add(i + 1);
            if c0 > 0.0 || c1 > 0.0 {
                let a0 = ca * c0;
                let a1 = ca * c1;
                let v_a = _mm256_set_ps(a1, a1, a1, a1, a0, a0, a0, a0);
                let v_inv = _mm256_sub_ps(v_one, v_a);
                let src = _mm256_mul_ps(v_color, v_a);
                let ptr = d_ptr.add(i * 4);
                let d = _mm256_loadu_ps(ptr);
                let out = _mm256_add_ps(src, _mm256_mul_ps(d, v_inv));
                _mm256_storeu_ps(ptr, out);
            }
            i += 2;
        }
        if i < cols {
            blend_stroke_row_scalar(&mut dst[i * 4..], &mask_row[i..], cr, cg, cb, ca);
        }
    }
}

/// Fused dab coverage computation + premultiplied source-over blending directly into `pixels`
/// over the clipped overlapping rectangle, skipping intermediate dab mask allocation and
/// memory round-trips while matching `fill_dab_mask_grid` + `blend_stroke_rect` bit-for-bit.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn stamp_dab_direct(
    pixels: &mut [f32],
    buf_stride_px: usize,
    lx_start: usize,
    ly_start: usize,
    rows: usize,
    cols: usize,
    mx_start: usize,
    my_start: usize,
    dx0: f32,
    radius: f64,
    sub_y: f64,
    radius_sq: f32,
    hard_edge: f32,
    hard_edge_sq: f32,
    inv_soft_span: f32,
    color: [f32; 4],
) {
    if rows == 0 || cols == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() {
            // SAFETY: runtime AVX2 check passed; slice bounds are verified per row.
            unsafe {
                stamp_dab_direct_avx2(
                    pixels,
                    buf_stride_px,
                    lx_start,
                    ly_start,
                    rows,
                    cols,
                    mx_start,
                    my_start,
                    dx0,
                    radius,
                    sub_y,
                    radius_sq,
                    hard_edge,
                    hard_edge_sq,
                    inv_soft_span,
                    color,
                );
            }
            return;
        }
    }
    stamp_dab_direct_scalar(
        pixels,
        buf_stride_px,
        lx_start,
        ly_start,
        rows,
        cols,
        mx_start,
        my_start,
        dx0,
        radius,
        sub_y,
        radius_sq,
        hard_edge,
        hard_edge_sq,
        inv_soft_span,
        color,
    );
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn stamp_dab_direct_scalar(
    pixels: &mut [f32],
    buf_stride_px: usize,
    lx_start: usize,
    ly_start: usize,
    rows: usize,
    cols: usize,
    mx_start: usize,
    my_start: usize,
    dx0: f32,
    radius: f64,
    sub_y: f64,
    radius_sq: f32,
    hard_edge: f32,
    hard_edge_sq: f32,
    inv_soft_span: f32,
    color: [f32; 4],
) {
    let [cr, cg, cb, ca] = color;
    let dst_row_stride = buf_stride_px * 4;
    for r in 0..rows {
        let my = my_start + r;
        let dy = (my as f64 - radius - sub_y + 0.5) as f32;
        let dy2 = dy * dy;
        if dy2 > radius_sq {
            continue;
        }
        let dst = &mut pixels[(ly_start + r) * dst_row_stride + lx_start * 4..][..cols * 4];
        for c in 0..cols {
            let dx = dx0 + (mx_start + c) as f32;
            let d2 = dx * dx + dy2;
            if d2 > radius_sq {
                continue;
            }
            let cov = if d2 <= hard_edge_sq {
                1.0
            } else {
                let t = 1.0 - (d2.sqrt() - hard_edge) * inv_soft_span;
                (t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0)
            };
            if cov > 0.0 {
                let a = ca * cov;
                let inv = 1.0 - a;
                let idx = c * 4;
                dst[idx] = cr * a + dst[idx] * inv;
                dst[idx + 1] = cg * a + dst[idx + 1] * inv;
                dst[idx + 2] = cb * a + dst[idx + 2] * inv;
                dst[idx + 3] = a + dst[idx + 3] * inv;
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn stamp_dab_direct_avx2(
    pixels: &mut [f32],
    buf_stride_px: usize,
    lx_start: usize,
    ly_start: usize,
    rows: usize,
    cols: usize,
    mx_start: usize,
    my_start: usize,
    dx0: f32,
    radius: f64,
    sub_y: f64,
    radius_sq: f32,
    hard_edge: f32,
    hard_edge_sq: f32,
    inv_soft_span: f32,
    color: [f32; 4],
) {
    use std::arch::x86_64::*;

    let [cr, cg, cb, ca] = color;
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_three = _mm256_set1_ps(3.0);
    let v_step = _mm256_set1_ps(8.0);
    let v_r2 = _mm256_set1_ps(radius_sq);
    let v_hard = _mm256_set1_ps(hard_edge);
    let v_h2 = _mm256_set1_ps(hard_edge_sq);
    let v_inv_soft = _mm256_set1_ps(inv_soft_span);
    let v_dx0 = _mm256_set1_ps(dx0);
    let v_col_init = _mm256_add_ps(
        _mm256_set1_ps(mx_start as f32),
        _mm256_set_ps(7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0, 0.0),
    );
    let v_color = _mm256_set_ps(1.0, cb, cg, cr, 1.0, cb, cg, cr);
    let v_solid_a = _mm256_set1_ps(ca);
    let v_solid_inv = _mm256_sub_ps(v_one, v_solid_a);
    let v_solid_src = _mm256_mul_ps(v_color, v_solid_a);
    let dst_row_stride = buf_stride_px * 4;

    for r in 0..rows {
        let my = my_start + r;
        let dy = (my as f64 - radius - sub_y + 0.5) as f32;
        let dy2 = dy * dy;
        if dy2 > radius_sq {
            continue;
        }
        let dst = &mut pixels[(ly_start + r) * dst_row_stride + lx_start * 4..][..cols * 4];
        let d_ptr = dst.as_mut_ptr();
        let v_dy2 = _mm256_set1_ps(dy2);
        let mut v_col = v_col_init;
        let mut c = 0usize;
        while c < cols {
            let chunk_len = (cols - c).min(8);
            let chunk_mask = (1i32 << chunk_len) - 1;
            let v_dx = _mm256_add_ps(v_dx0, v_col);
            let v_d2 = _mm256_add_ps(_mm256_mul_ps(v_dx, v_dx), v_dy2);
            let m_in = _mm256_cmp_ps(v_d2, v_r2, _CMP_LE_OQ);
            let in_bits = _mm256_movemask_ps(m_in) & chunk_mask;
            if in_bits != 0 {
                let m_hard = _mm256_cmp_ps(v_d2, v_h2, _CMP_LE_OQ);
                let hard_bits = _mm256_movemask_ps(m_hard);
                if chunk_len == 8 && hard_bits == 0xff {
                    let base = d_ptr.add(c * 4);
                    let d0 = _mm256_loadu_ps(base);
                    let d1 = _mm256_loadu_ps(base.add(8));
                    let d2 = _mm256_loadu_ps(base.add(16));
                    let d3 = _mm256_loadu_ps(base.add(24));
                    _mm256_storeu_ps(
                        base,
                        _mm256_add_ps(v_solid_src, _mm256_mul_ps(d0, v_solid_inv)),
                    );
                    _mm256_storeu_ps(
                        base.add(8),
                        _mm256_add_ps(v_solid_src, _mm256_mul_ps(d1, v_solid_inv)),
                    );
                    _mm256_storeu_ps(
                        base.add(16),
                        _mm256_add_ps(v_solid_src, _mm256_mul_ps(d2, v_solid_inv)),
                    );
                    _mm256_storeu_ps(
                        base.add(24),
                        _mm256_add_ps(v_solid_src, _mm256_mul_ps(d3, v_solid_inv)),
                    );
                } else {
                    let v_cov = if (hard_bits & chunk_mask) == chunk_mask {
                        v_one
                    } else {
                        let dist = _mm256_sqrt_ps(v_d2);
                        let t = _mm256_sub_ps(
                            v_one,
                            _mm256_mul_ps(_mm256_sub_ps(dist, v_hard), v_inv_soft),
                        );
                        let t2 = _mm256_mul_ps(t, t);
                        let smooth =
                            _mm256_mul_ps(t2, _mm256_sub_ps(v_three, _mm256_mul_ps(v_two, t)));
                        let clamped = _mm256_min_ps(_mm256_max_ps(smooth, v_zero), v_one);
                        let with_hard = _mm256_blendv_ps(clamped, v_one, m_hard);
                        _mm256_and_ps(with_hard, m_in)
                    };
                    let mut cov_buf = [0.0f32; 8];
                    _mm256_storeu_ps(cov_buf.as_mut_ptr(), v_cov);
                    let pairs = chunk_len / 2;
                    for p in 0..pairs {
                        if ((in_bits >> (p * 2)) & 0b11) != 0 {
                            let c0 = cov_buf[p * 2];
                            let c1 = cov_buf[p * 2 + 1];
                            if c0 > 0.0 || c1 > 0.0 {
                                let a0 = ca * c0;
                                let a1 = ca * c1;
                                let v_a = _mm256_set_ps(a1, a1, a1, a1, a0, a0, a0, a0);
                                let v_inv = _mm256_sub_ps(v_one, v_a);
                                let src = _mm256_mul_ps(v_color, v_a);
                                let ptr = d_ptr.add((c + p * 2) * 4);
                                let d = _mm256_loadu_ps(ptr);
                                _mm256_storeu_ps(ptr, _mm256_add_ps(src, _mm256_mul_ps(d, v_inv)));
                            }
                        }
                    }
                    if (chunk_len & 1) != 0 {
                        let last = chunk_len - 1;
                        if ((in_bits >> last) & 1) != 0 {
                            let cov = cov_buf[last];
                            if cov > 0.0 {
                                let a = ca * cov;
                                let inv = 1.0 - a;
                                let ptr = d_ptr.add((c + last) * 4);
                                *ptr = cr * a + *ptr * inv;
                                *ptr.add(1) = cg * a + *ptr.add(1) * inv;
                                *ptr.add(2) = cb * a + *ptr.add(2) * inv;
                                *ptr.add(3) = a + *ptr.add(3) * inv;
                            }
                        }
                    }
                }
            }
            v_col = _mm256_add_ps(v_col, v_step);
            c += 8;
        }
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

/// Encode a row of linear premultiplied `f32` RGBA pixels directly to sRGB `u8` RGBA
/// (matching `linear_premul_to_u8x4_u8lut` / `composite_over_linear_u8lut` bit-for-bit).
pub fn encode_linear_to_rgba8_row(
    src: &[f32],
    dst: &mut [u8],
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    bg_linear: Option<LinearRgba>,
    bg_bytes: [u8; 4],
) {
    debug_assert_eq!(src.len(), dst.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && src.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slice lengths verified by debug_assert and loop bounds.
            unsafe { encode_linear_to_rgba8_row_avx2(src, dst, table, bg_linear, bg_bytes) };
            return;
        }
    }
    encode_linear_to_rgba8_row_scalar(src, dst, table, bg_linear, bg_bytes);
}

#[inline]
fn encode_linear_to_rgba8_row_scalar(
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
                composite_over_linear_u8lut(table, [sp[0], sp[1], sp[2], sp[3]], bg)
            };
            dp.copy_from_slice(&bytes);
        }
    } else {
        for (sp, dp) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            if sp[3] <= 0.0 {
                dp.copy_from_slice(&[0, 0, 0, 0]);
            } else {
                dp.copy_from_slice(&linear_premul_to_u8x4_u8lut(
                    table,
                    [sp[0], sp[1], sp[2], sp[3]],
                ));
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
#[inline]
unsafe fn encode_two_pixels_avx(
    v: std::arch::x86_64::__m256,
    tp: *const u8,
    v_zero: std::arch::x86_64::__m256,
    v_one: std::arch::x86_64::__m256,
    v_half: std::arch::x86_64::__m256,
    v_scale: std::arch::x86_64::__m256,
) -> u64 {
    use std::arch::x86_64::*;

    let a_raw = _mm256_permute_ps(v, 0xFF);
    let a_clamped = _mm256_min_ps(_mm256_max_ps(a_raw, v_zero), v_one);

    let straight_or_alpha = if _mm256_movemask_ps(_mm256_cmp_ps(a_raw, v_one, _CMP_GE_OQ)) == 0xFF {
        _mm256_blend_ps(v, v_one, 0x88)
    } else {
        let alive = _mm256_cmp_ps(a_clamped, v_zero, _CMP_GT_OQ);
        if _mm256_movemask_ps(alive) == 0 {
            return 0u64;
        }
        let safe_a = _mm256_blendv_ps(v_one, a_clamped, alive);
        let inv_a = _mm256_div_ps(v_one, safe_a);
        let rgb = _mm256_and_ps(_mm256_mul_ps(v, inv_a), alive);
        _mm256_blend_ps(rgb, a_clamped, 0x88)
    };

    let clamped = _mm256_min_ps(_mm256_max_ps(straight_or_alpha, v_zero), v_one);
    let idx_f = _mm256_add_ps(_mm256_mul_ps(clamped, v_scale), v_half);
    let idx_v = _mm256_cvttps_epi32(idx_f);
    let lo = _mm256_castsi256_si128(idx_v);
    let hi = _mm256_extractf128_si256(idx_v, 1);

    let r0 = _mm_cvtsi128_si32(lo) as usize;
    let g0 = _mm_extract_epi32(lo, 1) as usize;
    let b0 = _mm_extract_epi32(lo, 2) as usize;
    let a0 = _mm_extract_epi32(lo, 3) as u64;

    let r1 = _mm_cvtsi128_si32(hi) as usize;
    let g1 = _mm_extract_epi32(hi, 1) as usize;
    let b1 = _mm_extract_epi32(hi, 2) as usize;
    let a1 = _mm_extract_epi32(hi, 3) as u64;

    let p0 = (*tp.add(r0) as u64)
        | ((*tp.add(g0) as u64) << 8)
        | ((*tp.add(b0) as u64) << 16)
        | (a0 << 24);
    let p1 = (*tp.add(r1) as u64)
        | ((*tp.add(g1) as u64) << 8)
        | ((*tp.add(b1) as u64) << 16)
        | (a1 << 24);
    p0 | (p1 << 32)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn encode_linear_to_rgba8_row_avx2(
    src: &[f32],
    dst: &mut [u8],
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    bg_linear: Option<LinearRgba>,
    bg_bytes: [u8; 4],
) {
    use std::arch::x86_64::*;

    let len = src.len();
    let tp = table.as_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let lut_max = (SRGB_ENCODE_LUT_SIZE - 1) as f32;
    let v_scale = _mm256_set_ps(
        255.0, lut_max, lut_max, lut_max, 255.0, lut_max, lut_max, lut_max,
    );
    let mut i = 0usize;
    let mut has_prev = false;
    let mut v_prev = v_zero;
    let mut prev_u64 = 0u64;

    if let Some(bg) = bg_linear {
        let v_bg = _mm256_set_ps(bg[3], bg[2], bg[1], bg[0], bg[3], bg[2], bg[1], bg[0]);
        let bg_u32 = u32::from_ne_bytes(bg_bytes);
        let bg_u64 = (bg_u32 as u64) | ((bg_u32 as u64) << 32);
        while i + 8 <= len {
            let v = _mm256_loadu_ps(src.as_ptr().add(i));
            if has_prev && _mm256_movemask_ps(_mm256_cmp_ps(v, v_prev, _CMP_EQ_OQ)) == 0xFF {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, prev_u64);
                i += 8;
                continue;
            }
            if _mm256_movemask_ps(_mm256_cmp_ps(v, v_zero, _CMP_EQ_OQ)) == 0xFF {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, bg_u64);
                v_prev = v_zero;
                prev_u64 = bg_u64;
                has_prev = true;
                i += 8;
                continue;
            }
            let a_src = _mm256_permute_ps(v, 0xFF);
            let oma = _mm256_sub_ps(v_one, a_src);
            let comp = _mm256_add_ps(v, _mm256_mul_ps(v_bg, oma));
            let packed = encode_two_pixels_avx(comp, tp, v_zero, v_one, v_half, v_scale);
            core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, packed);
            let p1_u32 = (packed >> 32) as u32;
            v_prev = _mm256_permute2f128_ps(v, v, 0x11);
            prev_u64 = (p1_u32 as u64) | ((p1_u32 as u64) << 32);
            has_prev = true;
            i += 8;
        }
    } else {
        while i + 8 <= len {
            let v = _mm256_loadu_ps(src.as_ptr().add(i));
            if has_prev && _mm256_movemask_ps(_mm256_cmp_ps(v, v_prev, _CMP_EQ_OQ)) == 0xFF {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, prev_u64);
                i += 8;
                continue;
            }
            let packed = encode_two_pixels_avx(v, tp, v_zero, v_one, v_half, v_scale);
            core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, packed);
            let p1_u32 = (packed >> 32) as u32;
            v_prev = _mm256_permute2f128_ps(v, v, 0x11);
            prev_u64 = (p1_u32 as u64) | ((p1_u32 as u64) << 32);
            has_prev = true;
            i += 8;
        }
    }

    if i < len {
        encode_linear_to_rgba8_row_scalar(&src[i..], &mut dst[i..], table, bg_linear, bg_bytes);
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
    let tp = table.as_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let lut_max = (SRGB_ENCODE_LUT_SIZE - 1) as f32;
    let v_scale = _mm256_set_ps(
        255.0, lut_max, lut_max, lut_max, 255.0, lut_max, lut_max, lut_max,
    );
    let mut i = 0usize;
    let mut has_prev = false;
    let mut v_prev = v_zero;
    let mut prev_u64 = 0u64;

    if let Some(bg) = bg_linear {
        let v_bg = _mm256_set_ps(bg[3], bg[2], bg[1], bg[0], bg[3], bg[2], bg[1], bg[0]);
        let bg_u32 = u32::from_ne_bytes(bg_bytes);
        let bg_u64 = (bg_u32 as u64) | ((bg_u32 as u64) << 32);
        while i + 8 <= len {
            let v = _mm256_loadu_ps(src.as_ptr().add(i));
            if has_prev && _mm256_movemask_ps(_mm256_cmp_ps(v, v_prev, _CMP_EQ_OQ)) == 0xFF {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, prev_u64);
                i += 8;
                continue;
            }
            if _mm256_movemask_ps(_mm256_cmp_ps(v, v_zero, _CMP_EQ_OQ)) == 0xFF {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, bg_u64);
                v_prev = v_zero;
                prev_u64 = bg_u64;
                has_prev = true;
                i += 8;
                continue;
            }
            let h = _mm256_cvtps_ph(v, _MM_FROUND_TO_NEAREST_INT);
            let q = _mm256_cvtph_ps(h);
            let a_src = _mm256_permute_ps(q, 0xFF);
            let oma = _mm256_sub_ps(v_one, a_src);
            let comp = _mm256_add_ps(q, _mm256_mul_ps(v_bg, oma));
            let packed = encode_two_pixels_avx(comp, tp, v_zero, v_one, v_half, v_scale);
            core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, packed);
            let p1_u32 = (packed >> 32) as u32;
            v_prev = _mm256_permute2f128_ps(v, v, 0x11);
            prev_u64 = (p1_u32 as u64) | ((p1_u32 as u64) << 32);
            has_prev = true;
            i += 8;
        }
    } else {
        while i + 8 <= len {
            let v = _mm256_loadu_ps(src.as_ptr().add(i));
            if has_prev && _mm256_movemask_ps(_mm256_cmp_ps(v, v_prev, _CMP_EQ_OQ)) == 0xFF {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, prev_u64);
                i += 8;
                continue;
            }
            let h = _mm256_cvtps_ph(v, _MM_FROUND_TO_NEAREST_INT);
            let q = _mm256_cvtph_ps(h);
            let packed = encode_two_pixels_avx(q, tp, v_zero, v_one, v_half, v_scale);
            core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, packed);
            let p1_u32 = (packed >> 32) as u32;
            v_prev = _mm256_permute2f128_ps(v, v, 0x11);
            prev_u64 = (p1_u32 as u64) | ((p1_u32 as u64) << 32);
            has_prev = true;
            i += 8;
        }
    }

    if i < len {
        encode_quantized_row_scalar(&src[i..], &mut dst[i..], table, bg_linear, bg_bytes);
    }
}

/// Encode a slice of IEEE-754 `f16` bit-pattern RGBA pixels (premultiplied linear)
/// directly to display-space sRGB `u8` RGBA using F16C/AVX2 + RLE on x86_64 and
/// a portable RLE + 4 KiB u8-LUT scalar fallback on wasm32/other targets.
/// Bit-exact with `Tile::to_rgba8` across native and wasm32.
pub fn encode_f16_to_rgba8_row(
    src: &[u16],
    dst: &mut [u8],
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    bg_linear: Option<LinearRgba>,
    bg_bytes: [u8; 4],
) {
    debug_assert_eq!(src.len(), dst.len());
    debug_assert_eq!(src.len() % 4, 0);
    #[cfg(target_arch = "x86_64")]
    {
        if has_f16c() && src.len() >= 8 {
            // SAFETY: runtime AVX + F16C check passed; slice lengths verified by debug_assert.
            unsafe { encode_f16_to_rgba8_row_f16c(src, dst, table, bg_linear, bg_bytes) };
            return;
        }
    }
    encode_f16_to_rgba8_row_scalar(src, dst, table, bg_linear, bg_bytes);
}

#[inline]
fn encode_f16_to_rgba8_row_scalar(
    src: &[u16],
    dst: &mut [u8],
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    bg_linear: Option<LinearRgba>,
    bg_bytes: [u8; 4],
) {
    if let Some(bg) = bg_linear {
        let mut prev_bits = [0u16; 4];
        let mut prev_out = bg_bytes;
        for (sp, dp) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            let bits = [sp[0], sp[1], sp[2], sp[3]];
            if bits == prev_bits {
                dp.copy_from_slice(&prev_out);
                continue;
            }
            let out = if bits == [0, 0, 0, 0] {
                bg_bytes
            } else {
                let pixel = [
                    crate::half::f16_bits_to_f32(bits[0]),
                    crate::half::f16_bits_to_f32(bits[1]),
                    crate::half::f16_bits_to_f32(bits[2]),
                    crate::half::f16_bits_to_f32(bits[3]),
                ];
                composite_over_linear_u8lut(table, pixel, bg)
            };
            prev_bits = bits;
            prev_out = out;
            dp.copy_from_slice(&out);
        }
    } else {
        let mut prev_bits = [0u16; 4];
        let mut prev_out = [0u8; 4];
        for (sp, dp) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            let bits = [sp[0], sp[1], sp[2], sp[3]];
            if bits == prev_bits {
                dp.copy_from_slice(&prev_out);
                continue;
            }
            let out = if bits == [0, 0, 0, 0] {
                [0, 0, 0, 0]
            } else {
                let pixel = [
                    crate::half::f16_bits_to_f32(bits[0]),
                    crate::half::f16_bits_to_f32(bits[1]),
                    crate::half::f16_bits_to_f32(bits[2]),
                    crate::half::f16_bits_to_f32(bits[3]),
                ];
                linear_premul_to_u8x4_u8lut(table, pixel)
            };
            prev_bits = bits;
            prev_out = out;
            dp.copy_from_slice(&out);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx", enable = "f16c")]
unsafe fn encode_f16_to_rgba8_row_f16c(
    src: &[u16],
    dst: &mut [u8],
    table: &[u8; SRGB_ENCODE_LUT_SIZE],
    bg_linear: Option<LinearRgba>,
    bg_bytes: [u8; 4],
) {
    use std::arch::x86_64::*;

    let len = src.len();
    let tp = table.as_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_half = _mm256_set1_ps(0.5);
    let lut_max = (SRGB_ENCODE_LUT_SIZE - 1) as f32;
    let v_scale = _mm256_set_ps(
        255.0, lut_max, lut_max, lut_max, 255.0, lut_max, lut_max, lut_max,
    );
    let mut i = 0usize;

    if let Some(bg) = bg_linear {
        let v_bg = _mm256_set_ps(bg[3], bg[2], bg[1], bg[0], bg[3], bg[2], bg[1], bg[0]);
        let bg_u32 = u32::from_ne_bytes(bg_bytes);
        let bg_u64 = (bg_u32 as u64) | ((bg_u32 as u64) << 32);
        let mut prev_src_u64: u64 = 0;
        let mut prev_dst_u64: u64 = bg_u64;
        while i + 8 <= len {
            let p0 = core::ptr::read_unaligned(src.as_ptr().add(i) as *const u64);
            let p1 = core::ptr::read_unaligned(src.as_ptr().add(i + 4) as *const u64);
            if p0 == prev_src_u64 && p1 == prev_src_u64 {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, prev_dst_u64);
                i += 8;
                continue;
            }
            if p0 == 0 && p1 == 0 {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, bg_u64);
                prev_src_u64 = 0;
                prev_dst_u64 = bg_u64;
                i += 8;
                continue;
            }
            let h = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
            let q = _mm256_cvtph_ps(h);
            let a_src = _mm256_permute_ps(q, 0xFF);
            let oma = _mm256_sub_ps(v_one, a_src);
            let comp = _mm256_add_ps(q, _mm256_mul_ps(v_bg, oma));
            let packed = encode_two_pixels_avx(comp, tp, v_zero, v_one, v_half, v_scale);
            core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, packed);
            let p1_u32 = (packed >> 32) as u32;
            prev_src_u64 = p1;
            prev_dst_u64 = (p1_u32 as u64) | ((p1_u32 as u64) << 32);
            i += 8;
        }
    } else {
        let mut prev_src_u64: u64 = 0;
        let mut prev_dst_u64: u64 = 0;
        while i + 8 <= len {
            let p0 = core::ptr::read_unaligned(src.as_ptr().add(i) as *const u64);
            let p1 = core::ptr::read_unaligned(src.as_ptr().add(i + 4) as *const u64);
            if p0 == prev_src_u64 && p1 == prev_src_u64 {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, prev_dst_u64);
                i += 8;
                continue;
            }
            if p0 == 0 && p1 == 0 {
                core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, 0u64);
                prev_src_u64 = 0;
                prev_dst_u64 = 0;
                i += 8;
                continue;
            }
            let h = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
            let q = _mm256_cvtph_ps(h);
            let packed = encode_two_pixels_avx(q, tp, v_zero, v_one, v_half, v_scale);
            core::ptr::write_unaligned(dst.as_mut_ptr().add(i) as *mut u64, packed);
            let p1_u32 = (packed >> 32) as u32;
            prev_src_u64 = p1;
            prev_dst_u64 = (p1_u32 as u64) | ((p1_u32 as u64) << 32);
            i += 8;
        }
    }

    if i < len {
        encode_f16_to_rgba8_row_scalar(&src[i..], &mut dst[i..], table, bg_linear, bg_bytes);
    }
}

/// Destination-out erase of a contiguous RGBA `f32` row using an RGBA8 alpha channel:
/// `dst[p] *= 1.0 - src_rgba8[p * 4 + 3] as f32 * scale` when alpha > 0.
#[inline]
pub fn erase_rgba8_row(dst: &mut [f32], src_rgba8: &[u8], scale: f32) {
    debug_assert_eq!(dst.len(), src_rgba8.len());
    debug_assert_eq!(dst.len() % 4, 0);
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && dst.len() >= 16 {
            // SAFETY: runtime AVX2 check passed; slice lengths verified by debug_assert and loop bounds.
            unsafe { erase_rgba8_row_avx2(dst, src_rgba8, scale) };
            return;
        }
    }
    erase_rgba8_row_scalar(dst, src_rgba8, scale);
}

#[inline]
fn erase_rgba8_row_scalar(dst: &mut [f32], src_rgba8: &[u8], scale: f32) {
    for (s, d) in src_rgba8.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = s[3];
        if a == 0 {
            continue;
        }
        let keep = 1.0 - f32::from(a) * scale;
        d[0] *= keep;
        d[1] *= keep;
        d[2] *= keep;
        d[3] *= keep;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn erase_rgba8_row_avx2(dst: &mut [f32], src_rgba8: &[u8], scale: f32) {
    use std::arch::x86_64::*;

    let len = dst.len();
    let v_one = _mm_set1_ps(1.0);
    let v_scale = _mm_set1_ps(scale);
    let mut i = 0usize;

    while i + 16 <= len {
        let a0 = *src_rgba8.get_unchecked(i + 3);
        let a1 = *src_rgba8.get_unchecked(i + 7);
        let a2 = *src_rgba8.get_unchecked(i + 11);
        let a3 = *src_rgba8.get_unchecked(i + 15);
        if (a0 | a1 | a2 | a3) != 0 {
            let va_i = _mm_set_epi32(a3 as i32, a2 as i32, a1 as i32, a0 as i32);
            let va_f = _mm_cvtepi32_ps(va_i);
            let vkeep = _mm_sub_ps(v_one, _mm_mul_ps(va_f, v_scale));

            let k0 = _mm_shuffle_ps(vkeep, vkeep, 0x00);
            let k1 = _mm_shuffle_ps(vkeep, vkeep, 0x55);
            let k01 = _mm256_insertf128_ps(_mm256_castps128_ps256(k0), k1, 1);
            let d01 = _mm256_loadu_ps(dst.as_ptr().add(i));
            _mm256_storeu_ps(dst.as_mut_ptr().add(i), _mm256_mul_ps(d01, k01));

            let k2 = _mm_shuffle_ps(vkeep, vkeep, 0xAA);
            let k3 = _mm_shuffle_ps(vkeep, vkeep, 0xFF);
            let k23 = _mm256_insertf128_ps(_mm256_castps128_ps256(k2), k3, 1);
            let d23 = _mm256_loadu_ps(dst.as_ptr().add(i + 8));
            _mm256_storeu_ps(dst.as_mut_ptr().add(i + 8), _mm256_mul_ps(d23, k23));
        }
        i += 16;
    }

    if i < len {
        erase_rgba8_row_scalar(&mut dst[i..], &src_rgba8[i..], scale);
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
    SoftLight,
    ColorDodge,
    ColorBurn,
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
        BlendMode::SoftLight => Some(FastBlendOp::SoftLight),
        BlendMode::ColorDodge => Some(FastBlendOp::ColorDodge),
        BlendMode::ColorBurn => Some(FastBlendOp::ColorBurn),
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
    #[cfg(target_arch = "x86_64")]
    {
        let hsl_op = match mode {
            BlendMode::Hue => Some(HslBlendOp::Hue),
            BlendMode::Saturation => Some(HslBlendOp::Saturation),
            BlendMode::Color => Some(HslBlendOp::Color),
            BlendMode::Luminosity => Some(HslBlendOp::Luminosity),
            _ => None,
        };
        if let Some(op) = hsl_op {
            if has_avx2() && dst.len() >= 32 {
                // SAFETY: runtime AVX2 check passed; slices have identical lengths (% 4 == 0).
                unsafe { composite_hsl_blend_row_avx2(dst, src, factor, op) };
                return;
            }
        }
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
                FastBlendOp::SoftLight => {
                    let cb = bc / ba;
                    let cs = sc / sa;
                    let b = if cs <= 0.5 {
                        cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
                    } else {
                        let d = if cb <= 0.25 {
                            ((16.0 * cb - 12.0) * cb + 4.0) * cb
                        } else {
                            cb.sqrt()
                        };
                        cb + (2.0 * cs - 1.0) * (d - cb)
                    };
                    sa * ba * b.clamp(0.0, 1.0)
                }
                FastBlendOp::ColorDodge => {
                    let cb = bc / ba;
                    let cs = sc / sa;
                    let b = if cs >= 1.0 {
                        1.0
                    } else {
                        (cb / (1.0 - cs)).clamp(0.0, 1.0)
                    };
                    sa * ba * b
                }
                FastBlendOp::ColorBurn => {
                    let cb = bc / ba;
                    let cs = sc / sa;
                    let b = if cb >= 1.0 {
                        1.0
                    } else if cs <= 0.0 {
                        0.0
                    } else {
                        (1.0 - ((1.0 - cb) / cs).min(1.0)).clamp(0.0, 1.0)
                    };
                    sa * ba * b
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
                FastBlendOp::SoftLight => {
                    let v_eps = _mm256_set1_ps(1e-30);
                    let v_half = _mm256_set1_ps(0.5);
                    let v_quarter = _mm256_set1_ps(0.25);
                    let v_16 = _mm256_set1_ps(16.0);
                    let v_12 = _mm256_set1_ps(12.0);
                    let v_4 = _mm256_set1_ps(4.0);
                    let cb_s = _mm256_div_ps(bc, _mm256_max_ps(ba, v_eps));
                    let cs_s = _mm256_div_ps(sc, _mm256_max_ps(sa, v_eps));
                    let two_cs = _mm256_mul_ps(v_two, cs_s);
                    let lo = _mm256_sub_ps(
                        cb_s,
                        _mm256_mul_ps(
                            _mm256_sub_ps(v_one, two_cs),
                            _mm256_mul_ps(cb_s, _mm256_sub_ps(v_one, cb_s)),
                        ),
                    );
                    let d_poly = _mm256_mul_ps(
                        _mm256_add_ps(
                            _mm256_mul_ps(_mm256_sub_ps(_mm256_mul_ps(v_16, cb_s), v_12), cb_s),
                            v_4,
                        ),
                        cb_s,
                    );
                    let d_sqrt = _mm256_sqrt_ps(cb_s);
                    let d = _mm256_blendv_ps(
                        d_sqrt,
                        d_poly,
                        _mm256_cmp_ps(cb_s, v_quarter, _CMP_LE_OQ),
                    );
                    let hi = _mm256_add_ps(
                        cb_s,
                        _mm256_mul_ps(_mm256_sub_ps(two_cs, v_one), _mm256_sub_ps(d, cb_s)),
                    );
                    let b = _mm256_min_ps(
                        _mm256_max_ps(
                            _mm256_blendv_ps(hi, lo, _mm256_cmp_ps(cs_s, v_half, _CMP_LE_OQ)),
                            v_zero,
                        ),
                        v_one,
                    );
                    _mm256_mul_ps(_mm256_mul_ps(sa, ba), b)
                }
                FastBlendOp::ColorDodge => {
                    let v_eps = _mm256_set1_ps(1e-30);
                    let cb_s = _mm256_div_ps(bc, _mm256_max_ps(ba, v_eps));
                    let cs_s = _mm256_div_ps(sc, _mm256_max_ps(sa, v_eps));
                    let denom = _mm256_max_ps(_mm256_sub_ps(v_one, cs_s), v_eps);
                    let raw =
                        _mm256_min_ps(_mm256_max_ps(_mm256_div_ps(cb_s, denom), v_zero), v_one);
                    let cs_ge_one = _mm256_cmp_ps(cs_s, v_one, _CMP_GE_OQ);
                    let b = _mm256_blendv_ps(raw, v_one, cs_ge_one);
                    _mm256_mul_ps(_mm256_mul_ps(sa, ba), b)
                }
                FastBlendOp::ColorBurn => {
                    let v_eps = _mm256_set1_ps(1e-30);
                    let cb_s = _mm256_div_ps(bc, _mm256_max_ps(ba, v_eps));
                    let cs_s = _mm256_div_ps(sc, _mm256_max_ps(sa, v_eps));
                    let denom = _mm256_max_ps(cs_s, v_eps);
                    let raw = _mm256_sub_ps(
                        v_one,
                        _mm256_min_ps(_mm256_div_ps(_mm256_sub_ps(v_one, cb_s), denom), v_one),
                    );
                    let cs_le_zero = _mm256_cmp_ps(cs_s, v_zero, _CMP_LE_OQ);
                    let cb_ge_one = _mm256_cmp_ps(cb_s, v_one, _CMP_GE_OQ);
                    let step1 = _mm256_blendv_ps(raw, v_zero, cs_le_zero);
                    let b = _mm256_min_ps(
                        _mm256_max_ps(_mm256_blendv_ps(step1, v_one, cb_ge_one), v_zero),
                        v_one,
                    );
                    _mm256_mul_ps(_mm256_mul_ps(sa, ba), b)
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

/// Fast trilinear 3D LUT lookup for an already-validated cell `i000` (`i000 + z_stride + y_stride + 5 < table.len()`).
#[inline(always)]
pub fn lut_trilinear_sample(
    table: &[f32],
    i000: usize,
    y_stride: usize,
    z_stride: usize,
    fr: f32,
    fg: f32,
    fb: f32,
) -> [f32; 3] {
    let i100 = i000 + 3;
    let i010 = i000 + y_stride;
    let i110 = i010 + 3;
    let i001 = i000 + z_stride;
    let i101 = i001 + 3;
    let i011 = i001 + y_stride;
    let i111 = i011 + 3;
    assert!(i111 + 2 < table.len());
    // SAFETY: `i111 + 2 < table.len()` is asserted above and all other indices are `<= i111`.
    unsafe {
        let p = table.as_ptr();
        let trilerp = |c: usize| -> f32 {
            let v000 = *p.add(i000 + c);
            let v100 = *p.add(i100 + c);
            let v010 = *p.add(i010 + c);
            let v110 = *p.add(i110 + c);
            let v001 = *p.add(i001 + c);
            let v101 = *p.add(i101 + c);
            let v011 = *p.add(i011 + c);
            let v111 = *p.add(i111 + c);
            let c00 = v000 + (v100 - v000) * fr;
            let c10 = v010 + (v110 - v010) * fr;
            let c01 = v001 + (v101 - v001) * fr;
            let c11 = v011 + (v111 - v011) * fr;
            let c0 = c00 + (c10 - c00) * fg;
            let c1 = c01 + (c11 - c01) * fg;
            (c0 + (c1 - c0) * fb).clamp(0.0, 1.0)
        };
        [trilerp(0), trilerp(1), trilerp(2)]
    }
}

/// Fast 4-channel interior Catmull-Rom tap (SSE2 on x86_64, scalar fallback elsewhere).
/// Caller guarantees `y0 + 3 * row_len + 16 <= pixels.len()`.
#[inline(always)]
pub fn sample_catmull_rom_interior(
    pixels: &[f32],
    y0: usize,
    row_len: usize,
    wx: [f32; 4],
    wy: [f32; 4],
) -> [f32; 4] {
    debug_assert!(y0 + row_len * 3 + 16 <= pixels.len());
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; caller guarantees all 4x4 RGBA taps are in bounds.
        unsafe {
            let p = pixels.as_ptr().add(y0);
            let wx0 = _mm_set1_ps(wx[0]);
            let wx1 = _mm_set1_ps(wx[1]);
            let wx2 = _mm_set1_ps(wx[2]);
            let wx3 = _mm_set1_ps(wx[3]);

            let r0 = p;
            let h0 = _mm_add_ps(
                _mm_add_ps(
                    _mm_mul_ps(wx0, _mm_loadu_ps(r0)),
                    _mm_mul_ps(wx1, _mm_loadu_ps(r0.add(4))),
                ),
                _mm_add_ps(
                    _mm_mul_ps(wx2, _mm_loadu_ps(r0.add(8))),
                    _mm_mul_ps(wx3, _mm_loadu_ps(r0.add(12))),
                ),
            );

            let r1 = p.add(row_len);
            let p11 = _mm_loadu_ps(r1.add(4));
            let p12 = _mm_loadu_ps(r1.add(8));
            let h1 = _mm_add_ps(
                _mm_add_ps(_mm_mul_ps(wx0, _mm_loadu_ps(r1)), _mm_mul_ps(wx1, p11)),
                _mm_add_ps(
                    _mm_mul_ps(wx2, p12),
                    _mm_mul_ps(wx3, _mm_loadu_ps(r1.add(12))),
                ),
            );

            let r2 = r1.add(row_len);
            let p21 = _mm_loadu_ps(r2.add(4));
            let p22 = _mm_loadu_ps(r2.add(8));
            let h2 = _mm_add_ps(
                _mm_add_ps(_mm_mul_ps(wx0, _mm_loadu_ps(r2)), _mm_mul_ps(wx1, p21)),
                _mm_add_ps(
                    _mm_mul_ps(wx2, p22),
                    _mm_mul_ps(wx3, _mm_loadu_ps(r2.add(12))),
                ),
            );

            let r3 = r2.add(row_len);
            let h3 = _mm_add_ps(
                _mm_add_ps(
                    _mm_mul_ps(wx0, _mm_loadu_ps(r3)),
                    _mm_mul_ps(wx1, _mm_loadu_ps(r3.add(4))),
                ),
                _mm_add_ps(
                    _mm_mul_ps(wx2, _mm_loadu_ps(r3.add(8))),
                    _mm_mul_ps(wx3, _mm_loadu_ps(r3.add(12))),
                ),
            );

            let v = _mm_add_ps(
                _mm_add_ps(
                    _mm_mul_ps(_mm_set1_ps(wy[0]), h0),
                    _mm_mul_ps(_mm_set1_ps(wy[1]), h1),
                ),
                _mm_add_ps(
                    _mm_mul_ps(_mm_set1_ps(wy[2]), h2),
                    _mm_mul_ps(_mm_set1_ps(wy[3]), h3),
                ),
            );
            let lo = _mm_min_ps(_mm_min_ps(p11, p12), _mm_min_ps(p21, p22));
            let hi = _mm_max_ps(_mm_max_ps(p11, p12), _mm_max_ps(p21, p22));
            let clamped = _mm_max_ps(_mm_min_ps(_mm_max_ps(v, lo), hi), _mm_setzero_ps());
            let mut out = [0.0f32; 4];
            _mm_storeu_ps(out.as_mut_ptr(), clamped);
            out[3] = out[3].min(1.0);
            out
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let r0 = &pixels[y0..y0 + 16];
        let r1 = &pixels[y0 + row_len..y0 + row_len + 16];
        let r2 = &pixels[y0 + row_len * 2..y0 + row_len * 2 + 16];
        let r3 = &pixels[y0 + row_len * 3..y0 + row_len * 3 + 16];
        let mut out = [0.0f32; 4];
        for c in 0..4 {
            let h0 = wx[0] * r0[c] + wx[1] * r0[4 + c] + wx[2] * r0[8 + c] + wx[3] * r0[12 + c];
            let h1 = wx[0] * r1[c] + wx[1] * r1[4 + c] + wx[2] * r1[8 + c] + wx[3] * r1[12 + c];
            let h2 = wx[0] * r2[c] + wx[1] * r2[4 + c] + wx[2] * r2[8 + c] + wx[3] * r2[12 + c];
            let h3 = wx[0] * r3[c] + wx[1] * r3[4 + c] + wx[2] * r3[8 + c] + wx[3] * r3[12 + c];
            let v = wy[0] * h0 + wy[1] * h1 + wy[2] * h2 + wy[3] * h3;
            let lo = r1[4 + c].min(r1[8 + c]).min(r2[4 + c]).min(r2[8 + c]);
            let hi = r1[4 + c].max(r1[8 + c]).max(r2[4 + c]).max(r2[8 + c]);
            out[c] = v.clamp(lo, hi);
        }
        out[3] = out[3].clamp(0.0, 1.0);
        out[0] = out[0].max(0.0);
        out[1] = out[1].max(0.0);
        out[2] = out[2].max(0.0);
        out
    }
}

/// Fast single-channel interior Catmull-Rom tap.
/// Caller guarantees `y0 + 3 * row_len + 12 < pixels.len()`.
#[inline(always)]
pub fn sample_catmull_rom_channel_interior(
    pixels: &[f32],
    y0: usize,
    row_len: usize,
    wx: [f32; 4],
    wy: [f32; 4],
) -> f32 {
    debug_assert!(y0 + row_len * 3 + 12 < pixels.len());
    // SAFETY: caller guarantees all 16 single-channel taps are in bounds.
    unsafe {
        let p0 = pixels.as_ptr().add(y0);
        let p1 = p0.add(row_len);
        let p2 = p1.add(row_len);
        let p3 = p2.add(row_len);
        let h0 = wx[0] * *p0 + wx[1] * *p0.add(4) + wx[2] * *p0.add(8) + wx[3] * *p0.add(12);
        let p11 = *p1.add(4);
        let p12 = *p1.add(8);
        let h1 = wx[0] * *p1 + wx[1] * p11 + wx[2] * p12 + wx[3] * *p1.add(12);
        let p21 = *p2.add(4);
        let p22 = *p2.add(8);
        let h2 = wx[0] * *p2 + wx[1] * p21 + wx[2] * p22 + wx[3] * *p2.add(12);
        let h3 = wx[0] * *p3 + wx[1] * *p3.add(4) + wx[2] * *p3.add(8) + wx[3] * *p3.add(12);
        let v = wy[0] * h0 + wy[1] * h1 + wy[2] * h2 + wy[3] * h3;
        let lo = p11.min(p12).min(p21).min(p22);
        let hi = p11.max(p12).max(p21).max(p22);
        v.clamp(lo, hi).max(0.0)
    }
}

/// Fast 4-channel RGBA ray accumulation for `radial_blur` (SSE2 on x86_64).
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub fn radial_blur_pixel(
    src: &[f32],
    row_len: usize,
    mut sx_f: f32,
    mut sy_f: f32,
    dx_step: f32,
    dy_step: f32,
    samples: usize,
    inv_n: f32,
    safe: bool,
    max_x_hi: f32,
    max_y_hi: f32,
) -> [f32; 4] {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; in the `safe` branch both endpoints lie in
        // `[0.5, w - 0.5] x [0.5, h - 0.5]`, and in the clamped branch indices are clamped in bounds.
        unsafe {
            let src_ptr = src.as_ptr();
            let mut acc = _mm_setzero_ps();
            if safe {
                for _ in 0..samples {
                    let idx = (sy_f as usize) * row_len + (sx_f as usize) * 4;
                    acc = _mm_add_ps(acc, _mm_loadu_ps(src_ptr.add(idx)));
                    sx_f -= dx_step;
                    sy_f -= dy_step;
                }
            } else {
                for _ in 0..samples {
                    let sx = sx_f.clamp(0.0, max_x_hi) as usize;
                    let sy = sy_f.clamp(0.0, max_y_hi) as usize;
                    let idx = sy * row_len + sx * 4;
                    acc = _mm_add_ps(acc, _mm_loadu_ps(src_ptr.add(idx)));
                    sx_f -= dx_step;
                    sy_f -= dy_step;
                }
            }
            let out_v = _mm_mul_ps(acc, _mm_set1_ps(inv_n));
            let mut out = [0.0f32; 4];
            _mm_storeu_ps(out.as_mut_ptr(), out_v);
            out
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let mut a0 = 0.0f32;
        let mut a1 = 0.0f32;
        let mut a2 = 0.0f32;
        let mut a3 = 0.0f32;
        if safe {
            for _ in 0..samples {
                let idx = (sy_f as usize) * row_len + (sx_f as usize) * 4;
                // SAFETY: both ray endpoints lie in `[0.5, w - 0.5] x [0.5, h - 0.5]`.
                unsafe {
                    a0 += *src.get_unchecked(idx);
                    a1 += *src.get_unchecked(idx + 1);
                    a2 += *src.get_unchecked(idx + 2);
                    a3 += *src.get_unchecked(idx + 3);
                }
                sx_f -= dx_step;
                sy_f -= dy_step;
            }
        } else {
            for _ in 0..samples {
                let sx = sx_f.clamp(0.0, max_x_hi) as usize;
                let sy = sy_f.clamp(0.0, max_y_hi) as usize;
                let idx = sy * row_len + sx * 4;
                a0 += src[idx];
                a1 += src[idx + 1];
                a2 += src[idx + 2];
                a3 += src[idx + 3];
                sx_f -= dx_step;
                sy_f -= dy_step;
            }
        }
        [a0 * inv_n, a1 * inv_n, a2 * inv_n, a3 * inv_n]
    }
}

/// Fast 3-channel sRGB encode (SSE2 degree-7 Chebyshev polynomial on `x86_64` for `[0, 1]`,
/// exact `srgb_encode_extended` fallback if any channel is outside `[0, 1]`).
#[inline(always)]
pub fn srgb_encode_rgb_fast(rgb: [f32; 3]) -> [f32; 3] {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; pure register arithmetic on 4-lane XMM values.
        unsafe {
            let v = _mm_set_ps(0.0, rgb[2], rgb[1], rgb[0]);
            let v_zero = _mm_setzero_ps();
            let v_one = _mm_set1_ps(1.0);
            let in_range = _mm_and_ps(_mm_cmpge_ps(v, v_zero), _mm_cmple_ps(v, v_one));
            if (_mm_movemask_ps(in_range) & 0x7) == 0x7 {
                let lin = _mm_mul_ps(v, _mm_set1_ps(12.92));
                let t = _mm_sqrt_ps(_mm_sqrt_ps(v));
                let mut p = _mm_set1_ps(-0.067_992_26);
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(0.358_946_38));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(-0.833_786_55));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(1.146_515));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(-1.120_849_3));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(1.450_242));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(0.125_506_09));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(-0.058_581_68));
                let le_lin = _mm_cmple_ps(v, _mm_set1_ps(0.003_130_8));
                let res = _mm_or_ps(_mm_and_ps(le_lin, lin), _mm_andnot_ps(le_lin, p));
                let eq_one = _mm_cmpeq_ps(v, v_one);
                let final_v = _mm_or_ps(_mm_and_ps(eq_one, v_one), _mm_andnot_ps(eq_one, res));
                let mut out = [0.0f32; 4];
                _mm_storeu_ps(out.as_mut_ptr(), final_v);
                return [out[0], out[1], out[2]];
            }
        }
    }
    srgb_encode_rgb_fallback(rgb)
}

#[cfg_attr(target_arch = "x86_64", cold, inline(never))]
fn srgb_encode_rgb_fallback(rgb: [f32; 3]) -> [f32; 3] {
    [
        crate::color::srgb_encode_extended_fast(rgb[0]),
        crate::color::srgb_encode_extended_fast(rgb[1]),
        crate::color::srgb_encode_extended_fast(rgb[2]),
    ]
}

/// Fast 3-channel sRGB decode (SSE2 `u^2 * P_5(u^(1/4))` Chebyshev polynomial on `x86_64` for `[0, 1]`,
/// exact `srgb_decode_extended` fallback if any channel is outside `[0, 1]`).
#[inline(always)]
pub fn srgb_decode_rgb_fast(rgb: [f32; 3]) -> [f32; 3] {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; pure register arithmetic on 4-lane XMM values.
        unsafe {
            let v = _mm_set_ps(0.0, rgb[2], rgb[1], rgb[0]);
            let v_zero = _mm_setzero_ps();
            let v_one = _mm_set1_ps(1.0);
            let in_range = _mm_and_ps(_mm_cmpge_ps(v, v_zero), _mm_cmple_ps(v, v_one));
            if (_mm_movemask_ps(in_range) & 0x7) == 0x7 {
                let lin = _mm_mul_ps(v, _mm_set1_ps(1.0 / 12.92));
                let u = _mm_mul_ps(_mm_add_ps(v, _mm_set1_ps(0.055)), _mm_set1_ps(1.0 / 1.055));
                let t = _mm_sqrt_ps(_mm_sqrt_ps(u));
                let mut p = _mm_set1_ps(-0.027_101_511);
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(0.147_810_01));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(-0.386_835_16));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(1.024_366_9));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(0.256_027_37));
                p = _mm_add_ps(_mm_mul_ps(p, t), _mm_set1_ps(-0.014_267_676_5));
                let poly = _mm_mul_ps(_mm_mul_ps(u, u), p);
                let le_lin = _mm_cmple_ps(v, _mm_set1_ps(0.040_45));
                let res = _mm_or_ps(_mm_and_ps(le_lin, lin), _mm_andnot_ps(le_lin, poly));
                let eq_one = _mm_cmpeq_ps(v, v_one);
                let final_v = _mm_or_ps(_mm_and_ps(eq_one, v_one), _mm_andnot_ps(eq_one, res));
                let mut out = [0.0f32; 4];
                _mm_storeu_ps(out.as_mut_ptr(), final_v);
                return [out[0], out[1], out[2]];
            }
        }
    }
    srgb_decode_rgb_fallback(rgb)
}

#[cfg_attr(target_arch = "x86_64", cold, inline(never))]
fn srgb_decode_rgb_fallback(rgb: [f32; 3]) -> [f32; 3] {
    [
        crate::color::srgb_decode_extended_fast(rgb[0]),
        crate::color::srgb_decode_extended_fast(rgb[1]),
        crate::color::srgb_decode_extended_fast(rgb[2]),
    ]
}

/// Bounds-check-free 3-channel linear-interpolated 4097-entry LUT lookup.
#[inline(always)]
pub fn eval_lut_4097_rgb(
    lut: &[f32; crate::color::SRGB_ENCODE_LUT_SIZE],
    rgb: [f32; 3],
) -> [f32; 3] {
    const SCALE: f32 = (crate::color::SRGB_ENCODE_LUT_SIZE - 1) as f32;
    const MAX_IDX: usize = crate::color::SRGB_ENCODE_LUT_SIZE - 2;
    let p = lut.as_ptr();
    let eval = |v: f32| -> f32 {
        let scaled = v.clamp(0.0, 1.0) * SCALE;
        let idx = (scaled as usize).min(MAX_IDX);
        let frac = scaled - idx as f32;
        // SAFETY: `idx <= SRGB_ENCODE_LUT_SIZE - 2`, so `idx + 1 < SRGB_ENCODE_LUT_SIZE`.
        unsafe {
            let a = *p.add(idx);
            let b = *p.add(idx + 1);
            a + (b - a) * frac
        }
    };
    [eval(rgb[0]), eval(rgb[1]), eval(rgb[2])]
}

#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
enum HslBlendOp {
    Hue,
    Saturation,
    Color,
    Luminosity,
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn composite_hsl_blend_row_avx2(dst: &mut [f32], src: &[f32], factor: f32, op: HslBlendOp) {
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn transpose4(
        r0: __m128,
        r1: __m128,
        r2: __m128,
        r3: __m128,
    ) -> (__m128, __m128, __m128, __m128) {
        let t0 = _mm_unpacklo_ps(r0, r1);
        let t1 = _mm_unpackhi_ps(r0, r1);
        let t2 = _mm_unpacklo_ps(r2, r3);
        let t3 = _mm_unpackhi_ps(r2, r3);
        (
            _mm_movelh_ps(t0, t2),
            _mm_movehl_ps(t2, t0),
            _mm_movelh_ps(t1, t3),
            _mm_movehl_ps(t3, t1),
        )
    }

    #[inline(always)]
    unsafe fn load_soa8(ptr: *const f32) -> (__m256, __m256, __m256, __m256) {
        let (r0, g0, b0, a0) = transpose4(
            _mm_loadu_ps(ptr),
            _mm_loadu_ps(ptr.add(4)),
            _mm_loadu_ps(ptr.add(8)),
            _mm_loadu_ps(ptr.add(12)),
        );
        let (r1, g1, b1, a1) = transpose4(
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

    #[inline(always)]
    unsafe fn store_soa8(ptr: *mut f32, r: __m256, g: __m256, b: __m256, a: __m256) {
        let (p0, p1, p2, p3) = transpose4(
            _mm256_castps256_ps128(r),
            _mm256_castps256_ps128(g),
            _mm256_castps256_ps128(b),
            _mm256_castps256_ps128(a),
        );
        _mm_storeu_ps(ptr, p0);
        _mm_storeu_ps(ptr.add(4), p1);
        _mm_storeu_ps(ptr.add(8), p2);
        _mm_storeu_ps(ptr.add(12), p3);
        let (p4, p5, p6, p7) = transpose4(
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

    let v_factor = _mm256_set1_ps(factor);
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_eps = _mm256_set1_ps(1e-6);
    let v_tiny = _mm256_set1_ps(1e-30);
    let v_abs_mask = _mm256_castsi256_ps(_mm256_set1_epi32(0x7FFF_FFFF));
    let v_lr = _mm256_set1_ps(0.3);
    let v_lg = _mm256_set1_ps(0.59);
    let v_lb = _mm256_set1_ps(0.11);

    let lum_v = |r: __m256, g: __m256, b: __m256| -> __m256 {
        _mm256_add_ps(
            _mm256_add_ps(_mm256_mul_ps(v_lr, r), _mm256_mul_ps(v_lg, g)),
            _mm256_mul_ps(v_lb, b),
        )
    };
    let sat_v = |r: __m256, g: __m256, b: __m256| -> __m256 {
        let mx = _mm256_max_ps(_mm256_max_ps(r, g), b);
        let mn = _mm256_min_ps(_mm256_min_ps(r, g), b);
        _mm256_sub_ps(mx, mn)
    };
    // Algebraic branchless set_sat: for c in {r,g,b}, (c - mn) * (s / span) if span > 1e-6 else 0.
    let set_sat_v = |r: __m256, g: __m256, b: __m256, s: __m256| -> (__m256, __m256, __m256) {
        let mx = _mm256_max_ps(_mm256_max_ps(r, g), b);
        let mn = _mm256_min_ps(_mm256_min_ps(r, g), b);
        let span = _mm256_sub_ps(mx, mn);
        let ok = _mm256_cmp_ps(span, v_eps, _CMP_GT_OQ);
        let scale = _mm256_and_ps(ok, _mm256_div_ps(s, _mm256_max_ps(span, v_eps)));
        (
            _mm256_mul_ps(_mm256_sub_ps(r, mn), scale),
            _mm256_mul_ps(_mm256_sub_ps(g, mn), scale),
            _mm256_mul_ps(_mm256_sub_ps(b, mn), scale),
        )
    };
    let set_lum_v =
        |r: __m256, g: __m256, b: __m256, l_target: __m256| -> (__m256, __m256, __m256) {
            let d = _mm256_sub_ps(l_target, lum_v(r, g, b));
            let mut cr = _mm256_add_ps(r, d);
            let mut cg = _mm256_add_ps(g, d);
            let mut cb = _mm256_add_ps(b, d);
            let l = lum_v(cr, cg, cb);
            let n = _mm256_min_ps(_mm256_min_ps(cr, cg), cb);
            let x = _mm256_max_ps(_mm256_max_ps(cr, cg), cb);
            let l_minus_n = _mm256_sub_ps(l, n);
            let neg_mask = _mm256_and_ps(
                _mm256_cmp_ps(n, v_zero, _CMP_LT_OQ),
                _mm256_cmp_ps(_mm256_and_ps(l_minus_n, v_abs_mask), v_eps, _CMP_GT_OQ),
            );
            let neg_scale = _mm256_div_ps(l, _mm256_blendv_ps(v_one, l_minus_n, neg_mask));
            cr = _mm256_blendv_ps(
                cr,
                _mm256_add_ps(l, _mm256_mul_ps(_mm256_sub_ps(cr, l), neg_scale)),
                neg_mask,
            );
            cg = _mm256_blendv_ps(
                cg,
                _mm256_add_ps(l, _mm256_mul_ps(_mm256_sub_ps(cg, l), neg_scale)),
                neg_mask,
            );
            cb = _mm256_blendv_ps(
                cb,
                _mm256_add_ps(l, _mm256_mul_ps(_mm256_sub_ps(cb, l), neg_scale)),
                neg_mask,
            );

            let x_minus_l = _mm256_sub_ps(x, l);
            let hi_mask = _mm256_and_ps(
                _mm256_cmp_ps(x, v_one, _CMP_GT_OQ),
                _mm256_cmp_ps(_mm256_and_ps(x_minus_l, v_abs_mask), v_eps, _CMP_GT_OQ),
            );
            let hi_scale = _mm256_div_ps(
                _mm256_sub_ps(v_one, l),
                _mm256_blendv_ps(v_one, x_minus_l, hi_mask),
            );
            cr = _mm256_blendv_ps(
                cr,
                _mm256_add_ps(l, _mm256_mul_ps(_mm256_sub_ps(cr, l), hi_scale)),
                hi_mask,
            );
            cg = _mm256_blendv_ps(
                cg,
                _mm256_add_ps(l, _mm256_mul_ps(_mm256_sub_ps(cg, l), hi_scale)),
                hi_mask,
            );
            cb = _mm256_blendv_ps(
                cb,
                _mm256_add_ps(l, _mm256_mul_ps(_mm256_sub_ps(cb, l), hi_scale)),
                hi_mask,
            );

            (
                _mm256_min_ps(_mm256_max_ps(cr, v_zero), v_one),
                _mm256_min_ps(_mm256_max_ps(cg, v_zero), v_one),
                _mm256_min_ps(_mm256_max_ps(cb, v_zero), v_one),
            )
        };

    let len = dst.len();
    let mut i = 0usize;
    let d_ptr = dst.as_mut_ptr();
    let s_ptr = src.as_ptr();
    while i + 32 <= len {
        let (sr_raw, sg_raw, sb_raw, sa_raw) = load_soa8(s_ptr.add(i));
        let sr = _mm256_mul_ps(sr_raw, v_factor);
        let sg = _mm256_mul_ps(sg_raw, v_factor);
        let sb = _mm256_mul_ps(sb_raw, v_factor);
        let sa_u = _mm256_mul_ps(sa_raw, v_factor);
        let sa = _mm256_min_ps(_mm256_max_ps(sa_u, v_zero), v_one);
        let sa_pos = _mm256_cmp_ps(sa, v_zero, _CMP_GT_OQ);
        if _mm256_movemask_ps(sa_pos) == 0 {
            i += 32;
            continue;
        }
        let (dr, dg, db, da_u) = load_soa8(d_ptr.add(i));
        let ba = _mm256_min_ps(_mm256_max_ps(da_u, v_zero), v_one);
        let ba_pos = _mm256_cmp_ps(ba, v_zero, _CMP_GT_OQ);

        let inv_sa_u = _mm256_div_ps(v_one, _mm256_max_ps(sa_u, v_tiny));
        let inv_ba_u = _mm256_div_ps(v_one, _mm256_max_ps(da_u, v_tiny));
        let cs_r_un = _mm256_mul_ps(sr, inv_sa_u);
        let cs_g_un = _mm256_mul_ps(sg, inv_sa_u);
        let cs_b_un = _mm256_mul_ps(sb, inv_sa_u);
        let cb_r_un = _mm256_mul_ps(dr, inv_ba_u);
        let cb_g_un = _mm256_mul_ps(dg, inv_ba_u);
        let cb_b_un = _mm256_mul_ps(db, inv_ba_u);

        let cs_r = _mm256_min_ps(_mm256_max_ps(cs_r_un, v_zero), v_one);
        let cs_g = _mm256_min_ps(_mm256_max_ps(cs_g_un, v_zero), v_one);
        let cs_b = _mm256_min_ps(_mm256_max_ps(cs_b_un, v_zero), v_one);
        let cb_r = _mm256_min_ps(_mm256_max_ps(cb_r_un, v_zero), v_one);
        let cb_g = _mm256_min_ps(_mm256_max_ps(cb_g_un, v_zero), v_one);
        let cb_b = _mm256_min_ps(_mm256_max_ps(cb_b_un, v_zero), v_one);

        let (bl_r, bl_g, bl_b) = match op {
            HslBlendOp::Hue => {
                let (tr, tg, tb) = set_sat_v(cs_r, cs_g, cs_b, sat_v(cb_r, cb_g, cb_b));
                set_lum_v(tr, tg, tb, lum_v(cb_r, cb_g, cb_b))
            }
            HslBlendOp::Saturation => {
                let (tr, tg, tb) = set_sat_v(cb_r, cb_g, cb_b, sat_v(cs_r, cs_g, cs_b));
                set_lum_v(tr, tg, tb, lum_v(cb_r, cb_g, cb_b))
            }
            HslBlendOp::Color => set_lum_v(cs_r, cs_g, cs_b, lum_v(cb_r, cb_g, cb_b)),
            HslBlendOp::Luminosity => set_lum_v(cb_r, cb_g, cb_b, lum_v(cs_r, cs_g, cs_b)),
        };

        let w_s = _mm256_mul_ps(_mm256_sub_ps(v_one, ba), sa);
        let w_b = _mm256_mul_ps(_mm256_sub_ps(v_one, sa), ba);
        let w_m = _mm256_mul_ps(sa, ba);

        let mix_r = _mm256_add_ps(
            _mm256_add_ps(_mm256_mul_ps(w_s, cs_r_un), _mm256_mul_ps(w_b, cb_r_un)),
            _mm256_mul_ps(w_m, bl_r),
        );
        let mix_g = _mm256_add_ps(
            _mm256_add_ps(_mm256_mul_ps(w_s, cs_g_un), _mm256_mul_ps(w_b, cb_g_un)),
            _mm256_mul_ps(w_m, bl_g),
        );
        let mix_b = _mm256_add_ps(
            _mm256_add_ps(_mm256_mul_ps(w_s, cs_b_un), _mm256_mul_ps(w_b, cb_b_un)),
            _mm256_mul_ps(w_m, bl_b),
        );
        let mix_a = _mm256_sub_ps(_mm256_add_ps(sa, ba), w_m);

        // If ba <= 0, result is src_scaled; if sa <= 0, result is dst unchanged.
        let r_when_sa = _mm256_blendv_ps(sr, mix_r, ba_pos);
        let g_when_sa = _mm256_blendv_ps(sg, mix_g, ba_pos);
        let b_when_sa = _mm256_blendv_ps(sb, mix_b, ba_pos);
        let a_when_sa = _mm256_blendv_ps(sa_u, mix_a, ba_pos);

        let out_r = _mm256_blendv_ps(dr, r_when_sa, sa_pos);
        let out_g = _mm256_blendv_ps(dg, g_when_sa, sa_pos);
        let out_b = _mm256_blendv_ps(db, b_when_sa, sa_pos);
        let out_a = _mm256_blendv_ps(da_u, a_when_sa, sa_pos);
        store_soa8(d_ptr.add(i), out_r, out_g, out_b, out_a);
        i += 32;
    }
    let mode = match op {
        HslBlendOp::Hue => BlendMode::Hue,
        HslBlendOp::Saturation => BlendMode::Saturation,
        HslBlendOp::Color => BlendMode::Color,
        HslBlendOp::Luminosity => BlendMode::Luminosity,
    };
    while i + 4 <= len {
        let sa = src[i + 3] * factor;
        if sa > 0.0 {
            let scaled = [
                src[i] * factor,
                src[i + 1] * factor,
                src[i + 2] * factor,
                sa,
            ];
            let ba = dst[i + 3];
            if ba <= 0.0 {
                dst[i..i + 4].copy_from_slice(&scaled);
            } else {
                let out = blend_pixel(mode, scaled, [dst[i], dst[i + 1], dst[i + 2], ba]);
                dst[i..i + 4].copy_from_slice(&out);
            }
        }
        i += 4;
    }
}

/// SSE2 glow highlight-extraction row kernel: copies pixels whose Rec.709 luma exceeds
/// `threshold * alpha` (with `alpha > 0`), zeros all others, and returns whether any pixel matched.
#[inline]
pub fn glow_extract_row(src: &[f32], dst: &mut [f32], threshold: f32) -> bool {
    debug_assert_eq!(src.len(), dst.len());
    debug_assert_eq!(src.len() % 4, 0);
    let mut any = false;
    let mut i = 0usize;
    let len = src.len();
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; slice bounds checked by `i + 16 <= len`.
        unsafe {
            let s_ptr = src.as_ptr();
            let d_ptr = dst.as_mut_ptr();
            let v_zero = _mm_setzero_ps();
            let v_lr = _mm_set1_ps(0.2126);
            let v_lg = _mm_set1_ps(0.7152);
            let v_lb = _mm_set1_ps(0.0722);
            let v_thr = _mm_set1_ps(threshold);
            while i + 16 <= len {
                let p0 = _mm_loadu_ps(s_ptr.add(i));
                let p1 = _mm_loadu_ps(s_ptr.add(i + 4));
                let p2 = _mm_loadu_ps(s_ptr.add(i + 8));
                let p3 = _mm_loadu_ps(s_ptr.add(i + 12));
                let t0 = _mm_unpacklo_ps(p0, p1);
                let t1 = _mm_unpackhi_ps(p0, p1);
                let t2 = _mm_unpacklo_ps(p2, p3);
                let t3 = _mm_unpackhi_ps(p2, p3);
                let r = _mm_movelh_ps(t0, t2);
                let g = _mm_movehl_ps(t2, t0);
                let b = _mm_movelh_ps(t1, t3);
                let a = _mm_movehl_ps(t3, t1);
                let luma = _mm_add_ps(
                    _mm_add_ps(_mm_mul_ps(v_lr, r), _mm_mul_ps(v_lg, g)),
                    _mm_mul_ps(v_lb, b),
                );
                let keep = _mm_and_ps(
                    _mm_cmpgt_ps(a, v_zero),
                    _mm_cmpgt_ps(luma, _mm_mul_ps(v_thr, a)),
                );
                let bits = _mm_movemask_ps(keep);
                if bits == 0 {
                    _mm_storeu_ps(d_ptr.add(i), v_zero);
                    _mm_storeu_ps(d_ptr.add(i + 4), v_zero);
                    _mm_storeu_ps(d_ptr.add(i + 8), v_zero);
                    _mm_storeu_ps(d_ptr.add(i + 12), v_zero);
                } else {
                    any = true;
                    _mm_storeu_ps(d_ptr.add(i), if (bits & 1) != 0 { p0 } else { v_zero });
                    _mm_storeu_ps(d_ptr.add(i + 4), if (bits & 2) != 0 { p1 } else { v_zero });
                    _mm_storeu_ps(d_ptr.add(i + 8), if (bits & 4) != 0 { p2 } else { v_zero });
                    _mm_storeu_ps(d_ptr.add(i + 12), if (bits & 8) != 0 { p3 } else { v_zero });
                }
                i += 16;
            }
        }
    }
    while i + 4 <= len {
        let a = src[i + 3];
        if a > 0.0 && (0.2126 * src[i] + 0.7152 * src[i + 1] + 0.0722 * src[i + 2]) > threshold * a
        {
            dst[i..i + 4].copy_from_slice(&src[i..i + 4]);
            any = true;
        } else {
            dst[i..i + 4].copy_from_slice(&[0.0; 4]);
        }
        i += 4;
    }
    any
}

/// SSE2 glow additive bloom-composite row kernel.
#[inline]
pub fn glow_add_bloom_row(dst: &mut [f32], bloom: &[f32], intensity: f32) {
    debug_assert_eq!(dst.len(), bloom.len());
    debug_assert_eq!(dst.len() % 4, 0);
    let mut i = 0usize;
    let len = dst.len();
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; slice bounds checked by `i + 4 <= len`.
        unsafe {
            let d_ptr = dst.as_mut_ptr();
            let b_ptr = bloom.as_ptr();
            let v_int = _mm_set1_ps(intensity);
            let v_zero = _mm_setzero_ps();
            let v_one = _mm_set1_ps(1.0);
            while i + 4 <= len {
                let d = _mm_loadu_ps(d_ptr.add(i));
                let b = _mm_loadu_ps(b_ptr.add(i));
                let sum = _mm_add_ps(d, _mm_mul_ps(b, v_int));
                let a_broadcast = _mm_shuffle_ps(sum, sum, 0xFF);
                let alpha = _mm_min_ps(_mm_max_ps(a_broadcast, v_zero), v_one);
                let clamped = _mm_min_ps(_mm_max_ps(sum, v_zero), alpha);
                _mm_storeu_ps(d_ptr.add(i), clamped);
                i += 4;
            }
        }
    }
    while i + 4 <= len {
        let alpha = (dst[i + 3] + bloom[i + 3] * intensity).clamp(0.0, 1.0);
        dst[i] = (dst[i] + bloom[i] * intensity).clamp(0.0, alpha);
        dst[i + 1] = (dst[i + 1] + bloom[i + 1] * intensity).clamp(0.0, alpha);
        dst[i + 2] = (dst[i + 2] + bloom[i + 2] * intensity).clamp(0.0, alpha);
        dst[i + 3] = alpha;
        i += 4;
    }
}

/// SSE2 premultiplied-RGBA RGB scale + clamp `[0, alpha]` (used by `exposure` and `white_balance`).
/// Algebraically identical to unpremultiply -> `(c * mul).clamp(0, 1)` -> repremultiply for `a > 0`.
#[inline]
pub fn scale_rgb_clamp_row(pixels: &mut [f32], mul: [f32; 3]) {
    debug_assert_eq!(pixels.len() % 4, 0);
    let mut i = 0usize;
    let len = pixels.len();
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; bounds checked by `i + 4 <= len`.
        unsafe {
            let ptr = pixels.as_mut_ptr();
            let v_mul = _mm_set_ps(1.0, mul[2], mul[1], mul[0]);
            let v_zero = _mm_setzero_ps();
            while i + 4 <= len {
                let p = _mm_loadu_ps(ptr.add(i));
                let a = _mm_shuffle_ps(p, p, 0xFF);
                let a_pos = _mm_cmpgt_ps(a, v_zero);
                let scaled = _mm_min_ps(_mm_max_ps(_mm_mul_ps(p, v_mul), v_zero), a);
                let out = _mm_or_ps(_mm_and_ps(a_pos, scaled), _mm_andnot_ps(a_pos, p));
                _mm_storeu_ps(ptr.add(i), out);
                i += 4;
            }
        }
    }
    while i + 4 <= len {
        let a = pixels[i + 3];
        if a > 0.0 {
            pixels[i] = (pixels[i] * mul[0]).clamp(0.0, a);
            pixels[i + 1] = (pixels[i + 1] * mul[1]).clamp(0.0, a);
            pixels[i + 2] = (pixels[i + 2] * mul[2]).clamp(0.0, a);
        }
        i += 4;
    }
}

/// SSE2 premultiplied-RGBA RGB invert (`a - c` for `a > 0`, alpha preserved).
#[inline]
pub fn invert_rgb_row(pixels: &mut [f32]) {
    debug_assert_eq!(pixels.len() % 4, 0);
    let mut i = 0usize;
    let len = pixels.len();
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; bounds checked by `i + 4 <= len`.
        unsafe {
            let ptr = pixels.as_mut_ptr();
            let v_zero = _mm_setzero_ps();
            // Mask to keep alpha lane unchanged (0x0000_0000 in lane 3, 0xFFFF_FFFF in lanes 0..3).
            let rgb_mask = _mm_castsi128_ps(_mm_set_epi32(0, -1, -1, -1));
            while i + 4 <= len {
                let p = _mm_loadu_ps(ptr.add(i));
                let a = _mm_shuffle_ps(p, p, 0xFF);
                let mask = _mm_and_ps(_mm_cmpgt_ps(a, v_zero), rgb_mask);
                let inv = _mm_sub_ps(a, p);
                let out = _mm_or_ps(_mm_and_ps(mask, inv), _mm_andnot_ps(mask, p));
                _mm_storeu_ps(ptr.add(i), out);
                i += 4;
            }
        }
    }
    while i + 4 <= len {
        let a = pixels[i + 3];
        if a > 0.0 {
            pixels[i] = a - pixels[i];
            pixels[i + 1] = a - pixels[i + 1];
            pixels[i + 2] = a - pixels[i + 2];
        }
        i += 4;
    }
}

/// SSE2 premultiplied-RGBA saturation adjustment (operates directly in premultiplied space).
#[inline]
pub fn saturation_row(pixels: &mut [f32], amount: f32) {
    debug_assert_eq!(pixels.len() % 4, 0);
    let inv_amount = 1.0 - amount;
    let mut i = 0usize;
    let len = pixels.len();
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; bounds checked by `i + 4 <= len`.
        unsafe {
            let ptr = pixels.as_mut_ptr();
            let v_zero = _mm_setzero_ps();
            let v_amount = _mm_set1_ps(amount);
            let rgb_mask = _mm_castsi128_ps(_mm_set_epi32(0, -1, -1, -1));
            while i + 4 <= len {
                let a_scalar = *ptr.add(i + 3);
                if a_scalar > 0.0 {
                    let p = _mm_loadu_ps(ptr.add(i));
                    let luma =
                        0.2126 * *ptr.add(i) + 0.7152 * *ptr.add(i + 1) + 0.0722 * *ptr.add(i + 2);
                    let base = _mm_set1_ps(luma * inv_amount);
                    let a = _mm_set1_ps(a_scalar);
                    let res = _mm_min_ps(
                        _mm_max_ps(_mm_add_ps(base, _mm_mul_ps(p, v_amount)), v_zero),
                        a,
                    );
                    let out = _mm_or_ps(_mm_and_ps(rgb_mask, res), _mm_andnot_ps(rgb_mask, p));
                    _mm_storeu_ps(ptr.add(i), out);
                }
                i += 4;
            }
        }
    }
    while i + 4 <= len {
        let a = pixels[i + 3];
        if a > 0.0 {
            let luma = 0.2126 * pixels[i] + 0.7152 * pixels[i + 1] + 0.0722 * pixels[i + 2];
            let base = luma * inv_amount;
            pixels[i] = (base + pixels[i] * amount).clamp(0.0, a);
            pixels[i + 1] = (base + pixels[i + 1] * amount).clamp(0.0, a);
            pixels[i + 2] = (base + pixels[i + 2] * amount).clamp(0.0, a);
        }
        i += 4;
    }
}

/// SSE2 premultiplied-RGBA 3x3 + constant channel mixer (operates directly in premultiplied space).
#[inline]
pub fn channel_mixer_row(pixels: &mut [f32], matrix: [[f32; 3]; 3], constants: [f32; 3]) {
    debug_assert_eq!(pixels.len() % 4, 0);
    let mut i = 0usize;
    let len = pixels.len();
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; bounds checked by `i + 4 <= len`.
        unsafe {
            let ptr = pixels.as_mut_ptr();
            let v_zero = _mm_setzero_ps();
            let col0 = _mm_set_ps(0.0, matrix[2][0], matrix[1][0], matrix[0][0]);
            let col1 = _mm_set_ps(0.0, matrix[2][1], matrix[1][1], matrix[0][1]);
            let col2 = _mm_set_ps(0.0, matrix[2][2], matrix[1][2], matrix[0][2]);
            let col3 = _mm_set_ps(1.0, constants[2], constants[1], constants[0]);
            while i + 4 <= len {
                let a_scalar = *ptr.add(i + 3);
                if a_scalar > 0.0 {
                    let p = _mm_loadu_ps(ptr.add(i));
                    let r = _mm_shuffle_ps(p, p, 0x00);
                    let g = _mm_shuffle_ps(p, p, 0x55);
                    let b = _mm_shuffle_ps(p, p, 0xAA);
                    let a = _mm_shuffle_ps(p, p, 0xFF);
                    let sum = _mm_add_ps(
                        _mm_add_ps(_mm_mul_ps(col0, r), _mm_mul_ps(col1, g)),
                        _mm_add_ps(_mm_mul_ps(col2, b), _mm_mul_ps(col3, a)),
                    );
                    let clamped = _mm_min_ps(_mm_max_ps(sum, v_zero), a);
                    _mm_storeu_ps(ptr.add(i), clamped);
                }
                i += 4;
            }
        }
    }
    while i + 4 <= len {
        let a = pixels[i + 3];
        if a > 0.0 {
            let (r, g, b) = (pixels[i], pixels[i + 1], pixels[i + 2]);
            pixels[i] = (matrix[0][0] * r + matrix[0][1] * g + matrix[0][2] * b + constants[0] * a)
                .clamp(0.0, a);
            pixels[i + 1] =
                (matrix[1][0] * r + matrix[1][1] * g + matrix[1][2] * b + constants[1] * a)
                    .clamp(0.0, a);
            pixels[i + 2] =
                (matrix[2][0] * r + matrix[2][1] * g + matrix[2][2] * b + constants[2] * a)
                    .clamp(0.0, a);
        }
        i += 4;
    }
}

/// SSE2 premultiplied-RGBA vibrance adjustment (operates directly in premultiplied space).
#[inline]
pub fn vibrance_row(pixels: &mut [f32], amount: f32) {
    debug_assert_eq!(pixels.len() % 4, 0);
    let mut i = 0usize;
    let len = pixels.len();
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; bounds checked by `i + 4 <= len`.
        unsafe {
            let ptr = pixels.as_mut_ptr();
            let v_zero = _mm_setzero_ps();
            let rgb_mask = _mm_castsi128_ps(_mm_set_epi32(0, -1, -1, -1));
            while i + 4 <= len {
                let a_scalar = *ptr.add(i + 3);
                if a_scalar > 0.0 {
                    let r = *ptr.add(i);
                    let g = *ptr.add(i + 1);
                    let b = *ptr.add(i + 2);
                    let max = r.max(g).max(b);
                    let min = r.min(g).min(b);
                    let sat = if max <= 0.0 {
                        0.0
                    } else {
                        ((max - min) / max).clamp(0.0, 1.0)
                    };
                    let k = amount * (1.0 - sat);
                    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    let p = _mm_loadu_ps(ptr.add(i));
                    let kp1 = _mm_set1_ps(1.0 + k);
                    let offset = _mm_set1_ps(-luma * k);
                    let a = _mm_set1_ps(a_scalar);
                    let res = _mm_min_ps(
                        _mm_max_ps(_mm_add_ps(_mm_mul_ps(p, kp1), offset), v_zero),
                        a,
                    );
                    let out = _mm_or_ps(_mm_and_ps(rgb_mask, res), _mm_andnot_ps(rgb_mask, p));
                    _mm_storeu_ps(ptr.add(i), out);
                }
                i += 4;
            }
        }
    }
    while i + 4 <= len {
        let a = pixels[i + 3];
        if a > 0.0 {
            let (r, g, b) = (pixels[i], pixels[i + 1], pixels[i + 2]);
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let sat = if max <= 0.0 {
                0.0
            } else {
                ((max - min) / max).clamp(0.0, 1.0)
            };
            let k = amount * (1.0 - sat);
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let kp1 = 1.0 + k;
            let offset = -luma * k;
            pixels[i] = (r * kp1 + offset).clamp(0.0, a);
            pixels[i + 1] = (g * kp1 + offset).clamp(0.0, a);
            pixels[i + 2] = (b * kp1 + offset).clamp(0.0, a);
        }
        i += 4;
    }
}

/// SSE2 unclamped interior sliding-window pass for RGBA horizontal box blur.
/// Processes pixels `x in inner_start..inner_end` keeping `acc` in a single XMM register.
#[inline]
pub fn blur_horizontal_interior(
    row: &[f32],
    out_row: &mut [f32],
    acc: &mut [f32; 4],
    inner_start: usize,
    inner_end: usize,
    r: usize,
    inv_window: f32,
) {
    if inner_start >= inner_end {
        return;
    }
    debug_assert!((inner_end - 1 + r + 1) * 4 + 4 <= row.len());
    debug_assert!(inner_end * 4 <= out_row.len());
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; bounds verified by caller (`inner_start >= r`, `inner_end <= width - r - 1`).
        unsafe {
            let src_ptr = row.as_ptr();
            let dst_ptr = out_row.as_mut_ptr();
            let mut v_acc = _mm_loadu_ps(acc.as_ptr());
            let v_inv = _mm_set1_ps(inv_window);
            for x in inner_start..inner_end {
                let dst = x * 4;
                _mm_storeu_ps(dst_ptr.add(dst), _mm_mul_ps(v_acc, v_inv));
                let leave = _mm_loadu_ps(src_ptr.add((x - r) * 4));
                let enter = _mm_loadu_ps(src_ptr.add((x + r + 1) * 4));
                v_acc = _mm_add_ps(v_acc, _mm_sub_ps(enter, leave));
            }
            _mm_storeu_ps(acc.as_mut_ptr(), v_acc);
            return;
        }
    }
    #[allow(unreachable_code)]
    for x in inner_start..inner_end {
        let dst = x * 4;
        out_row[dst] = acc[0] * inv_window;
        out_row[dst + 1] = acc[1] * inv_window;
        out_row[dst + 2] = acc[2] * inv_window;
        out_row[dst + 3] = acc[3] * inv_window;
        let leave = (x - r) * 4;
        let enter = (x + r + 1) * 4;
        acc[0] += row[enter] - row[leave];
        acc[1] += row[enter + 1] - row[leave + 1];
        acc[2] += row[enter + 2] - row[leave + 2];
        acc[3] += row[enter + 3] - row[leave + 3];
    }
}

/// Fused vertical box-blur step: `dst[i] = acc[i] * inv_window; acc[i] += enter[i] - leave[i]`.
/// Halves accumulator load/store traffic compared to separate `scale_row` + `slide_acc_row`.
#[inline]
pub fn blur_vert_step(
    dst: &mut [f32],
    acc: &mut [f32],
    enter: &[f32],
    leave: &[f32],
    inv_window: f32,
) {
    let len = dst.len();
    let mut i = 0usize;
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() {
            // SAFETY: runtime AVX2 check passed; all 4 slices have length `len`.
            unsafe {
                blur_vert_step_avx2(dst, acc, enter, leave, inv_window);
            }
            return;
        }
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; bounds checked by `i + 4 <= len`.
        unsafe {
            let v_inv = _mm_set1_ps(inv_window);
            let dp = dst.as_mut_ptr();
            let ap = acc.as_mut_ptr();
            let ep = enter.as_ptr();
            let lp = leave.as_ptr();
            while i + 4 <= len {
                let a = _mm_loadu_ps(ap.add(i));
                _mm_storeu_ps(dp.add(i), _mm_mul_ps(a, v_inv));
                let e = _mm_loadu_ps(ep.add(i));
                let l = _mm_loadu_ps(lp.add(i));
                _mm_storeu_ps(ap.add(i), _mm_add_ps(a, _mm_sub_ps(e, l)));
                i += 4;
            }
        }
    }
    while i < len {
        let a = acc[i];
        dst[i] = a * inv_window;
        acc[i] = a + (enter[i] - leave[i]);
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blur_vert_step_avx2(
    dst: &mut [f32],
    acc: &mut [f32],
    enter: &[f32],
    leave: &[f32],
    inv_window: f32,
) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let mut i = 0usize;
    let v_inv = _mm256_set1_ps(inv_window);
    let dp = dst.as_mut_ptr();
    let ap = acc.as_mut_ptr();
    let ep = enter.as_ptr();
    let lp = leave.as_ptr();
    while i + 8 <= len {
        let a = _mm256_loadu_ps(ap.add(i));
        _mm256_storeu_ps(dp.add(i), _mm256_mul_ps(a, v_inv));
        let e = _mm256_loadu_ps(ep.add(i));
        let l = _mm256_loadu_ps(lp.add(i));
        _mm256_storeu_ps(ap.add(i), _mm256_add_ps(a, _mm256_sub_ps(e, l)));
        i += 8;
    }
    while i < len {
        let a = *ap.add(i);
        *dp.add(i) = a * inv_window;
        *ap.add(i) = a + (*ep.add(i) - *lp.add(i));
        i += 1;
    }
}

/// Parallel column-strip vertical box blur for both RGBA (`row_len = w*4`) and scalar (`row_len = w`) buffers.
/// Bitwise identical to serial vertical sliding window because each worker owns disjoint column strips.
#[allow(clippy::too_many_arguments)]
pub fn blur_vertical_strips(
    dst: &mut [f32],
    snapshot: &[f32],
    row_len: usize,
    height: usize,
    y_start: usize,
    y_end: usize,
    radius: i64,
    inv_window: f32,
    workers: usize,
) {
    const STRIP: usize = 1024;
    if row_len == 0 || height == 0 || y_start >= y_end {
        return;
    }
    let last = height as i64 - 1;
    let run_range = |dst_ptr: *mut f32, col_start: usize, col_end: usize| {
        let mut acc = [0.0f32; STRIP];
        let mut s_off = col_start;
        while s_off < col_end {
            let len = (col_end - s_off).min(STRIP);
            let acc_s = &mut acc[..len];
            acc_s.fill(0.0);
            for offset in -radius..=radius {
                let sy = (y_start as i64 + offset).clamp(0, last) as usize;
                let base = sy * row_len + s_off;
                add_row(acc_s, &snapshot[base..base + len]);
            }
            for y in y_start..y_end {
                let dst_base = y * row_len + s_off;
                // SAFETY: each worker owns strictly disjoint `[col_start..col_end)` within every row `y`.
                let dst_slice =
                    unsafe { std::slice::from_raw_parts_mut(dst_ptr.add(dst_base), len) };
                if y + 1 < y_end {
                    let leave_y = (y as i64 - radius).clamp(0, last) as usize;
                    let enter_y = (y as i64 + radius + 1).clamp(0, last) as usize;
                    let e_base = enter_y * row_len + s_off;
                    let l_base = leave_y * row_len + s_off;
                    blur_vert_step(
                        dst_slice,
                        acc_s,
                        &snapshot[e_base..e_base + len],
                        &snapshot[l_base..l_base + len],
                        inv_window,
                    );
                } else {
                    scale_row(dst_slice, acc_s, inv_window);
                }
            }
            s_off += len;
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    if workers > 1 && row_len * (y_end - y_start) >= 64 * 1024 {
        let chunks = workers.min(row_len.div_ceil(64));
        if chunks > 1 {
            // Wrap raw pointer as usize so worker closures are `Send` (disjoint column ranges guaranteed).
            let dst_addr = dst.as_mut_ptr() as usize;
            let chunk_w = (row_len.div_ceil(chunks) + 7) & !7;
            std::thread::scope(|scope| {
                let mut c0 = 0usize;
                while c0 < row_len {
                    let c1 = (c0 + chunk_w).min(row_len);
                    let run_ref = &run_range;
                    scope.spawn(move || run_ref(dst_addr as *mut f32, c0, c1));
                    c0 = c1;
                }
            });
            return;
        }
    }
    run_range(dst.as_mut_ptr(), 0, row_len);
}

/// SSE2 posterize row kernel for premultiplied RGBA (`levels` steps, 3 channels simultaneously).
#[inline]
pub fn posterize_row(pixels: &mut [f32], steps: f32, inv_steps: f32) {
    debug_assert_eq!(pixels.len() % 4, 0);
    let mut i = 0usize;
    let len = pixels.len();
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; bounds checked by `i + 4 <= len`.
        unsafe {
            let ptr = pixels.as_mut_ptr();
            let v_zero = _mm_setzero_ps();
            let v_half = _mm_set1_ps(0.5);
            let v_steps = _mm_set1_ps(steps);
            let v_inv_steps = _mm_set1_ps(inv_steps);
            let rgb_mask = _mm_castsi128_ps(_mm_set_epi32(0, -1, -1, -1));
            while i + 4 <= len {
                let a = *ptr.add(i + 3);
                if a > 0.0 {
                    let p = _mm_loadu_ps(ptr.add(i));
                    let scaled = if a == 1.0 {
                        _mm_mul_ps(p, v_steps)
                    } else {
                        _mm_mul_ps(p, _mm_set1_ps(steps / a))
                    };
                    let ge_zero = _mm_cmpge_ps(scaled, v_zero);
                    if (_mm_movemask_ps(ge_zero) & 0x7) == 0x7 {
                        let q = _mm_cvtepi32_ps(_mm_cvttps_epi32(_mm_add_ps(scaled, v_half)));
                        let res = if a == 1.0 {
                            _mm_mul_ps(q, v_inv_steps)
                        } else {
                            _mm_mul_ps(q, _mm_set1_ps(inv_steps * a))
                        };
                        let out = _mm_or_ps(_mm_and_ps(rgb_mask, res), _mm_andnot_ps(rgb_mask, p));
                        _mm_storeu_ps(ptr.add(i), out);
                    } else {
                        let inv_a = 1.0 / a;
                        for c in 0..3 {
                            let sc = *ptr.add(i + c) * inv_a * steps;
                            let q = if sc >= 0.0 {
                                (sc + 0.5) as u32 as f32
                            } else {
                                sc.round()
                            };
                            *ptr.add(i + c) = q * inv_steps * a;
                        }
                    }
                }
                i += 4;
            }
        }
    }
    while i + 4 <= len {
        let a = pixels[i + 3];
        if a > 0.0 {
            let inv_a = 1.0 / a;
            for c in 0..3 {
                let sc = pixels[i + c] * inv_a * steps;
                let q = if sc >= 0.0 {
                    (sc + 0.5) as u32 as f32
                } else {
                    sc.round()
                };
                pixels[i + c] = q * inv_steps * a;
            }
        }
        i += 4;
    }
}

/// Fill one row of a circular dab coverage mask (0.0..=1.0).
/// `dx0` is the x-offset at index 0 (`-radius - sub_x + 0.5`), incrementing by 1.0 per pixel.
#[inline]
pub fn fill_dab_mask_row(
    row: &mut [f32],
    dx0: f32,
    dy2: f32,
    radius_sq: f32,
    hard_edge: f32,
    hard_edge_sq: f32,
    inv_soft_span: f32,
) {
    if dy2 > radius_sq {
        row.fill(0.0);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && row.len() >= 8 {
            // SAFETY: runtime AVX2 check passed; slice length bounds checked inside loop.
            unsafe {
                fill_dab_mask_row_avx2(
                    row,
                    dx0,
                    dy2,
                    radius_sq,
                    hard_edge,
                    hard_edge_sq,
                    inv_soft_span,
                );
            }
            return;
        }
    }
    fill_dab_mask_row_scalar(
        row,
        dx0,
        dy2,
        radius_sq,
        hard_edge,
        hard_edge_sq,
        inv_soft_span,
    );
}

#[inline]
fn fill_dab_mask_row_scalar(
    row: &mut [f32],
    dx0: f32,
    dy2: f32,
    radius_sq: f32,
    hard_edge: f32,
    hard_edge_sq: f32,
    inv_soft_span: f32,
) {
    for (i, out) in row.iter_mut().enumerate() {
        let dx = dx0 + i as f32;
        let d2 = dx * dx + dy2;
        *out = if d2 > radius_sq {
            0.0
        } else if d2 <= hard_edge_sq {
            1.0
        } else {
            let t = 1.0 - (d2.sqrt() - hard_edge) * inv_soft_span;
            (t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0)
        };
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn fill_dab_mask_row_avx2(
    row: &mut [f32],
    dx0: f32,
    dy2: f32,
    radius_sq: f32,
    hard_edge: f32,
    hard_edge_sq: f32,
    inv_soft_span: f32,
) {
    use std::arch::x86_64::*;

    let n = row.len();
    let ptr = row.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_three = _mm256_set1_ps(3.0);
    let v_step = _mm256_set1_ps(8.0);
    let v_dy2 = _mm256_set1_ps(dy2);
    let v_r2 = _mm256_set1_ps(radius_sq);
    let v_hard = _mm256_set1_ps(hard_edge);
    let v_h2 = _mm256_set1_ps(hard_edge_sq);
    let v_inv_soft = _mm256_set1_ps(inv_soft_span);
    let mut v_dx = _mm256_add_ps(
        _mm256_set1_ps(dx0),
        _mm256_set_ps(7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0, 0.0),
    );
    let mut i = 0usize;
    while i + 8 <= n {
        let v_d2 = _mm256_add_ps(_mm256_mul_ps(v_dx, v_dx), v_dy2);
        let m_in = _mm256_cmp_ps(v_d2, v_r2, _CMP_LE_OQ);
        let in_bits = _mm256_movemask_ps(m_in);
        if in_bits == 0 {
            _mm256_storeu_ps(ptr.add(i), v_zero);
        } else {
            let m_hard = _mm256_cmp_ps(v_d2, v_h2, _CMP_LE_OQ);
            if _mm256_movemask_ps(m_hard) == 0xff {
                _mm256_storeu_ps(ptr.add(i), v_one);
            } else {
                let dist = _mm256_sqrt_ps(v_d2);
                let t = _mm256_sub_ps(
                    v_one,
                    _mm256_mul_ps(_mm256_sub_ps(dist, v_hard), v_inv_soft),
                );
                let t2 = _mm256_mul_ps(t, t);
                let smooth = _mm256_mul_ps(t2, _mm256_sub_ps(v_three, _mm256_mul_ps(v_two, t)));
                let clamped = _mm256_min_ps(_mm256_max_ps(smooth, v_zero), v_one);
                let with_hard = _mm256_blendv_ps(clamped, v_one, m_hard);
                let masked = _mm256_and_ps(with_hard, m_in);
                _mm256_storeu_ps(ptr.add(i), masked);
            }
        }
        v_dx = _mm256_add_ps(v_dx, v_step);
        i += 8;
    }
    if i < n {
        fill_dab_mask_row_scalar(
            &mut row[i..],
            dx0 + i as f32,
            dy2,
            radius_sq,
            hard_edge,
            hard_edge_sq,
            inv_soft_span,
        );
    }
}

/// Fill an entire `stride x stride` dab coverage mask in a single SIMD dispatch,
/// hoisting `has_avx2()` and all AVX2 vector constants across all rows.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn fill_dab_mask_grid(
    mask: &mut [f32],
    stride: usize,
    dx0: f32,
    radius: f64,
    sub_y: f64,
    radius_sq: f32,
    hard_edge: f32,
    hard_edge_sq: f32,
    inv_soft_span: f32,
) {
    debug_assert!(mask.len() >= stride * stride);
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && stride >= 8 {
            // SAFETY: runtime AVX2 check passed; slice length bounds checked via debug_assert and loop bounds.
            unsafe {
                fill_dab_mask_grid_avx2(
                    mask,
                    stride,
                    dx0,
                    radius,
                    sub_y,
                    radius_sq,
                    hard_edge,
                    hard_edge_sq,
                    inv_soft_span,
                );
            }
            return;
        }
    }
    for my in 0..stride {
        let dy = (my as f64 - radius - sub_y + 0.5) as f32;
        let dy2 = dy * dy;
        let row = &mut mask[my * stride..(my + 1) * stride];
        if dy2 > radius_sq {
            row.fill(0.0);
        } else {
            fill_dab_mask_row_scalar(
                row,
                dx0,
                dy2,
                radius_sq,
                hard_edge,
                hard_edge_sq,
                inv_soft_span,
            );
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn fill_dab_mask_grid_avx2(
    mask: &mut [f32],
    stride: usize,
    dx0: f32,
    radius: f64,
    sub_y: f64,
    radius_sq: f32,
    hard_edge: f32,
    hard_edge_sq: f32,
    inv_soft_span: f32,
) {
    use std::arch::x86_64::*;

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_three = _mm256_set1_ps(3.0);
    let v_step = _mm256_set1_ps(8.0);
    let v_r2 = _mm256_set1_ps(radius_sq);
    let v_hard = _mm256_set1_ps(hard_edge);
    let v_h2 = _mm256_set1_ps(hard_edge_sq);
    let v_inv_soft = _mm256_set1_ps(inv_soft_span);
    let v_dx_init = _mm256_add_ps(
        _mm256_set1_ps(dx0),
        _mm256_set_ps(7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0, 0.0),
    );

    for my in 0..stride {
        let dy = (my as f64 - radius - sub_y + 0.5) as f32;
        let dy2 = dy * dy;
        let row = &mut mask[my * stride..(my + 1) * stride];
        if dy2 > radius_sq {
            row.fill(0.0);
            continue;
        }
        let ptr = row.as_mut_ptr();
        let v_dy2 = _mm256_set1_ps(dy2);
        let mut v_dx = v_dx_init;
        let mut i = 0usize;
        while i + 8 <= stride {
            let v_d2 = _mm256_add_ps(_mm256_mul_ps(v_dx, v_dx), v_dy2);
            let m_in = _mm256_cmp_ps(v_d2, v_r2, _CMP_LE_OQ);
            let in_bits = _mm256_movemask_ps(m_in);
            if in_bits == 0 {
                _mm256_storeu_ps(ptr.add(i), v_zero);
            } else {
                let m_hard = _mm256_cmp_ps(v_d2, v_h2, _CMP_LE_OQ);
                if _mm256_movemask_ps(m_hard) == 0xff {
                    _mm256_storeu_ps(ptr.add(i), v_one);
                } else {
                    let dist = _mm256_sqrt_ps(v_d2);
                    let t = _mm256_sub_ps(
                        v_one,
                        _mm256_mul_ps(_mm256_sub_ps(dist, v_hard), v_inv_soft),
                    );
                    let t2 = _mm256_mul_ps(t, t);
                    let smooth = _mm256_mul_ps(t2, _mm256_sub_ps(v_three, _mm256_mul_ps(v_two, t)));
                    let clamped = _mm256_min_ps(_mm256_max_ps(smooth, v_zero), v_one);
                    let with_hard = _mm256_blendv_ps(clamped, v_one, m_hard);
                    let masked = _mm256_and_ps(with_hard, m_in);
                    _mm256_storeu_ps(ptr.add(i), masked);
                }
            }
            v_dx = _mm256_add_ps(v_dx, v_step);
            i += 8;
        }
        if i < stride {
            fill_dab_mask_row_scalar(
                &mut row[i..],
                dx0 + i as f32,
                dy2,
                radius_sq,
                hard_edge,
                hard_edge_sq,
                inv_soft_span,
            );
        }
    }
}

/// Premultiplied destination-out eraser dab row:
/// `dst[i] *= 1.0 - mask_row[i] * strength` for `mask_row[i] > 0.0`.
#[inline]
pub fn erase_stroke_row(dst: &mut [f32], mask_row: &[f32], strength: f32) {
    debug_assert_eq!(dst.len(), mask_row.len() * 4);
    if strength <= 0.0 || mask_row.is_empty() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && mask_row.len() >= 2 {
            // SAFETY: runtime AVX2 check passed; slice lengths verified by debug_assert and loop bounds.
            unsafe { erase_stroke_row_avx2(dst, mask_row, strength) };
            return;
        }
    }
    erase_stroke_row_scalar(dst, mask_row, strength);
}

#[inline]
fn erase_stroke_row_scalar(dst: &mut [f32], mask_row: &[f32], strength: f32) {
    for (&cov, d) in mask_row.iter().zip(dst.chunks_exact_mut(4)) {
        if cov > 0.0 {
            let keep = 1.0 - cov * strength;
            if keep < 1.0 {
                d[0] *= keep;
                d[1] *= keep;
                d[2] *= keep;
                d[3] *= keep;
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn erase_stroke_row_avx2(dst: &mut [f32], mask_row: &[f32], strength: f32) {
    use std::arch::x86_64::*;

    let n = mask_row.len();
    let ptr = dst.as_mut_ptr();
    let mut i = 0usize;
    while i + 2 <= n {
        let c0 = *mask_row.get_unchecked(i);
        let c1 = *mask_row.get_unchecked(i + 1);
        if c0 > 0.0 || c1 > 0.0 {
            let k0 = if c0 > 0.0 { 1.0 - c0 * strength } else { 1.0 };
            let k1 = if c1 > 0.0 { 1.0 - c1 * strength } else { 1.0 };
            let v_k = _mm256_set_ps(k1, k1, k1, k1, k0, k0, k0, k0);
            let p = ptr.add(i * 4);
            let d = _mm256_loadu_ps(p);
            _mm256_storeu_ps(p, _mm256_mul_ps(d, v_k));
        }
        i += 2;
    }
    if i < n {
        erase_stroke_row_scalar(&mut dst[i * 4..], &mask_row[i..], strength);
    }
}

/// Premultiplied stroke/coverage row blending for any `BlendMode`:
/// builds a compact premultiplied source span over the active (non-zero) portion of `mask_row`
/// and dispatches to `composite_blend_row` (AVX2 for all 20 blend modes).
#[inline]
pub fn blend_stroke_mode_row(
    dst: &mut [f32],
    mask_row: &[f32],
    cr: f32,
    cg: f32,
    cb: f32,
    ca: f32,
    mode: BlendMode,
) {
    debug_assert_eq!(dst.len(), mask_row.len() * 4);
    if ca <= 0.0 || mask_row.is_empty() {
        return;
    }
    if mode == BlendMode::Normal {
        blend_stroke_row(dst, mask_row, cr, cg, cb, ca);
        return;
    }
    let mut lo = 0usize;
    let mut hi = mask_row.len();
    while lo < hi && mask_row[lo] <= 0.0 {
        lo += 1;
    }
    while hi > lo && mask_row[hi - 1] <= 0.0 {
        hi -= 1;
    }
    if lo >= hi {
        return;
    }
    let span = hi - lo;
    thread_local! {
        static STROKE_SRC_SCRATCH: std::cell::RefCell<Vec<f32>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    STROKE_SRC_SCRATCH.with(|cell| {
        let mut src = cell.borrow_mut();
        let need = span * 4;
        if src.len() < need {
            src.resize(need, 0.0);
        }
        let src_slice = &mut src[..need];
        fill_premul_stroke_src(src_slice, &mask_row[lo..hi], cr, cg, cb, ca);
        composite_blend_row(&mut dst[lo * 4..hi * 4], src_slice, 1.0, mode);
    });
}

#[inline]
fn fill_premul_stroke_src(src: &mut [f32], mask: &[f32], cr: f32, cg: f32, cb: f32, ca: f32) {
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2() && mask.len() >= 2 {
            // SAFETY: runtime AVX2 check passed; `src.len() == mask.len() * 4`.
            unsafe { fill_premul_stroke_src_avx2(src, mask, cr, cg, cb, ca) };
            return;
        }
    }
    for (&cov, out) in mask.iter().zip(src.chunks_exact_mut(4)) {
        let a = if cov > 0.0 { ca * cov } else { 0.0 };
        out[0] = cr * a;
        out[1] = cg * a;
        out[2] = cb * a;
        out[3] = a;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn fill_premul_stroke_src_avx2(
    src: &mut [f32],
    mask: &[f32],
    cr: f32,
    cg: f32,
    cb: f32,
    ca: f32,
) {
    use std::arch::x86_64::*;

    let n = mask.len();
    let ptr = src.as_mut_ptr();
    let v_color = _mm256_set_ps(1.0, cb, cg, cr, 1.0, cb, cg, cr);
    let mut i = 0usize;
    while i + 2 <= n {
        let c0 = *mask.get_unchecked(i);
        let c1 = *mask.get_unchecked(i + 1);
        let a0 = if c0 > 0.0 { ca * c0 } else { 0.0 };
        let a1 = if c1 > 0.0 { ca * c1 } else { 0.0 };
        let v_a = _mm256_set_ps(a1, a1, a1, a1, a0, a0, a0, a0);
        _mm256_storeu_ps(ptr.add(i * 4), _mm256_mul_ps(v_color, v_a));
        i += 2;
    }
    if i < n {
        let cov = *mask.get_unchecked(i);
        let a = if cov > 0.0 { ca * cov } else { 0.0 };
        let base = i * 4;
        *ptr.add(base) = cr * a;
        *ptr.add(base + 1) = cg * a;
        *ptr.add(base + 2) = cb * a;
        *ptr.add(base + 3) = a;
    }
}

/// Mix a contiguous row of `[u16; 4]` pixels: `dst = round(dst * (1 - amount) + src * amount)`.
/// Returns the number of pixels whose value changed.
/// BUG-01: Alpha-safe smudge mixing for transparent layers.
/// When a sampled `src` pixel has alpha < 5% (`src[3] < 3277`), skips mixing so empty
/// transparent pixels never bleach or dilute newly deposited pigment.
/// For semi-transparent `src` pixels, scales `effective_amount = amount * (src_alpha / 65535.0)`.
/// When the entire `src` slice is opaque (`src[3] == 65535`), delegates to SIMD `smudge_mix_u16_row`.
#[inline]
pub fn smudge_mix_u16_row_alpha_safe(dst: &mut [[u16; 4]], src: &[[u16; 4]], amount: f32) -> usize {
    debug_assert_eq!(dst.len(), src.len());
    const ALPHA_MIN_U16: u16 = 3277; // ~0.05 * 65535
    if src.iter().all(|s| s[3] == 65535) {
        return smudge_mix_u16_row(dst, src, amount);
    }
    let mut touched = 0usize;
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        if s[3] < ALPHA_MIN_U16 || d == s {
            continue;
        }
        let eff = amount * (f32::from(s[3]) * (1.0 / 65535.0));
        let inv = 1.0 - eff;
        let mix = |dv: u16, sv: u16| -> u16 {
            (f32::from(dv) * inv + f32::from(sv) * eff)
                .round()
                .clamp(0.0, 65535.0) as u16
        };
        let out = [
            mix(d[0], s[0]),
            mix(d[1], s[1]),
            mix(d[2], s[2]),
            mix(d[3], s[3]),
        ];
        if out != *d {
            *d = out;
            touched += 1;
        }
    }
    touched
}

/// Mix a contiguous row of `[u16; 4]` pixels: `dst = round(dst * (1 - amount) + src * amount)`.
/// Returns the number of pixels whose value changed.
#[inline]
pub fn smudge_mix_u16_row(dst: &mut [[u16; 4]], src: &[[u16; 4]], amount: f32) -> usize {
    debug_assert_eq!(dst.len(), src.len());
    let inv_amount = 1.0 - amount;
    #[cfg(target_arch = "x86_64")]
    {
        if dst.len() >= 2 {
            // SAFETY: SSE2 is baseline on x86_64; slice lengths match and bounds are checked.
            return unsafe { smudge_mix_u16_row_sse2(dst, src, amount, inv_amount) };
        }
    }
    smudge_mix_u16_row_scalar(dst, src, amount, inv_amount)
}

#[inline]
fn smudge_mix_u16_row_scalar(
    dst: &mut [[u16; 4]],
    src: &[[u16; 4]],
    amount: f32,
    inv_amount: f32,
) -> usize {
    let mut touched = 0usize;
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        if d == s {
            continue;
        }
        let mix = |dv: u16, sv: u16| -> u16 {
            (f32::from(dv) * inv_amount + f32::from(sv) * amount)
                .round()
                .clamp(0.0, 65535.0) as u16
        };
        let out = [
            mix(d[0], s[0]),
            mix(d[1], s[1]),
            mix(d[2], s[2]),
            mix(d[3], s[3]),
        ];
        if out != *d {
            *d = out;
            touched += 1;
        }
    }
    touched
}

#[cfg(target_arch = "x86_64")]
unsafe fn smudge_mix_u16_row_sse2(
    dst: &mut [[u16; 4]],
    src: &[[u16; 4]],
    amount: f32,
    inv_amount: f32,
) -> usize {
    use std::arch::x86_64::*;

    let n = dst.len();
    let d_ptr = dst.as_mut_ptr() as *mut __m128i;
    let s_ptr = src.as_ptr() as *const __m128i;
    let v_zero = _mm_setzero_si128();
    let v_zero_f = _mm_setzero_ps();
    let v_max_f = _mm_set1_ps(65535.0);
    let v_half = _mm_set1_ps(0.5);
    let v_amt = _mm_set1_ps(amount);
    let v_inv = _mm_set1_ps(inv_amount);
    let v_bias = _mm_set1_epi32(32768);
    let v_sign = _mm_set1_epi16(-32768i16);

    let mut touched = 0usize;
    let mut i = 0usize;
    while i + 2 <= n {
        let dp = (d_ptr as *mut [u16; 4]).add(i) as *mut __m128i;
        let sp = (s_ptr as *const [u16; 4]).add(i) as *const __m128i;
        let d_u16 = _mm_loadu_si128(dp);
        let s_u16 = _mm_loadu_si128(sp);
        if _mm_movemask_epi8(_mm_cmpeq_epi16(d_u16, s_u16)) != 0xffff {
            let d0 = _mm_cvtepi32_ps(_mm_unpacklo_epi16(d_u16, v_zero));
            let s0 = _mm_cvtepi32_ps(_mm_unpacklo_epi16(s_u16, v_zero));
            let m0 = _mm_add_ps(_mm_mul_ps(d0, v_inv), _mm_mul_ps(s0, v_amt));
            let c0 = _mm_min_ps(_mm_max_ps(_mm_add_ps(m0, v_half), v_zero_f), v_max_f);
            let i0 = _mm_sub_epi32(_mm_cvttps_epi32(c0), v_bias);

            let d1 = _mm_cvtepi32_ps(_mm_unpackhi_epi16(d_u16, v_zero));
            let s1 = _mm_cvtepi32_ps(_mm_unpackhi_epi16(s_u16, v_zero));
            let m1 = _mm_add_ps(_mm_mul_ps(d1, v_inv), _mm_mul_ps(s1, v_amt));
            let c1 = _mm_min_ps(_mm_max_ps(_mm_add_ps(m1, v_half), v_zero_f), v_max_f);
            let i1 = _mm_sub_epi32(_mm_cvttps_epi32(c1), v_bias);

            let out_u16 = _mm_xor_si128(_mm_packs_epi32(i0, i1), v_sign);
            let eq_mask = _mm_movemask_epi8(_mm_cmpeq_epi16(out_u16, d_u16));
            if eq_mask != 0xffff {
                _mm_storeu_si128(dp, out_u16);
                if (eq_mask & 0x00ff) != 0x00ff {
                    touched += 1;
                }
                if (eq_mask & 0xff00) != 0xff00 {
                    touched += 1;
                }
            }
        }
        i += 2;
    }
    if i < n {
        touched += smudge_mix_u16_row_scalar(&mut dst[i..], &src[i..], amount, inv_amount);
    }
    touched
}

/// Exact `div255(m_old * (255 - d) + target * d)` per byte for selection mask `LerpDeposit`.
#[inline]
pub fn lerp_deposit_u8_row(dst: &mut [u8], src: &[u8], target: u8) {
    debug_assert_eq!(dst.len(), src.len());
    #[cfg(target_arch = "x86_64")]
    {
        if dst.len() >= 8 {
            // SAFETY: SSE2 is baseline on x86_64; slice lengths match and bounds are checked.
            unsafe { lerp_deposit_u8_row_sse2(dst, src, target) };
            return;
        }
    }
    lerp_deposit_u8_row_scalar(dst, src, target);
}

#[inline]
fn lerp_deposit_u8_row_scalar(dst: &mut [u8], src: &[u8], target: u8) {
    let t = u32::from(target);
    for (m, &d_u8) in dst.iter_mut().zip(src.iter()) {
        if d_u8 == 0 {
            continue;
        }
        let d = u32::from(d_u8);
        let x = u32::from(*m) * (255 - d) + t * d;
        let x128 = x + 128;
        *m = ((x128 + (x128 >> 8)) >> 8) as u8;
    }
}

#[cfg(target_arch = "x86_64")]
unsafe fn lerp_deposit_u8_row_sse2(dst: &mut [u8], src: &[u8], target: u8) {
    use std::arch::x86_64::*;

    let n = dst.len();
    let d_ptr = dst.as_mut_ptr();
    let s_ptr = src.as_ptr();
    let v_zero = _mm_setzero_si128();
    let v_255 = _mm_set1_epi16(255);
    let v_128 = _mm_set1_epi16(128);
    let v_target = _mm_set1_epi16(i16::from(target));

    let mut i = 0usize;
    while i + 8 <= n {
        let s8 = _mm_loadl_epi64(s_ptr.add(i) as *const __m128i);
        // Fast skip if all 8 deposit bytes are zero
        if (_mm_movemask_epi8(_mm_cmpeq_epi8(s8, v_zero)) & 0xff) != 0xff {
            let d8 = _mm_loadl_epi64(d_ptr.add(i) as *const __m128i);
            let s16 = _mm_unpacklo_epi8(s8, v_zero);
            let d16 = _mm_unpacklo_epi8(d8, v_zero);
            let inv = _mm_sub_epi16(v_255, s16);
            // Max value: 255*255 + 128 = 65153; + (65153 >> 8) = 65407 <= 65535 (fits unsigned u16!)
            let x = _mm_add_epi16(_mm_mullo_epi16(d16, inv), _mm_mullo_epi16(v_target, s16));
            let x128 = _mm_add_epi16(x, v_128);
            let res16 = _mm_srli_epi16(_mm_add_epi16(x128, _mm_srli_epi16(x128, 8)), 8);
            let res8 = _mm_packus_epi16(res16, v_zero);
            _mm_storel_epi64(d_ptr.add(i) as *mut __m128i, res8);
        }
        i += 8;
    }
    if i < n {
        lerp_deposit_u8_row_scalar(&mut dst[i..], &src[i..], target);
    }
}

/// 将一行 u8 蒙版值（`0..=255`，可选反相）按像素乘到预乘 RGBA `f32` 行缓冲上。
///
/// 精确等价于标量 `alpha = if invert { 1.0 - m * (1.0/255.0) } else { m * (1.0/255.0) }; dst[4i..4i+4] *= alpha`。
#[inline]
pub fn multiply_alpha_u8_row(dst_row: &mut [f32], mask_row: &[u8], invert: bool) {
    let n = (dst_row.len() / 4).min(mask_row.len());
    if n == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: x86_64 基线即保证 SSE2。
        unsafe {
            multiply_alpha_u8_row_sse2(&mut dst_row[..n * 4], &mask_row[..n], invert);
        }
        return;
    }
    #[allow(unreachable_code)]
    multiply_alpha_u8_row_scalar(&mut dst_row[..n * 4], &mask_row[..n], invert);
}

#[inline]
fn multiply_alpha_u8_row_scalar(dst_row: &mut [f32], mask_row: &[u8], invert: bool) {
    const INV_255: f32 = 1.0 / 255.0;
    for (p, &m) in dst_row.chunks_exact_mut(4).zip(mask_row.iter()) {
        let base = f32::from(m) * INV_255;
        let alpha = if invert { 1.0 - base } else { base };
        if alpha == 1.0 {
            continue;
        }
        if alpha == 0.0 {
            p[0] = 0.0;
            p[1] = 0.0;
            p[2] = 0.0;
            p[3] = 0.0;
        } else {
            p[0] *= alpha;
            p[1] *= alpha;
            p[2] *= alpha;
            p[3] *= alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn multiply_alpha_u8_row_sse2(dst_row: &mut [f32], mask_row: &[u8], invert: bool) {
    use std::arch::x86_64::*;
    let n = mask_row.len();
    let d_ptr = dst_row.as_mut_ptr();
    let m_ptr = mask_row.as_ptr();
    let v_zero = _mm_setzero_ps();
    let v_one = _mm_set1_ps(1.0);
    let v_inv255 = _mm_set1_ps(1.0 / 255.0);
    let keep_word: u32 = if invert { 0 } else { u32::MAX };
    let zero_word: u32 = if invert { u32::MAX } else { 0 };
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: i + 4 <= n，mask_row 至少有 4 字节，dst_row 至少有 16 个 f32。
        unsafe {
            let m0 = *m_ptr.add(i);
            let m1 = *m_ptr.add(i + 1);
            let m2 = *m_ptr.add(i + 2);
            let m3 = *m_ptr.add(i + 3);
            let word = u32::from_ne_bytes([m0, m1, m2, m3]);
            if word == keep_word {
                i += 4;
                continue;
            }
            let dp = d_ptr.add(i * 4);
            if word == zero_word {
                _mm_storeu_ps(dp, v_zero);
                _mm_storeu_ps(dp.add(4), v_zero);
                _mm_storeu_ps(dp.add(8), v_zero);
                _mm_storeu_ps(dp.add(12), v_zero);
                i += 4;
                continue;
            }
            let mi = _mm_setr_epi32(i32::from(m0), i32::from(m1), i32::from(m2), i32::from(m3));
            let mut a = _mm_mul_ps(_mm_cvtepi32_ps(mi), v_inv255);
            if invert {
                a = _mm_sub_ps(v_one, a);
            }
            let a0 = _mm_shuffle_ps::<0x00>(a, a);
            let a1 = _mm_shuffle_ps::<0x55>(a, a);
            let a2 = _mm_shuffle_ps::<0xAA>(a, a);
            let a3 = _mm_shuffle_ps::<0xFF>(a, a);
            _mm_storeu_ps(dp, _mm_mul_ps(_mm_loadu_ps(dp), a0));
            _mm_storeu_ps(dp.add(4), _mm_mul_ps(_mm_loadu_ps(dp.add(4)), a1));
            _mm_storeu_ps(dp.add(8), _mm_mul_ps(_mm_loadu_ps(dp.add(8)), a2));
            _mm_storeu_ps(dp.add(12), _mm_mul_ps(_mm_loadu_ps(dp.add(12)), a3));
        }
        i += 4;
    }
    if i < n {
        multiply_alpha_u8_row_scalar(&mut dst_row[i * 4..], &mask_row[i..], invert);
    }
}

/// 将一行 `f32` 覆盖率（钳制到 `0..=1`，可选反相）按像素乘到预乘 RGBA `f32` 行缓冲上。
#[inline]
pub fn multiply_alpha_f32_row(dst_row: &mut [f32], cov_row: &[f32], invert: bool) {
    let n = (dst_row.len() / 4).min(cov_row.len());
    if n == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: x86_64 基线即保证 SSE2。
        unsafe {
            multiply_alpha_f32_row_sse2(&mut dst_row[..n * 4], &cov_row[..n], invert);
        }
        return;
    }
    #[allow(unreachable_code)]
    multiply_alpha_f32_row_scalar(&mut dst_row[..n * 4], &cov_row[..n], invert);
}

#[inline]
fn multiply_alpha_f32_row_scalar(dst_row: &mut [f32], cov_row: &[f32], invert: bool) {
    for (p, &cov) in dst_row.chunks_exact_mut(4).zip(cov_row.iter()) {
        let c = cov.clamp(0.0, 1.0);
        let alpha = if invert { 1.0 - c } else { c };
        if alpha == 1.0 {
            continue;
        }
        if alpha == 0.0 {
            p[0] = 0.0;
            p[1] = 0.0;
            p[2] = 0.0;
            p[3] = 0.0;
        } else {
            p[0] *= alpha;
            p[1] *= alpha;
            p[2] *= alpha;
            p[3] *= alpha;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn multiply_alpha_f32_row_sse2(dst_row: &mut [f32], cov_row: &[f32], invert: bool) {
    use std::arch::x86_64::*;
    let n = cov_row.len();
    let d_ptr = dst_row.as_mut_ptr();
    let c_ptr = cov_row.as_ptr();
    let v_zero = _mm_setzero_ps();
    let v_one = _mm_set1_ps(1.0);
    let mut i = 0usize;
    while i + 4 <= n {
        // SAFETY: i + 4 <= n，cov_row 至少有 4 个 f32，dst_row 至少有 16 个 f32。
        unsafe {
            let mut a = _mm_min_ps(_mm_max_ps(_mm_loadu_ps(c_ptr.add(i)), v_zero), v_one);
            if invert {
                a = _mm_sub_ps(v_one, a);
            }
            if _mm_movemask_ps(_mm_cmpeq_ps(a, v_one)) == 0xF {
                i += 4;
                continue;
            }
            let dp = d_ptr.add(i * 4);
            if _mm_movemask_ps(_mm_cmpeq_ps(a, v_zero)) == 0xF {
                _mm_storeu_ps(dp, v_zero);
                _mm_storeu_ps(dp.add(4), v_zero);
                _mm_storeu_ps(dp.add(8), v_zero);
                _mm_storeu_ps(dp.add(12), v_zero);
                i += 4;
                continue;
            }
            let a0 = _mm_shuffle_ps::<0x00>(a, a);
            let a1 = _mm_shuffle_ps::<0x55>(a, a);
            let a2 = _mm_shuffle_ps::<0xAA>(a, a);
            let a3 = _mm_shuffle_ps::<0xFF>(a, a);
            _mm_storeu_ps(dp, _mm_mul_ps(_mm_loadu_ps(dp), a0));
            _mm_storeu_ps(dp.add(4), _mm_mul_ps(_mm_loadu_ps(dp.add(4)), a1));
            _mm_storeu_ps(dp.add(8), _mm_mul_ps(_mm_loadu_ps(dp.add(8)), a2));
            _mm_storeu_ps(dp.add(12), _mm_mul_ps(_mm_loadu_ps(dp.add(12)), a3));
        }
        i += 4;
    }
    if i < n {
        multiply_alpha_f32_row_scalar(&mut dst_row[i * 4..], &cov_row[i..], invert);
    }
}

#[path = "simd_color_adjust.rs"]
mod simd_color_adjust;
#[path = "simd_filters.rs"]
mod simd_filters;
#[path = "simd_raster.rs"]
mod simd_raster;

pub use simd_color_adjust::*;
pub use simd_filters::*;
pub use simd_raster::*;

#[cfg(test)]
#[path = "simd_tests.rs"]
mod simd_tests;
