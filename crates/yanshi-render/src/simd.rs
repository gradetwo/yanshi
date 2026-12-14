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
unsafe fn load_soa8_avx2(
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
unsafe fn store_soa8_avx2(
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
fn shadows_highlights_pixel_scalar(color: &mut [f32; 3], shadows: f32, highlights: f32) {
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

fn shadows_highlights_row_scalar(pixels: &mut [f32], shadows: f32, highlights: f32) {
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

fn color_balance_row_scalar(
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

fn split_toning_row_scalar(pixels: &mut [f32], shadows: [f32; 3], highlights: [f32; 3], lo: f32) {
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
fn mat3_mul_scalar(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn selective_color_row_scalar(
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

fn extract_srgb_luma_row_scalar(src: &[f32], dst: &mut [f32]) {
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

fn brightness_contrast_row_scalar(pixels: &mut [f32], brightness: f32, contrast: f32) {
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
fn hsl_decompose_scalar(color: [f32; 3]) -> (f32, f32, f32) {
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
fn hsl_compose_scalar(h: f32, s: f32, l: f32) -> [f32; 3] {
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

fn hsl_row_scalar(pixels: &mut [f32], hue_shift: f32, saturation: f32, lightness: f32) {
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
fn hsl_range_pair_bounded_scalar(h: f32) -> (usize, usize, f32) {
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

fn hsl_with_ranges_row_scalar(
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

fn color_lut_row_scalar(pixels: &mut [f32], table: &[f32], size: usize) {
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

fn denoise_rgba_to_ycbcr_row_scalar(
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

fn denoise_ycbcr_to_rgba_row_scalar(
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
unsafe fn eval_lut_4097_avx2(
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
fn eval_lut_4097_scalar(lut: &[f32; 4097], v: f32) -> f32 {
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

fn curves_l_row_scalar(pixels: &mut [f32], lut: &[f32; 4097]) {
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

fn curves_hs_row_scalar(pixels: &mut [f32], lut: &[f32; 4097], is_hue: bool) {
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

fn dehaze_extract_transmission_row_scalar(src: &[f32], dst: &mut [f32], omega_over_air: f32) {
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

fn dehaze_apply_row_scalar(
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
fn relief_apply_row_scalar(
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

fn vignette_span_row_scalar(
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

fn black_and_white_with_ranges_row_scalar(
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

fn levels_row_scalar(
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

fn curves_rgb_row_scalar(pixels: &mut [f32], lut: &[f32; 4097], channel: u8) {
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

fn gradient_map_row_scalar(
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

fn black_and_white_row_scalar(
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

fn extract_linear_luma_row_scalar(src: &[f32], dst: &mut [f32]) {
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

fn edge_detect_sobel_row_scalar(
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

fn red_eye_row_scalar(pixels: &mut [f32], strength: f32, threshold: f32) {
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

fn box_blur_scalar_horiz_band_scalar(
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

fn noise_sigma_extract_row_scalar(pixels: &[u8], luma: &mut [f32], anscombe: &mut [f32]) {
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
fn noise_sigma_diffs_slopes_row_scalar(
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

fn convolve_horizontal_interior_scalar(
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

fn convolve_vertical_row_scalar(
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
fn radial_blur_row_scalar(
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
fn merged_geo_warp_band_scalar(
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
fn high_pass_blend_row_scalar(dst: &mut [f32], low: &[f32]) {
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

fn motion_blur_row_interior_scalar(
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

fn unfilter_png_paeth4_row_scalar(line: &mut [u8], previous: &[u8]) {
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

fn clarity_blend_row_scalar(dst: &mut [f32], low: &[f32], amount: f32) {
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

fn guided_detail_apply_ab_row_scalar(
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

fn relief_extract_heights_row_scalar(src: &[f32], dst: &mut [f32], is_alpha_height: bool) {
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

fn planar_rgba8_interleave_scalar(r: &[u8], g: &[u8], b: &[u8], a: Option<&[u8]>, dst: &mut [u8]) {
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

fn rgba8_deinterleave_planes_scalar(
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

fn rgb24_to_rgba8_scalar(src: &[u8], dst: &mut [u8]) {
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

fn sum_rgba_f32_slice_scalar(slice: &[f32]) -> [f32; 4] {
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

fn micro_contrast_row_sum_scalar(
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

fn sat_accum_row_f32_to_f64_scalar(src: &[f32], prev: &[f64], dst: &mut [f64], w: usize) {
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

fn hf_ratio_row_energies_scalar(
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

#[inline(always)]
fn splitmix64_top24(seed_xor_k: u64, index: u64) -> i32 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let state = seed_xor_k ^ index.wrapping_mul(K);
    let mut z = state.wrapping_add(K);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 40) as i32
}

/// 噪点滤镜单行原地施加（与 `Prng::derive(seed, row_hash + doc_x).signed()` 逐位等价）。
#[inline]
pub(crate) fn noise_row(row: &mut [f32], amount: f32, seed: u64, row_hash: u64, origin_x: i64) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            unsafe { noise_row_avx2(row, amount, seed, row_hash, origin_x) };
            return;
        }
    }
    noise_row_scalar(row, amount, seed, row_hash, origin_x);
}

fn noise_row_scalar(row: &mut [f32], amount: f32, seed: u64, row_hash: u64, origin_x: i64) {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    const SCALE: f32 = 2.0 / (1u32 << 24) as f32;
    let seed_xor_k = seed ^ K;
    for (x, p) in row.chunks_exact_mut(4).enumerate() {
        let max_c = p[3].max(0.0);
        if max_c == 0.0 {
            p[0] = 0.0;
            p[1] = 0.0;
            p[2] = 0.0;
            continue;
        }
        let doc_x = (origin_x + x as i64) as u64;
        let signed =
            (splitmix64_top24(seed_xor_k, row_hash.wrapping_add(doc_x)) as f32) * SCALE - 1.0;
        let factor = 1.0 + amount * signed;
        p[0] = (p[0] * factor).clamp(0.0, max_c);
        p[1] = (p[1] * factor).clamp(0.0, max_c);
        p[2] = (p[2] * factor).clamp(0.0, max_c);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn noise_row_avx2(row: &mut [f32], amount: f32, seed: u64, row_hash: u64, origin_x: i64) {
    use std::arch::x86_64::*;
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    const SCALE: f32 = 2.0 / (1u32 << 24) as f32;
    let seed_xor_k = seed ^ K;
    let w = row.len() / 4;
    let ptr = row.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_scale = _mm256_set1_ps(SCALE);
    let v_amount = _mm256_set1_ps(amount);
    let mut x = 0usize;
    while x + 8 <= w {
        let base = row_hash.wrapping_add((origin_x + x as i64) as u64);
        let bits = [
            splitmix64_top24(seed_xor_k, base),
            splitmix64_top24(seed_xor_k, base.wrapping_add(1)),
            splitmix64_top24(seed_xor_k, base.wrapping_add(2)),
            splitmix64_top24(seed_xor_k, base.wrapping_add(3)),
            splitmix64_top24(seed_xor_k, base.wrapping_add(4)),
            splitmix64_top24(seed_xor_k, base.wrapping_add(5)),
            splitmix64_top24(seed_xor_k, base.wrapping_add(6)),
            splitmix64_top24(seed_xor_k, base.wrapping_add(7)),
        ];
        let v_bits = _mm256_loadu_si256(bits.as_ptr().cast::<__m256i>());
        let v_signed = _mm256_sub_ps(_mm256_mul_ps(_mm256_cvtepi32_ps(v_bits), v_scale), v_one);
        let v_factor = _mm256_add_ps(v_one, _mm256_mul_ps(v_amount, v_signed));
        let p = ptr.add(x * 4);
        let (r, g, b, a) = load_soa8_avx2(p);
        let max_c = _mm256_max_ps(a, v_zero);
        let zero_mask = _mm256_cmp_ps(max_c, v_zero, _CMP_EQ_OQ);
        let nr = _mm256_andnot_ps(
            zero_mask,
            _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(r, v_factor), v_zero), max_c),
        );
        let ng = _mm256_andnot_ps(
            zero_mask,
            _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(g, v_factor), v_zero), max_c),
        );
        let nb = _mm256_andnot_ps(
            zero_mask,
            _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(b, v_factor), v_zero), max_c),
        );
        store_soa8_avx2(p, nr, ng, nb, a);
        x += 8;
    }
    if x < w {
        noise_row_scalar(
            &mut row[x * 4..],
            amount,
            seed,
            row_hash,
            origin_x + x as i64,
        );
    }
}

/// 胶片颗粒滤镜单行原地施加，AVX2+FMA 8 像素/步。
#[inline]
pub(crate) fn film_grain_row(
    row: &mut [f32],
    block_w: usize,
    first_rem: usize,
    start_bx: u64,
    seed: u64,
    row_hash: u64,
    scale: f32,
) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            // SAFETY: AVX2+FMA verified by runtime feature detection.
            unsafe {
                film_grain_row_avx2(row, block_w, first_rem, start_bx, seed, row_hash, scale);
            }
            return;
        }
    }
    film_grain_row_scalar(row, block_w, first_rem, start_bx, seed, row_hash, scale);
}

fn film_grain_row_scalar(
    row: &mut [f32],
    block_w: usize,
    first_rem: usize,
    start_bx: u64,
    seed: u64,
    row_hash: u64,
    scale: f32,
) {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    const UNIT_SCALE: f32 = 2.0 / (1u32 << 24) as f32;
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    let seed_xor_k = seed ^ K;
    let w = row.len() / 4;
    let mut cur_bx = start_bx;
    let mut x = 0usize;
    let mut seg_len = first_rem.min(w);
    while x < w {
        let grain_scale = ((splitmix64_top24(seed_xor_k, row_hash.wrapping_add(cur_bx)) as f32)
            * UNIT_SCALE
            - 1.0)
            * scale;
        let seg = &mut row[x * 4..(x + seg_len) * 4];
        for p in seg.chunks_exact_mut(4) {
            let alpha = p[3];
            if alpha == 0.0 {
                continue;
            }
            let delta = if alpha == 1.0 {
                let luma = (LUMA[0] * p[0] + LUMA[1] * p[1] + LUMA[2] * p[2]).clamp(0.0, 1.0);
                let centered = 2.0 * luma - 1.0;
                grain_scale * (1.0 - centered * centered)
            } else {
                let inv_a = 1.0 / alpha.max(1e-3);
                let luma =
                    ((LUMA[0] * p[0] + LUMA[1] * p[1] + LUMA[2] * p[2]) * inv_a).clamp(0.0, 1.0);
                let centered = 2.0 * luma - 1.0;
                grain_scale * (1.0 - centered * centered) * alpha
            };
            p[0] += delta;
            p[1] += delta;
            p[2] += delta;
        }
        x += seg_len;
        cur_bx = cur_bx.wrapping_add(1);
        seg_len = block_w.min(w - x);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn film_grain_row_avx2(
    row: &mut [f32],
    block_w: usize,
    first_rem: usize,
    start_bx: u64,
    seed: u64,
    row_hash: u64,
    scale: f32,
) {
    use std::arch::x86_64::*;
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    const UNIT_SCALE: f32 = 2.0 / (1u32 << 24) as f32;
    let seed_xor_k = seed ^ K;
    let w = row.len() / 4;
    let ptr = row.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_two = _mm256_set1_ps(2.0);
    let v_eps = _mm256_set1_ps(1e-3);
    let v_lr = _mm256_set1_ps(0.2126);
    let v_lg = _mm256_set1_ps(0.7152);
    let v_lb = _mm256_set1_ps(0.0722);
    let v_unit_scale = _mm256_set1_ps(UNIT_SCALE);
    let v_scale = _mm256_set1_ps(scale);

    let mut cur_bx = start_bx;
    let mut rem_in_block = first_rem;
    let mut cur_gs = if block_w > 1 && w > 0 {
        ((splitmix64_top24(seed_xor_k, row_hash.wrapping_add(cur_bx)) as f32) * UNIT_SCALE - 1.0)
            * scale
    } else {
        0.0
    };
    let mut x = 0usize;
    while x + 8 <= w {
        let v_gs = if block_w == 1 {
            let base = row_hash.wrapping_add(cur_bx);
            let bits = [
                splitmix64_top24(seed_xor_k, base),
                splitmix64_top24(seed_xor_k, base.wrapping_add(1)),
                splitmix64_top24(seed_xor_k, base.wrapping_add(2)),
                splitmix64_top24(seed_xor_k, base.wrapping_add(3)),
                splitmix64_top24(seed_xor_k, base.wrapping_add(4)),
                splitmix64_top24(seed_xor_k, base.wrapping_add(5)),
                splitmix64_top24(seed_xor_k, base.wrapping_add(6)),
                splitmix64_top24(seed_xor_k, base.wrapping_add(7)),
            ];
            cur_bx = cur_bx.wrapping_add(8);
            let v_bits = _mm256_loadu_si256(bits.as_ptr().cast::<__m256i>());
            let v_signed = _mm256_sub_ps(
                _mm256_mul_ps(_mm256_cvtepi32_ps(v_bits), v_unit_scale),
                v_one,
            );
            _mm256_mul_ps(v_signed, v_scale)
        } else {
            let mut gs = [0.0f32; 8];
            let mut i = 0usize;
            while i < 8 {
                let take = rem_in_block.min(8 - i);
                for slot in &mut gs[i..i + take] {
                    *slot = cur_gs;
                }
                i += take;
                rem_in_block -= take;
                if rem_in_block == 0 {
                    cur_bx = cur_bx.wrapping_add(1);
                    rem_in_block = block_w;
                    cur_gs = ((splitmix64_top24(seed_xor_k, row_hash.wrapping_add(cur_bx)) as f32)
                        * UNIT_SCALE
                        - 1.0)
                        * scale;
                }
            }
            _mm256_loadu_ps(gs.as_ptr())
        };

        let p = ptr.add(x * 4);
        let (r, g, b, a) = load_soa8_avx2(p);
        let raw_luma = _mm256_fmadd_ps(v_lb, b, _mm256_fmadd_ps(v_lg, g, _mm256_mul_ps(v_lr, r)));
        let all_opaque = _mm256_movemask_ps(_mm256_cmp_ps(a, v_one, _CMP_EQ_OQ)) == 0xFF;
        let delta = if all_opaque {
            let luma = _mm256_min_ps(_mm256_max_ps(raw_luma, v_zero), v_one);
            let centered = _mm256_fmsub_ps(v_two, luma, v_one);
            let weight = _mm256_fnmadd_ps(centered, centered, v_one);
            _mm256_mul_ps(v_gs, weight)
        } else {
            let nz_mask = _mm256_cmp_ps(a, v_zero, _CMP_NEQ_OQ);
            let inv_a = _mm256_div_ps(v_one, _mm256_max_ps(a, v_eps));
            let luma = _mm256_min_ps(_mm256_max_ps(_mm256_mul_ps(raw_luma, inv_a), v_zero), v_one);
            let centered = _mm256_fmsub_ps(v_two, luma, v_one);
            let weight = _mm256_fnmadd_ps(centered, centered, v_one);
            _mm256_and_ps(nz_mask, _mm256_mul_ps(_mm256_mul_ps(v_gs, weight), a))
        };
        store_soa8_avx2(
            p,
            _mm256_add_ps(r, delta),
            _mm256_add_ps(g, delta),
            _mm256_add_ps(b, delta),
            a,
        );
        x += 8;
    }
    if x < w {
        let tail_rem = if block_w == 1 { 1 } else { rem_in_block };
        film_grain_row_scalar(
            &mut row[x * 4..],
            block_w,
            tail_rem,
            cur_bx,
            seed,
            row_hash,
            scale,
        );
    }
}

/// 从 `[0, 1]` 浮点数组中收集落入单个 4096-bin 目标桶 `target_b` 的值，AVX2 8 路跳过非目标块。
#[inline]
pub(crate) fn collect_unit_bucket_single(values: &[f32], target_b: usize, out: &mut Vec<f32>) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            unsafe { collect_unit_bucket_single_avx2(values, target_b, out) };
            return;
        }
    }
    collect_unit_bucket_single_scalar(values, target_b, out);
}

fn collect_unit_bucket_single_scalar(values: &[f32], target_b: usize, out: &mut Vec<f32>) {
    for &v in values {
        if ((v * 4095.0) as usize).min(4095) == target_b {
            out.push(v);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn collect_unit_bucket_single_avx2(values: &[f32], target_b: usize, out: &mut Vec<f32>) {
    use std::arch::x86_64::*;
    let n = values.len();
    let ptr = values.as_ptr();
    let v_scale = _mm256_set1_ps(4095.0);
    let v_max = _mm256_set1_epi32(4095);
    let v_target = _mm256_set1_epi32(target_b as i32);
    let mut i = 0usize;
    while i + 8 <= n {
        let v = _mm256_loadu_ps(ptr.add(i));
        let idx = _mm256_min_epi32(_mm256_cvttps_epi32(_mm256_mul_ps(v, v_scale)), v_max);
        let eq = _mm256_cmpeq_epi32(idx, v_target);
        let mut mask = _mm256_movemask_ps(_mm256_castsi256_ps(eq)) as u32;
        while mask != 0 {
            let lane = mask.trailing_zeros() as usize;
            out.push(*ptr.add(i + lane));
            mask &= mask - 1;
        }
        i += 8;
    }
    if i < n {
        collect_unit_bucket_single_scalar(&values[i..], target_b, out);
    }
}

/// 从 `[0, 1]` 浮点数组中按 `bucket_to_slot`（4096 项）收集落入多个目标桶的值，AVX2 8 路索引计算。
#[inline]
pub(crate) fn collect_unit_bucket_multi(
    values: &[f32],
    bucket_to_slot: &[u8; 4096],
    bins: &mut [Vec<f32>],
) {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            unsafe { collect_unit_bucket_multi_avx2(values, bucket_to_slot, bins) };
            return;
        }
    }
    collect_unit_bucket_multi_scalar(values, bucket_to_slot, bins);
}

fn collect_unit_bucket_multi_scalar(
    values: &[f32],
    bucket_to_slot: &[u8; 4096],
    bins: &mut [Vec<f32>],
) {
    for &v in values {
        let slot = bucket_to_slot[((v * 4095.0) as usize).min(4095)];
        if slot != u8::MAX {
            bins[slot as usize].push(v);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn collect_unit_bucket_multi_avx2(
    values: &[f32],
    bucket_to_slot: &[u8; 4096],
    bins: &mut [Vec<f32>],
) {
    use std::arch::x86_64::*;
    let n = values.len();
    let ptr = values.as_ptr();
    let v_scale = _mm256_set1_ps(4095.0);
    let v_max = _mm256_set1_epi32(4095);
    let mut idxs = [0i32; 8];
    let mut i = 0usize;
    while i + 8 <= n {
        let v = _mm256_loadu_ps(ptr.add(i));
        let idx = _mm256_min_epi32(_mm256_cvttps_epi32(_mm256_mul_ps(v, v_scale)), v_max);
        _mm256_storeu_si256(idxs.as_mut_ptr().cast::<__m256i>(), idx);
        for (lane, &b_idx) in idxs.iter().enumerate() {
            let slot = *bucket_to_slot.get_unchecked(b_idx as usize);
            if slot != u8::MAX {
                bins[slot as usize].push(*ptr.add(i + lane));
            }
        }
        i += 8;
    }
    if i < n {
        collect_unit_bucket_multi_scalar(&values[i..], bucket_to_slot, bins);
    }
}

/// 8 像素图像统计批处理结果（供 `stats::image_stats_rgba8_with_params` 加速逐像素扫描）。
#[repr(align(32))]
pub(crate) struct StatsBatch8 {
    pub luma_bytes: [u8; 8],
    pub dark_bytes: [u8; 8],
    pub lin_bins: [u16; 8],
    pub sat_bins: [u16; 8],
    pub hue_bins: [u8; 8],
    pub hue_weights: [f32; 8],
    pub sat_sum: f64,
    pub skin_count: u32,
    pub wb_band_mask: u8,
    pub wb_anchor_cand_mask: u8,
}

/// 若 8 个 RGBA8 像素全部非完全透明（`a != 0`），用 AVX2 批量计算统计量；否则返回 `None` 回退标量。
#[inline]
#[allow(clippy::too_many_arguments)]
pub(crate) fn stats_scan_batch8(
    px32: &[u8; 32],
    decode: &[f32; 256],
    inv_u8: &[f32; 256],
    wb_band_lo: f32,
    wb_band_hi: f32,
    wb_log_floor: f32,
    luma_out: Option<&mut [f32; 8]>,
    lin_out: &mut [f32; 8],
    sat_out: &mut [f32; 8],
) -> Option<StatsBatch8> {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 verified by runtime feature detection.
            return unsafe {
                stats_scan_batch8_avx2(
                    px32,
                    decode,
                    inv_u8,
                    wb_band_lo,
                    wb_band_hi,
                    wb_log_floor,
                    luma_out,
                    lin_out,
                    sat_out,
                )
            };
        }
    }
    let _ = (
        px32,
        decode,
        inv_u8,
        wb_band_lo,
        wb_band_hi,
        wb_log_floor,
        luma_out,
        lin_out,
        sat_out,
    );
    None
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn stats_scan_batch8_avx2(
    px32: &[u8; 32],
    decode: &[f32; 256],
    inv_u8: &[f32; 256],
    wb_band_lo: f32,
    wb_band_hi: f32,
    wb_log_floor: f32,
    luma_out: Option<&mut [f32; 8]>,
    lin_out: &mut [f32; 8],
    sat_out: &mut [f32; 8],
) -> Option<StatsBatch8> {
    use std::arch::x86_64::*;
    let raw = _mm256_loadu_si256(px32.as_ptr().cast::<__m256i>());
    let zero_i = _mm256_setzero_si256();
    let a_zero_mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(raw, zero_i)) as u32;
    if (a_zero_mask & 0x8888_8888) != 0 {
        return None;
    }

    let mask_ff = _mm256_set1_epi32(0xFF);
    let ri = _mm256_and_si256(raw, mask_ff);
    let gi = _mm256_and_si256(_mm256_srli_epi32::<8>(raw), mask_ff);
    let bi = _mm256_and_si256(_mm256_srli_epi32::<16>(raw), mask_ff);

    // Exact integer display_luma_byte: (299*r + 587*g + 114*b + 500) / 1000
    let num = _mm256_add_epi32(
        _mm256_add_epi32(
            _mm256_mullo_epi32(ri, _mm256_set1_epi32(299)),
            _mm256_mullo_epi32(gi, _mm256_set1_epi32(587)),
        ),
        _mm256_add_epi32(
            _mm256_mullo_epi32(bi, _mm256_set1_epi32(114)),
            _mm256_set1_epi32(500),
        ),
    );
    let magic = _mm256_set1_epi32(0x1062_4DD3u32 as i32);
    let even_q = _mm256_srli_epi64::<38>(_mm256_mul_epu32(num, magic));
    let odd_q = _mm256_srli_epi64::<38>(_mm256_mul_epu32(_mm256_srli_epi64::<32>(num), magic));
    let luma_i = _mm256_blend_epi32::<0xAA>(even_q, _mm256_slli_epi64::<32>(odd_q));
    let mut luma_i_arr = [0i32; 8];
    _mm256_storeu_si256(luma_i_arr.as_mut_ptr().cast::<__m256i>(), luma_i);
    let luma_bytes = [
        luma_i_arr[0] as u8,
        luma_i_arr[1] as u8,
        luma_i_arr[2] as u8,
        luma_i_arr[3] as u8,
        luma_i_arr[4] as u8,
        luma_i_arr[5] as u8,
        luma_i_arr[6] as u8,
        luma_i_arr[7] as u8,
    ];

    let v_inv255 = _mm256_set1_ps(1.0 / 255.0);
    if let Some(lg_out) = luma_out {
        let rf = _mm256_mul_ps(_mm256_cvtepi32_ps(ri), v_inv255);
        let gf = _mm256_mul_ps(_mm256_cvtepi32_ps(gi), v_inv255);
        let bf = _mm256_mul_ps(_mm256_cvtepi32_ps(bi), v_inv255);
        let lf = _mm256_add_ps(
            _mm256_add_ps(
                _mm256_mul_ps(_mm256_set1_ps(0.299), rf),
                _mm256_mul_ps(_mm256_set1_ps(0.587), gf),
            ),
            _mm256_mul_ps(_mm256_set1_ps(0.114), bf),
        );
        _mm256_storeu_ps(lg_out.as_mut_ptr(), lf);
    }

    // Linear luma via sRGB decode LUT gather
    let dec_ptr = decode.as_ptr();
    let lr = _mm256_i32gather_ps::<4>(dec_ptr, ri);
    let lg = _mm256_i32gather_ps::<4>(dec_ptr, gi);
    let lb = _mm256_i32gather_ps::<4>(dec_ptr, bi);
    let lin_luma = _mm256_add_ps(
        _mm256_add_ps(
            _mm256_mul_ps(_mm256_set1_ps(0.2126), lr),
            _mm256_mul_ps(_mm256_set1_ps(0.7152), lg),
        ),
        _mm256_mul_ps(_mm256_set1_ps(0.0722), lb),
    );
    _mm256_storeu_ps(lin_out.as_mut_ptr(), lin_luma);

    let v_unit_scale = _mm256_set1_ps(4095.0);
    let v_unit_max = _mm256_set1_epi32(4095);
    let lin_b = _mm256_min_epi32(
        _mm256_cvttps_epi32(_mm256_mul_ps(lin_luma, v_unit_scale)),
        v_unit_max,
    );
    let mut lin_b_arr = [0i32; 8];
    _mm256_storeu_si256(lin_b_arr.as_mut_ptr().cast::<__m256i>(), lin_b);
    let lin_bins = [
        lin_b_arr[0] as u16,
        lin_b_arr[1] as u16,
        lin_b_arr[2] as u16,
        lin_b_arr[3] as u16,
        lin_b_arr[4] as u16,
        lin_b_arr[5] as u16,
        lin_b_arr[6] as u16,
        lin_b_arr[7] as u16,
    ];

    // WB band & anchor candidate bitmasks
    let v_75 = _mm256_set1_ps(0.75);
    let in_band = _mm256_and_ps(
        _mm256_and_ps(
            _mm256_cmp_ps(lin_luma, _mm256_set1_ps(wb_band_lo), _CMP_GE_OQ),
            _mm256_cmp_ps(lin_luma, _mm256_set1_ps(wb_band_hi), _CMP_LE_OQ),
        ),
        _mm256_and_ps(
            _mm256_and_ps(
                _mm256_cmp_ps(lr, v_75, _CMP_LE_OQ),
                _mm256_cmp_ps(lg, v_75, _CMP_LE_OQ),
            ),
            _mm256_cmp_ps(lb, v_75, _CMP_LE_OQ),
        ),
    );
    let wb_band_mask = _mm256_movemask_ps(in_band) as u8;
    let wb_anchor_cand_mask = if wb_band_mask != 0 {
        let v_floor = _mm256_set1_ps(wb_log_floor);
        let in_cand = _mm256_and_ps(
            in_band,
            _mm256_and_ps(
                _mm256_and_ps(
                    _mm256_cmp_ps(lr, v_floor, _CMP_GE_OQ),
                    _mm256_cmp_ps(lg, v_floor, _CMP_GE_OQ),
                ),
                _mm256_cmp_ps(lb, v_floor, _CMP_GE_OQ),
            ),
        );
        _mm256_movemask_ps(in_cand) as u8
    } else {
        0
    };

    // HSV (max_u, min_u, chroma_u, v, s, hue)
    let max_u = _mm256_max_epi32(_mm256_max_epi32(ri, gi), bi);
    let min_u = _mm256_min_epi32(_mm256_min_epi32(ri, gi), bi);
    let chroma_u = _mm256_sub_epi32(max_u, min_u);

    let mut min_arr = [0i32; 8];
    _mm256_storeu_si256(min_arr.as_mut_ptr().cast::<__m256i>(), min_u);
    let dark_bytes = [
        min_arr[0] as u8,
        min_arr[1] as u8,
        min_arr[2] as u8,
        min_arr[3] as u8,
        min_arr[4] as u8,
        min_arr[5] as u8,
        min_arr[6] as u8,
        min_arr[7] as u8,
    ];

    let inv_ptr = inv_u8.as_ptr();
    let v_val = _mm256_mul_ps(_mm256_cvtepi32_ps(max_u), v_inv255);
    let inv_max = _mm256_i32gather_ps::<4>(inv_ptr, max_u);
    let s_val = _mm256_mul_ps(_mm256_cvtepi32_ps(chroma_u), inv_max);
    _mm256_storeu_ps(sat_out.as_mut_ptr(), s_val);

    let sat_b = _mm256_min_epi32(
        _mm256_cvttps_epi32(_mm256_mul_ps(s_val, v_unit_scale)),
        v_unit_max,
    );
    let mut sat_b_arr = [0i32; 8];
    _mm256_storeu_si256(sat_b_arr.as_mut_ptr().cast::<__m256i>(), sat_b);
    let sat_bins = [
        sat_b_arr[0] as u16,
        sat_b_arr[1] as u16,
        sat_b_arr[2] as u16,
        sat_b_arr[3] as u16,
        sat_b_arr[4] as u16,
        sat_b_arr[5] as u16,
        sat_b_arr[6] as u16,
        sat_b_arr[7] as u16,
    ];

    let s_lo = _mm256_cvtps_pd(_mm256_castps256_ps128(s_val));
    let s_hi = _mm256_cvtps_pd(_mm256_extractf128_ps::<1>(s_val));
    let s_sum4 = _mm256_add_pd(s_lo, s_hi);
    let mut s_tmp = [0.0f64; 4];
    _mm256_storeu_pd(s_tmp.as_mut_ptr(), s_sum4);
    let sat_sum = (s_tmp[0] + s_tmp[1]) + (s_tmp[2] + s_tmp[3]);

    let inv_c = _mm256_i32gather_ps::<4>(inv_ptr, chroma_u);
    let v_60 = _mm256_set1_ps(60.0);
    let hr_raw = _mm256_mul_ps(_mm256_cvtepi32_ps(_mm256_sub_epi32(gi, bi)), inv_c);
    let hr_neg = _mm256_cmp_ps(hr_raw, _mm256_setzero_ps(), _CMP_LT_OQ);
    let hr = _mm256_mul_ps(
        v_60,
        _mm256_add_ps(hr_raw, _mm256_and_ps(hr_neg, _mm256_set1_ps(6.0))),
    );
    let hg = _mm256_mul_ps(
        v_60,
        _mm256_add_ps(
            _mm256_mul_ps(_mm256_cvtepi32_ps(_mm256_sub_epi32(bi, ri)), inv_c),
            _mm256_set1_ps(2.0),
        ),
    );
    let hb = _mm256_mul_ps(
        v_60,
        _mm256_add_ps(
            _mm256_mul_ps(_mm256_cvtepi32_ps(_mm256_sub_epi32(ri, gi)), inv_c),
            _mm256_set1_ps(4.0),
        ),
    );
    let is_r = _mm256_castsi256_ps(_mm256_cmpeq_epi32(max_u, ri));
    let is_g = _mm256_castsi256_ps(_mm256_cmpeq_epi32(max_u, gi));
    let nz_chroma = _mm256_castsi256_ps(_mm256_cmpgt_epi32(chroma_u, zero_i));
    let hue = _mm256_and_ps(
        nz_chroma,
        _mm256_blendv_ps(_mm256_blendv_ps(hb, hg, is_g), hr, is_r),
    );

    let hue_b = _mm256_min_epi32(
        _mm256_cvttps_epi32(_mm256_mul_ps(hue, _mm256_set1_ps(0.1))),
        _mm256_set1_epi32(35),
    );
    let mut hue_b_arr = [0i32; 8];
    _mm256_storeu_si256(hue_b_arr.as_mut_ptr().cast::<__m256i>(), hue_b);
    let hue_bins = [
        hue_b_arr[0] as u8,
        hue_b_arr[1] as u8,
        hue_b_arr[2] as u8,
        hue_b_arr[3] as u8,
        hue_b_arr[4] as u8,
        hue_b_arr[5] as u8,
        hue_b_arr[6] as u8,
        hue_b_arr[7] as u8,
    ];

    let mut hue_weights = [0.0f32; 8];
    _mm256_storeu_ps(hue_weights.as_mut_ptr(), _mm256_mul_ps(s_val, v_val));

    let skin_mask = _mm256_and_ps(
        _mm256_and_ps(
            _mm256_cmp_ps(hue, _mm256_set1_ps(8.0), _CMP_GE_OQ),
            _mm256_cmp_ps(hue, _mm256_set1_ps(50.0), _CMP_LE_OQ),
        ),
        _mm256_and_ps(
            _mm256_and_ps(
                _mm256_cmp_ps(s_val, _mm256_set1_ps(0.15), _CMP_GE_OQ),
                _mm256_cmp_ps(s_val, _mm256_set1_ps(0.75), _CMP_LE_OQ),
            ),
            _mm256_and_ps(
                _mm256_cmp_ps(v_val, _mm256_set1_ps(0.15), _CMP_GE_OQ),
                _mm256_cmp_ps(v_val, _mm256_set1_ps(0.95), _CMP_LE_OQ),
            ),
        ),
    );
    let skin_count = (_mm256_movemask_ps(skin_mask) as u32).count_ones();

    Some(StatsBatch8 {
        luma_bytes,
        dark_bytes,
        lin_bins,
        sat_bins,
        hue_bins,
        hue_weights,
        sat_sum,
        skin_count,
        wb_band_mask,
        wb_anchor_cand_mask,
    })
}

/// Parameters for [`liquify_row_unclipped`].
#[derive(Clone, Copy)]
pub struct LiquifyRowParams {
    /// 0 = Push, 1 = Pinch, 2 = Twirl.
    pub mode: u8,
    /// First pixel X index (inclusive).
    pub x_lo: usize,
    /// Last pixel X index (exclusive).
    pub x_hi: usize,
    /// Document X origin of the destination buffer.
    pub origin_x_f: f64,
    /// Document coordinate step per buffer pixel.
    pub step_f: f64,
    /// Reciprocal of `step_f`.
    pub inv_step: f64,
    /// Document Y coordinate of the current row.
    pub document_y: f64,
    /// Squared brush radius.
    pub r2: f64,
    /// Reciprocal of brush radius.
    pub inv_r: f64,
    /// Clamped liquify strength.
    pub clamped_strength: f64,
    /// Pre-scaled push shift along X.
    pub push_x: f64,
    /// Pre-scaled push shift along Y.
    pub push_y: f64,
    /// Document X origin of the source snapshot.
    pub src_origin_x_f: f64,
    /// Document Y origin of the source snapshot.
    pub src_origin_y_f: f64,
    /// Destination buffer width as `f64`.
    pub width_f: f64,
    /// Destination buffer height as `f64`.
    pub height_f: f64,
    /// Source snapshot width in pixels.
    pub src_w: usize,
    /// Source snapshot height in pixels.
    pub src_h: usize,
}

/// Bilinear RGBA sample from `src_pixels` (`src_w * src_h * 4` floats) with clamped edges.
#[inline]
pub fn sample_bilinear_rgba(
    src_pixels: &[f32],
    src_w: usize,
    src_h: usize,
    sample_x: f64,
    sample_y: f64,
) -> [f32; 4] {
    let x0 = sample_x.floor();
    let y0 = sample_y.floor();
    let fx = (sample_x - x0) as f32;
    let fy = (sample_y - y0) as f32;
    let src_w_max = src_w as i64 - 1;
    let src_h_max = src_h as i64 - 1;
    let x0i = (x0 as i64).clamp(0, src_w_max) as usize;
    let y0i = (y0 as i64).clamp(0, src_h_max) as usize;
    let x1i = (x0 as i64 + 1).clamp(0, src_w_max) as usize;
    let y1i = (y0 as i64 + 1).clamp(0, src_h_max) as usize;
    let i00 = (y0i * src_w + x0i) * 4;
    let i10 = (y0i * src_w + x1i) * 4;
    let i01 = (y1i * src_w + x0i) * 4;
    let i11 = (y1i * src_w + x1i) * 4;
    #[cfg(target_arch = "x86_64")]
    {
        debug_assert!(i11 + 4 <= src_pixels.len());
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is baseline on x86_64; indices are clamped within `src_w * src_h`.
        unsafe {
            let ptr = src_pixels.as_ptr();
            let p00 = _mm_loadu_ps(ptr.add(i00));
            let p10 = _mm_loadu_ps(ptr.add(i10));
            let p01 = _mm_loadu_ps(ptr.add(i01));
            let p11 = _mm_loadu_ps(ptr.add(i11));
            let vfx = _mm_set1_ps(fx);
            let vfy = _mm_set1_ps(fy);
            let top = _mm_add_ps(p00, _mm_mul_ps(_mm_sub_ps(p10, p00), vfx));
            let bot = _mm_add_ps(p01, _mm_mul_ps(_mm_sub_ps(p11, p01), vfx));
            let res = _mm_add_ps(top, _mm_mul_ps(_mm_sub_ps(bot, top), vfy));
            let mut out = [0.0f32; 4];
            _mm_storeu_ps(out.as_mut_ptr(), res);
            return out;
        }
    }
    #[allow(unreachable_code)]
    {
        let p00 = &src_pixels[i00..i00 + 4];
        let p10 = &src_pixels[i10..i10 + 4];
        let p01 = &src_pixels[i01..i01 + 4];
        let p11 = &src_pixels[i11..i11 + 4];
        let mut out = [0.0f32; 4];
        for c in 0..4 {
            let top = p00[c] + (p10[c] - p00[c]) * fx;
            let bottom = p01[c] + (p11[c] - p01[c]) * fx;
            out[c] = top + (bottom - top) * fy;
        }
        out
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn liquify_row_unclipped_avx2(
    dst_row: &mut [f32],
    src_pixels: &[f32],
    row_pts: &[(f64, f64, f64)],
    p: &LiquifyRowParams,
) {
    use std::arch::x86_64::*;

    let src_ptr = src_pixels.as_ptr();
    let dst_ptr = dst_row.as_mut_ptr();
    let src_w = p.src_w;
    let src_w_max = p.src_w as i64 - 1;
    let src_h_max = p.src_h as i64 - 1;
    let v_r2 = _mm256_set1_pd(p.r2);
    let v_inv_r = _mm256_set1_pd(p.inv_r);
    let v_one = _mm256_set1_pd(1.0);
    let v_two = _mm256_set1_pd(2.0);
    let v_three = _mm256_set1_pd(3.0);
    let v_step = _mm256_set1_pd(p.step_f);
    let v_origin_x = _mm256_set1_pd(p.origin_x_f);
    let v_lanes = _mm256_setr_pd(0.0, 1.0, 2.0, 3.0);
    let v_strength = _mm256_set1_pd(p.clamped_strength);
    let v_push_x = _mm256_set1_pd(p.push_x);
    let v_push_y = _mm256_set1_pd(p.push_y);

    let mut x = p.x_lo;
    let x_hi = p.x_hi;
    while x + 4 <= x_hi {
        let v_x = _mm256_add_pd(_mm256_set1_pd(x as f64), v_lanes);
        let v_doc_x = _mm256_fmadd_pd(v_x, v_step, v_origin_x);
        let mut sx_arr = [0.0f64; 4];
        let mut sy_arr = [0.0f64; 4];

        match p.mode {
            0 => {
                let mut v_sx = _mm256_setzero_pd();
                let mut v_sy = _mm256_setzero_pd();
                for &(px, _dy, dy2) in row_pts {
                    let v_dx = _mm256_sub_pd(v_doc_x, _mm256_set1_pd(px));
                    let v_d2 = _mm256_fmadd_pd(v_dx, v_dx, _mm256_set1_pd(dy2));
                    let v_mask = _mm256_cmp_pd(v_d2, v_r2, _CMP_LT_OQ);
                    if _mm256_movemask_pd(v_mask) == 0 {
                        continue;
                    }
                    let v_dist = _mm256_sqrt_pd(v_d2);
                    let v_t = _mm256_fnmadd_pd(v_dist, v_inv_r, v_one);
                    let v_t2 = _mm256_mul_pd(v_t, v_t);
                    let v_falloff = _mm256_and_pd(
                        v_mask,
                        _mm256_mul_pd(v_t2, _mm256_fnmadd_pd(v_two, v_t, v_three)),
                    );
                    v_sx = _mm256_fmadd_pd(v_push_x, v_falloff, v_sx);
                    v_sy = _mm256_fmadd_pd(v_push_y, v_falloff, v_sy);
                }
                _mm256_storeu_pd(sx_arr.as_mut_ptr(), v_sx);
                _mm256_storeu_pd(sy_arr.as_mut_ptr(), v_sy);
            }
            1 => {
                let mut v_sx = _mm256_setzero_pd();
                let mut v_sy = _mm256_setzero_pd();
                for &(px, dy, dy2) in row_pts {
                    let v_dx = _mm256_sub_pd(v_doc_x, _mm256_set1_pd(px));
                    let v_d2 = _mm256_fmadd_pd(v_dx, v_dx, _mm256_set1_pd(dy2));
                    let v_mask = _mm256_cmp_pd(v_d2, v_r2, _CMP_LT_OQ);
                    if _mm256_movemask_pd(v_mask) == 0 {
                        continue;
                    }
                    let v_dist = _mm256_sqrt_pd(v_d2);
                    let v_t = _mm256_fnmadd_pd(v_dist, v_inv_r, v_one);
                    let v_t2 = _mm256_mul_pd(v_t, v_t);
                    let v_falloff = _mm256_and_pd(
                        v_mask,
                        _mm256_mul_pd(v_t2, _mm256_fnmadd_pd(v_two, v_t, v_three)),
                    );
                    let v_scale = _mm256_mul_pd(v_strength, v_falloff);
                    v_sx = _mm256_fnmadd_pd(v_dx, v_scale, v_sx);
                    v_sy = _mm256_fnmadd_pd(_mm256_set1_pd(dy), v_scale, v_sy);
                }
                _mm256_storeu_pd(sx_arr.as_mut_ptr(), v_sx);
                _mm256_storeu_pd(sy_arr.as_mut_ptr(), v_sy);
            }
            _ => {
                for &(px, dy, dy2) in row_pts {
                    let v_dx = _mm256_sub_pd(v_doc_x, _mm256_set1_pd(px));
                    let v_d2 = _mm256_fmadd_pd(v_dx, v_dx, _mm256_set1_pd(dy2));
                    let v_mask = _mm256_cmp_pd(v_d2, v_r2, _CMP_LT_OQ);
                    let m = _mm256_movemask_pd(v_mask);
                    if m == 0 {
                        continue;
                    }
                    let v_dist = _mm256_sqrt_pd(v_d2);
                    let v_t = _mm256_fnmadd_pd(v_dist, v_inv_r, v_one);
                    let v_t2 = _mm256_mul_pd(v_t, v_t);
                    let v_falloff = _mm256_mul_pd(v_t2, _mm256_fnmadd_pd(v_two, v_t, v_three));
                    let v_angle = _mm256_mul_pd(v_strength, v_falloff);
                    let mut ang_arr = [0.0f64; 4];
                    let mut dx_arr = [0.0f64; 4];
                    _mm256_storeu_pd(ang_arr.as_mut_ptr(), v_angle);
                    _mm256_storeu_pd(dx_arr.as_mut_ptr(), v_dx);
                    for k in 0..4 {
                        if (m & (1 << k)) != 0 {
                            let (sin, cos) = libm::sincos(ang_arr[k]);
                            let dx = dx_arr[k];
                            let rotated_x = dx * cos - dy * sin;
                            let rotated_y = dx * sin + dy * cos;
                            sx_arr[k] += dx - rotated_x;
                            sy_arr[k] += dy - rotated_y;
                        }
                    }
                }
            }
        }

        let mut doc_x_arr = [0.0f64; 4];
        _mm256_storeu_pd(doc_x_arr.as_mut_ptr(), v_doc_x);
        for k in 0..4 {
            let shift_x = sx_arr[k];
            let shift_y = sy_arr[k];
            if shift_x == 0.0 && shift_y == 0.0 {
                continue;
            }
            let sample_x = (doc_x_arr[k] - shift_x - p.src_origin_x_f) * p.inv_step;
            let sample_y = (p.document_y - shift_y - p.src_origin_y_f) * p.inv_step;
            if sample_x < -1.0 || sample_y < -1.0 || sample_x > p.width_f || sample_y > p.height_f {
                continue;
            }
            let x0 = sample_x.floor();
            let y0 = sample_y.floor();
            let fx = (sample_x - x0) as f32;
            let fy = (sample_y - y0) as f32;
            let x0i = (x0 as i64).clamp(0, src_w_max) as usize;
            let y0i = (y0 as i64).clamp(0, src_h_max) as usize;
            let x1i = (x0 as i64 + 1).clamp(0, src_w_max) as usize;
            let y1i = (y0 as i64 + 1).clamp(0, src_h_max) as usize;
            let p00 = _mm_loadu_ps(src_ptr.add((y0i * src_w + x0i) * 4));
            let p10 = _mm_loadu_ps(src_ptr.add((y0i * src_w + x1i) * 4));
            let p01 = _mm_loadu_ps(src_ptr.add((y1i * src_w + x0i) * 4));
            let p11 = _mm_loadu_ps(src_ptr.add((y1i * src_w + x1i) * 4));
            let vfx = _mm_set1_ps(fx);
            let vfy = _mm_set1_ps(fy);
            let top = _mm_fmadd_ps(_mm_sub_ps(p10, p00), vfx, p00);
            let bot = _mm_fmadd_ps(_mm_sub_ps(p11, p01), vfx, p01);
            let res = _mm_fmadd_ps(_mm_sub_ps(bot, top), vfy, top);
            _mm_storeu_ps(dst_ptr.add((x + k) * 4), res);
        }
        x += 4;
    }

    if x < x_hi {
        let mut tail = *p;
        tail.x_lo = x;
        liquify_row_unclipped_scalar(dst_row, src_pixels, row_pts, &tail);
    }
}

fn liquify_row_unclipped_scalar(
    dst_row: &mut [f32],
    src_pixels: &[f32],
    row_pts: &[(f64, f64, f64)],
    p: &LiquifyRowParams,
) {
    for x in p.x_lo..p.x_hi {
        let document_x = p.origin_x_f + x as f64 * p.step_f;
        let mut shift_x = 0.0f64;
        let mut shift_y = 0.0f64;
        for &(px, dy, dy2) in row_pts {
            let dx = document_x - px;
            let d2 = dx * dx + dy2;
            if d2 >= p.r2 {
                continue;
            }
            let distance = d2.sqrt();
            let t = 1.0 - distance * p.inv_r;
            let falloff = t * t * (3.0 - 2.0 * t);
            match p.mode {
                2 => {
                    let angle = p.clamped_strength * falloff;
                    let (sin, cos) = libm::sincos(angle);
                    let rotated_x = dx * cos - dy * sin;
                    let rotated_y = dx * sin + dy * cos;
                    shift_x += dx - rotated_x;
                    shift_y += dy - rotated_y;
                }
                1 => {
                    let scale = p.clamped_strength * falloff;
                    shift_x -= dx * scale;
                    shift_y -= dy * scale;
                }
                _ => {
                    shift_x += p.push_x * falloff;
                    shift_y += p.push_y * falloff;
                }
            }
        }
        if shift_x == 0.0 && shift_y == 0.0 {
            continue;
        }
        let sample_x = (document_x - shift_x - p.src_origin_x_f) * p.inv_step;
        let sample_y = (p.document_y - shift_y - p.src_origin_y_f) * p.inv_step;
        if sample_x < -1.0 || sample_y < -1.0 || sample_x > p.width_f || sample_y > p.height_f {
            continue;
        }
        let out = sample_bilinear_rgba(src_pixels, p.src_w, p.src_h, sample_x, sample_y);
        let di = x * 4;
        dst_row[di..di + 4].copy_from_slice(&out);
    }
}

/// Evaluates an unclipped liquify row (`x_lo..x_hi`) using AVX2+FMA when available.
pub fn liquify_row_unclipped(
    dst_row: &mut [f32],
    src_pixels: &[f32],
    row_pts: &[(f64, f64, f64)],
    p: &LiquifyRowParams,
) {
    debug_assert!(p.x_hi * 4 <= dst_row.len());
    debug_assert!(p.src_w * p.src_h * 4 <= src_pixels.len());
    #[cfg(target_arch = "x86_64")]
    {
        if has_avx2_fma() {
            // SAFETY: runtime AVX2+FMA check passed; bounds checked by caller and assertions.
            unsafe {
                liquify_row_unclipped_avx2(dst_row, src_pixels, row_pts, p);
            }
            return;
        }
    }
    liquify_row_unclipped_scalar(dst_row, src_pixels, row_pts, p);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn linear_gradient_mask_span_avx2(span: &mut [f32], t_start: f64, dt: f64, invert: bool) {
    use std::arch::x86_64::*;

    let pixels = span.len() / 4;
    let ptr = span.as_mut_ptr();
    let v_zero = _mm256_setzero_pd();
    let v_one = _mm256_set1_pd(1.0);
    let v_two = _mm256_set1_pd(2.0);
    let v_three = _mm256_set1_pd(3.0);
    let v_t_start = _mm256_set1_pd(t_start);
    let v_dt = _mm256_set1_pd(dt);
    let v_lanes = _mm256_setr_pd(0.0, 1.0, 2.0, 3.0);

    let mut x = 0usize;
    while x + 4 <= pixels {
        let v_x = _mm256_add_pd(_mm256_set1_pd(x as f64), v_lanes);
        let v_t_raw = _mm256_fmadd_pd(v_x, v_dt, v_t_start);
        let v_t = _mm256_min_pd(_mm256_max_pd(v_t_raw, v_zero), v_one);
        let v_s = _mm256_mul_pd(
            _mm256_mul_pd(v_t, v_t),
            _mm256_fnmadd_pd(v_two, v_t, v_three),
        );
        let v_alpha_d = if invert {
            v_s
        } else {
            _mm256_sub_pd(v_one, v_s)
        };
        let v_a4 = _mm256_cvtpd_ps(v_alpha_d);
        let a0 = _mm_shuffle_ps(v_a4, v_a4, 0x00);
        let a1 = _mm_shuffle_ps(v_a4, v_a4, 0x55);
        let a2 = _mm_shuffle_ps(v_a4, v_a4, 0xAA);
        let a3 = _mm_shuffle_ps(v_a4, v_a4, 0xFF);
        let mul01 = _mm256_set_m128(a1, a0);
        let mul23 = _mm256_set_m128(a3, a2);
        let p01 = _mm256_loadu_ps(ptr.add(x * 4));
        let p23 = _mm256_loadu_ps(ptr.add(x * 4 + 8));
        _mm256_storeu_ps(ptr.add(x * 4), _mm256_mul_ps(p01, mul01));
        _mm256_storeu_ps(ptr.add(x * 4 + 8), _mm256_mul_ps(p23, mul23));
        x += 4;
    }
    if x < pixels {
        linear_gradient_mask_span_scalar(&mut span[x * 4..], t_start + x as f64 * dt, dt, invert);
    }
}

fn linear_gradient_mask_span_scalar(span: &mut [f32], t_start: f64, dt: f64, invert: bool) {
    let pixels = span.len() / 4;
    for x in 0..pixels {
        let t = (t_start + x as f64 * dt).clamp(0.0, 1.0);
        let s = t * t * (3.0 - 2.0 * t);
        let base = (1.0 - s) as f32;
        let alpha = if invert { 1.0 - base } else { base }.clamp(0.0, 1.0);
        let p = &mut span[x * 4..x * 4 + 4];
        p[0] *= alpha;
        p[1] *= alpha;
        p[2] *= alpha;
        p[3] *= alpha;
    }
}

/// Applies a smoothstep linear-gradient selection mask across an RGBA `f32` span.
pub fn linear_gradient_mask_span(span: &mut [f32], t_start: f64, dt: f64, invert: bool) {
    debug_assert_eq!(span.len() % 4, 0);
    #[cfg(target_arch = "x86_64")]
    {
        if span.len() >= 16 && has_avx2_fma() {
            // SAFETY: runtime AVX2+FMA check passed; span length is a multiple of 4.
            unsafe {
                linear_gradient_mask_span_avx2(span, t_start, dt, invert);
            }
            return;
        }
    }
    linear_gradient_mask_span_scalar(span, t_start, dt, invert);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn radial_gradient_mask_span_avx2(
    span: &mut [f32],
    nx_start: f64,
    inv_a: f64,
    ny2: f64,
    inner: f64,
    inner_sq: f64,
    inv_f: f64,
    invert: bool,
) {
    use std::arch::x86_64::*;

    let pixels = span.len() / 4;
    let ptr = span.as_mut_ptr();
    let v_zero = _mm256_setzero_pd();
    let v_one = _mm256_set1_pd(1.0);
    let v_two = _mm256_set1_pd(2.0);
    let v_three = _mm256_set1_pd(3.0);
    let v_nx_start = _mm256_set1_pd(nx_start);
    let v_inv_a = _mm256_set1_pd(inv_a);
    let v_ny2 = _mm256_set1_pd(ny2);
    let v_inner = _mm256_set1_pd(inner);
    let v_inner_sq = _mm256_set1_pd(inner_sq);
    let v_inv_f = _mm256_set1_pd(inv_f);
    let v_lanes = _mm256_setr_pd(0.0, 1.0, 2.0, 3.0);
    let hard_edge = inv_f == 0.0;

    let mut x = 0usize;
    while x + 4 <= pixels {
        let v_x = _mm256_add_pd(_mm256_set1_pd(x as f64), v_lanes);
        let v_nx = _mm256_fmadd_pd(v_x, v_inv_a, v_nx_start);
        let v_d2 = _mm256_fmadd_pd(v_nx, v_nx, v_ny2);
        let v_base = if hard_edge {
            _mm256_and_pd(_mm256_cmp_pd(v_d2, v_inner_sq, _CMP_LE_OQ), v_one)
        } else {
            let v_d = _mm256_sqrt_pd(v_d2);
            let v_u_raw = _mm256_mul_pd(_mm256_sub_pd(v_d, v_inner), v_inv_f);
            let v_u = _mm256_min_pd(_mm256_max_pd(v_u_raw, v_zero), v_one);
            let v_s = _mm256_mul_pd(
                _mm256_mul_pd(v_u, v_u),
                _mm256_fnmadd_pd(v_two, v_u, v_three),
            );
            _mm256_sub_pd(v_one, v_s)
        };
        let v_alpha_d = if invert {
            _mm256_sub_pd(v_one, v_base)
        } else {
            v_base
        };
        let v_a4 = _mm256_cvtpd_ps(v_alpha_d);
        let a0 = _mm_shuffle_ps(v_a4, v_a4, 0x00);
        let a1 = _mm_shuffle_ps(v_a4, v_a4, 0x55);
        let a2 = _mm_shuffle_ps(v_a4, v_a4, 0xAA);
        let a3 = _mm_shuffle_ps(v_a4, v_a4, 0xFF);
        let mul01 = _mm256_set_m128(a1, a0);
        let mul23 = _mm256_set_m128(a3, a2);
        let p01 = _mm256_loadu_ps(ptr.add(x * 4));
        let p23 = _mm256_loadu_ps(ptr.add(x * 4 + 8));
        _mm256_storeu_ps(ptr.add(x * 4), _mm256_mul_ps(p01, mul01));
        _mm256_storeu_ps(ptr.add(x * 4 + 8), _mm256_mul_ps(p23, mul23));
        x += 4;
    }
    if x < pixels {
        radial_gradient_mask_span_scalar(
            &mut span[x * 4..],
            nx_start + x as f64 * inv_a,
            inv_a,
            ny2,
            inner,
            inner_sq,
            inv_f,
            invert,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn radial_gradient_mask_span_scalar(
    span: &mut [f32],
    nx_start: f64,
    inv_a: f64,
    ny2: f64,
    inner: f64,
    inner_sq: f64,
    inv_f: f64,
    invert: bool,
) {
    let pixels = span.len() / 4;
    for x in 0..pixels {
        let nx = nx_start + x as f64 * inv_a;
        let d2 = nx * nx + ny2;
        let base = if d2 <= inner_sq {
            1.0f32
        } else if d2 >= 1.0 {
            0.0f32
        } else {
            let d = d2.sqrt();
            let u = ((d - inner) * inv_f).clamp(0.0, 1.0);
            (1.0 - u * u * (3.0 - 2.0 * u)) as f32
        };
        let alpha = if invert { 1.0 - base } else { base }.clamp(0.0, 1.0);
        let p = &mut span[x * 4..x * 4 + 4];
        p[0] *= alpha;
        p[1] *= alpha;
        p[2] *= alpha;
        p[3] *= alpha;
    }
}

/// Applies a smoothstep radial-gradient selection mask across an RGBA `f32` span.
#[allow(clippy::too_many_arguments)]
pub fn radial_gradient_mask_span(
    span: &mut [f32],
    nx_start: f64,
    inv_a: f64,
    ny2: f64,
    inner: f64,
    inner_sq: f64,
    inv_f: f64,
    invert: bool,
) {
    debug_assert_eq!(span.len() % 4, 0);
    #[cfg(target_arch = "x86_64")]
    {
        if span.len() >= 16 && has_avx2_fma() {
            // SAFETY: runtime AVX2+FMA check passed; span length is a multiple of 4.
            unsafe {
                radial_gradient_mask_span_avx2(
                    span, nx_start, inv_a, ny2, inner, inner_sq, inv_f, invert,
                );
            }
            return;
        }
    }
    radial_gradient_mask_span_scalar(span, nx_start, inv_a, ny2, inner, inner_sq, inv_f, invert);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn rgba8_to_premul_f32_row_avx2(src: &[u8], dst: &mut [f32]) {
    use std::arch::x86_64::*;

    let pixels = src.len() / 4;
    let s_ptr = src.as_ptr();
    let d_ptr = dst.as_mut_ptr();
    let v_inv255 = _mm256_set1_ps(1.0 / 255.0);
    let mut i = 0usize;
    while i + 4 <= pixels {
        let raw = _mm_loadu_si128(s_ptr.add(i * 4) as *const __m128i);
        let lo_i32 = _mm256_cvtepu8_epi32(raw);
        let hi_i32 = _mm256_cvtepu8_epi32(_mm_srli_si128(raw, 8));
        let lo_f = _mm256_mul_ps(_mm256_cvtepi32_ps(lo_i32), v_inv255);
        let hi_f = _mm256_mul_ps(_mm256_cvtepi32_ps(hi_i32), v_inv255);
        let lo_a = _mm256_shuffle_ps(lo_f, lo_f, 0xFF);
        let hi_a = _mm256_shuffle_ps(hi_f, hi_f, 0xFF);
        let lo_out = _mm256_blend_ps(_mm256_mul_ps(lo_f, lo_a), lo_f, 0x88);
        let hi_out = _mm256_blend_ps(_mm256_mul_ps(hi_f, hi_a), hi_f, 0x88);
        _mm256_storeu_ps(d_ptr.add(i * 4), lo_out);
        _mm256_storeu_ps(d_ptr.add(i * 4 + 8), hi_out);
        i += 4;
    }
    if i < pixels {
        rgba8_to_premul_f32_row_scalar(&src[i * 4..], &mut dst[i * 4..]);
    }
}

fn rgba8_to_premul_f32_row_scalar(src: &[u8], dst: &mut [f32]) {
    const INV255: f32 = 1.0 / 255.0;
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a_u8 = s[3];
        if a_u8 == 255 {
            d[0] = f32::from(s[0]) * INV255;
            d[1] = f32::from(s[1]) * INV255;
            d[2] = f32::from(s[2]) * INV255;
            d[3] = 1.0;
        } else {
            let a = f32::from(a_u8) * INV255;
            let k = a * INV255;
            d[0] = f32::from(s[0]) * k;
            d[1] = f32::from(s[1]) * k;
            d[2] = f32::from(s[2]) * k;
            d[3] = a;
        }
    }
}

/// Converts straight RGBA8 bytes into premultiplied linear-scale `f32` RGBA (`0.0..=1.0`).
pub fn rgba8_to_premul_f32_row(src: &[u8], dst: &mut [f32]) {
    debug_assert_eq!(src.len(), dst.len());
    debug_assert_eq!(src.len() % 4, 0);
    #[cfg(target_arch = "x86_64")]
    {
        if src.len() >= 16 && has_avx2_fma() {
            // SAFETY: runtime AVX2+FMA check passed; lengths match and are multiples of 4.
            unsafe {
                rgba8_to_premul_f32_row_avx2(src, dst);
            }
            return;
        }
    }
    rgba8_to_premul_f32_row_scalar(src, dst);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn premul_f32_to_rgba8_row_avx2(src: &[f32], dst: &mut [u8]) {
    use std::arch::x86_64::*;

    let pixels = src.len() / 4;
    let s_ptr = src.as_ptr();
    let d_ptr = dst.as_mut_ptr();
    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_255 = _mm256_set1_ps(255.0);
    let v_half = _mm256_set1_ps(0.5);
    let mut i = 0usize;
    while i + 4 <= pixels {
        let p01 = _mm256_loadu_ps(s_ptr.add(i * 4));
        let p23 = _mm256_loadu_ps(s_ptr.add(i * 4 + 8));

        let a01 = _mm256_shuffle_ps(p01, p01, 0xFF);
        let a23 = _mm256_shuffle_ps(p23, p23, 0xFF);

        // inv_a = if a >= 1.0 { 1.0 } else if a > 0.0 { 1.0 / a } else { 0.0 }
        let safe_a01 = _mm256_max_ps(a01, _mm256_set1_ps(1e-30));
        let safe_a23 = _mm256_max_ps(a23, _mm256_set1_ps(1e-30));
        let inv01 = _mm256_and_ps(
            _mm256_cmp_ps(a01, v_zero, _CMP_GT_OQ),
            _mm256_blendv_ps(
                _mm256_div_ps(v_one, safe_a01),
                v_one,
                _mm256_cmp_ps(a01, v_one, _CMP_GE_OQ),
            ),
        );
        let inv23 = _mm256_and_ps(
            _mm256_cmp_ps(a23, v_zero, _CMP_GT_OQ),
            _mm256_blendv_ps(
                _mm256_div_ps(v_one, safe_a23),
                v_one,
                _mm256_cmp_ps(a23, v_one, _CMP_GE_OQ),
            ),
        );

        let straight01 = _mm256_blend_ps(_mm256_mul_ps(p01, inv01), a01, 0x88);
        let straight23 = _mm256_blend_ps(_mm256_mul_ps(p23, inv23), a23, 0x88);

        let clamped01 = _mm256_min_ps(_mm256_max_ps(straight01, v_zero), v_one);
        let clamped23 = _mm256_min_ps(_mm256_max_ps(straight23, v_zero), v_one);

        let q01 = _mm256_cvttps_epi32(_mm256_fmadd_ps(clamped01, v_255, v_half));
        let q23 = _mm256_cvttps_epi32(_mm256_fmadd_ps(clamped23, v_255, v_half));

        let q0 = _mm256_castsi256_si128(q01);
        let q1 = _mm256_extracti128_si256(q01, 1);
        let q2 = _mm256_castsi256_si128(q23);
        let q3 = _mm256_extracti128_si256(q23, 1);
        let p16_01 = _mm_packus_epi32(q0, q1);
        let p16_23 = _mm_packus_epi32(q2, q3);
        let p8 = _mm_packus_epi16(p16_01, p16_23);
        _mm_storeu_si128(d_ptr.add(i * 4) as *mut __m128i, p8);
        i += 4;
    }
    if i < pixels {
        premul_f32_to_rgba8_row_scalar(&src[i * 4..], &mut dst[i * 4..]);
    }
}

fn premul_f32_to_rgba8_row_scalar(src: &[f32], dst: &mut [u8]) {
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = s[3];
        if a >= 1.0 {
            d[0] = (s[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            d[1] = (s[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            d[2] = (s[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            d[3] = 255;
        } else if a > 0.0 {
            let inv_a = 1.0 / a;
            d[0] = ((s[0] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            d[1] = ((s[1] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            d[2] = ((s[2] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            d[3] = (a * 255.0 + 0.5) as u8;
        } else {
            d[0] = 0;
            d[1] = 0;
            d[2] = 0;
            d[3] = 0;
        }
    }
}

/// Converts premultiplied `f32` RGBA (`0.0..=1.0`) back into straight RGBA8 bytes.
pub fn premul_f32_to_rgba8_row(src: &[f32], dst: &mut [u8]) {
    debug_assert_eq!(src.len(), dst.len());
    debug_assert_eq!(src.len() % 4, 0);
    #[cfg(target_arch = "x86_64")]
    {
        if src.len() >= 16 && has_avx2_fma() {
            // SAFETY: runtime AVX2+FMA check passed; lengths match and are multiples of 4.
            unsafe {
                premul_f32_to_rgba8_row_avx2(src, dst);
            }
            return;
        }
    }
    premul_f32_to_rgba8_row_scalar(src, dst);
}

/// Applies EXIF orientation `2..=8` to a horizontal output band (`y_start..y_start+band_rows`)
/// of an RGBA8 image using SSE2 4×4 transpose / 4-pixel reverse when on `x86_64`.
#[allow(clippy::too_many_arguments)]
pub fn orient_rgba8_band(
    rgba: &[u8],
    w: usize,
    h: usize,
    out_w: usize,
    orientation: u8,
    y_start: usize,
    band_rows: usize,
    dst_band: &mut [u8],
) {
    debug_assert_eq!(rgba.len(), w * h * 4);
    debug_assert_eq!(dst_band.len(), band_rows * out_w * 4);
    let dst_row_bytes = out_w * 4;
    let src_row_bytes = w * 4;

    match orientation {
        2 | 3 => {
            let flip_y = orientation == 3;
            for ry in 0..band_rows {
                let sy = if flip_y {
                    h - 1 - (y_start + ry)
                } else {
                    y_start + ry
                };
                let src_row = &rgba[sy * src_row_bytes..(sy + 1) * src_row_bytes];
                let dst_row = &mut dst_band[ry * dst_row_bytes..(ry + 1) * dst_row_bytes];
                let mut x = 0usize;
                #[cfg(target_arch = "x86_64")]
                {
                    use std::arch::x86_64::*;
                    // SAFETY: SSE2 is baseline on x86_64; bounds checked by `x + 4 <= w`.
                    unsafe {
                        let s_ptr = src_row.as_ptr();
                        let d_ptr = dst_row.as_mut_ptr();
                        while x + 4 <= w {
                            let sx = w - x - 4;
                            let v = _mm_loadu_si128(s_ptr.add(sx * 4) as *const __m128i);
                            let rev = _mm_shuffle_epi32(v, 0x1B);
                            _mm_storeu_si128(d_ptr.add(x * 4) as *mut __m128i, rev);
                            x += 4;
                        }
                    }
                }
                while x < w {
                    let sx = w - 1 - x;
                    dst_row[x * 4..x * 4 + 4].copy_from_slice(&src_row[sx * 4..sx * 4 + 4]);
                    x += 1;
                }
            }
        }
        4 => {
            for ry in 0..band_rows {
                let sy = h - 1 - (y_start + ry);
                let src_row = &rgba[sy * src_row_bytes..(sy + 1) * src_row_bytes];
                let dst_row = &mut dst_band[ry * dst_row_bytes..(ry + 1) * dst_row_bytes];
                dst_row.copy_from_slice(src_row);
            }
        }
        5..=8 => {
            let flip_sy = orientation == 6 || orientation == 7;
            let flip_sx = orientation == 7 || orientation == 8;
            #[cfg(target_arch = "x86_64")]
            {
                use std::arch::x86_64::*;
                const TILE: usize = 32;
                let s_ptr = rgba.as_ptr();
                let d_ptr = dst_band.as_mut_ptr();
                let mut ty = 0usize;
                while ty + 4 <= band_rows {
                    let bh = ((band_rows - ty) & !3).min(TILE);
                    let mut tx = 0usize;
                    while tx + 4 <= out_w {
                        let bw = ((out_w - tx) & !3).min(TILE);
                        let mut ly = 0usize;
                        while ly < bh {
                            let y_abs = y_start + ty + ly;
                            let sx_base = if flip_sx { w - 4 - y_abs } else { y_abs };
                            let mut lx = 0usize;
                            while lx < bw {
                                let sy0 = if flip_sy { h - 1 - (tx + lx) } else { tx + lx };
                                let sy1 = if flip_sy {
                                    h - 2 - (tx + lx)
                                } else {
                                    tx + lx + 1
                                };
                                let sy2 = if flip_sy {
                                    h - 3 - (tx + lx)
                                } else {
                                    tx + lx + 2
                                };
                                let sy3 = if flip_sy {
                                    h - 4 - (tx + lx)
                                } else {
                                    tx + lx + 3
                                };
                                // SAFETY: SSE2 is baseline on x86_64; all 4x4 block coords are in bounds.
                                unsafe {
                                    let mut r0 = _mm_loadu_si128(
                                        s_ptr.add((sy0 * w + sx_base) * 4) as *const __m128i,
                                    );
                                    let mut r1 = _mm_loadu_si128(
                                        s_ptr.add((sy1 * w + sx_base) * 4) as *const __m128i,
                                    );
                                    let mut r2 = _mm_loadu_si128(
                                        s_ptr.add((sy2 * w + sx_base) * 4) as *const __m128i,
                                    );
                                    let mut r3 = _mm_loadu_si128(
                                        s_ptr.add((sy3 * w + sx_base) * 4) as *const __m128i,
                                    );
                                    if flip_sx {
                                        r0 = _mm_shuffle_epi32(r0, 0x1B);
                                        r1 = _mm_shuffle_epi32(r1, 0x1B);
                                        r2 = _mm_shuffle_epi32(r2, 0x1B);
                                        r3 = _mm_shuffle_epi32(r3, 0x1B);
                                    }
                                    let f0 = _mm_castsi128_ps(r0);
                                    let f1 = _mm_castsi128_ps(r1);
                                    let f2 = _mm_castsi128_ps(r2);
                                    let f3 = _mm_castsi128_ps(r3);
                                    let t0 = _mm_unpacklo_ps(f0, f1);
                                    let t1 = _mm_unpackhi_ps(f0, f1);
                                    let t2 = _mm_unpacklo_ps(f2, f3);
                                    let t3 = _mm_unpackhi_ps(f2, f3);
                                    let c0 = _mm_castps_si128(_mm_movelh_ps(t0, t2));
                                    let c1 = _mm_castps_si128(_mm_movehl_ps(t2, t0));
                                    let c2 = _mm_castps_si128(_mm_movelh_ps(t1, t3));
                                    let c3 = _mm_castps_si128(_mm_movehl_ps(t3, t1));
                                    let dx = tx + lx;
                                    let dy = ty + ly;
                                    _mm_storeu_si128(
                                        d_ptr.add((dy * out_w + dx) * 4) as *mut __m128i,
                                        c0,
                                    );
                                    _mm_storeu_si128(
                                        d_ptr.add(((dy + 1) * out_w + dx) * 4) as *mut __m128i,
                                        c1,
                                    );
                                    _mm_storeu_si128(
                                        d_ptr.add(((dy + 2) * out_w + dx) * 4) as *mut __m128i,
                                        c2,
                                    );
                                    _mm_storeu_si128(
                                        d_ptr.add(((dy + 3) * out_w + dx) * 4) as *mut __m128i,
                                        c3,
                                    );
                                }
                                lx += 4;
                            }
                            ly += 4;
                        }
                        tx += bw;
                    }
                    // Right edge columns (out_w % 4)
                    for ly in 0..bh {
                        let y_abs = y_start + ty + ly;
                        let sx = if flip_sx { w - 1 - y_abs } else { y_abs };
                        for x in (out_w & !3)..out_w {
                            let sy = if flip_sy { h - 1 - x } else { x };
                            let d_off = ((ty + ly) * out_w + x) * 4;
                            let s_off = (sy * w + sx) * 4;
                            dst_band[d_off..d_off + 4].copy_from_slice(&rgba[s_off..s_off + 4]);
                        }
                    }
                    ty += bh;
                }
                // Bottom edge rows (band_rows % 4)
                for ry in (band_rows & !3)..band_rows {
                    let y_abs = y_start + ry;
                    let sx = if flip_sx { w - 1 - y_abs } else { y_abs };
                    for x in 0..out_w {
                        let sy = if flip_sy { h - 1 - x } else { x };
                        let d_off = (ry * out_w + x) * 4;
                        let s_off = (sy * w + sx) * 4;
                        dst_band[d_off..d_off + 4].copy_from_slice(&rgba[s_off..s_off + 4]);
                    }
                }
                return;
            }
            #[allow(unreachable_code)]
            for ry in 0..band_rows {
                let y_abs = y_start + ry;
                let sx = if flip_sx { w - 1 - y_abs } else { y_abs };
                for x in 0..out_w {
                    let sy = if flip_sy { h - 1 - x } else { x };
                    let d_off = (ry * out_w + x) * 4;
                    let s_off = (sy * w + sx) * 4;
                    dst_band[d_off..d_off + 4].copy_from_slice(&rgba[s_off..s_off + 4]);
                }
            }
        }
        _ => {}
    }
}

/// Exact RGB sum of squared differences over two RGBA8 slices (ignoring alpha).
/// 100% bit-exact with scalar `u64` accumulation.
pub(crate) fn rgb_ssd_u8_row(a: &[u8], b: &[u8]) -> u64 {
    let px_count = a.len().min(b.len()) / 4;
    if px_count == 0 {
        return 0;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if px_count >= 8 && std::is_x86_feature_detected!("avx2") {
            return unsafe { rgb_ssd_u8_row_avx2(a, b, px_count) };
        }
        if px_count >= 4 {
            return unsafe { rgb_ssd_u8_row_sse2(a, b, px_count) };
        }
    }
    rgb_ssd_u8_row_scalar(a, b, px_count)
}

#[inline]
fn rgb_ssd_u8_row_scalar(a: &[u8], b: &[u8], px_count: usize) -> u64 {
    let mut sum = 0u64;
    for i in 0..px_count {
        let o = i * 4;
        let dr = i64::from(a[o]) - i64::from(b[o]);
        let dg = i64::from(a[o + 1]) - i64::from(b[o + 1]);
        let db = i64::from(a[o + 2]) - i64::from(b[o + 2]);
        sum += (dr * dr + dg * dg + db * db) as u64;
    }
    sum
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn rgb_ssd_u8_row_avx2(a: &[u8], b: &[u8], px_count: usize) -> u64 {
    use std::arch::x86_64::*;
    let zero = _mm256_setzero_si256();
    let rgb_mask = _mm256_set1_epi32(0x00FF_FFFFu32 as i32);
    let mut total = 0u64;
    let mut i = 0usize;
    let a_ptr = a.as_ptr();
    let b_ptr = b.as_ptr();
    // Chunk by 1024 iterations (8192 pixels) so 32-bit lane accumulators never overflow i32.
    while i + 8 <= px_count {
        let chunk_end = (i + 8192).min(px_count & !7);
        let mut acc32 = _mm256_setzero_si256();
        while i < chunk_end {
            let va = _mm256_and_si256(
                _mm256_loadu_si256(a_ptr.add(i * 4) as *const __m256i),
                rgb_mask,
            );
            let vb = _mm256_and_si256(
                _mm256_loadu_si256(b_ptr.add(i * 4) as *const __m256i),
                rgb_mask,
            );
            let diff = _mm256_sub_epi8(_mm256_max_epu8(va, vb), _mm256_min_epu8(va, vb));
            let lo = _mm256_unpacklo_epi8(diff, zero);
            let hi = _mm256_unpackhi_epi8(diff, zero);
            let sq_lo = _mm256_madd_epi16(lo, lo);
            let sq_hi = _mm256_madd_epi16(hi, hi);
            acc32 = _mm256_add_epi32(acc32, _mm256_add_epi32(sq_lo, sq_hi));
            i += 8;
        }
        let mut lanes = [0u32; 8];
        _mm256_storeu_si256(lanes.as_mut_ptr() as *mut __m256i, acc32);
        for &v in &lanes {
            total += u64::from(v);
        }
    }
    if i < px_count {
        total += rgb_ssd_u8_row_scalar(&a[i * 4..], &b[i * 4..], px_count - i);
    }
    total
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn rgb_ssd_u8_row_sse2(a: &[u8], b: &[u8], px_count: usize) -> u64 {
    use std::arch::x86_64::*;
    let zero = _mm_setzero_si128();
    let rgb_mask = _mm_set1_epi32(0x00FF_FFFFu32 as i32);
    let mut total = 0u64;
    let mut i = 0usize;
    let a_ptr = a.as_ptr();
    let b_ptr = b.as_ptr();
    while i + 4 <= px_count {
        let chunk_end = (i + 4096).min(px_count & !3);
        let mut acc32 = _mm_setzero_si128();
        while i < chunk_end {
            let va = _mm_and_si128(
                _mm_loadu_si128(a_ptr.add(i * 4) as *const __m128i),
                rgb_mask,
            );
            let vb = _mm_and_si128(
                _mm_loadu_si128(b_ptr.add(i * 4) as *const __m128i),
                rgb_mask,
            );
            let diff = _mm_sub_epi8(_mm_max_epu8(va, vb), _mm_min_epu8(va, vb));
            let lo = _mm_unpacklo_epi8(diff, zero);
            let hi = _mm_unpackhi_epi8(diff, zero);
            let sq_lo = _mm_madd_epi16(lo, lo);
            let sq_hi = _mm_madd_epi16(hi, hi);
            acc32 = _mm_add_epi32(acc32, _mm_add_epi32(sq_lo, sq_hi));
            i += 4;
        }
        let mut lanes = [0u32; 4];
        _mm_storeu_si128(lanes.as_mut_ptr() as *mut __m128i, acc32);
        for &v in &lanes {
            total += u64::from(v);
        }
    }
    if i < px_count {
        total += rgb_ssd_u8_row_scalar(&a[i * 4..], &b[i * 4..], px_count - i);
    }
    total
}

/// Bilinear RGBA8 affine interior span sampler (100% bit-exact with 16.16 fixed-point u64 math).
/// Caller guarantees every pixel in `dst_row` maps to `0 <= x0 < sw - 1` and `0 <= y0 < sh - 1`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sample_affine_rgba8_interior_span(
    src: &[u8],
    sw: usize,
    dst_row: &mut [u8],
    sx_fixed: i64,
    sy_fixed: i64,
    sx_step: i64,
    sy_step: i64,
) {
    let count = dst_row.len() / 4;
    if count == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::is_x86_feature_detected!("avx2") {
            unsafe {
                sample_affine_rgba8_interior_span_avx2(
                    src, sw, dst_row, count, sx_fixed, sy_fixed, sx_step, sy_step,
                );
            }
            return;
        }
        unsafe {
            sample_affine_rgba8_interior_span_sse2(
                src, sw, dst_row, count, sx_fixed, sy_fixed, sx_step, sy_step,
            );
        }
        return;
    }
    #[allow(unreachable_code)]
    sample_affine_rgba8_interior_span_scalar(
        src, sw, dst_row, count, sx_fixed, sy_fixed, sx_step, sy_step,
    );
}

#[allow(clippy::too_many_arguments)]
fn sample_affine_rgba8_interior_span_scalar(
    src: &[u8],
    sw: usize,
    dst_row: &mut [u8],
    count: usize,
    mut sx_fixed: i64,
    mut sy_fixed: i64,
    sx_step: i64,
    sy_step: i64,
) {
    let row_stride = sw * 4;
    for i in 0..count {
        let x0 = (sx_fixed >> 16) as usize;
        let y0 = (sy_fixed >> 16) as usize;
        let fx = (sx_fixed & 0xffff) as u32;
        let fy = (sy_fixed & 0xffff) as u64;
        let inv_fx = 65536 - fx;
        let inv_fy = 65536 - fy;
        let i00 = y0 * row_stride + x0 * 4;
        let i01 = i00 + row_stride;
        let dst = &mut dst_row[i * 4..i * 4 + 4];
        for c in 0..4 {
            let top = u32::from(src[i00 + c]) * inv_fx + u32::from(src[i00 + 4 + c]) * fx;
            let bot = u32::from(src[i01 + c]) * inv_fx + u32::from(src[i01 + 4 + c]) * fx;
            let acc = u64::from(top) * inv_fy + u64::from(bot) * fy;
            dst[c] = ((acc + (1u64 << 31)) >> 32) as u8;
        }
        sx_fixed = sx_fixed.wrapping_add(sx_step);
        sy_fixed = sy_fixed.wrapping_add(sy_step);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn sample_affine_rgba8_interior_span_avx2(
    src: &[u8],
    sw: usize,
    dst_row: &mut [u8],
    count: usize,
    mut sx_fixed: i64,
    mut sy_fixed: i64,
    sx_step: i64,
    sy_step: i64,
) {
    use std::arch::x86_64::*;
    let row_stride = sw * 4;
    let s_ptr = src.as_ptr();
    let d_ptr = dst_row.as_mut_ptr();
    let v_half = _mm256_set1_epi64x(1i64 << 31);
    let pack_shuf = _mm_setr_epi8(0, 8, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1);

    for i in 0..count {
        let x0 = (sx_fixed >> 16) as usize;
        let y0 = (sy_fixed >> 16) as usize;
        let fx = (sx_fixed & 0xffff) as i32;
        let fy = sy_fixed & 0xffff;
        let inv_fx = 65536 - fx;
        let inv_fy = 65536 - fy;

        let i00 = y0 * row_stride + x0 * 4;
        let i01 = i00 + row_stride;

        // Load 8 bytes (p00 | p10) and 8 bytes (p01 | p11)
        let r0 = _mm_loadl_epi64(s_ptr.add(i00) as *const __m128i);
        let r1 = _mm_loadl_epi64(s_ptr.add(i01) as *const __m128i);
        // p00 in low 32 bits, p01 in next 32 bits -> 8 u32s: [p00_rgba, p01_rgba]
        let p0x_bytes = _mm_unpacklo_epi32(r0, r1);
        // p10 in low 32 bits, p11 in next 32 bits -> 8 u32s: [p10_rgba, p11_rgba]
        let p1x_bytes = _mm_unpacklo_epi32(_mm_srli_si128::<4>(r0), _mm_srli_si128::<4>(r1));

        let v_p0x = _mm256_cvtepu8_epi32(p0x_bytes);
        let v_p1x = _mm256_cvtepu8_epi32(p1x_bytes);
        let v_inv_fx = _mm256_set1_epi32(inv_fx);
        let v_fx = _mm256_set1_epi32(fx);

        let tb = _mm256_add_epi32(
            _mm256_mullo_epi32(v_p0x, v_inv_fx),
            _mm256_mullo_epi32(v_p1x, v_fx),
        );
        let top4 = _mm256_castsi256_si128(tb);
        let bot4 = _mm256_extracti128_si256::<1>(tb);

        let top64 = _mm256_cvtepu32_epi64(top4);
        let bot64 = _mm256_cvtepu32_epi64(bot4);
        let v_inv_fy = _mm256_set1_epi64x(inv_fy);
        let v_fy = _mm256_set1_epi64x(fy);

        let acc = _mm256_add_epi64(
            _mm256_mul_epu32(top64, v_inv_fy),
            _mm256_mul_epu32(bot64, v_fy),
        );
        let shifted = _mm256_srli_epi64::<32>(_mm256_add_epi64(acc, v_half));
        let lo128 = _mm256_castsi256_si128(shifted);
        let hi128 = _mm256_extracti128_si256::<1>(shifted);
        let rg = _mm_shuffle_epi8(lo128, pack_shuf);
        let ba = _mm_shuffle_epi8(hi128, pack_shuf);
        let rgba = _mm_unpacklo_epi16(rg, ba);
        let px = _mm_cvtsi128_si32(rgba) as u32;
        std::ptr::write_unaligned(d_ptr.add(i * 4) as *mut u32, px);

        sx_fixed = sx_fixed.wrapping_add(sx_step);
        sy_fixed = sy_fixed.wrapping_add(sy_step);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[allow(clippy::too_many_arguments)]
unsafe fn sample_affine_rgba8_interior_span_sse2(
    src: &[u8],
    sw: usize,
    dst_row: &mut [u8],
    count: usize,
    mut sx_fixed: i64,
    mut sy_fixed: i64,
    sx_step: i64,
    sy_step: i64,
) {
    use std::arch::x86_64::*;
    let row_stride = sw * 4;
    let s_ptr = src.as_ptr();
    let d_ptr = dst_row.as_mut_ptr();
    let v_half = _mm_set1_epi64x(1i64 << 31);
    let zero = _mm_setzero_si128();

    for i in 0..count {
        let x0 = (sx_fixed >> 16) as usize;
        let y0 = (sy_fixed >> 16) as usize;
        let fx = (sx_fixed & 0xffff) as u32;
        let fy = sy_fixed & 0xffff;
        let inv_fx = 65536 - fx;
        let inv_fy = 65536 - fy;

        let i00 = y0 * row_stride + x0 * 4;
        let i01 = i00 + row_stride;

        let r0 = _mm_loadl_epi64(s_ptr.add(i00) as *const __m128i);
        let r1 = _mm_loadl_epi64(s_ptr.add(i01) as *const __m128i);
        let r0_16 = _mm_unpacklo_epi8(r0, zero);
        let r1_16 = _mm_unpacklo_epi8(r1, zero);

        let p00 = _mm_unpacklo_epi16(r0_16, zero);
        let p10 = _mm_unpackhi_epi16(r0_16, zero);
        let p01 = _mm_unpacklo_epi16(r1_16, zero);
        let p11 = _mm_unpackhi_epi16(r1_16, zero);

        let mut p00_a = [0u32; 4];
        let mut p10_a = [0u32; 4];
        let mut p01_a = [0u32; 4];
        let mut p11_a = [0u32; 4];
        _mm_storeu_si128(p00_a.as_mut_ptr() as *mut __m128i, p00);
        _mm_storeu_si128(p10_a.as_mut_ptr() as *mut __m128i, p10);
        _mm_storeu_si128(p01_a.as_mut_ptr() as *mut __m128i, p01);
        _mm_storeu_si128(p11_a.as_mut_ptr() as *mut __m128i, p11);

        let top01 = _mm_set_epi64x(
            i64::from(p00_a[1] * inv_fx + p10_a[1] * fx),
            i64::from(p00_a[0] * inv_fx + p10_a[0] * fx),
        );
        let bot01 = _mm_set_epi64x(
            i64::from(p01_a[1] * inv_fx + p11_a[1] * fx),
            i64::from(p01_a[0] * inv_fx + p11_a[0] * fx),
        );
        let top23 = _mm_set_epi64x(
            i64::from(p00_a[3] * inv_fx + p10_a[3] * fx),
            i64::from(p00_a[2] * inv_fx + p10_a[2] * fx),
        );
        let bot23 = _mm_set_epi64x(
            i64::from(p01_a[3] * inv_fx + p11_a[3] * fx),
            i64::from(p01_a[2] * inv_fx + p11_a[2] * fx),
        );
        let v_inv_fy = _mm_set1_epi64x(inv_fy);
        let v_fy = _mm_set1_epi64x(fy);
        let a01 = _mm_srli_epi64::<32>(_mm_add_epi64(
            _mm_add_epi64(_mm_mul_epu32(top01, v_inv_fy), _mm_mul_epu32(bot01, v_fy)),
            v_half,
        ));
        let a23 = _mm_srli_epi64::<32>(_mm_add_epi64(
            _mm_add_epi64(_mm_mul_epu32(top23, v_inv_fy), _mm_mul_epu32(bot23, v_fy)),
            v_half,
        ));
        let out = [
            _mm_cvtsi128_si64(a01) as u8,
            _mm_cvtsi128_si64(_mm_srli_si128::<8>(a01)) as u8,
            _mm_cvtsi128_si64(a23) as u8,
            _mm_cvtsi128_si64(_mm_srli_si128::<8>(a23)) as u8,
        ];
        std::ptr::copy_nonoverlapping(out.as_ptr(), d_ptr.add(i * 4), 4);

        sx_fixed = sx_fixed.wrapping_add(sx_step);
        sy_fixed = sy_fixed.wrapping_add(sy_step);
    }
}

/// Exact `a as f32 / 255.0` LUT for `blit_rgba8_row`.
fn u8_alpha_lut() -> &'static [f32; 256] {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = i as f32 / 255.0;
        }
        t
    })
}

/// Composites an sRGB RGBA8 row onto a premultiplied linear f32 RGBA row with opacity `factor`.
/// 100% bit-exact with scalar `Buffer::blit_rgba8`.
pub(crate) fn blit_rgba8_row(
    dst_row: &mut [f32],
    src_row: &[u8],
    decode_table: &[f32; 256],
    factor: f32,
) {
    let count = (dst_row.len() / 4).min(src_row.len() / 4);
    if count == 0 {
        return;
    }
    let alpha_lut = u8_alpha_lut();
    #[cfg(target_arch = "x86_64")]
    {
        if std::is_x86_feature_detected!("avx2") {
            unsafe {
                blit_rgba8_row_avx2(dst_row, src_row, decode_table, alpha_lut, factor, count);
            }
            return;
        }
        unsafe {
            blit_rgba8_row_sse2(dst_row, src_row, decode_table, alpha_lut, factor, count);
        }
        return;
    }
    #[allow(unreachable_code)]
    blit_rgba8_row_scalar(dst_row, src_row, decode_table, alpha_lut, factor, count);
}

#[inline]
fn blit_rgba8_row_scalar(
    dst_row: &mut [f32],
    src_row: &[u8],
    decode_table: &[f32; 256],
    alpha_lut: &[f32; 256],
    factor: f32,
    count: usize,
) {
    let full_opacity = factor >= 1.0;
    for i in 0..count {
        let si = i * 4;
        let a_u8 = src_row[si + 3];
        if a_u8 == 0 {
            continue;
        }
        if a_u8 == 255 && full_opacity {
            dst_row[si] = decode_table[src_row[si] as usize];
            dst_row[si + 1] = decode_table[src_row[si + 1] as usize];
            dst_row[si + 2] = decode_table[src_row[si + 2] as usize];
            dst_row[si + 3] = 1.0;
            continue;
        }
        let alpha = alpha_lut[a_u8 as usize];
        let p0 = (decode_table[src_row[si] as usize] * alpha) * factor;
        let p1 = (decode_table[src_row[si + 1] as usize] * alpha) * factor;
        let p2 = (decode_table[src_row[si + 2] as usize] * alpha) * factor;
        let p3 = alpha * factor;
        let inv = 1.0 - p3;
        dst_row[si] = p0 + dst_row[si] * inv;
        dst_row[si + 1] = p1 + dst_row[si + 1] * inv;
        dst_row[si + 2] = p2 + dst_row[si + 2] * inv;
        dst_row[si + 3] = p3 + dst_row[si + 3] * inv;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blit_rgba8_row_avx2(
    dst_row: &mut [f32],
    src_row: &[u8],
    decode_table: &[f32; 256],
    alpha_lut: &[f32; 256],
    factor: f32,
    count: usize,
) {
    use std::arch::x86_64::*;
    let full_opacity = factor >= 1.0;
    let d_ptr = dst_row.as_mut_ptr();
    let s_ptr = src_row.as_ptr();
    let lut = decode_table.as_ptr();
    let alut = alpha_lut.as_ptr();
    let v_factor = _mm256_set1_ps(factor);
    let v_one = _mm256_set1_ps(1.0);
    let mut i = 0usize;

    if full_opacity {
        while i + 4 <= count {
            let si = i * 4;
            let a0 = *s_ptr.add(si + 3);
            let a1 = *s_ptr.add(si + 7);
            let a2 = *s_ptr.add(si + 11);
            let a3 = *s_ptr.add(si + 15);
            if (a0 & a1 & a2 & a3) == 255 {
                let v01 = _mm256_setr_ps(
                    *lut.add(*s_ptr.add(si) as usize),
                    *lut.add(*s_ptr.add(si + 1) as usize),
                    *lut.add(*s_ptr.add(si + 2) as usize),
                    1.0,
                    *lut.add(*s_ptr.add(si + 4) as usize),
                    *lut.add(*s_ptr.add(si + 5) as usize),
                    *lut.add(*s_ptr.add(si + 6) as usize),
                    1.0,
                );
                let v23 = _mm256_setr_ps(
                    *lut.add(*s_ptr.add(si + 8) as usize),
                    *lut.add(*s_ptr.add(si + 9) as usize),
                    *lut.add(*s_ptr.add(si + 10) as usize),
                    1.0,
                    *lut.add(*s_ptr.add(si + 12) as usize),
                    *lut.add(*s_ptr.add(si + 13) as usize),
                    *lut.add(*s_ptr.add(si + 14) as usize),
                    1.0,
                );
                _mm256_storeu_ps(d_ptr.add(si), v01);
                _mm256_storeu_ps(d_ptr.add(si + 8), v23);
                i += 4;
                continue;
            }
            if (a0 | a1 | a2 | a3) == 0 {
                i += 4;
                continue;
            }
            blit_rgba8_row_sse2(
                &mut dst_row[si..si + 16],
                &src_row[si..si + 16],
                decode_table,
                alpha_lut,
                factor,
                4,
            );
            i += 4;
        }
    } else {
        while i + 2 <= count {
            let si = i * 4;
            let a0 = *s_ptr.add(si + 3);
            let a1 = *s_ptr.add(si + 7);
            if (a0 | a1) == 0 {
                i += 2;
                continue;
            }
            let al0 = *alut.add(a0 as usize);
            let al1 = *alut.add(a1 as usize);
            let v_rgb = _mm256_setr_ps(
                *lut.add(*s_ptr.add(si) as usize),
                *lut.add(*s_ptr.add(si + 1) as usize),
                *lut.add(*s_ptr.add(si + 2) as usize),
                1.0,
                *lut.add(*s_ptr.add(si + 4) as usize),
                *lut.add(*s_ptr.add(si + 5) as usize),
                *lut.add(*s_ptr.add(si + 6) as usize),
                1.0,
            );
            let v_alpha = _mm256_setr_ps(al0, al0, al0, al0, al1, al1, al1, al1);
            let v_premul = _mm256_mul_ps(v_rgb, v_alpha);
            let v_p = _mm256_mul_ps(v_premul, v_factor);
            let v_p3 = _mm256_shuffle_ps::<0xFF>(v_p, v_p);
            let v_inv = _mm256_sub_ps(v_one, v_p3);
            let v_dst = _mm256_loadu_ps(d_ptr.add(si));
            let v_out = _mm256_add_ps(v_p, _mm256_mul_ps(v_dst, v_inv));
            _mm256_storeu_ps(d_ptr.add(si), v_out);
            i += 2;
        }
    }
    if i < count {
        blit_rgba8_row_scalar(
            &mut dst_row[i * 4..],
            &src_row[i * 4..],
            decode_table,
            alpha_lut,
            factor,
            count - i,
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn blit_rgba8_row_sse2(
    dst_row: &mut [f32],
    src_row: &[u8],
    decode_table: &[f32; 256],
    alpha_lut: &[f32; 256],
    factor: f32,
    count: usize,
) {
    use std::arch::x86_64::*;
    let full_opacity = factor >= 1.0;
    let d_ptr = dst_row.as_mut_ptr();
    let s_ptr = src_row.as_ptr();
    let lut = decode_table.as_ptr();
    let alut = alpha_lut.as_ptr();
    let v_factor = _mm_set1_ps(factor);
    let v_one = _mm_set1_ps(1.0);

    for i in 0..count {
        let si = i * 4;
        let a_u8 = *s_ptr.add(si + 3);
        if a_u8 == 0 {
            continue;
        }
        let v_rgb = _mm_setr_ps(
            *lut.add(*s_ptr.add(si) as usize),
            *lut.add(*s_ptr.add(si + 1) as usize),
            *lut.add(*s_ptr.add(si + 2) as usize),
            1.0,
        );
        if a_u8 == 255 && full_opacity {
            _mm_storeu_ps(d_ptr.add(si), v_rgb);
            continue;
        }
        let v_alpha = _mm_set1_ps(*alut.add(a_u8 as usize));
        let v_p = _mm_mul_ps(_mm_mul_ps(v_rgb, v_alpha), v_factor);
        let v_p3 = _mm_shuffle_ps::<0xFF>(v_p, v_p);
        let v_inv = _mm_sub_ps(v_one, v_p3);
        let v_dst = _mm_loadu_ps(d_ptr.add(si));
        _mm_storeu_ps(d_ptr.add(si), _mm_add_ps(v_p, _mm_mul_ps(v_dst, v_inv)));
    }
}

/// Composites an opaque linear RGB f32 row onto a premultiplied linear RGBA f32 row with `factor`.
/// 100% bit-exact with scalar `Buffer::blit_linear`.
pub(crate) fn blit_linear_row(dst_row: &mut [f32], src_row: &[f32], factor: f32) {
    let count = (dst_row.len() / 4).min(src_row.len() / 3);
    if count == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::is_x86_feature_detected!("avx2") {
            unsafe {
                blit_linear_row_avx2(dst_row, src_row, factor, count);
            }
            return;
        }
        unsafe {
            blit_linear_row_sse2(dst_row, src_row, factor, count);
        }
        return;
    }
    #[allow(unreachable_code)]
    blit_linear_row_scalar(dst_row, src_row, factor, count);
}

#[inline]
fn blit_linear_row_scalar(dst_row: &mut [f32], src_row: &[f32], factor: f32, count: usize) {
    if factor >= 1.0 {
        for i in 0..count {
            let si = i * 3;
            let di = i * 4;
            dst_row[di] = src_row[si];
            dst_row[di + 1] = src_row[si + 1];
            dst_row[di + 2] = src_row[si + 2];
            dst_row[di + 3] = 1.0;
        }
    } else {
        let inv = 1.0 - factor;
        for i in 0..count {
            let si = i * 3;
            let di = i * 4;
            dst_row[di] = src_row[si] * factor + dst_row[di] * inv;
            dst_row[di + 1] = src_row[si + 1] * factor + dst_row[di + 1] * inv;
            dst_row[di + 2] = src_row[si + 2] * factor + dst_row[di + 2] * inv;
            dst_row[di + 3] = factor + dst_row[di + 3] * inv;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blit_linear_row_avx2(dst_row: &mut [f32], src_row: &[f32], factor: f32, count: usize) {
    use std::arch::x86_64::*;
    let d_ptr = dst_row.as_mut_ptr();
    let s_ptr = src_row.as_ptr();
    let mut i = 0usize;
    if factor >= 1.0 {
        while i + 2 <= count {
            let si = i * 3;
            let di = i * 4;
            let v = _mm256_setr_ps(
                *s_ptr.add(si),
                *s_ptr.add(si + 1),
                *s_ptr.add(si + 2),
                1.0,
                *s_ptr.add(si + 3),
                *s_ptr.add(si + 4),
                *s_ptr.add(si + 5),
                1.0,
            );
            _mm256_storeu_ps(d_ptr.add(di), v);
            i += 2;
        }
    } else {
        let inv = 1.0 - factor;
        let v_factor = _mm256_set1_ps(factor);
        let v_inv = _mm256_set1_ps(inv);
        while i + 2 <= count {
            let si = i * 3;
            let di = i * 4;
            let v_src = _mm256_setr_ps(
                *s_ptr.add(si),
                *s_ptr.add(si + 1),
                *s_ptr.add(si + 2),
                1.0,
                *s_ptr.add(si + 3),
                *s_ptr.add(si + 4),
                *s_ptr.add(si + 5),
                1.0,
            );
            let v_dst = _mm256_loadu_ps(d_ptr.add(di));
            let v_out = _mm256_add_ps(_mm256_mul_ps(v_src, v_factor), _mm256_mul_ps(v_dst, v_inv));
            _mm256_storeu_ps(d_ptr.add(di), v_out);
            i += 2;
        }
    }
    if i < count {
        blit_linear_row_scalar(&mut dst_row[i * 4..], &src_row[i * 3..], factor, count - i);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn blit_linear_row_sse2(dst_row: &mut [f32], src_row: &[f32], factor: f32, count: usize) {
    use std::arch::x86_64::*;
    let d_ptr = dst_row.as_mut_ptr();
    let s_ptr = src_row.as_ptr();
    if factor >= 1.0 {
        for i in 0..count {
            let si = i * 3;
            let v = _mm_setr_ps(*s_ptr.add(si), *s_ptr.add(si + 1), *s_ptr.add(si + 2), 1.0);
            _mm_storeu_ps(d_ptr.add(i * 4), v);
        }
    } else {
        let inv = 1.0 - factor;
        let v_factor = _mm_set1_ps(factor);
        let v_inv = _mm_set1_ps(inv);
        for i in 0..count {
            let si = i * 3;
            let di = i * 4;
            let v_src = _mm_setr_ps(*s_ptr.add(si), *s_ptr.add(si + 1), *s_ptr.add(si + 2), 1.0);
            let v_dst = _mm_loadu_ps(d_ptr.add(di));
            _mm_storeu_ps(
                d_ptr.add(di),
                _mm_add_ps(_mm_mul_ps(v_src, v_factor), _mm_mul_ps(v_dst, v_inv)),
            );
        }
    }
}

/// Converts RGBA8 bytes to `[u16; 4]` pixels with `u16::from(b) << 7` (Hokusai tile format).
/// 100% bit-exact.
pub(crate) fn rgba8_to_u16_shl7_row(dst: &mut [[u16; 4]], src: &[u8]) {
    let count = dst.len().min(src.len() / 4);
    if count == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if count >= 4 && std::is_x86_feature_detected!("avx2") {
            unsafe {
                rgba8_to_u16_shl7_row_avx2(dst, src, count);
            }
            return;
        }
        if count >= 2 {
            unsafe {
                rgba8_to_u16_shl7_row_sse2(dst, src, count);
            }
            return;
        }
    }
    rgba8_to_u16_shl7_row_scalar(dst, src, count);
}

#[inline]
fn rgba8_to_u16_shl7_row_scalar(dst: &mut [[u16; 4]], src: &[u8], count: usize) {
    for (slot, px) in dst.iter_mut().take(count).zip(src.chunks_exact(4)) {
        *slot = [
            u16::from(px[0]) << 7,
            u16::from(px[1]) << 7,
            u16::from(px[2]) << 7,
            u16::from(px[3]) << 7,
        ];
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn rgba8_to_u16_shl7_row_avx2(dst: &mut [[u16; 4]], src: &[u8], count: usize) {
    use std::arch::x86_64::*;
    let s_ptr = src.as_ptr();
    let d_ptr = dst.as_mut_ptr() as *mut u16;
    let mut i = 0usize;
    while i + 4 <= count {
        let v8 = _mm_loadu_si128(s_ptr.add(i * 4) as *const __m128i);
        let v16 = _mm256_slli_epi16::<7>(_mm256_cvtepu8_epi16(v8));
        _mm256_storeu_si256(d_ptr.add(i * 4) as *mut __m256i, v16);
        i += 4;
    }
    if i < count {
        rgba8_to_u16_shl7_row_scalar(&mut dst[i..], &src[i * 4..], count - i);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn rgba8_to_u16_shl7_row_sse2(dst: &mut [[u16; 4]], src: &[u8], count: usize) {
    use std::arch::x86_64::*;
    let zero = _mm_setzero_si128();
    let s_ptr = src.as_ptr();
    let d_ptr = dst.as_mut_ptr() as *mut u16;
    let mut i = 0usize;
    while i + 2 <= count {
        let v8 = _mm_loadl_epi64(s_ptr.add(i * 4) as *const __m128i);
        let v16 = _mm_slli_epi16::<7>(_mm_unpacklo_epi8(v8, zero));
        _mm_storeu_si128(d_ptr.add(i * 4) as *mut __m128i, v16);
        i += 2;
    }
    if i < count {
        rgba8_to_u16_shl7_row_scalar(&mut dst[i..], &src[i * 4..], count - i);
    }
}

/// Bilinear linear-RGB f32 affine interior span sampler (100% bit-exact with scalar f64 math).
/// Caller guarantees every pixel in `dx_start..dx_start + dst_row.len() / 3` maps to
/// `0 <= x0 < sw - 1` and `0 <= y0 < sh - 1`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sample_affine_linear_interior_span(
    src: &[f32],
    sw: usize,
    dst_row: &mut [f32],
    dx_start: usize,
    ox_base: f64,
    step: f64,
    ia: f64,
    ib: f64,
    row_sx: f64,
    row_sy: f64,
) {
    let count = dst_row.len() / 3;
    if count == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if count >= 4 && std::is_x86_feature_detected!("avx2") {
            unsafe {
                sample_affine_linear_interior_span_avx2(
                    src, sw, dst_row, count, dx_start, ox_base, step, ia, ib, row_sx, row_sy,
                );
            }
            return;
        }
        unsafe {
            sample_affine_linear_interior_span_sse2(
                src, sw, dst_row, count, dx_start, ox_base, step, ia, ib, row_sx, row_sy,
            );
        }
        return;
    }
    #[allow(unreachable_code)]
    sample_affine_linear_interior_span_scalar(
        src, sw, dst_row, count, dx_start, ox_base, step, ia, ib, row_sx, row_sy,
    );
}

#[allow(clippy::too_many_arguments)]
fn sample_affine_linear_interior_span_scalar(
    src: &[f32],
    sw: usize,
    dst_row: &mut [f32],
    count: usize,
    dx_start: usize,
    ox_base: f64,
    step: f64,
    ia: f64,
    ib: f64,
    row_sx: f64,
    row_sy: f64,
) {
    let row_stride = sw * 3;
    for i in 0..count {
        let dx = dx_start + i;
        let cx = ox_base + dx as f64 * step;
        let sx = ia * cx + row_sx;
        let sy = ib * cx + row_sy;
        let x0 = sx.floor() as usize;
        let y0 = sy.floor() as usize;
        let fx = sx - x0 as f64;
        let fy = sy - y0 as f64;
        let inv_fx = 1.0 - fx;
        let inv_fy = 1.0 - fy;
        let w00 = inv_fx * inv_fy;
        let w10 = fx * inv_fy;
        let w01 = inv_fx * fy;
        let w11 = fx * fy;
        let i00 = y0 * row_stride + x0 * 3;
        let i10 = i00 + 3;
        let i01 = i00 + row_stride;
        let i11 = i01 + 3;
        let d = i * 3;
        dst_row[d] = (src[i00] as f64 * w00
            + src[i10] as f64 * w10
            + src[i01] as f64 * w01
            + src[i11] as f64 * w11) as f32;
        dst_row[d + 1] = (src[i00 + 1] as f64 * w00
            + src[i10 + 1] as f64 * w10
            + src[i01 + 1] as f64 * w01
            + src[i11 + 1] as f64 * w11) as f32;
        dst_row[d + 2] = (src[i00 + 2] as f64 * w00
            + src[i10 + 2] as f64 * w10
            + src[i01 + 2] as f64 * w01
            + src[i11 + 2] as f64 * w11) as f32;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn sample_affine_linear_interior_span_avx2(
    src: &[f32],
    sw: usize,
    dst_row: &mut [f32],
    count: usize,
    dx_start: usize,
    ox_base: f64,
    step: f64,
    ia: f64,
    ib: f64,
    row_sx: f64,
    row_sy: f64,
) {
    use std::arch::x86_64::*;
    let row_stride = sw * 3;
    let s_ptr = src.as_ptr();
    let d_ptr = dst_row.as_mut_ptr();
    let v_ox = _mm256_set1_pd(ox_base);
    let v_step = _mm256_set1_pd(step);
    let v_ia = _mm256_set1_pd(ia);
    let v_ib = _mm256_set1_pd(ib);
    let v_rsx = _mm256_set1_pd(row_sx);
    let v_rsy = _mm256_set1_pd(row_sy);
    let v_one = _mm256_set1_pd(1.0);
    let v_offsets = _mm256_setr_pd(0.0, 1.0, 2.0, 3.0);

    let mut i = 0usize;
    while i + 4 <= count {
        let v_dx = _mm256_add_pd(_mm256_set1_pd((dx_start + i) as f64), v_offsets);
        let v_cx = _mm256_add_pd(v_ox, _mm256_mul_pd(v_dx, v_step));
        let v_sx = _mm256_add_pd(_mm256_mul_pd(v_ia, v_cx), v_rsx);
        let v_sy = _mm256_add_pd(_mm256_mul_pd(v_ib, v_cx), v_rsy);
        let v_x0 = _mm256_floor_pd(v_sx);
        let v_y0 = _mm256_floor_pd(v_sy);
        let v_fx = _mm256_sub_pd(v_sx, v_x0);
        let v_fy = _mm256_sub_pd(v_sy, v_y0);
        let v_ifx = _mm256_sub_pd(v_one, v_fx);
        let v_ify = _mm256_sub_pd(v_one, v_fy);
        let v_w00 = _mm256_mul_pd(v_ifx, v_ify);
        let v_w10 = _mm256_mul_pd(v_fx, v_ify);
        let v_w01 = _mm256_mul_pd(v_ifx, v_fy);
        let v_w11 = _mm256_mul_pd(v_fx, v_fy);

        let mut x0_a = [0.0f64; 4];
        let mut y0_a = [0.0f64; 4];
        let mut w00_a = [0.0f64; 4];
        let mut w10_a = [0.0f64; 4];
        let mut w01_a = [0.0f64; 4];
        let mut w11_a = [0.0f64; 4];
        _mm256_storeu_pd(x0_a.as_mut_ptr(), v_x0);
        _mm256_storeu_pd(y0_a.as_mut_ptr(), v_y0);
        _mm256_storeu_pd(w00_a.as_mut_ptr(), v_w00);
        _mm256_storeu_pd(w10_a.as_mut_ptr(), v_w10);
        _mm256_storeu_pd(w01_a.as_mut_ptr(), v_w01);
        _mm256_storeu_pd(w11_a.as_mut_ptr(), v_w11);

        for k in 0..4 {
            let x0 = x0_a[k] as usize;
            let y0 = y0_a[k] as usize;
            let i00 = y0 * row_stride + x0 * 3;
            let i10 = i00 + 3;
            let i01 = i00 + row_stride;
            let i11 = i01 + 3;
            let p00 = _mm256_setr_pd(
                *s_ptr.add(i00) as f64,
                *s_ptr.add(i00 + 1) as f64,
                *s_ptr.add(i00 + 2) as f64,
                0.0,
            );
            let p10 = _mm256_setr_pd(
                *s_ptr.add(i10) as f64,
                *s_ptr.add(i10 + 1) as f64,
                *s_ptr.add(i10 + 2) as f64,
                0.0,
            );
            let p01 = _mm256_setr_pd(
                *s_ptr.add(i01) as f64,
                *s_ptr.add(i01 + 1) as f64,
                *s_ptr.add(i01 + 2) as f64,
                0.0,
            );
            let p11 = _mm256_setr_pd(
                *s_ptr.add(i11) as f64,
                *s_ptr.add(i11 + 1) as f64,
                *s_ptr.add(i11 + 2) as f64,
                0.0,
            );
            let acc = _mm256_add_pd(
                _mm256_add_pd(
                    _mm256_add_pd(
                        _mm256_mul_pd(p00, _mm256_set1_pd(w00_a[k])),
                        _mm256_mul_pd(p10, _mm256_set1_pd(w10_a[k])),
                    ),
                    _mm256_mul_pd(p01, _mm256_set1_pd(w01_a[k])),
                ),
                _mm256_mul_pd(p11, _mm256_set1_pd(w11_a[k])),
            );
            let f4 = _mm256_cvtpd_ps(acc);
            let mut out = [0.0f32; 4];
            _mm_storeu_ps(out.as_mut_ptr(), f4);
            let d = (i + k) * 3;
            *d_ptr.add(d) = out[0];
            *d_ptr.add(d + 1) = out[1];
            *d_ptr.add(d + 2) = out[2];
        }
        i += 4;
    }
    if i < count {
        sample_affine_linear_interior_span_scalar(
            src,
            sw,
            &mut dst_row[i * 3..],
            count - i,
            dx_start + i,
            ox_base,
            step,
            ia,
            ib,
            row_sx,
            row_sy,
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[allow(clippy::too_many_arguments)]
unsafe fn sample_affine_linear_interior_span_sse2(
    src: &[f32],
    sw: usize,
    dst_row: &mut [f32],
    count: usize,
    dx_start: usize,
    ox_base: f64,
    step: f64,
    ia: f64,
    ib: f64,
    row_sx: f64,
    row_sy: f64,
) {
    sample_affine_linear_interior_span_scalar(
        src, sw, dst_row, count, dx_start, ox_base, step, ia, ib, row_sx, row_sy,
    );
}

/// Updates `dst[i] = dst[i].min(dist_sq((start_x + i, py), segment (ax,ay)-(ax+dx,ay+dy)))`
/// for each pixel in a scanline span. 100% bit-exact with scalar IEEE `f64` math.
#[allow(clippy::too_many_arguments)]
pub(crate) fn min_poly_edge_dist_sq_row(
    dst: &mut [f64],
    start_x: i32,
    py: f64,
    ax: f64,
    ay: f64,
    dx: f64,
    dy: f64,
    len_sq: f64,
) {
    if dst.is_empty() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if dst.len() >= 4 && std::is_x86_feature_detected!("avx2") {
            unsafe {
                min_poly_edge_dist_sq_row_avx2(dst, start_x, py, ax, ay, dx, dy, len_sq);
            }
            return;
        }
        if dst.len() >= 2 {
            unsafe {
                min_poly_edge_dist_sq_row_sse2(dst, start_x, py, ax, ay, dx, dy, len_sq);
            }
            return;
        }
    }
    min_poly_edge_dist_sq_row_scalar(dst, start_x, py, ax, ay, dx, dy, len_sq);
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn min_poly_edge_dist_sq_row_scalar(
    dst: &mut [f64],
    start_x: i32,
    py: f64,
    ax: f64,
    ay: f64,
    dx: f64,
    dy: f64,
    len_sq: f64,
) {
    if len_sq <= 0.0 {
        let ey = py - ay;
        let ey2 = ey * ey;
        for (offset, slot) in dst.iter_mut().enumerate() {
            let ex = (start_x + offset as i32) as f64 - ax;
            let d2 = ex * ex + ey2;
            if d2 < *slot {
                *slot = d2;
            }
        }
        return;
    }
    let py_term = (py - ay) * dy;
    for (offset, slot) in dst.iter_mut().enumerate() {
        let px = (start_x + offset as i32) as f64;
        let t = (((px - ax) * dx + py_term) / len_sq).clamp(0.0, 1.0);
        let ex = px - (ax + t * dx);
        let ey = py - (ay + t * dy);
        let d2 = ex * ex + ey * ey;
        if d2 < *slot {
            *slot = d2;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn min_poly_edge_dist_sq_row_avx2(
    dst: &mut [f64],
    start_x: i32,
    py: f64,
    ax: f64,
    ay: f64,
    dx: f64,
    dy: f64,
    len_sq: f64,
) {
    use std::arch::x86_64::*;
    let n = dst.len();
    let d_ptr = dst.as_mut_ptr();
    let v_ax = _mm256_set1_pd(ax);
    let v_offsets = _mm256_setr_pd(0.0, 1.0, 2.0, 3.0);
    let mut i = 0usize;

    if len_sq <= 0.0 {
        let ey = py - ay;
        let v_ey2 = _mm256_set1_pd(ey * ey);
        while i + 4 <= n {
            let v_px = _mm256_add_pd(_mm256_set1_pd((start_x + i as i32) as f64), v_offsets);
            let v_ex = _mm256_sub_pd(v_px, v_ax);
            let v_d2 = _mm256_add_pd(_mm256_mul_pd(v_ex, v_ex), v_ey2);
            let v_cur = _mm256_loadu_pd(d_ptr.add(i));
            _mm256_storeu_pd(d_ptr.add(i), _mm256_min_pd(v_cur, v_d2));
            i += 4;
        }
    } else {
        let v_py = _mm256_set1_pd(py);
        let v_ay = _mm256_set1_pd(ay);
        let v_dx = _mm256_set1_pd(dx);
        let v_dy = _mm256_set1_pd(dy);
        let v_len_sq = _mm256_set1_pd(len_sq);
        let v_py_term = _mm256_set1_pd((py - ay) * dy);
        let v_zero = _mm256_setzero_pd();
        let v_one = _mm256_set1_pd(1.0);
        while i + 4 <= n {
            let v_px = _mm256_add_pd(_mm256_set1_pd((start_x + i as i32) as f64), v_offsets);
            let v_num = _mm256_add_pd(_mm256_mul_pd(_mm256_sub_pd(v_px, v_ax), v_dx), v_py_term);
            let v_t = _mm256_min_pd(_mm256_max_pd(_mm256_div_pd(v_num, v_len_sq), v_zero), v_one);
            let v_ex = _mm256_sub_pd(v_px, _mm256_add_pd(v_ax, _mm256_mul_pd(v_t, v_dx)));
            let v_ey = _mm256_sub_pd(v_py, _mm256_add_pd(v_ay, _mm256_mul_pd(v_t, v_dy)));
            let v_d2 = _mm256_add_pd(_mm256_mul_pd(v_ex, v_ex), _mm256_mul_pd(v_ey, v_ey));
            let v_cur = _mm256_loadu_pd(d_ptr.add(i));
            _mm256_storeu_pd(d_ptr.add(i), _mm256_min_pd(v_cur, v_d2));
            i += 4;
        }
    }
    if i < n {
        min_poly_edge_dist_sq_row_scalar(
            &mut dst[i..],
            start_x + i as i32,
            py,
            ax,
            ay,
            dx,
            dy,
            len_sq,
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
#[allow(clippy::too_many_arguments)]
unsafe fn min_poly_edge_dist_sq_row_sse2(
    dst: &mut [f64],
    start_x: i32,
    py: f64,
    ax: f64,
    ay: f64,
    dx: f64,
    dy: f64,
    len_sq: f64,
) {
    use std::arch::x86_64::*;
    let n = dst.len();
    let d_ptr = dst.as_mut_ptr();
    let v_ax = _mm_set1_pd(ax);
    let v_offsets = _mm_setr_pd(0.0, 1.0);
    let mut i = 0usize;

    if len_sq <= 0.0 {
        let ey = py - ay;
        let v_ey2 = _mm_set1_pd(ey * ey);
        while i + 2 <= n {
            let v_px = _mm_add_pd(_mm_set1_pd((start_x + i as i32) as f64), v_offsets);
            let v_ex = _mm_sub_pd(v_px, v_ax);
            let v_d2 = _mm_add_pd(_mm_mul_pd(v_ex, v_ex), v_ey2);
            let v_cur = _mm_loadu_pd(d_ptr.add(i));
            _mm_storeu_pd(d_ptr.add(i), _mm_min_pd(v_cur, v_d2));
            i += 2;
        }
    } else {
        let v_py = _mm_set1_pd(py);
        let v_ay = _mm_set1_pd(ay);
        let v_dx = _mm_set1_pd(dx);
        let v_dy = _mm_set1_pd(dy);
        let v_len_sq = _mm_set1_pd(len_sq);
        let v_py_term = _mm_set1_pd((py - ay) * dy);
        let v_zero = _mm_setzero_pd();
        let v_one = _mm_set1_pd(1.0);
        while i + 2 <= n {
            let v_px = _mm_add_pd(_mm_set1_pd((start_x + i as i32) as f64), v_offsets);
            let v_num = _mm_add_pd(_mm_mul_pd(_mm_sub_pd(v_px, v_ax), v_dx), v_py_term);
            let v_t = _mm_min_pd(_mm_max_pd(_mm_div_pd(v_num, v_len_sq), v_zero), v_one);
            let v_ex = _mm_sub_pd(v_px, _mm_add_pd(v_ax, _mm_mul_pd(v_t, v_dx)));
            let v_ey = _mm_sub_pd(v_py, _mm_add_pd(v_ay, _mm_mul_pd(v_t, v_dy)));
            let v_d2 = _mm_add_pd(_mm_mul_pd(v_ex, v_ex), _mm_mul_pd(v_ey, v_ey));
            let v_cur = _mm_loadu_pd(d_ptr.add(i));
            _mm_storeu_pd(d_ptr.add(i), _mm_min_pd(v_cur, v_d2));
            i += 2;
        }
    }
    if i < n {
        min_poly_edge_dist_sq_row_scalar(
            &mut dst[i..],
            start_x + i as i32,
            py,
            ax,
            ay,
            dx,
            dy,
            len_sq,
        );
    }
}

/// Finds the smallest index `i >= start` in `row0[..n]` / `row1[..n]` where
/// `(row0[i] >= threshold) != want_ge || (row1[i] >= threshold) != want_ge`.
/// Returns `n` if the entire remainder is uniform. Used to skip empty/solid runs in
/// `svg::marching_squares` with 100% bit-exact results.
pub(crate) fn find_next_ms_active_col(
    row0: &[f32],
    row1: &[f32],
    threshold: f32,
    start: usize,
    want_ge: bool,
) -> usize {
    let n = row0.len().min(row1.len());
    if start >= n {
        return n;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if n - start >= 8 && std::is_x86_feature_detected!("avx2") {
            return unsafe {
                find_next_ms_active_col_avx2(row0, row1, threshold, start, n, want_ge)
            };
        }
        if n - start >= 4 {
            return unsafe {
                find_next_ms_active_col_sse2(row0, row1, threshold, start, n, want_ge)
            };
        }
    }
    find_next_ms_active_col_scalar(row0, row1, threshold, start, n, want_ge)
}

#[inline]
fn find_next_ms_active_col_scalar(
    row0: &[f32],
    row1: &[f32],
    threshold: f32,
    mut i: usize,
    n: usize,
    want_ge: bool,
) -> usize {
    while i < n {
        if (row0[i] >= threshold) != want_ge || (row1[i] >= threshold) != want_ge {
            return i;
        }
        i += 1;
    }
    n
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn find_next_ms_active_col_avx2(
    row0: &[f32],
    row1: &[f32],
    threshold: f32,
    mut i: usize,
    n: usize,
    want_ge: bool,
) -> usize {
    use std::arch::x86_64::*;
    let v_th = _mm256_set1_ps(threshold);
    let p0 = row0.as_ptr();
    let p1 = row1.as_ptr();
    if !want_ge {
        while i + 8 <= n {
            let m0 = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_GE_OQ>(
                _mm256_loadu_ps(p0.add(i)),
                v_th,
            ));
            let m1 = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_GE_OQ>(
                _mm256_loadu_ps(p1.add(i)),
                v_th,
            ));
            let diff = (m0 | m1) as u32;
            if diff != 0 {
                return i + diff.trailing_zeros() as usize;
            }
            i += 8;
        }
    } else {
        while i + 8 <= n {
            let m0 = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_GE_OQ>(
                _mm256_loadu_ps(p0.add(i)),
                v_th,
            ));
            let m1 = _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_GE_OQ>(
                _mm256_loadu_ps(p1.add(i)),
                v_th,
            ));
            let diff = (!(m0 & m1) & 0xFF) as u32;
            if diff != 0 {
                return i + diff.trailing_zeros() as usize;
            }
            i += 8;
        }
    }
    find_next_ms_active_col_scalar(row0, row1, threshold, i, n, want_ge)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn find_next_ms_active_col_sse2(
    row0: &[f32],
    row1: &[f32],
    threshold: f32,
    mut i: usize,
    n: usize,
    want_ge: bool,
) -> usize {
    use std::arch::x86_64::*;
    let v_th = _mm_set1_ps(threshold);
    let p0 = row0.as_ptr();
    let p1 = row1.as_ptr();
    if !want_ge {
        while i + 4 <= n {
            let m0 = _mm_movemask_ps(_mm_cmpge_ps(_mm_loadu_ps(p0.add(i)), v_th));
            let m1 = _mm_movemask_ps(_mm_cmpge_ps(_mm_loadu_ps(p1.add(i)), v_th));
            let diff = (m0 | m1) as u32;
            if diff != 0 {
                return i + diff.trailing_zeros() as usize;
            }
            i += 4;
        }
    } else {
        while i + 4 <= n {
            let m0 = _mm_movemask_ps(_mm_cmpge_ps(_mm_loadu_ps(p0.add(i)), v_th));
            let m1 = _mm_movemask_ps(_mm_cmpge_ps(_mm_loadu_ps(p1.add(i)), v_th));
            let diff = (!(m0 & m1) & 0xF) as u32;
            if diff != 0 {
                return i + diff.trailing_zeros() as usize;
            }
            i += 4;
        }
    }
    find_next_ms_active_col_scalar(row0, row1, threshold, i, n, want_ge)
}

/// Marks interior edge pixels `x in 1..w-1` where any 8-neighbor in `ref` or `cand`
/// differs from the center alpha by `> 0.05` in `f64` (100% bit-exact with scalar `f64`).
/// Uses AVX2/SSE2 3x3 min/max pre-filtering to skip flat/background blocks in ~12 ops.
#[inline]
pub fn mark_stroke_edge_row(
    r_up: &[f32],
    r_md: &[f32],
    r_dn: &[f32],
    c_up: &[f32],
    c_md: &[f32],
    c_dn: &[f32],
    dst: &mut [u8],
) {
    let w = dst.len();
    if w < 3 {
        return;
    }
    debug_assert_eq!(r_up.len(), w);
    debug_assert_eq!(r_md.len(), w);
    debug_assert_eq!(r_dn.len(), w);
    debug_assert_eq!(c_up.len(), w);
    debug_assert_eq!(c_md.len(), w);
    debug_assert_eq!(c_dn.len(), w);

    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 is verified above and slice lengths match `w`.
            unsafe {
                mark_stroke_edge_row_avx2(r_up, r_md, r_dn, c_up, c_md, c_dn, dst);
            }
            return;
        }
        // SAFETY: SSE2 is baseline on x86_64 and slice lengths match `w`.
        unsafe {
            mark_stroke_edge_row_sse2(r_up, r_md, r_dn, c_up, c_md, c_dn, dst);
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    mark_stroke_edge_row_scalar(r_up, r_md, r_dn, c_up, c_md, c_dn, dst, 1, w - 1);
}

#[inline(always)]
fn stroke_edge_px_exact(
    r_up: &[f32],
    r_md: &[f32],
    r_dn: &[f32],
    c_up: &[f32],
    c_md: &[f32],
    c_dn: &[f32],
    x: usize,
) -> u8 {
    let rc = f64::from(r_md[x]);
    if (f64::from(r_up[x - 1]) - rc).abs() > 0.05
        || (f64::from(r_up[x]) - rc).abs() > 0.05
        || (f64::from(r_up[x + 1]) - rc).abs() > 0.05
        || (f64::from(r_md[x - 1]) - rc).abs() > 0.05
        || (f64::from(r_md[x + 1]) - rc).abs() > 0.05
        || (f64::from(r_dn[x - 1]) - rc).abs() > 0.05
        || (f64::from(r_dn[x]) - rc).abs() > 0.05
        || (f64::from(r_dn[x + 1]) - rc).abs() > 0.05
    {
        return 1;
    }
    let cc = f64::from(c_md[x]);
    if (f64::from(c_up[x - 1]) - cc).abs() > 0.05
        || (f64::from(c_up[x]) - cc).abs() > 0.05
        || (f64::from(c_up[x + 1]) - cc).abs() > 0.05
        || (f64::from(c_md[x - 1]) - cc).abs() > 0.05
        || (f64::from(c_md[x + 1]) - cc).abs() > 0.05
        || (f64::from(c_dn[x - 1]) - cc).abs() > 0.05
        || (f64::from(c_dn[x]) - cc).abs() > 0.05
        || (f64::from(c_dn[x + 1]) - cc).abs() > 0.05
    {
        return 1;
    }
    0
}

#[allow(dead_code, clippy::too_many_arguments)]
#[inline]
fn mark_stroke_edge_row_scalar(
    r_up: &[f32],
    r_md: &[f32],
    r_dn: &[f32],
    c_up: &[f32],
    c_md: &[f32],
    c_dn: &[f32],
    dst: &mut [u8],
    x_start: usize,
    x_end: usize,
) {
    for (x, cell) in dst.iter_mut().enumerate().take(x_end).skip(x_start) {
        *cell = stroke_edge_px_exact(r_up, r_md, r_dn, c_up, c_md, c_dn, x);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn mark_stroke_edge_row_avx2(
    r_up: &[f32],
    r_md: &[f32],
    r_dn: &[f32],
    c_up: &[f32],
    c_md: &[f32],
    c_dn: &[f32],
    dst: &mut [u8],
) {
    use std::arch::x86_64::*;
    let w = dst.len();
    let thr = _mm256_set1_ps(0.0499f32);
    let ru = r_up.as_ptr();
    let rm = r_md.as_ptr();
    let rd = r_dn.as_ptr();
    let cu = c_up.as_ptr();
    let cm = c_md.as_ptr();
    let cd = c_dn.as_ptr();
    let mut x = 1usize;
    let end = w - 1;
    while x + 8 <= end {
        let a0 = _mm256_loadu_ps(ru.add(x - 1));
        let a1 = _mm256_loadu_ps(ru.add(x));
        let a2 = _mm256_loadu_ps(ru.add(x + 1));
        let b0 = _mm256_loadu_ps(rm.add(x - 1));
        let b1 = _mm256_loadu_ps(rm.add(x));
        let b2 = _mm256_loadu_ps(rm.add(x + 1));
        let d0 = _mm256_loadu_ps(rd.add(x - 1));
        let d1 = _mm256_loadu_ps(rd.add(x));
        let d2 = _mm256_loadu_ps(rd.add(x + 1));
        let rmin = _mm256_min_ps(
            _mm256_min_ps(_mm256_min_ps(a0, a1), _mm256_min_ps(a2, b0)),
            _mm256_min_ps(
                _mm256_min_ps(b1, b2),
                _mm256_min_ps(_mm256_min_ps(d0, d1), d2),
            ),
        );
        let rmax = _mm256_max_ps(
            _mm256_max_ps(_mm256_max_ps(a0, a1), _mm256_max_ps(a2, b0)),
            _mm256_max_ps(
                _mm256_max_ps(b1, b2),
                _mm256_max_ps(_mm256_max_ps(d0, d1), d2),
            ),
        );

        let ca0 = _mm256_loadu_ps(cu.add(x - 1));
        let ca1 = _mm256_loadu_ps(cu.add(x));
        let ca2 = _mm256_loadu_ps(cu.add(x + 1));
        let cb0 = _mm256_loadu_ps(cm.add(x - 1));
        let cb1 = _mm256_loadu_ps(cm.add(x));
        let cb2 = _mm256_loadu_ps(cm.add(x + 1));
        let cd0 = _mm256_loadu_ps(cd.add(x - 1));
        let cd1 = _mm256_loadu_ps(cd.add(x));
        let cd2 = _mm256_loadu_ps(cd.add(x + 1));
        let cmin = _mm256_min_ps(
            _mm256_min_ps(_mm256_min_ps(ca0, ca1), _mm256_min_ps(ca2, cb0)),
            _mm256_min_ps(
                _mm256_min_ps(cb1, cb2),
                _mm256_min_ps(_mm256_min_ps(cd0, cd1), cd2),
            ),
        );
        let cmax = _mm256_max_ps(
            _mm256_max_ps(_mm256_max_ps(ca0, ca1), _mm256_max_ps(ca2, cb0)),
            _mm256_max_ps(
                _mm256_max_ps(cb1, cb2),
                _mm256_max_ps(_mm256_max_ps(cd0, cd1), cd2),
            ),
        );

        let rdiff = _mm256_sub_ps(rmax, rmin);
        let cdiff = _mm256_sub_ps(cmax, cmin);
        let maybe = _mm256_or_ps(
            _mm256_cmp_ps(rdiff, thr, _CMP_GT_OQ),
            _mm256_cmp_ps(cdiff, thr, _CMP_GT_OQ),
        );
        let mut mask = _mm256_movemask_ps(maybe) as u32;
        if mask != 0 {
            while mask != 0 {
                let k = mask.trailing_zeros() as usize;
                dst[x + k] = stroke_edge_px_exact(r_up, r_md, r_dn, c_up, c_md, c_dn, x + k);
                mask &= mask - 1;
            }
        }
        x += 8;
    }
    mark_stroke_edge_row_scalar(r_up, r_md, r_dn, c_up, c_md, c_dn, dst, x, end);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn mark_stroke_edge_row_sse2(
    r_up: &[f32],
    r_md: &[f32],
    r_dn: &[f32],
    c_up: &[f32],
    c_md: &[f32],
    c_dn: &[f32],
    dst: &mut [u8],
) {
    use std::arch::x86_64::*;
    let w = dst.len();
    let thr = _mm_set1_ps(0.0499f32);
    let ru = r_up.as_ptr();
    let rm = r_md.as_ptr();
    let rd = r_dn.as_ptr();
    let cu = c_up.as_ptr();
    let cm = c_md.as_ptr();
    let cd = c_dn.as_ptr();
    let mut x = 1usize;
    let end = w - 1;
    while x + 4 <= end {
        let a0 = _mm_loadu_ps(ru.add(x - 1));
        let a1 = _mm_loadu_ps(ru.add(x));
        let a2 = _mm_loadu_ps(ru.add(x + 1));
        let b0 = _mm_loadu_ps(rm.add(x - 1));
        let b1 = _mm_loadu_ps(rm.add(x));
        let b2 = _mm_loadu_ps(rm.add(x + 1));
        let d0 = _mm_loadu_ps(rd.add(x - 1));
        let d1 = _mm_loadu_ps(rd.add(x));
        let d2 = _mm_loadu_ps(rd.add(x + 1));
        let rmin = _mm_min_ps(
            _mm_min_ps(_mm_min_ps(a0, a1), _mm_min_ps(a2, b0)),
            _mm_min_ps(_mm_min_ps(b1, b2), _mm_min_ps(_mm_min_ps(d0, d1), d2)),
        );
        let rmax = _mm_max_ps(
            _mm_max_ps(_mm_max_ps(a0, a1), _mm_max_ps(a2, b0)),
            _mm_max_ps(_mm_max_ps(b1, b2), _mm_max_ps(_mm_max_ps(d0, d1), d2)),
        );

        let ca0 = _mm_loadu_ps(cu.add(x - 1));
        let ca1 = _mm_loadu_ps(cu.add(x));
        let ca2 = _mm_loadu_ps(cu.add(x + 1));
        let cb0 = _mm_loadu_ps(cm.add(x - 1));
        let cb1 = _mm_loadu_ps(cm.add(x));
        let cb2 = _mm_loadu_ps(cm.add(x + 1));
        let cd0 = _mm_loadu_ps(cd.add(x - 1));
        let cd1 = _mm_loadu_ps(cd.add(x));
        let cd2 = _mm_loadu_ps(cd.add(x + 1));
        let cmin = _mm_min_ps(
            _mm_min_ps(_mm_min_ps(ca0, ca1), _mm_min_ps(ca2, cb0)),
            _mm_min_ps(_mm_min_ps(cb1, cb2), _mm_min_ps(_mm_min_ps(cd0, cd1), cd2)),
        );
        let cmax = _mm_max_ps(
            _mm_max_ps(_mm_max_ps(ca0, ca1), _mm_max_ps(ca2, cb0)),
            _mm_max_ps(_mm_max_ps(cb1, cb2), _mm_max_ps(_mm_max_ps(cd0, cd1), cd2)),
        );

        let maybe = _mm_or_ps(
            _mm_cmpgt_ps(_mm_sub_ps(rmax, rmin), thr),
            _mm_cmpgt_ps(_mm_sub_ps(cmax, cmin), thr),
        );
        let mut mask = _mm_movemask_ps(maybe) as u32;
        if mask != 0 {
            while mask != 0 {
                let k = mask.trailing_zeros() as usize;
                dst[x + k] = stroke_edge_px_exact(r_up, r_md, r_dn, c_up, c_md, c_dn, x + k);
                mask &= mask - 1;
            }
        }
        x += 4;
    }
    mark_stroke_edge_row_scalar(r_up, r_md, r_dn, c_up, c_md, c_dn, dst, x, end);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composite_over_uniform_bg_matches_composite_normal_bitwise() {
        let bg = [0.95f32, 0.9, 0.85, 1.0];
        let src: Vec<f32> = (0..33)
            .flat_map(|i| {
                if i % 4 == 0 {
                    [0.0, 0.0, 0.0, 0.0]
                } else {
                    let a = ((i % 7) as f32 + 1.0) / 8.0;
                    [0.2 * a, 0.4 * a, 0.7 * a, a]
                }
            })
            .collect();
        for factor in [0.0f32, 0.5, 1.0] {
            let mut ref_dst: Vec<f32> = (0..33).flat_map(|_| bg).collect();
            composite_normal_row(&mut ref_dst, &src, factor);
            let mut in_place = src.clone();
            composite_over_uniform_bg_in_place(&mut in_place, bg, factor);
            let mut scalar = src.clone();
            if factor <= 0.0 {
                for px in scalar.chunks_exact_mut(4) {
                    px.copy_from_slice(&bg);
                }
            } else {
                composite_over_uniform_bg_in_place_scalar(&mut scalar, bg, factor);
            }
            for idx in 0..src.len() {
                assert_eq!(in_place[idx].to_bits(), ref_dst[idx].to_bits());
                assert_eq!(in_place[idx].to_bits(), scalar[idx].to_bits());
            }
        }
    }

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
    fn encode_linear_and_quantized_rows_match_scalar_edge_cases() {
        let table = crate::color::srgb_encode_u8_table();
        let opaque_bg = crate::color::background_linear_premul([255, 255, 255, 255]);
        let semi_bg = crate::color::background_linear_premul([40, 120, 220, 180]);
        // 19 pixels (odd count -> exercises AVX2 loop + scalar tail) including:
        // zero alpha, flat runs, opaque, semi-transparent, HDR > 1, negative, NaN.
        let src: Vec<f32> = vec![
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.25,
            0.5,
            0.75,
            1.0,
            0.25,
            0.5,
            0.75,
            1.0,
            0.25,
            0.5,
            0.75,
            1.0,
            0.12,
            0.34,
            0.56,
            0.65,
            0.0,
            0.0,
            0.0,
            -0.2,
            1.4,
            -0.1,
            0.5,
            1.0,
            0.8,
            0.2,
            0.1,
            0.4,
            0.8,
            0.2,
            0.1,
            0.4,
            f32::NAN,
            0.5,
            0.2,
            1.0,
            0.3,
            0.4,
            0.5,
            f32::NAN,
            0.001,
            0.002,
            0.003,
            0.01,
            0.99,
            0.98,
            0.97,
            0.999,
            0.1,
            0.2,
            0.3,
            0.0,
            0.5,
            0.25,
            0.125,
            0.5,
            1.2,
            0.9,
            0.0,
            1.2,
            0.0,
            0.0,
            0.0,
            0.0,
            0.42,
            0.18,
            0.73,
            0.87,
        ];
        let bgs = [None, Some(opaque_bg), Some(semi_bg)];
        for bg in bgs {
            let bg_bytes = bg
                .map(|b| linear_premul_to_u8x4_u8lut(table, b))
                .unwrap_or([0, 0, 0, 0]);
            let mut lin_simd = vec![0u8; src.len()];
            let mut lin_scalar = vec![0u8; src.len()];
            encode_linear_to_rgba8_row(&src, &mut lin_simd, table, bg, bg_bytes);
            encode_linear_to_rgba8_row_scalar(&src, &mut lin_scalar, table, bg, bg_bytes);
            assert_eq!(lin_simd, lin_scalar, "linear mismatch for bg={bg:?}");

            let mut q_simd = vec![0u8; src.len()];
            let mut q_scalar = vec![0u8; src.len()];
            encode_quantized_row_simd(&src, &mut q_simd, table, bg, bg_bytes);
            encode_quantized_row_scalar(&src, &mut q_scalar, table, bg, bg_bytes);
            assert_eq!(q_simd, q_scalar, "quantized mismatch for bg={bg:?}");
        }
    }

    #[test]
    fn erase_rgba8_row_matches_scalar_bitwise() {
        let pixels = 23usize;
        let mut dst_simd: Vec<f32> = (0..pixels * 4).map(|i| (i as f32 * 0.037) % 1.0).collect();
        let mut dst_scalar = dst_simd.clone();
        let mut src = vec![0u8; pixels * 4];
        for p in 0..pixels {
            // Exercise all-zero 4-pixel blocks (4..8), partial zero, full 255, and tail.
            src[p * 4 + 3] = match p {
                4..=7 => 0,
                0 | 9 | 15 => 0,
                1 | 10 => 255,
                _ => ((p * 37) % 255) as u8,
            };
        }
        let scale = 0.75f32 / 255.0;
        erase_rgba8_row(&mut dst_simd, &src, scale);
        erase_rgba8_row_scalar(&mut dst_scalar, &src, scale);
        for (i, (a, b)) in dst_simd.iter().zip(dst_scalar.iter()).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "erase_rgba8_row mismatch at {i}");
        }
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

    #[test]
    fn stamp_dab_direct_matches_fill_plus_blend_bitwise() {
        let color = [0.25f32, 0.5, 0.75, 0.6];
        for &(radius, hardness, sub_x, sub_y, mx_start, my_start) in &[
            (2.1f64, 0.75f64, 0.13f64, 0.42f64, 0usize, 0usize),
            (3.0, 0.0, 0.37, 0.81, 1, 2),
            (4.8, 1.0, 0.5, 0.5, 0, 0),
            (7.5, 0.75, 0.25, 0.6, 2, 1),
            (13.2, 0.5, 0.1, 0.9, 3, 4),
        ] {
            let hard_edge = radius * hardness.clamp(0.0, 1.0);
            let soft_span = (radius - hard_edge).max(1e-6);
            let radius_sq = (radius * radius) as f32;
            let hard_edge_f32 = hard_edge as f32;
            let hard_edge_sq = (hard_edge * hard_edge) as f32;
            let inv_soft_span = (1.0 / soft_span) as f32;
            let dx0 = (-radius - sub_x + 0.5) as f32;
            let stride = (radius * 2.0).ceil() as usize + 2;
            let rows = stride - my_start;
            let cols = stride - mx_start;
            let buf_w = stride + 4;
            let buf_h = stride + 4;
            let mut ref_px = vec![0.125f32; buf_w * buf_h * 4];
            let mut direct_px = ref_px.clone();
            let mut scalar_px = ref_px.clone();

            let mut mask = vec![0.0f32; stride * stride];
            fill_dab_mask_grid(
                &mut mask,
                stride,
                dx0,
                radius,
                sub_y,
                radius_sq,
                hard_edge_f32,
                hard_edge_sq,
                inv_soft_span,
            );
            blend_stroke_rect(
                &mut ref_px,
                buf_w,
                2,
                1,
                rows,
                cols,
                &mask,
                stride,
                mx_start,
                my_start,
                color,
            );
            stamp_dab_direct(
                &mut direct_px,
                buf_w,
                2,
                1,
                rows,
                cols,
                mx_start,
                my_start,
                dx0,
                radius,
                sub_y,
                radius_sq,
                hard_edge_f32,
                hard_edge_sq,
                inv_soft_span,
                color,
            );
            stamp_dab_direct_scalar(
                &mut scalar_px,
                buf_w,
                2,
                1,
                rows,
                cols,
                mx_start,
                my_start,
                dx0,
                radius,
                sub_y,
                radius_sq,
                hard_edge_f32,
                hard_edge_sq,
                inv_soft_span,
                color,
            );
            for (idx, (a, b)) in direct_px.iter().zip(scalar_px.iter()).enumerate() {
                assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "direct vs scalar mismatch at {idx} for radius={radius}"
                );
            }
            for (idx, (a, b)) in direct_px.iter().zip(ref_px.iter()).enumerate() {
                assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "direct vs fill+blend mismatch at {idx} for radius={radius} mx={mx_start}"
                );
            }
        }
    }

    #[test]
    fn fill_dab_mask_row_matches_scalar() {
        let mut simd_row = vec![0.0f32; 37];
        let mut scalar_row = vec![0.0f32; 37];
        let r = 16.5f32;
        let hard = r * 0.5;
        let inv_soft = 1.0 / (r - hard);
        fill_dab_mask_row(
            &mut simd_row,
            -17.25,
            36.0,
            r * r,
            hard,
            hard * hard,
            inv_soft,
        );
        fill_dab_mask_row_scalar(
            &mut scalar_row,
            -17.25,
            36.0,
            r * r,
            hard,
            hard * hard,
            inv_soft,
        );
        for (a, b) in simd_row.iter().zip(scalar_row.iter()) {
            assert!((a - b).abs() < 1e-6, "dab mask mismatch: {a} vs {b}");
        }
    }

    #[test]
    fn erase_stroke_row_matches_scalar() {
        let mask = [0.0f32, 0.25, 0.0, 0.0, 0.75, 1.0, 0.5];
        let mut dst_simd: Vec<f32> = (0..mask.len() * 4)
            .map(|i| (i as f32 + 1.0) * 0.03)
            .collect();
        let mut dst_scalar = dst_simd.clone();
        erase_stroke_row(&mut dst_simd, &mask, 0.8);
        erase_stroke_row_scalar(&mut dst_scalar, &mask, 0.8);
        for (a, b) in dst_simd.iter().zip(dst_scalar.iter()) {
            assert!((a - b).abs() < 1e-6, "erase mismatch: {a} vs {b}");
        }
    }

    #[test]
    fn blend_stroke_mode_row_matches_blend_pixel() {
        let mask = [0.0f32, 0.0, 0.4, 0.9, 1.0, 0.2, 0.0];
        let (cr, cg, cb, ca) = (0.3, 0.6, 0.85, 0.7);
        for mode in [BlendMode::Multiply, BlendMode::Overlay, BlendMode::Color] {
            let mut dst_simd: Vec<f32> = (0..mask.len() * 4)
                .map(|i| ((i * 19 + 7) % 100) as f32 / 100.0)
                .collect();
            let mut dst_ref = dst_simd.clone();
            blend_stroke_mode_row(&mut dst_simd, &mask, cr, cg, cb, ca, mode);
            for (i, &cov) in mask.iter().enumerate() {
                if cov > 0.0 {
                    let a = ca * cov;
                    let src = [cr * a, cg * a, cb * a, a];
                    let d = &mut dst_ref[i * 4..i * 4 + 4];
                    let out = crate::blend::blend_pixel(mode, src, [d[0], d[1], d[2], d[3]]);
                    d.copy_from_slice(&out);
                }
            }
            for (a, b) in dst_simd.iter().zip(dst_ref.iter()) {
                assert!((a - b).abs() < 1e-4, "mode {mode:?} mismatch: {a} vs {b}");
            }
        }
    }

    #[test]
    fn smudge_mix_u16_row_matches_scalar() {
        let src: Vec<[u16; 4]> = (0..11)
            .map(|i| [i * 5000, i * 3333, 65535 - i * 4000, 65535])
            .collect();
        let mut dst_simd: Vec<[u16; 4]> = (0..11)
            .map(|i| [i * 2000, 60000 - i * 3000, i * 1111, 50000])
            .collect();
        dst_simd[3] = src[3]; // identical pixel check
        let mut dst_scalar = dst_simd.clone();
        let t_simd = smudge_mix_u16_row(&mut dst_simd, &src, 0.6);
        let t_scalar = smudge_mix_u16_row_scalar(&mut dst_scalar, &src, 0.6, 0.4);
        assert_eq!(t_simd, t_scalar);
        assert_eq!(dst_simd, dst_scalar);
    }

    #[test]
    fn lerp_deposit_u8_row_matches_scalar_bitwise() {
        let src: Vec<u8> = (0..=255u8).collect();
        for target in [0u8, 127, 255] {
            let mut dst_simd: Vec<u8> = (0..=255u8).rev().collect();
            let mut dst_scalar = dst_simd.clone();
            lerp_deposit_u8_row(&mut dst_simd, &src, target);
            lerp_deposit_u8_row_scalar(&mut dst_scalar, &src, target);
            assert_eq!(
                dst_simd, dst_scalar,
                "lerp_deposit mismatch for target={target}"
            );
        }
    }

    #[test]
    fn multiply_alpha_u8_row_matches_scalar_bitwise() {
        let mask: Vec<u8> = [
            0u8, 0, 0, 0, 255, 255, 255, 255, 1, 64, 128, 254, 17, 200, 0,
        ]
        .into_iter()
        .collect();
        for invert in [false, true] {
            let mut dst_simd: Vec<f32> = (0..mask.len() * 4)
                .map(|i| ((i * 13 + 5) % 100) as f32 / 100.0)
                .collect();
            let mut dst_scalar = dst_simd.clone();
            multiply_alpha_u8_row(&mut dst_simd, &mask, invert);
            multiply_alpha_u8_row_scalar(&mut dst_scalar, &mask, invert);
            assert_eq!(
                dst_simd, dst_scalar,
                "multiply_alpha_u8_row mismatch invert={invert}"
            );
        }
    }

    #[test]
    fn multiply_alpha_f32_row_matches_scalar_bitwise() {
        let cov = [
            0.0f32, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, -0.2, 0.25, 0.75, 1.4, 0.5, 0.0, 1.0,
        ];
        for invert in [false, true] {
            let mut dst_simd: Vec<f32> = (0..cov.len() * 4)
                .map(|i| ((i * 17 + 3) % 100) as f32 / 100.0)
                .collect();
            let mut dst_scalar = dst_simd.clone();
            multiply_alpha_f32_row(&mut dst_simd, &cov, invert);
            multiply_alpha_f32_row_scalar(&mut dst_scalar, &cov, invert);
            assert_eq!(
                dst_simd, dst_scalar,
                "multiply_alpha_f32_row mismatch invert={invert}"
            );
        }
    }
    #[test]
    fn color_grading_avx2_kernels_match_scalar() {
        // 19 pixels: covers 2x8 AVX2 chunks + 3-pixel scalar tail, opaque, transparent,
        // semi-transparent, black (luma==0), white, HDR > 1.0, and negative < 0.0.
        let sample: Vec<f32> = vec![
            0.0, 0.0, 0.0, 1.0, // black opaque
            1.0, 1.0, 1.0, 1.0, // white opaque
            0.8, 0.1, 0.2, 1.0, // saturated red
            0.1, 0.7, 0.2, 1.0, // saturated green
            0.1, 0.2, 0.9, 1.0, // saturated blue
            0.6, 0.1, 0.7, 1.0, // magenta
            0.4, 0.4, 0.4, 1.0, // neutral gray
            0.95, 0.92, 0.98, 1.0, // near-white highlight
            0.0, 0.0, 0.0, 0.0, // fully transparent
            0.25, 0.15, 0.35, 0.5, // semi-transparent
            1.35, 0.9, -0.15, 1.0, // extended HDR + negative
            0.02, 0.01, 0.03, 1.0, // deep shadow
            0.5, 0.6, 0.1, 0.8, // yellow semi-transparent
            0.1, 0.6, 0.7, 1.0, // cyan
            0.3, 0.2, 0.1, 0.0, // transparent with payload
            0.99, 0.99, 0.99, 1.0, // near-1.0
            0.12, 0.34, 0.56, 1.0, // tail 0
            0.78, 0.22, 0.44, 0.6, // tail 1
            0.0, 0.0, 0.0, 1.0, // tail 2
        ];

        // 1. shadows_highlights_row
        {
            let mut got = sample.clone();
            let mut expected = sample.clone();
            shadows_highlights_row(&mut got, 0.6, -0.5);
            shadows_highlights_row_scalar(&mut expected, 0.6, -0.5);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "shadows_highlights mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 2. color_balance_row
        {
            let mut got = sample.clone();
            let mut expected = sample.clone();
            color_balance_row(
                &mut got,
                [0.15, -0.05, 0.1],
                [0.05, 0.02, -0.04],
                [-0.1, 0.08, 0.12],
            );
            color_balance_row_scalar(
                &mut expected,
                [0.15, -0.05, 0.1],
                [0.05, 0.02, -0.04],
                [-0.1, 0.08, 0.12],
            );
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "color_balance mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 3. split_toning_row
        {
            let mut got = sample.clone();
            let mut expected = sample.clone();
            split_toning_row(&mut got, [0.1, 0.2, 0.35], [0.35, 0.2, 0.05], 0.3);
            split_toning_row_scalar(&mut expected, [0.1, 0.2, 0.35], [0.35, 0.2, 0.05], 0.3);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "split_toning mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 4. selective_color_row
        {
            const S2P: [[f32; 3]; 3] = [
                [0.529_201, 0.330_110, 0.140_653],
                [0.098_394, 0.873_509, 0.028_148],
                [0.016_861, 0.117_561, 0.864_617],
            ];
            // Inverse of S2P
            const P2S: [[f32; 3]; 3] = [
                [2.034_193_5, -0.727_420_2, -0.306_766_1],
                [-0.228_811_1, 1.231_729_7, -0.002_918_6],
                [-0.008_564_8, -0.153_272_6, 1.161_837_4],
            ];
            let ranges = [
                [0.2, -0.1, 0.05, 0.0],
                [-0.1, 0.15, 0.0, 0.05],
                [0.0, 0.0, 0.0, 0.0],
                [0.1, 0.0, -0.2, 0.1],
                [-0.15, 0.1, 0.2, -0.05],
                [0.05, -0.05, 0.1, 0.0],
                [0.1, 0.05, -0.05, 0.0],
                [-0.05, 0.05, 0.0, 0.1],
                [0.0, 0.1, -0.1, 0.15],
            ];
            let mask: u16 = 0b1_1111_1011;
            let mut got = sample.clone();
            let mut expected = sample.clone();
            selective_color_row(&mut got, &ranges, mask, &S2P, &P2S);
            selective_color_row_scalar(&mut expected, &ranges, mask, &S2P, &P2S);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "selective_color mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 5. extract_srgb_luma_row + guided helpers
        {
            let n_px = sample.len() / 4;
            let mut got = vec![0.0f32; n_px];
            let mut expected = vec![0.0f32; n_px];
            extract_srgb_luma_row(&sample, &mut got);
            extract_srgb_luma_row_scalar(&sample, &mut expected);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "extract_srgb_luma mismatch at {i}: got={a} expected={b}"
                );
            }
            let mut mi = vec![0.0f32; n_px];
            let mut mii = vec![0.0f32; n_px];
            guided_init_sq_slice(&got, &mut mi, &mut mii);
            for i in 0..n_px {
                assert!((mi[i] - got[i]).abs() < 1e-6);
                assert!((mii[i] - got[i] * got[i]).abs() < 1e-6);
            }
            // Perturb mii slightly to ensure positive variance
            for v in &mut mii {
                *v += 0.01;
            }
            let mi_copy = mi.clone();
            let mii_copy = mii.clone();
            guided_ab_slice(&mut mi, &mut mii, 0.005);
            for i in 0..n_px {
                let m = mi_copy[i];
                let var = (mii_copy[i] - m * m).max(0.0);
                let ea = var / (var + 0.005);
                let eb = m * (1.0 - ea);
                assert!((mii[i] - ea).abs() < 1e-5);
                assert!((mi[i] - eb).abs() < 1e-5);
            }
            let mut y_got = got.clone();
            guided_apply_slice(&mut y_got, &mii, &mi, 0.6);
            for i in 0..n_px {
                let q = mii[i] * got[i] + mi[i];
                let ey = got[i] + (q - got[i]) * 0.6;
                assert!((y_got[i] - ey).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn batch12_row_kernels_match_scalar() {
        // 19 pixels (2 AVX2 chunks + 3-pixel scalar tail): opaque, semi-transparent,
        // transparent, pure gray, primaries, wrap-around hue, HDR > 1, and black/white corners.
        let sample: Vec<f32> = vec![
            0.0, 0.0, 0.0, 0.0, // transparent
            0.0, 0.0, 0.0, 1.0, // black
            1.0, 1.0, 1.0, 1.0, // white (hits LUT i111 max corner)
            0.5, 0.5, 0.5, 1.0, // gray
            0.9, 0.1, 0.15, 1.0, // red-magenta wrap
            0.95, 0.45, 0.05, 1.0, // orange
            0.85, 0.85, 0.1, 1.0, // yellow
            0.1, 0.8, 0.15, 1.0, // green
            0.1, 0.75, 0.8, 1.0, // aqua
            0.15, 0.2, 0.9, 1.0, // blue
            0.55, 0.1, 0.85, 1.0, // purple
            0.85, 0.1, 0.65, 1.0, // magenta
            0.4, 0.2, 0.1, 0.5, // semi-transparent
            0.1, 0.3, 0.2, 0.4, // semi-transparent
            0.0, 0.0, 0.0, 0.0, // transparent in chunk 2
            1.3, 0.5, -0.05, 1.0, // extended range
            0.25, 0.6, 0.9, 1.0, // tail 1
            0.7, 0.3, 0.2, 0.8, // tail 2
            1.0, 1.0, 1.0, 1.0, // tail 3 (white corner)
        ];

        // 1. brightness_contrast_row
        {
            let mut got = sample.clone();
            let mut expected = sample.clone();
            brightness_contrast_row(&mut got, 0.15, 1.25);
            brightness_contrast_row_scalar(&mut expected, 0.15, 1.25);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "brightness_contrast mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 2. hsl_row (regular + zero saturation)
        for &(hs, sat, light) in &[(0.12f32, 1.3f32, -0.08f32), (-0.35, 0.0, 0.15)] {
            let mut got = sample.clone();
            let mut expected = sample.clone();
            hsl_row(&mut got, hs, sat, light);
            hsl_row_scalar(&mut expected, hs, sat, light);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "hsl_row mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 3. hsl_with_ranges_row (both global+ranges and selective global-identity)
        let ranges_all: [[f32; 3]; 8] = [
            [0.05, 0.2, -0.05],
            [-0.04, 0.15, 0.08],
            [0.08, -0.25, 0.04],
            [-0.06, 0.3, -0.1],
            [0.03, -0.1, 0.06],
            [-0.08, 0.25, -0.04],
            [0.06, 0.1, 0.05],
            [-0.05, -0.2, -0.06],
        ];
        let ranges_selective: [[f32; 3]; 8] = [
            [0.08, 0.25, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        ];
        for &(hs, sat, light, ranges) in &[
            (0.05f32, 1.15f32, 0.03f32, &ranges_all),
            (0.0, 1.0, 0.0, &ranges_selective),
        ] {
            let mut got = sample.clone();
            let mut expected = sample.clone();
            hsl_with_ranges_row(&mut got, hs, sat, light, ranges);
            hsl_with_ranges_row_scalar(&mut expected, hs, sat, light, ranges);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "hsl_with_ranges mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 4. color_lut_row (both size=2 minimal cube and size=5 cube)
        for &size in &[2usize, 5usize] {
            let mut table = Vec::with_capacity(size * size * size * 3);
            for b in 0..size {
                for g in 0..size {
                    for r in 0..size {
                        let rf = r as f32 / (size - 1) as f32;
                        let gf = g as f32 / (size - 1) as f32;
                        let bf = b as f32 / (size - 1) as f32;
                        table.push((0.9 * rf + 0.1 * gf).clamp(0.0, 1.0));
                        table.push((0.85 * gf + 0.15 * bf).clamp(0.0, 1.0));
                        table.push((0.8 * bf + 0.2 * rf).clamp(0.0, 1.0));
                    }
                }
            }
            let mut got = sample.clone();
            let mut expected = sample.clone();
            color_lut_row(&mut got, &table, size);
            color_lut_row_scalar(&mut expected, &table, size);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "color_lut_row(size={size}) mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 5. denoise_rgba_to_ycbcr_row + denoise_ycbcr_to_rgba_row
        {
            let n_px = sample.len() / 4;
            let (mut y_g, mut cb_g, mut cr_g) = (vec![0.0; n_px], vec![0.0; n_px], vec![0.0; n_px]);
            let (mut y_e, mut cb_e, mut cr_e) = (vec![0.0; n_px], vec![0.0; n_px], vec![0.0; n_px]);
            denoise_rgba_to_ycbcr_row(&sample, &mut y_g, &mut cb_g, &mut cr_g);
            denoise_rgba_to_ycbcr_row_scalar(&sample, &mut y_e, &mut cb_e, &mut cr_e);
            for i in 0..n_px {
                assert!((y_g[i] - y_e[i]).abs() < 1e-5, "denoise y mismatch at {i}");
                assert!(
                    (cb_g[i] - cb_e[i]).abs() < 1e-5,
                    "denoise cb mismatch at {i}"
                );
                assert!(
                    (cr_g[i] - cr_e[i]).abs() < 1e-5,
                    "denoise cr mismatch at {i}"
                );
            }
            let mut dst_g = sample.clone();
            let mut dst_e = sample.clone();
            denoise_ycbcr_to_rgba_row(&y_g, &cb_g, &cr_g, &mut dst_g);
            denoise_ycbcr_to_rgba_row_scalar(&y_e, &cb_e, &cr_e, &mut dst_e);
            for (i, (a, b)) in dst_g.iter().zip(dst_e.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "denoise decode mismatch at {i}: got={a} expected={b}"
                );
            }
        }
    }

    #[test]
    fn batch13_row_kernels_match_scalar() {
        let sample: Vec<f32> = vec![
            0.0, 0.0, 0.0, 0.0, // transparent
            0.0, 0.0, 0.0, 1.0, // black
            1.0, 1.0, 1.0, 1.0, // white
            0.5, 0.5, 0.5, 1.0, // pure gray (neutral)
            0.49, 0.5, 0.51, 1.0, // near-neutral (triggers dehaze neutral damp)
            0.9, 0.1, 0.15, 1.0, // red
            0.95, 0.45, 0.05, 1.0, // orange
            0.85, 0.85, 0.1, 1.0, // yellow
            0.1, 0.8, 0.15, 1.0, // green
            0.1, 0.75, 0.8, 1.0, // aqua
            0.15, 0.2, 0.9, 1.0, // blue
            0.55, 0.1, 0.85, 1.0, // purple
            0.85, 0.1, 0.65, 1.0, // magenta
            0.4, 0.2, 0.1, 0.5, // semi-transparent
            0.1, 0.3, 0.2, 0.4, // semi-transparent
            0.0, 0.0, 0.0, 0.0, // transparent
            0.25, 0.6, 0.9, 1.0, // tail 1
            0.7, 0.3, 0.2, 0.8, // tail 2
            0.5, 0.5, 0.5, 0.5, // tail 3
        ];
        let n_px = sample.len() / 4;

        // 1. curves_l_row & curves_hs_row
        let lut: [f32; 4097] = std::array::from_fn(|i| {
            let t = i as f32 / 4096.0;
            (t * 0.85 + 0.15 * t * t).clamp(0.0, 1.0)
        });
        {
            let mut got = sample.clone();
            let mut expected = sample.clone();
            curves_l_row(&mut got, &lut);
            curves_l_row_scalar(&mut expected, &lut);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "curves_l_row mismatch at {i}: got={a} expected={b}"
                );
            }
        }
        for is_hue in [true, false] {
            let mut got = sample.clone();
            let mut expected = sample.clone();
            curves_hs_row(&mut got, &lut, is_hue);
            curves_hs_row_scalar(&mut expected, &lut, is_hue);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "curves_hs_row(is_hue={is_hue}) mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 2. dehaze_extract_transmission_row & dehaze_apply_row
        {
            let mut t_got = vec![0.0f32; n_px];
            let mut t_exp = vec![0.0f32; n_px];
            dehaze_extract_transmission_row(&sample, &mut t_got, 0.85);
            dehaze_extract_transmission_row_scalar(&sample, &mut t_exp, 0.85);
            for i in 0..n_px {
                assert!((t_got[i] - t_exp[i]).abs() < 1e-6);
            }
            let mut got = sample.clone();
            let mut expected = sample.clone();
            let air = [0.85, 0.88, 0.92];
            let air_luma = 0.2126 * air[0] + 0.7152 * air[1] + 0.0722 * air[2];
            dehaze_apply_row(&mut got, &t_got, air, air_luma, 0.2);
            dehaze_apply_row_scalar(&mut expected, &t_exp, air, air_luma, 0.2);
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "dehaze_apply_row mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 3. relief_apply_row
        {
            let w = n_px + 2;
            let row_u: Vec<f32> = (0..w)
                .map(|i| {
                    if i % 7 == 0 {
                        -1.0
                    } else {
                        (i as f32 * 0.07) % 1.0
                    }
                })
                .collect();
            let row_c: Vec<f32> = (0..w)
                .map(|i| {
                    if i == 3 {
                        -1.0
                    } else {
                        (i as f32 * 0.11) % 1.0
                    }
                })
                .collect();
            let row_d: Vec<f32> = (0..w)
                .map(|i| {
                    if i % 5 == 0 {
                        -1.0
                    } else {
                        (i as f32 * 0.13) % 1.0
                    }
                })
                .collect();
            let mut got = sample.clone();
            let mut expected = sample.clone();
            relief_apply_row(&row_u, &row_c, &row_d, &mut got, 2.0, 0.5, 0.6, 0.8);
            relief_apply_row_scalar(
                &row_u,
                &row_c,
                &row_d,
                &mut expected,
                n_px,
                2.0,
                0.5,
                0.6,
                0.8,
            );
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "relief_apply_row mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 4. vignette_span_row
        {
            let nx2: Vec<f32> = (0..n_px)
                .map(|i| {
                    let x = i as f32 / n_px as f32;
                    x * x
                })
                .collect();
            let mut got = sample.clone();
            let mut expected = sample.clone();
            vignette_span_row(&mut got, &nx2, 0.12, 0.35, 0.35 * 0.35, 1.0 / 0.55, 0.65);
            vignette_span_row_scalar(
                &mut expected,
                &nx2,
                0.12,
                0.35,
                0.35 * 0.35,
                1.0 / 0.55,
                0.65,
            );
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "vignette_span_row mismatch at {i}: got={a} expected={b}"
                );
            }
        }

        // 5. black_and_white_with_ranges_row (with and without tint)
        let ranges = [1.2, 0.9, 1.3, 0.8, 1.1, 0.7, 1.25, 0.95];
        for tint in [None, Some([1.0, 0.95, 0.88])] {
            let mut got = sample.clone();
            let mut expected = sample.clone();
            black_and_white_with_ranges_row(
                &mut got,
                [0.2126, 0.7152, 0.0722],
                tint,
                0.85,
                &ranges,
            );
            black_and_white_with_ranges_row_scalar(
                &mut expected,
                [0.2126, 0.7152, 0.0722],
                tint,
                0.85,
                &ranges,
            );
            for (i, (a, b)) in got.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "bw_with_ranges(tint={tint:?}) mismatch at {i}: got={a} expected={b}"
                );
            }
        }
    }

    #[test]
    fn batch14_row_kernels_match_scalar() {
        let mut sample = Vec::with_capacity(23 * 4);
        for i in 0..23 {
            let t = i as f32 / 22.0;
            let a = match i % 5 {
                0 => 0.0,
                1 => 0.45,
                2 => 0.8,
                _ => 1.0,
            };
            let (r, g, b) = if i == 11 || i == 19 {
                (0.92, 0.12, 0.08) // red-eye trigger
            } else {
                (
                    (0.05 + 0.9 * t).clamp(0.0, 1.0),
                    (0.15 + 0.7 * (1.0 - t)).clamp(0.0, 1.0),
                    (0.2 + 0.6 * ((i % 4) as f32 / 3.0)).clamp(0.0, 1.0),
                )
            };
            sample.extend_from_slice(&[r * a, g * a, b * a, a]);
        }

        // 1. levels_row (all channels)
        let lut: [f32; 4097] = std::array::from_fn(|i| {
            let x = i as f32 / 4096.0;
            (x * x * 0.7 + x * 0.3).clamp(0.0, 1.0)
        });
        for ch in 0..=3u8 {
            let mut got = sample.clone();
            let mut exp = sample.clone();
            levels_row(&mut got, &lut, 0.08, 0.88, ch);
            levels_row_scalar(&mut exp, &lut, 0.08, 0.88, ch);
            for (i, (a, b)) in got.iter().zip(exp.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "levels(ch={ch}) mismatch at {i}: {a} vs {b}"
                );
            }
        }

        // 2. curves_rgb_row (all channels)
        for ch in 0..=3u8 {
            let mut got = sample.clone();
            let mut exp = sample.clone();
            curves_rgb_row(&mut got, &lut, ch);
            curves_rgb_row_scalar(&mut exp, &lut, ch);
            for (i, (a, b)) in got.iter().zip(exp.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "curves_rgb(ch={ch}) mismatch at {i}: {a} vs {b}"
                );
            }
        }

        // 3. gradient_map_row
        let lut_r: [f32; 1025] = std::array::from_fn(|i| i as f32 / 1024.0);
        let lut_g: [f32; 1025] = std::array::from_fn(|i| (1.0 - i as f32 / 1024.0) * 0.8);
        let lut_b: [f32; 1025] =
            std::array::from_fn(|i| ((i as f32 / 1024.0) * 0.5 + 0.25).min(1.0));
        {
            let mut got = sample.clone();
            let mut exp = sample.clone();
            gradient_map_row(&mut got, &lut_r, &lut_g, &lut_b);
            gradient_map_row_scalar(&mut exp, &lut_r, &lut_g, &lut_b);
            for (i, (a, b)) in got.iter().zip(exp.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "gradient_map mismatch at {i}: {a} vs {b}"
                );
            }
        }

        // 4. black_and_white_row
        for tint in [None, Some([1.0, 0.9, 0.78])] {
            let mut got = sample.clone();
            let mut exp = sample.clone();
            black_and_white_row(&mut got, [0.299, 0.587, 0.114], tint, 0.8);
            black_and_white_row_scalar(&mut exp, [0.299, 0.587, 0.114], tint, 0.8);
            for (i, (a, b)) in got.iter().zip(exp.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "bw(tint={tint:?}) mismatch at {i}: {a} vs {b}"
                );
            }
        }

        // 5. extract_linear_luma_row + edge_detect_sobel_row
        {
            let mut l_got = vec![0.0f32; 23];
            let mut l_exp = vec![0.0f32; 23];
            extract_linear_luma_row(&sample, &mut l_got);
            extract_linear_luma_row_scalar(&sample, &mut l_exp);
            for (i, (a, b)) in l_got.iter().zip(l_exp.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "extract_linear_luma mismatch at {i}: {a} vs {b}"
                );
            }

            let row_m: Vec<f32> = (0..25).map(|i| (i as f32 * 0.03) % 1.0).collect();
            let row_c: Vec<f32> = (0..25).map(|i| ((i as f32 * 0.07) + 0.2) % 1.0).collect();
            let row_p: Vec<f32> = (0..25).map(|i| ((i as f32 * 0.11) + 0.4) % 1.0).collect();
            let mut d_got = sample.clone();
            let mut d_exp = sample.clone();
            edge_detect_sobel_row(&row_m, &row_c, &row_p, &mut d_got, 1.5);
            edge_detect_sobel_row_scalar(&row_m, &row_c, &row_p, &mut d_exp, 1.5);
            for (i, (a, b)) in d_got.iter().zip(d_exp.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-5,
                    "edge_detect_sobel mismatch at {i}: {a} vs {b}"
                );
            }
        }

        // 8. red_eye_row
        {
            let mut got = sample.clone();
            let mut exp = sample.clone();
            red_eye_row(&mut got, 0.85, 1.5);
            red_eye_row_scalar(&mut exp, 0.85, 1.5);
            for (i, (a, b)) in got.iter().zip(exp.iter()).enumerate() {
                assert!((a - b).abs() < 1e-5, "red_eye mismatch at {i}: {a} vs {b}");
            }
        }
    }

    #[test]
    fn batch15_kernels_match_scalar() {
        // 1. box_blur_scalar_horiz_band_simd (bitwise exact!)
        let (w, h) = (37usize, 19usize);
        let src: Vec<f32> = (0..w * h).map(|i| ((i * 17) % 101) as f32 * 0.01).collect();
        for r in [1i64, 3, 7] {
            let inv_w = 1.0 / (2 * r + 1) as f32;
            let mut got = vec![0.0f32; w * h];
            let mut exp = vec![0.0f32; w * h];
            box_blur_scalar_horiz_band_simd(&src, &mut got, w, r, inv_w);
            box_blur_scalar_horiz_band_scalar(&src, &mut exp, w, r, inv_w);
            for (i, (a, b)) in got.iter().zip(exp.iter()).enumerate() {
                assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "box_blur_horiz(r={r}) bitwise mismatch at {i}: {a} vs {b}"
                );
            }
        }

        // 2. noise_sigma_extract_row
        let mut rgba = Vec::with_capacity(23 * 4);
        for i in 0..23u8 {
            rgba.extend_from_slice(&[
                i.wrapping_mul(11),
                i.wrapping_mul(23),
                i.wrapping_mul(37),
                if i % 6 == 0 { 0 } else { 255 },
            ]);
        }
        let mut l_got = vec![0.0f32; 23];
        let mut a_got = vec![0.0f32; 23];
        let mut l_exp = vec![0.0f32; 23];
        let mut a_exp = vec![0.0f32; 23];
        noise_sigma_extract_row(&rgba, &mut l_got, &mut a_got);
        noise_sigma_extract_row_scalar(&rgba, &mut l_exp, &mut a_exp);
        for i in 0..23 {
            assert!((l_got[i] - l_exp[i]).abs() < 1e-4, "luma mismatch at {i}");
            assert!(
                (a_got[i] - a_exp[i]).abs() < 1e-4,
                "anscombe mismatch at {i}"
            );
        }

        // 3. noise_sigma_diffs_slopes_row
        let mut d_got = vec![0.0f32; 17];
        let mut s_got = vec![0.0f32; 17];
        let mut d_exp = vec![0.0f32; 17];
        let mut s_exp = vec![0.0f32; 17];
        noise_sigma_diffs_slopes_row(
            &a_got[0..17],
            &a_got[3..20],
            &a_got[6..23],
            &l_got[0..17],
            &l_got[3..20],
            &l_got[6..23],
            &mut d_got,
            &mut s_got,
        );
        noise_sigma_diffs_slopes_row_scalar(
            &a_got[0..17],
            &a_got[3..20],
            &a_got[6..23],
            &l_got[0..17],
            &l_got[3..20],
            &l_got[6..23],
            &mut d_exp,
            &mut s_exp,
        );
        for i in 0..17 {
            assert!((d_got[i] - d_exp[i]).abs() < 1e-5, "diff mismatch at {i}");
            assert!((s_got[i] - s_exp[i]).abs() < 1e-5, "slope mismatch at {i}");
        }

        // 4. abs_sub_scalar_in_place
        let mut v_got = d_got.clone();
        let mut v_exp: Vec<f32> = d_got.iter().map(|&x| (x - 0.123).abs()).collect();
        abs_sub_scalar_in_place(&mut v_got, 0.123);
        for (i, (a, b)) in v_got.iter().zip(v_exp.iter_mut()).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "abs_sub mismatch at {i}");
        }
    }

    #[test]
    fn batch16_kernels_match_scalar() {
        // 1. convolve_horizontal_interior bitwise parity
        let width = 73usize;
        let row_len = width * 4;
        let radius = 5usize;
        let kernel: Vec<f32> = (0..=radius * 2)
            .map(|i| {
                let d = i as f32 - radius as f32;
                1.0 / (1.0 + d * d)
            })
            .collect();
        let src_row: Vec<f32> = (0..row_len)
            .map(|i| ((i * 37) % 251) as f32 / 251.0)
            .collect();
        let inner_start_f = radius * 4;
        let inner_floats = (width - 2 * radius) * 4;
        let mut dst_simd = vec![0.0f32; row_len];
        let mut dst_scalar = vec![0.0f32; row_len];
        convolve_horizontal_interior(
            &mut dst_simd,
            &src_row,
            inner_start_f,
            inner_floats,
            &kernel,
            radius,
        );
        convolve_horizontal_interior_scalar(
            &mut dst_scalar,
            &src_row,
            inner_start_f,
            inner_floats,
            &kernel,
            radius,
        );
        assert_eq!(dst_simd, dst_scalar);

        // 2. convolve_vertical_row bitwise parity
        let h = 19usize;
        let img: Vec<f32> = (0..h * row_len)
            .map(|i| ((i * 53) % 257) as f32 / 257.0)
            .collect();
        for y in [0, 3, 9, h - 1] {
            let mut v_simd = vec![0.0f32; row_len];
            let mut v_scalar = vec![0.0f32; row_len];
            convolve_vertical_row(&mut v_simd, &img, row_len, h, y, &kernel, radius);
            let last_y = h as i64 - 1;
            let top_offs: Vec<usize> = (1..=radius)
                .map(|k| (y as i64 - k as i64).clamp(0, last_y) as usize * row_len)
                .collect();
            let bot_offs: Vec<usize> = (1..=radius)
                .map(|k| (y as i64 + k as i64).clamp(0, last_y) as usize * row_len)
                .collect();
            convolve_vertical_row_scalar(
                &mut v_scalar,
                &img,
                y * row_len,
                &top_offs,
                &bot_offs,
                &kernel,
                radius,
            );
            assert_eq!(v_simd, v_scalar);
        }

        // 3. radial_blur_row bitwise parity against radial_blur_pixel
        let samples = 12usize;
        let strength = 0.25f32;
        let inv_n = 1.0 / samples as f32;
        let step_t = inv_n * strength;
        let max_t = ((samples - 1) as f32) * step_t;
        let cx = width as f32 * 0.5;
        let cy = h as f32 * 0.5;
        let fy = 7.0f32;
        let mut r_simd = vec![0.0f32; row_len];
        radial_blur_row(
            &mut r_simd,
            &img,
            width,
            h,
            fy,
            cx,
            cy,
            samples,
            step_t,
            inv_n,
        );
        let max_x = (width - 1) as f32;
        let max_y = (h - 1) as f32;
        let dy = fy - cy;
        let dy_step = dy * step_t;
        let end_y = fy - dy * max_t;
        let y_safe = end_y >= 0.0 && end_y <= max_y;
        let mut r_ref = vec![0.0f32; row_len];
        for x in 0..width {
            let fx = x as f32;
            let dx = fx - cx;
            let dx_step = dx * step_t;
            let end_x = fx - dx * max_t;
            let out = radial_blur_pixel(
                &img,
                row_len,
                fx + 0.5,
                fy + 0.5,
                dx_step,
                dy_step,
                samples,
                inv_n,
                y_safe && end_x >= 0.0 && end_x <= max_x,
                max_x + 0.5,
                max_y + 0.5,
            );
            r_ref[x * 4..x * 4 + 4].copy_from_slice(&out);
        }
        assert_eq!(r_simd, r_ref);

        // 4. merged_geo_warp_band parity against scalar
        let mut g_simd = vec![0.0f32; h * row_len];
        let mut g_scalar = vec![0.0f32; h * row_len];
        merged_geo_warp_band(
            &mut g_simd,
            &img,
            width,
            h,
            0,
            None,
            -0.15,
            0.04,
            1.01,
            0.99,
            0.4,
            0.1,
            1.0,
            width as f32,
            h as f32,
            0.0,
            0.0,
        );
        merged_geo_warp_band_scalar(
            &mut g_scalar,
            &img,
            width,
            h,
            0,
            None,
            -0.15,
            0.04,
            1.01,
            0.99,
            0.4,
            0.1,
            1.0,
            width as f32,
            h as f32,
            0.0,
            0.0,
        );
        for (a, b) in g_simd.iter().zip(g_scalar.iter()) {
            assert!((a - b).abs() < 1e-5, "geo warp mismatch: {a} vs {b}");
        }
    }

    #[test]
    fn batch17_kernels_match_scalar() {
        let width = 65usize;
        let row_len = width * 4;
        let r = 4usize;
        let inv_w = 1.0 / (2 * r + 1) as f32;
        let rows: Vec<Vec<f32>> = (0..4)
            .map(|k| {
                (0..row_len)
                    .map(|i| (((i + k * 19) * 41) % 251) as f32 / 251.0)
                    .collect()
            })
            .collect();
        let mut dst_4: Vec<Vec<f32>> = (0..4).map(|_| vec![0.0f32; row_len]).collect();
        let mut dst_1: Vec<Vec<f32>> = (0..4).map(|_| vec![0.0f32; row_len]).collect();
        let mut acc_4 = [[0.1f32, 0.2, 0.3, 0.4]; 4];
        let mut acc_1 = acc_4;
        let (d0, rest) = dst_4.split_at_mut(1);
        let (d1, rest) = rest.split_at_mut(1);
        let (d2, d3) = rest.split_at_mut(1);
        let [a0, a1, a2, a3] = &mut acc_4;
        blur_horizontal_4rows_interior(
            &rows[0],
            &rows[1],
            &rows[2],
            &rows[3],
            &mut d0[0],
            &mut d1[0],
            &mut d2[0],
            &mut d3[0],
            a0,
            a1,
            a2,
            a3,
            r,
            width - r - 1,
            r,
            inv_w,
        );
        for k in 0..4 {
            blur_horizontal_interior(
                &rows[k],
                &mut dst_1[k],
                &mut acc_1[k],
                r,
                width - r - 1,
                r,
                inv_w,
            );
            assert_eq!(dst_4[k], dst_1[k]);
            assert_eq!(acc_4[k], acc_1[k]);
        }

        let mut hp_simd: Vec<f32> = (0..100)
            .map(|i| {
                if i % 4 == 3 {
                    if i == 39 {
                        0.5
                    } else {
                        1.0
                    }
                } else {
                    (i as f32) * 0.009
                }
            })
            .collect();
        let low: Vec<f32> = (0..100)
            .map(|i| {
                if i % 4 == 3 {
                    1.0
                } else {
                    ((i * 7) % 100) as f32 * 0.01
                }
            })
            .collect();
        let mut hp_scalar = hp_simd.clone();
        high_pass_blend_row(&mut hp_simd, &low);
        high_pass_blend_row_scalar(&mut hp_scalar, &low);
        assert_eq!(hp_simd, hp_scalar);

        let img: Vec<f32> = (0..512).map(|i| ((i * 29) % 239) as f32 / 239.0).collect();
        let offs = [0usize, 16, 44, 88, 128, 176];
        let mut mb_simd = vec![0.0f32; 148];
        let mut mb_scalar = vec![0.0f32; 148];
        motion_blur_row_interior(&mut mb_simd, &img, &offs, 1.0 / offs.len() as f32);
        motion_blur_row_interior_scalar(&mut mb_scalar, &img, &offs, 1.0 / offs.len() as f32);
        assert_eq!(mb_simd, mb_scalar);
    }

    #[test]
    fn batch18_png_unfilter_kernels_match_scalar() {
        let len = 132usize;
        let prev: Vec<u8> = (0..len).map(|i| ((i * 53 + 17) & 0xFF) as u8).collect();
        let base: Vec<u8> = (0..len).map(|i| ((i * 31 + 91) & 0xFF) as u8).collect();

        // Up
        let mut up_simd = base.clone();
        let mut up_ref = base.clone();
        unfilter_png_up_row(&mut up_simd, &prev);
        for i in 0..len {
            up_ref[i] = up_ref[i].wrapping_add(prev[i]);
        }
        assert_eq!(up_simd, up_ref);

        // Sub (4ch)
        let mut sub_simd = base.clone();
        let mut sub_ref = base.clone();
        unfilter_png_sub4_row(&mut sub_simd);
        for i in 4..len {
            sub_ref[i] = sub_ref[i].wrapping_add(sub_ref[i - 4]);
        }
        assert_eq!(sub_simd, sub_ref);

        // Avg (4ch)
        let mut avg_simd = base.clone();
        let mut avg_ref = base.clone();
        unfilter_png_avg4_row(&mut avg_simd, &prev);
        for i in 0..4 {
            avg_ref[i] = avg_ref[i].wrapping_add(prev[i] >> 1);
        }
        for i in 4..len {
            let pred = ((u16::from(avg_ref[i - 4]) + u16::from(prev[i])) >> 1) as u8;
            avg_ref[i] = avg_ref[i].wrapping_add(pred);
        }
        assert_eq!(avg_simd, avg_ref);

        // Paeth (4ch)
        let mut paeth_simd = base.clone();
        let mut paeth_ref = base.clone();
        unfilter_png_paeth4_row(&mut paeth_simd, &prev);
        unfilter_png_paeth4_row_scalar(&mut paeth_ref, &prev);
        assert_eq!(paeth_simd, paeth_ref);
    }

    #[test]
    fn batch19_kernels_match_scalar() {
        let n = 37usize;
        let mut src = vec![0.0f32; n * 4];
        let mut low = vec![0.0f32; n * 4];
        for i in 0..n {
            src[i * 4] = (i as f32 * 0.031) % 1.0;
            src[i * 4 + 1] = (i as f32 * 0.057 + 0.1) % 1.0;
            src[i * 4 + 2] = (i as f32 * 0.073 + 0.2) % 1.0;
            src[i * 4 + 3] = if i % 7 == 0 {
                0.0
            } else if i % 5 == 0 {
                0.6
            } else {
                1.0
            };
            low[i * 4] = (i as f32 * 0.023 + 0.05) % 1.0;
            low[i * 4 + 1] = (i as f32 * 0.041 + 0.15) % 1.0;
            low[i * 4 + 2] = (i as f32 * 0.061 + 0.25) % 1.0;
            low[i * 4 + 3] = src[i * 4 + 3];
        }

        // clarity_blend_row
        let mut c_simd = src.clone();
        let mut c_ref = src.clone();
        clarity_blend_row(&mut c_simd, &low, 0.75);
        clarity_blend_row_scalar(&mut c_ref, &low, 0.75);
        for (a, b) in c_simd.iter().zip(c_ref.iter()) {
            assert!((a - b).abs() < 1e-5, "clarity mismatch: {a} vs {b}");
        }

        // guided_detail_apply_ab_row (both midtone_weighted modes)
        let luma: Vec<f32> = (0..n)
            .map(|i| {
                if i % 7 == 0 {
                    0.0
                } else {
                    (i as f32 + 1.0) / (n as f32 + 2.0)
                }
            })
            .collect();
        let mean_a: Vec<f32> = (0..n).map(|i| 0.4 + (i as f32 * 0.013) % 0.5).collect();
        let mean_b: Vec<f32> = (0..n).map(|i| 0.05 + (i as f32 * 0.017) % 0.2).collect();
        for mw in [false, true] {
            let mut g_simd = src.clone();
            let mut g_ref = src.clone();
            guided_detail_apply_ab_row(&mut g_simd, &luma, &mean_a, &mean_b, 0.6, mw);
            guided_detail_apply_ab_row_scalar(&mut g_ref, &luma, &mean_a, &mean_b, 0.6, mw);
            for (a, b) in g_simd.iter().zip(g_ref.iter()) {
                assert!(
                    (a - b).abs() < 1e-5,
                    "guided_detail_ab (mw={mw}) mismatch: {a} vs {b}"
                );
            }
        }

        // relief_extract_heights_row (both modes)
        for is_alpha in [false, true] {
            let mut r_simd = vec![0.0f32; n];
            let mut r_ref = vec![0.0f32; n];
            relief_extract_heights_row(&src, &mut r_simd, is_alpha);
            relief_extract_heights_row_scalar(&src, &mut r_ref, is_alpha);
            for (a, b) in r_simd.iter().zip(r_ref.iter()) {
                assert!(
                    (a - b).abs() < 1e-6,
                    "relief_extract (alpha={is_alpha}) mismatch: {a} vs {b}"
                );
            }
        }

        // box_blur_diff_f64_to_f32 & box_blur_vert_accum_f64 (bit-exact)
        let hi: Vec<f64> = (0..n).map(|i| (i as f64 + 3.0) * 1.37).collect();
        let lo: Vec<f64> = (0..n).map(|i| (i as f64) * 0.91).collect();
        let inv = 1.0 / 41.0;
        let mut diff_simd = vec![0.0f32; n];
        let mut diff_ref = vec![0.0f32; n];
        box_blur_diff_f64_to_f32(&hi, &lo, &mut diff_simd, inv);
        for i in 0..n {
            diff_ref[i] = ((hi[i] - lo[i]) * inv) as f32;
        }
        assert_eq!(diff_simd, diff_ref);

        let src_f32: Vec<f32> = (0..n).map(|i| (i as f32) * 0.125).collect();
        let mut acc_simd = vec![0.0f64; n];
        let mut acc_ref = vec![0.0f64; n];
        box_blur_vert_accum_f64(&lo, &src_f32, &mut acc_simd);
        for i in 0..n {
            acc_ref[i] = lo[i] + f64::from(src_f32[i]);
        }
        assert_eq!(acc_simd, acc_ref);

        // planar_rgba8_interleave (with and without alpha)
        let pr: Vec<u8> = (0..n).map(|i| (i * 7) as u8).collect();
        let pg: Vec<u8> = (0..n).map(|i| (i * 13 + 3) as u8).collect();
        let pb: Vec<u8> = (0..n).map(|i| (i * 29 + 11) as u8).collect();
        let pa: Vec<u8> = (0..n).map(|i| (i * 41 + 5) as u8).collect();
        for alpha in [Some(pa.as_slice()), None] {
            let mut p_simd = vec![0u8; n * 4];
            let mut p_ref = vec![0u8; n * 4];
            planar_rgba8_interleave(&pr, &pg, &pb, alpha, &mut p_simd);
            planar_rgba8_interleave_scalar(&pr, &pg, &pb, alpha, &mut p_ref);
            assert_eq!(p_simd, p_ref);
        }
    }

    #[test]
    fn batch20_kernels_match_scalar() {
        let n = 53usize;
        let rgba: Vec<u8> = (0..n * 4).map(|i| ((i * 37 + 11) & 0xFF) as u8).collect();

        // rgba8_deinterleave_planes (with and without alpha)
        for with_a in [true, false] {
            let (mut r_s, mut g_s, mut b_s, mut a_s) =
                (vec![0u8; n], vec![0u8; n], vec![0u8; n], vec![0u8; n]);
            let (mut r_r, mut g_r, mut b_r, mut a_r) =
                (vec![0u8; n], vec![0u8; n], vec![0u8; n], vec![0u8; n]);
            rgba8_deinterleave_planes(
                &rgba,
                &mut r_s,
                &mut g_s,
                &mut b_s,
                if with_a { Some(&mut a_s) } else { None },
            );
            rgba8_deinterleave_planes_scalar(
                &rgba,
                &mut r_r,
                &mut g_r,
                &mut b_r,
                if with_a { Some(&mut a_r) } else { None },
            );
            assert_eq!(r_s, r_r);
            assert_eq!(g_s, g_r);
            assert_eq!(b_s, b_r);
            if with_a {
                assert_eq!(a_s, a_r);
            }
        }

        // rgb24_to_rgba8
        let rgb: Vec<u8> = (0..n * 3).map(|i| ((i * 23 + 7) & 0xFF) as u8).collect();
        let mut out_s = vec![0u8; n * 4];
        let mut out_r = vec![0u8; n * 4];
        rgb24_to_rgba8(&rgb, &mut out_s);
        rgb24_to_rgba8_scalar(&rgb, &mut out_r);
        assert_eq!(out_s, out_r);

        // l8_to_rgba8
        let l8: Vec<u8> = (0..n).map(|i| ((i * 19 + 3) & 0xFF) as u8).collect();
        let mut l_s = vec![0u8; n * 4];
        let mut l_r = vec![0u8; n * 4];
        l8_to_rgba8(&l8, &mut l_s);
        for (i, &v) in l8.iter().enumerate() {
            l_r[i * 4..i * 4 + 4].copy_from_slice(&[v, v, v, 255]);
        }
        assert_eq!(l_s, l_r);

        // sum_rgba_f32_slice
        let f32s: Vec<f32> = (0..n * 4).map(|i| ((i % 29) as f32) * 0.03).collect();
        let s_simd = sum_rgba_f32_slice(&f32s);
        let s_ref = sum_rgba_f32_slice_scalar(&f32s);
        for c in 0..4 {
            assert!(
                (s_simd[c] - s_ref[c]).abs() < 1e-4,
                "sum_rgba[{c}]: {} vs {}",
                s_simd[c],
                s_ref[c]
            );
        }
    }

    #[test]
    fn batch21_kernels_match_scalar() {
        // micro_contrast_row_sum
        let w = 73usize;
        let prev: Vec<f32> = (0..w).map(|i| ((i * 7 + 3) % 100) as f32 * 0.01).collect();
        let curr: Vec<f32> = (0..w).map(|i| ((i * 11 + 5) % 100) as f32 * 0.01).collect();
        let next: Vec<f32> = (0..w).map(|i| ((i * 13 + 1) % 100) as f32 * 0.01).collect();
        let mc_s = micro_contrast_row_sum(&prev, &curr, &next);
        let mc_r = micro_contrast_row_sum_scalar(&prev, &curr, &next, w);
        assert!((mc_s - mc_r).abs() < 1e-6, "mc: {mc_s} vs {mc_r}");

        // sat_accum_row_f32_to_f64
        let prev64: Vec<f64> = (0..w).map(|i| i as f64 * 0.37).collect();
        let mut dst_s = vec![0.0f64; w];
        let mut dst_r = vec![0.0f64; w];
        sat_accum_row_f32_to_f64(&curr, &prev64, &mut dst_s);
        sat_accum_row_f32_to_f64_scalar(&curr, &prev64, &mut dst_r, w);
        for i in 0..w {
            assert!(
                (dst_s[i] - dst_r[i]).abs() < 1e-9,
                "sat[{i}]: {} vs {}",
                dst_s[i],
                dst_r[i]
            );
        }

        // hf_ratio_row_energies
        let r1t: Vec<f64> = (0..w + 1).map(|i| i as f64 * 0.11).collect();
        let r1b: Vec<f64> = (0..w + 1).map(|i| i as f64 * 0.23 + 1.0).collect();
        let r4t: Vec<f64> = (0..w + 1).map(|i| i as f64 * 0.07).collect();
        let r4b: Vec<f64> = (0..w + 1).map(|i| i as f64 * 0.31 + 2.0).collect();
        let (e1_s, e4_s) = hf_ratio_row_energies(&curr, &r1t, &r1b, &r4t, &r4b);
        let (e1_r, e4_r) = hf_ratio_row_energies_scalar(&curr, &r1t, &r1b, &r4t, &r4b, w);
        assert!((e1_s - e1_r).abs() < 1e-9, "e1: {e1_s} vs {e1_r}");
        assert!((e4_s - e4_r).abs() < 1e-9, "e4: {e4_s} vs {e4_r}");

        // noise_row
        let base_row: Vec<f32> = (0..w * 4)
            .map(|i| match i % 4 {
                3 => {
                    if (i / 4) % 11 == 0 {
                        0.0
                    } else if (i / 4) % 5 == 0 {
                        0.6
                    } else {
                        1.0
                    }
                }
                _ => ((i * 17 + 3) % 97) as f32 / 120.0,
            })
            .collect();
        let mut n_s = base_row.clone();
        let mut n_r = base_row.clone();
        noise_row(&mut n_s, 0.35, 0x1234_5678, 0x9E37_79B9_7F4A_7C15, -5);
        noise_row_scalar(&mut n_r, 0.35, 0x1234_5678, 0x9E37_79B9_7F4A_7C15, -5);
        assert_eq!(n_s, n_r);

        // film_grain_row (block_w = 1 and block_w = 3)
        for &(bw, rem) in &[(1usize, 1usize), (3, 2), (5, 4)] {
            let mut fg_s = base_row.clone();
            let mut fg_r = base_row.clone();
            film_grain_row(
                &mut fg_s,
                bw,
                rem,
                17,
                0xDEAD_BEEF,
                0x1234_5678_9ABC_DEF0,
                0.125,
            );
            film_grain_row_scalar(
                &mut fg_r,
                bw,
                rem,
                17,
                0xDEAD_BEEF,
                0x1234_5678_9ABC_DEF0,
                0.125,
            );
            for i in 0..fg_s.len() {
                assert!(
                    (fg_s[i] - fg_r[i]).abs() < 1e-6,
                    "fg(bw={bw})[{i}]: {} vs {}",
                    fg_s[i],
                    fg_r[i]
                );
            }
        }
    }

    #[test]
    fn batch22_kernels_match_scalar() {
        // collect_unit_bucket_single & multi
        let vals: Vec<f32> = (0..257).map(|i| (i as f32) / 256.0).collect();
        let mut s_simd = Vec::new();
        let mut s_ref = Vec::new();
        collect_unit_bucket_single(&vals, 2047, &mut s_simd);
        collect_unit_bucket_single_scalar(&vals, 2047, &mut s_ref);
        assert_eq!(s_simd, s_ref);

        let mut b2s = [u8::MAX; 4096];
        b2s[0] = 0;
        b2s[1024] = 1;
        b2s[4095] = 2;
        let mut m_simd = vec![Vec::new(); 3];
        let mut m_ref = vec![Vec::new(); 3];
        collect_unit_bucket_multi(&vals, &b2s, &mut m_simd);
        collect_unit_bucket_multi_scalar(&vals, &b2s, &mut m_ref);
        assert_eq!(m_simd, m_ref);

        // stats_scan_batch8
        let mut decode = [0.0f32; 256];
        let mut inv_u8 = [0.0f32; 256];
        for i in 0..256 {
            decode[i] = (i as f32 / 255.0) * (i as f32 / 255.0);
            if i > 0 {
                inv_u8[i] = 1.0 / i as f32;
            }
        }
        let px32: [u8; 32] = [
            10, 20, 30, 255, 200, 120, 80, 255, 50, 220, 60, 255, 40, 50, 240, 255, 0, 0, 0, 255,
            255, 255, 255, 255, 180, 140, 100, 255, 128, 128, 128, 255,
        ];
        let mut lg = [0.0f32; 8];
        let mut lin = [0.0f32; 8];
        let mut sat = [0.0f32; 8];
        if let Some(b) = stats_scan_batch8(
            &px32,
            &decode,
            &inv_u8,
            0.05,
            0.75,
            0.004,
            Some(&mut lg),
            &mut lin,
            &mut sat,
        ) {
            for k in 0..8 {
                let (r, g, bl) = (px32[k * 4], px32[k * 4 + 1], px32[k * 4 + 2]);
                let exp_lb = ((299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(bl) + 500)
                    / 1000) as u8;
                assert_eq!(b.luma_bytes[k], exp_lb);
                assert_eq!(b.dark_bytes[k], r.min(g).min(bl));
                let exp_lin = 0.2126 * decode[r as usize]
                    + 0.7152 * decode[g as usize]
                    + 0.0722 * decode[bl as usize];
                assert!((lin[k] - exp_lin).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn batch23_kernels_match_scalar() {
        // linear_gradient_mask_span
        let base: Vec<f32> = (0..68)
            .map(|i| ((i * 19 + 7) % 100) as f32 / 100.0)
            .collect();
        for &inv in &[false, true] {
            let mut a = base.clone();
            let mut b = base.clone();
            linear_gradient_mask_span(&mut a, -0.15, 0.08, inv);
            linear_gradient_mask_span_scalar(&mut b, -0.15, 0.08, inv);
            for i in 0..a.len() {
                assert!((a[i] - b[i]).abs() < 1e-6, "lin[{i}]: {} vs {}", a[i], b[i]);
            }
        }
        // radial_gradient_mask_span (smooth and hard edge)
        for &inv in &[false, true] {
            for &(inner, inv_f) in &[(0.25, 1.0 / 0.75), (1.0, 0.0)] {
                let mut a = base.clone();
                let mut b = base.clone();
                radial_gradient_mask_span(
                    &mut a,
                    -1.1,
                    0.14,
                    0.12,
                    inner,
                    inner * inner,
                    inv_f,
                    inv,
                );
                radial_gradient_mask_span_scalar(
                    &mut b,
                    -1.1,
                    0.14,
                    0.12,
                    inner,
                    inner * inner,
                    inv_f,
                    inv,
                );
                for i in 0..a.len() {
                    assert!(
                        (a[i] - b[i]).abs() < 1e-6,
                        "rad(inv={inv},inner={inner})[{i}]: {} vs {}",
                        a[i],
                        b[i]
                    );
                }
            }
        }
        // liquify_row_unclipped (Push, Pinch, Twirl)
        let (src_w, src_h) = (24usize, 16usize);
        let src: Vec<f32> = (0..src_w * src_h * 4)
            .map(|i| ((i * 13 + 5) % 251) as f32 / 255.0)
            .collect();
        let row_pts = vec![(8.5, -1.5, 2.25), (15.0, 2.0, 4.0)];
        for mode in 0u8..=2 {
            let params = LiquifyRowParams {
                mode,
                x_lo: 2,
                x_hi: 21,
                origin_x_f: 0.0,
                step_f: 1.0,
                inv_step: 1.0,
                document_y: 8.0,
                r2: 64.0,
                inv_r: 1.0 / 8.0,
                clamped_strength: 0.7,
                push_x: 2.5,
                push_y: -1.5,
                src_origin_x_f: 0.0,
                src_origin_y_f: 0.0,
                width_f: src_w as f64,
                height_f: src_h as f64,
                src_w,
                src_h,
            };
            let mut a = vec![0.5f32; src_w * 4];
            let mut b = vec![0.5f32; src_w * 4];
            liquify_row_unclipped(&mut a, &src, &row_pts, &params);
            liquify_row_unclipped_scalar(&mut b, &src, &row_pts, &params);
            for i in 0..a.len() {
                assert!(
                    (a[i] - b[i]).abs() < 1e-5,
                    "liq(mode={mode})[{i}]: {} vs {}",
                    a[i],
                    b[i]
                );
            }
        }
    }

    #[test]
    fn batch24_kernels_match_scalar() {
        let rgba: Vec<u8> = (0..68)
            .map(|i| match i % 4 {
                3 => match (i / 4) % 4 {
                    0 => 0,
                    1 => 128,
                    2 => 255,
                    _ => 200,
                },
                _ => ((i * 29 + 11) % 256) as u8,
            })
            .collect();
        let mut f_simd = vec![0.0f32; rgba.len()];
        let mut f_ref = vec![0.0f32; rgba.len()];
        rgba8_to_premul_f32_row(&rgba, &mut f_simd);
        rgba8_to_premul_f32_row_scalar(&rgba, &mut f_ref);
        for i in 0..f_simd.len() {
            assert!(
                (f_simd[i] - f_ref[i]).abs() < 1e-6,
                "to_premul[{i}]: {} vs {}",
                f_simd[i],
                f_ref[i]
            );
        }

        let mut u_simd = vec![0u8; rgba.len()];
        let mut u_ref = vec![0u8; rgba.len()];
        premul_f32_to_rgba8_row(&f_simd, &mut u_simd);
        premul_f32_to_rgba8_row_scalar(&f_simd, &mut u_ref);
        assert_eq!(u_simd, u_ref);

        // orient_rgba8_band on non-multiple-of-4 dimensions (17x13) for orientations 2..=8
        let (w, h) = (17usize, 13usize);
        let src: Vec<u8> = (0..w * h * 4)
            .map(|i| ((i * 37 + 13) % 256) as u8)
            .collect();
        for ori in 2u8..=8 {
            let (ow, oh) = yanshi_core::orientation::output_size(w, h, u32::from(ori));
            let mut got = vec![0u8; ow * oh * 4];
            orient_rgba8_band(&src, w, h, ow, ori, 0, oh, &mut got);
            let mut exp = vec![0u8; ow * oh * 4];
            for y in 0..oh {
                for x in 0..ow {
                    let (sx, sy) =
                        yanshi_core::orientation::source_coord(x, y, w, h, u32::from(ori));
                    exp[(y * ow + x) * 4..(y * ow + x) * 4 + 4]
                        .copy_from_slice(&src[(sy * w + sx) * 4..(sy * w + sx) * 4 + 4]);
                }
            }
            assert_eq!(got, exp, "orient_rgba8_band mismatch for orientation {ori}");
        }
    }

    #[test]
    fn rgb_ssd_u8_row_matches_scalar_bitwise() {
        let a: Vec<u8> = (0..132).map(|i| ((i * 19 + 7) & 255) as u8).collect();
        let b: Vec<u8> = (0..132).map(|i| ((i * 31 + 13) & 255) as u8).collect();
        for n in [0usize, 1, 3, 4, 7, 8, 9, 17, 33] {
            let len = n * 4;
            assert_eq!(
                rgb_ssd_u8_row(&a[..len], &b[..len]),
                rgb_ssd_u8_row_scalar(&a[..len], &b[..len], n)
            );
        }
    }

    #[test]
    fn sample_affine_rgba8_interior_span_matches_scalar_bitwise() {
        let sw = 16usize;
        let sh = 16usize;
        let src: Vec<u8> = (0..sw * sh * 4)
            .map(|i| ((i * 23 + 5) & 255) as u8)
            .collect();
        let mut dst_simd = vec![0u8; 19 * 4];
        let mut dst_scalar = vec![0u8; 19 * 4];
        let sx0 = (2i64 << 16) + 12345;
        let sy0 = (3i64 << 16) + 54321;
        let sx_step = 31234i64;
        let sy_step = 19876i64;
        sample_affine_rgba8_interior_span(&src, sw, &mut dst_simd, sx0, sy0, sx_step, sy_step);
        sample_affine_rgba8_interior_span_scalar(
            &src,
            sw,
            &mut dst_scalar,
            19,
            sx0,
            sy0,
            sx_step,
            sy_step,
        );
        assert_eq!(dst_simd, dst_scalar);
    }

    #[test]
    fn blit_rgba8_and_linear_rows_match_scalar_bitwise() {
        let table = crate::color::srgb_decode_table();
        let alut = u8_alpha_lut();
        let mut src8: Vec<u8> = (0..23 * 4).map(|i| ((i * 37 + 11) & 255) as u8).collect();
        // Force edge alpha values: 0, 255, semi
        for px in src8[..16].chunks_exact_mut(4) {
            px[3] = 255;
        }
        for px in src8[16..32].chunks_exact_mut(4) {
            px[3] = 0;
        }
        let dst_init: Vec<f32> = (0..23 * 4)
            .map(|i| ((i * 13) % 100) as f32 * 0.01)
            .collect();
        for factor in [1.0f32, 0.65f32] {
            let mut d_simd = dst_init.clone();
            let mut d_scalar = dst_init.clone();
            blit_rgba8_row(&mut d_simd, &src8, table, factor);
            blit_rgba8_row_scalar(&mut d_scalar, &src8, table, alut, factor, 23);
            assert_eq!(d_simd, d_scalar);
        }
        let src_lin: Vec<f32> = (0..23 * 3)
            .map(|i| ((i * 17) % 100) as f32 * 0.01)
            .collect();
        for factor in [1.0f32, 0.65f32] {
            let mut d_simd = dst_init.clone();
            let mut d_scalar = dst_init.clone();
            blit_linear_row(&mut d_simd, &src_lin, factor);
            blit_linear_row_scalar(&mut d_scalar, &src_lin, factor, 23);
            assert_eq!(d_simd, d_scalar);
        }
    }

    #[test]
    fn rgba8_to_u16_shl7_row_matches_scalar_bitwise() {
        let src: Vec<u8> = (0..19 * 4).map(|i| ((i * 29 + 3) & 255) as u8).collect();
        let mut d_simd = vec![[0u16; 4]; 19];
        let mut d_scalar = vec![[0u16; 4]; 19];
        rgba8_to_u16_shl7_row(&mut d_simd, &src);
        rgba8_to_u16_shl7_row_scalar(&mut d_scalar, &src, 19);
        assert_eq!(d_simd, d_scalar);
    }

    #[test]
    fn sample_affine_linear_interior_span_matches_scalar_bitwise() {
        let sw = 16usize;
        let sh = 16usize;
        let src: Vec<f32> = (0..sw * sh * 3)
            .map(|i| ((i * 29 + 7) % 1000) as f32 * 0.001)
            .collect();
        let mut d_simd = vec![0.0f32; 19 * 3];
        let mut d_scalar = vec![0.0f32; 19 * 3];
        sample_affine_linear_interior_span(
            &src,
            sw,
            &mut d_simd,
            2,
            0.5,
            1.0,
            0.43,
            0.31,
            1.25,
            2.75,
        );
        sample_affine_linear_interior_span_scalar(
            &src,
            sw,
            &mut d_scalar,
            19,
            2,
            0.5,
            1.0,
            0.43,
            0.31,
            1.25,
            2.75,
        );
        assert_eq!(d_simd, d_scalar);
    }

    #[test]
    fn min_poly_edge_dist_sq_row_matches_scalar_bitwise() {
        let init: Vec<f64> = (0..23).map(|i| 250.0 + (i % 5) as f64 * 17.0).collect();
        // Normal edge
        let mut d_simd = init.clone();
        let mut d_scalar = init.clone();
        min_poly_edge_dist_sq_row(
            &mut d_simd,
            -5,
            12.0,
            2.3,
            4.7,
            9.5,
            11.2,
            9.5 * 9.5 + 11.2 * 11.2,
        );
        min_poly_edge_dist_sq_row_scalar(
            &mut d_scalar,
            -5,
            12.0,
            2.3,
            4.7,
            9.5,
            11.2,
            9.5 * 9.5 + 11.2 * 11.2,
        );
        assert_eq!(d_simd, d_scalar);
        // Degenerate zero-length edge
        let mut z_simd = init.clone();
        let mut z_scalar = init;
        min_poly_edge_dist_sq_row(&mut z_simd, -5, 12.0, 2.3, 4.7, 0.0, 0.0, 0.0);
        min_poly_edge_dist_sq_row_scalar(&mut z_scalar, -5, 12.0, 2.3, 4.7, 0.0, 0.0, 0.0);
        assert_eq!(z_simd, z_scalar);
    }

    #[test]
    fn find_next_ms_active_col_matches_scalar_bitwise() {
        let mut r0 = vec![0.1f32; 43];
        let mut r1 = vec![0.2f32; 43];
        for pos in [0usize, 1, 7, 8, 19, 31, 42] {
            r0.fill(0.1);
            r1.fill(0.2);
            r0[pos] = 0.8;
            for start in [0usize, 1, 5, pos, (pos + 1).min(43)] {
                assert_eq!(
                    find_next_ms_active_col(&r0, &r1, 0.5, start, false),
                    find_next_ms_active_col_scalar(&r0, &r1, 0.5, start, 43, false)
                );
            }
            r0.fill(0.9);
            r1.fill(0.8);
            r1[pos] = 0.2;
            for start in [0usize, 1, 5, pos, (pos + 1).min(43)] {
                assert_eq!(
                    find_next_ms_active_col(&r0, &r1, 0.5, start, true),
                    find_next_ms_active_col_scalar(&r0, &r1, 0.5, start, 43, true)
                );
            }
        }
    }

    #[test]
    fn mark_stroke_edge_row_matches_scalar_bitwise() {
        let w = 47usize;
        let mut r_up = vec![0.0f32; w];
        let mut r_md = vec![0.0f32; w];
        let mut r_dn = vec![0.0f32; w];
        let c_up = vec![0.5f32; w];
        let mut c_md = vec![0.5f32; w];
        let mut c_dn = vec![0.5f32; w];
        r_md[5] = 0.06;
        r_up[17] = 0.051;
        c_dn[29] = 0.56;
        c_md[30] = 0.5499;
        r_dn[45] = 0.2;
        let mut d_simd = vec![0u8; w];
        let mut d_scalar = vec![0u8; w];
        mark_stroke_edge_row(&r_up, &r_md, &r_dn, &c_up, &c_md, &c_dn, &mut d_simd);
        mark_stroke_edge_row_scalar(
            &r_up,
            &r_md,
            &r_dn,
            &c_up,
            &c_md,
            &c_dn,
            &mut d_scalar,
            1,
            w - 1,
        );
        assert_eq!(d_simd, d_scalar);
    }
}
