//! 显式 AVX2 / FMA SIMD 热路径像素内核（含运行时特性探测与安全回退）。
//!
//! 覆盖三大 720p/1080p 渲染热路径：
//! 1. `post_process_simple_film_grade_simd`：胶片调色（融合 3×3 色彩矩阵 + ACES Filmic + 闪光 + 暗角 + 胶片颗粒）8 像素并行 AVX2+FMA。
//! 2. `composite_int_translate_src_over_simd`：整数平移 `SrcOver` 8 像素并行 AVX2（全透明 1 周期跳过、全不透明直拷、无除法 `mulhi_epu16` 混合）。
//! 3. `composite_axis_aligned_bilinear_src_over_simd`：轴对齐缩放+平移双线性 `SrcOver`（行内无裁剪跨度切分 + 64-bit 双像素加载 + 零溢出 `u16` 可分离双线性插值）。

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
use std::arch::x86_64::*;

/// 胶片后处理热路径参数包（预计算融合 3×3 色彩矩阵 + 偏置）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct SimpleFilmGradeParams {
    pub do_color_matrix: bool,
    /// 融合 `INV_255 * (contrast + saturation + warmth)` 后的 3×3 矩阵（行主序）
    pub m: [[f32; 3]; 3],
    /// 融合后的 3 通道偏置
    pub b: [f32; 3],
    pub filmic: bool,
    pub do_flash: bool,
    pub flash: f32,
    pub do_vig: bool,
    pub vig_r0: f32,
    pub vig_r0_sq: f32,
    pub vig_s: f32,
    pub vig_inv_span: f32,
    pub do_grain: bool,
    pub grain: f32,
    pub seed_mix: u32,
}

impl SimpleFilmGradeParams {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        do_contrast: bool,
        contrast: f32,
        do_sat: bool,
        sat: f32,
        do_warmth: bool,
        warmth: f32,
        filmic: bool,
        do_flash: bool,
        flash: f32,
        do_vig: bool,
        vig_r0: f32,
        vig_s: f32,
        vig_inv_span: f32,
        do_grain: bool,
        grain: f32,
        seed_mix: u32,
    ) -> Self {
        const INV_255: f32 = 1.0 / 255.0;
        let mut m = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let mut b = [0.0f32; 3];

        if do_contrast {
            let c_bias = 0.5 * (1.0 - contrast);
            for i in 0..3 {
                for j in 0..3 {
                    m[i][j] *= contrast;
                }
                b[i] = b[i] * contrast + c_bias;
            }
        }
        if do_sat {
            let luma = [0.2126f32, 0.7152, 0.0722];
            let inv_s = 1.0 - sat;
            let mut s_mat = [[0.0f32; 3]; 3];
            for i in 0..3 {
                for j in 0..3 {
                    s_mat[i][j] = inv_s * luma[j] + if i == j { sat } else { 0.0 };
                }
            }
            let mut next_m = [[0.0f32; 3]; 3];
            let mut next_b = [0.0f32; 3];
            for i in 0..3 {
                for j in 0..3 {
                    next_m[i][j] = s_mat[i][0] * m[0][j] + s_mat[i][1] * m[1][j] + s_mat[i][2] * m[2][j];
                }
                next_b[i] = s_mat[i][0] * b[0] + s_mat[i][1] * b[1] + s_mat[i][2] * b[2];
            }
            m = next_m;
            b = next_b;
        }
        if do_warmth {
            b[0] += warmth * 0.10;
            b[1] += warmth * 0.02;
            b[2] -= warmth * 0.10;
        }

        // 将 INV_255 折叠进 3×3 矩阵，省去每像素 3 次浮点乘法
        for row in &mut m {
            for v in row.iter_mut() {
                *v *= INV_255;
            }
        }

        Self {
            do_color_matrix: do_contrast || do_sat || do_warmth,
            m,
            b,
            filmic,
            do_flash,
            flash,
            do_vig,
            vig_r0,
            vig_r0_sq: vig_r0 * vig_r0,
            vig_s,
            vig_inv_span,
            do_grain,
            grain,
            seed_mix,
        }
    }
}

/// 尝试使用 AVX2+FMA 执行单帧简单胶片后处理；若当前 CPU 不支持则返回 `false` 由标量路径回退。
pub(crate) fn post_process_simple_film_grade_simd(
    active_slice: &mut [u8],
    wi: usize,
    active_y0: u32,
    cy: f32,
    inv_cy: f32,
    nx2_lut: &[f32],
    params: &SimpleFilmGradeParams,
) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
            // SAFETY: 已在运行时确认 CPU 支持 AVX2 与 FMA，且下面严格校验行宽与切片长度。
            unsafe {
                post_process_simple_film_grade_avx2(
                    active_slice,
                    wi,
                    active_y0,
                    cy,
                    inv_cy,
                    nx2_lut,
                    params,
                );
            }
            return true;
        }
    }
    let _ = (active_slice, wi, active_y0, cy, inv_cy, nx2_lut, params);
    false
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2", enable = "fma")]
#[inline]
unsafe fn aces_filmic_avx2(x: __m256, v_zero: __m256, v_one: __m256) -> __m256 {
    let v = _mm256_max_ps(x, v_zero);
    let c251 = _mm256_set1_ps(2.51);
    let c003 = _mm256_set1_ps(0.03);
    let c243 = _mm256_set1_ps(2.43);
    let c059 = _mm256_set1_ps(0.59);
    let c014 = _mm256_set1_ps(0.14);
    let num = _mm256_mul_ps(v, _mm256_fmadd_ps(c251, v, c003));
    let den = _mm256_fmadd_ps(v, _mm256_fmadd_ps(c243, v, c059), c014);
    let q = _mm256_div_ps(num, den);
    _mm256_min_ps(_mm256_max_ps(q, v_zero), v_one)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn post_process_simple_film_grade_avx2(
    active_slice: &mut [u8],
    wi: usize,
    active_y0: u32,
    cy: f32,
    inv_cy: f32,
    nx2_lut: &[f32],
    p: &SimpleFilmGradeParams,
) {
    let row_bytes = wi * 4;
    if wi == 0 || nx2_lut.len() < wi {
        return;
    }

    let v_zero = _mm256_setzero_ps();
    let v_one = _mm256_set1_ps(1.0);
    let v_255 = _mm256_set1_ps(255.0);
    let v_half = _mm256_set1_ps(0.5);
    let v_inv_255 = _mm256_set1_ps(1.0 / 255.0);
    let v_mask_ff = _mm256_set1_epi32(0xFF);
    let v_mask_alpha = _mm256_set1_epi32(0xFF00_0000u32 as i32);

    let m00 = _mm256_set1_ps(p.m[0][0]);
    let m01 = _mm256_set1_ps(p.m[0][1]);
    let m02 = _mm256_set1_ps(p.m[0][2]);
    let m10 = _mm256_set1_ps(p.m[1][0]);
    let m11 = _mm256_set1_ps(p.m[1][1]);
    let m12 = _mm256_set1_ps(p.m[1][2]);
    let m20 = _mm256_set1_ps(p.m[2][0]);
    let m21 = _mm256_set1_ps(p.m[2][1]);
    let m22 = _mm256_set1_ps(p.m[2][2]);
    let b0 = _mm256_set1_ps(p.b[0]);
    let b1 = _mm256_set1_ps(p.b[1]);
    let b2 = _mm256_set1_ps(p.b[2]);

    let v_fl = _mm256_set1_ps(p.flash);
    let v_one_minus_fl = _mm256_set1_ps(1.0 - p.flash);

    let v_vig_r0 = _mm256_set1_ps(p.vig_r0);
    let v_vig_r0_sq = _mm256_set1_ps(p.vig_r0_sq);
    let v_vig_s = _mm256_set1_ps(p.vig_s);
    let v_vig_inv_span = _mm256_set1_ps(p.vig_inv_span);
    let v_3 = _mm256_set1_ps(3.0);
    let v_2 = _mm256_set1_ps(2.0);

    let v_grain_c1 = _mm256_set1_epi32(374_761_393u32 as i32);
    let v_grain_c2 = _mm256_set1_epi32(1_274_126_177u32 as i32);
    let v_ffff = _mm256_set1_epi32(0xFFFF);
    let v_grain_scale = _mm256_set1_ps((2.0 / 65535.0) * p.grain);
    let v_grain_neg = _mm256_set1_ps(-p.grain);
    let v_lane_offsets = _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7);
    let v_step8 = _mm256_set1_epi32(8);

    let simd_end = wi & !7;
    let nx2_ptr = nx2_lut.as_ptr();

    for (local_y, row_slice) in active_slice.chunks_exact_mut(row_bytes).enumerate() {
        let y = active_y0 + local_y as u32;
        let ny = (y as f32 + 0.5 - cy) * inv_cy;
        let ny2 = ny * ny;
        let v_ny2 = _mm256_set1_ps(ny2);
        let row_grain_mix = y.wrapping_mul(668_265_263) ^ p.seed_mix;
        let v_row_grain_mix = _mm256_set1_epi32(row_grain_mix as i32);
        let mut v_x = v_lane_offsets;

        let row_ptr = row_slice.as_mut_ptr();
        let mut x = 0usize;
        while x < simd_end {
            let px_ptr = row_ptr.add(x * 4) as *mut __m256i;
            let px = _mm256_loadu_si256(px_ptr);

            let r_u32 = _mm256_and_si256(px, v_mask_ff);
            let g_u32 = _mm256_and_si256(_mm256_srli_epi32::<8>(px), v_mask_ff);
            let b_u32 = _mm256_and_si256(_mm256_srli_epi32::<16>(px), v_mask_ff);
            let a_mask = _mm256_and_si256(px, v_mask_alpha);

            let rf = _mm256_cvtepi32_ps(r_u32);
            let gf = _mm256_cvtepi32_ps(g_u32);
            let bf = _mm256_cvtepi32_ps(b_u32);

            let (mut r, mut g, mut b) = if p.do_color_matrix {
                (
                    _mm256_fmadd_ps(m00, rf, _mm256_fmadd_ps(m01, gf, _mm256_fmadd_ps(m02, bf, b0))),
                    _mm256_fmadd_ps(m10, rf, _mm256_fmadd_ps(m11, gf, _mm256_fmadd_ps(m12, bf, b1))),
                    _mm256_fmadd_ps(m20, rf, _mm256_fmadd_ps(m21, gf, _mm256_fmadd_ps(m22, bf, b2))),
                )
            } else {
                (
                    _mm256_mul_ps(rf, v_inv_255),
                    _mm256_mul_ps(gf, v_inv_255),
                    _mm256_mul_ps(bf, v_inv_255),
                )
            };

            if p.filmic {
                r = aces_filmic_avx2(r, v_zero, v_one);
                g = aces_filmic_avx2(g, v_zero, v_one);
                b = aces_filmic_avx2(b, v_zero, v_one);
            }

            if p.do_flash {
                r = _mm256_fmadd_ps(v_one_minus_fl, r, v_fl);
                g = _mm256_fmadd_ps(v_one_minus_fl, g, v_fl);
                b = _mm256_fmadd_ps(v_one_minus_fl, b, v_fl);
            }

            if p.do_vig {
                let r2 = _mm256_add_ps(_mm256_loadu_ps(nx2_ptr.add(x)), v_ny2);
                let cmp = _mm256_cmp_ps::<_CMP_GT_OQ>(r2, v_vig_r0_sq);
                if _mm256_movemask_ps(cmp) != 0 {
                    let dist = _mm256_sqrt_ps(r2);
                    let t_raw = _mm256_mul_ps(_mm256_sub_ps(dist, v_vig_r0), v_vig_inv_span);
                    let t = _mm256_min_ps(_mm256_max_ps(t_raw, v_zero), v_one);
                    let smooth = _mm256_mul_ps(_mm256_mul_ps(t, t), _mm256_fnmadd_ps(v_2, t, v_3));
                    let fall = _mm256_fnmadd_ps(v_vig_s, smooth, v_one);
                    r = _mm256_mul_ps(r, fall);
                    g = _mm256_mul_ps(g, fall);
                    b = _mm256_mul_ps(b, fall);
                }
            }

            if p.do_grain {
                let mut h = _mm256_xor_si256(_mm256_mullo_epi32(v_x, v_grain_c1), v_row_grain_mix);
                h = _mm256_mullo_epi32(_mm256_xor_si256(h, _mm256_srli_epi32::<13>(h)), v_grain_c2);
                h = _mm256_and_si256(_mm256_xor_si256(h, _mm256_srli_epi32::<16>(h)), v_ffff);
                let n = _mm256_fmadd_ps(_mm256_cvtepi32_ps(h), v_grain_scale, v_grain_neg);
                r = _mm256_add_ps(r, n);
                g = _mm256_add_ps(g, n);
                b = _mm256_add_ps(b, n);
                v_x = _mm256_add_epi32(v_x, v_step8);
            }

            let rc = _mm256_min_ps(_mm256_max_ps(r, v_zero), v_one);
            let gc = _mm256_min_ps(_mm256_max_ps(g, v_zero), v_one);
            let bc = _mm256_min_ps(_mm256_max_ps(b, v_zero), v_one);

            let ro = _mm256_cvttps_epi32(_mm256_fmadd_ps(rc, v_255, v_half));
            let go = _mm256_cvttps_epi32(_mm256_fmadd_ps(gc, v_255, v_half));
            let bo = _mm256_cvttps_epi32(_mm256_fmadd_ps(bc, v_255, v_half));

            let packed = _mm256_or_si256(
                _mm256_or_si256(ro, _mm256_slli_epi32::<8>(go)),
                _mm256_or_si256(_mm256_slli_epi32::<16>(bo), a_mask),
            );
            _mm256_storeu_si256(px_ptr, packed);
            x += 8;
        }

        // 尾部 < 8 像素标量收尾
        while x < wi {
            let off = x * 4;
            let rf = row_slice[off] as f32;
            let gf = row_slice[off + 1] as f32;
            let bf = row_slice[off + 2] as f32;
            let (mut r, mut g, mut b) = if p.do_color_matrix {
                (
                    p.m[0][0] * rf + p.m[0][1] * gf + p.m[0][2] * bf + p.b[0],
                    p.m[1][0] * rf + p.m[1][1] * gf + p.m[1][2] * bf + p.b[1],
                    p.m[2][0] * rf + p.m[2][1] * gf + p.m[2][2] * bf + p.b[2],
                )
            } else {
                (rf * (1.0 / 255.0), gf * (1.0 / 255.0), bf * (1.0 / 255.0))
            };
            if p.filmic {
                let f = |v: f32| {
                    let v = v.max(0.0);
                    ((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14)).clamp(0.0, 1.0)
                };
                r = f(r);
                g = f(g);
                b = f(b);
            }
            if p.do_flash {
                r += p.flash * (1.0 - r);
                g += p.flash * (1.0 - g);
                b += p.flash * (1.0 - b);
            }
            if p.do_vig {
                let r2 = nx2_lut[x] + ny2;
                if r2 > p.vig_r0_sq {
                    let dist = r2.sqrt();
                    let t = ((dist - p.vig_r0) * p.vig_inv_span).clamp(0.0, 1.0);
                    let fall = 1.0 - p.vig_s * (t * t * (3.0 - 2.0 * t));
                    r *= fall;
                    g *= fall;
                    b *= fall;
                }
            }
            if p.do_grain {
                let mut h = (x as u32).wrapping_mul(374_761_393) ^ row_grain_mix;
                h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
                let n = (((h ^ (h >> 16)) & 0xFFFF) as f32 * (2.0 / 65535.0) - 1.0) * p.grain;
                r += n;
                g += n;
                b += n;
            }
            row_slice[off] = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            row_slice[off + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            row_slice[off + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            x += 1;
        }
    }
}

/// 尝试使用 AVX2 执行整数平移 `SrcOver`（`opacity >= 0.998`，目标画布通常不透明）。
/// 若 CPU 不支持 AVX2 返回 `false`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn composite_int_translate_src_over_simd(
    dst: &mut [u8],
    dw: usize,
    src: &[u8],
    sw: usize,
    dx0: usize,
    dx1: usize,
    dy0: usize,
    dy1: usize,
    ox: i32,
    oy: i32,
) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            unsafe {
                composite_int_translate_src_over_avx2(dst, dw, src, sw, dx0, dx1, dy0, dy1, ox, oy);
            }
            return true;
        }
    }
    let _ = (dst, dw, src, sw, dx0, dx1, dy0, dy1, ox, oy);
    false
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn composite_int_translate_src_over_avx2(
    dst: &mut [u8],
    dw: usize,
    src: &[u8],
    sw: usize,
    dx0: usize,
    dx1: usize,
    dy0: usize,
    dy1: usize,
    ox: i32,
    oy: i32,
) {
    let v_zero = _mm256_setzero_si256();
    let v_alpha_mask = _mm256_set1_epi32(0xFF00_0000u32 as i32);
    let v_255_u16 = _mm256_set1_epi16(255);
    let v_128_u16 = _mm256_set1_epi16(128);
    let v_257_u16 = _mm256_set1_epi16(257);

    let span = dx1.saturating_sub(dx0);
    let simd_count = span & !7;

    for y in dy0..dy1 {
        let sy = (y as i32 - oy) as usize;
        let sx0 = (dx0 as i32 - ox) as usize;
        let src_row_ptr = src.as_ptr().add((sy * sw + sx0) * 4);
        let dst_row_ptr = dst.as_mut_ptr().add((y * dw + dx0) * 4);

        let mut i = 0usize;
        while i < simd_count {
            let sp = src_row_ptr.add(i * 4) as *const __m256i;
            let dp = dst_row_ptr.add(i * 4) as *mut __m256i;
            let s = _mm256_loadu_si256(sp);

            // 1 周期全透明跳过
            if _mm256_testz_si256(s, v_alpha_mask) != 0 {
                i += 8;
                continue;
            }

            // 全不透明直接 32-byte 拷贝
            let s_alpha = _mm256_and_si256(s, v_alpha_mask);
            let all_opaque = _mm256_cmpeq_epi32(s_alpha, v_alpha_mask);
            if _mm256_movemask_epi8(all_opaque) == -1 {
                _mm256_storeu_si256(dp, s);
                i += 8;
                continue;
            }

            // 混合 8 像素（低 4 + 高 4 拆包到 u16，mulhi_epu16 无除法 /255）
            let d = _mm256_loadu_si256(dp);
            let s_lo = _mm256_unpacklo_epi8(s, v_zero);
            let s_hi = _mm256_unpackhi_epi8(s, v_zero);
            let d_lo = _mm256_unpacklo_epi8(d, v_zero);
            let d_hi = _mm256_unpackhi_epi8(d, v_zero);

            // 广播每像素的 alpha (lane 3 & lane 7) 到 RGBA 4 通道
            let a_lo = _mm256_shufflehi_epi16::<0xFF>(_mm256_shufflelo_epi16::<0xFF>(s_lo));
            let a_hi = _mm256_shufflehi_epi16::<0xFF>(_mm256_shufflelo_epi16::<0xFF>(s_hi));
            let inv_lo = _mm256_sub_epi16(v_255_u16, a_lo);
            let inv_hi = _mm256_sub_epi16(v_255_u16, a_hi);

            let sum_lo = _mm256_add_epi16(
                _mm256_add_epi16(_mm256_mullo_epi16(s_lo, a_lo), _mm256_mullo_epi16(d_lo, inv_lo)),
                v_128_u16,
            );
            let sum_hi = _mm256_add_epi16(
                _mm256_add_epi16(_mm256_mullo_epi16(s_hi, a_hi), _mm256_mullo_epi16(d_hi, inv_hi)),
                v_128_u16,
            );

            let out_lo = _mm256_mulhi_epu16(sum_lo, v_257_u16);
            let out_hi = _mm256_mulhi_epu16(sum_hi, v_257_u16);
            let blended = _mm256_packus_epi16(out_lo, out_hi);

            // 仅对 sa > 0 的像素写回并将 alpha 置 255（与标量路径语义一致）
            let has_alpha = _mm256_cmpeq_epi32(s_alpha, v_zero);
            let blended_opaque_a = _mm256_or_si256(blended, v_alpha_mask);
            let res = _mm256_blendv_epi8(blended_opaque_a, d, has_alpha);
            _mm256_storeu_si256(dp, res);
            i += 8;
        }

        // 尾部 < 8 像素标量收尾
        while i < span {
            let sp = src_row_ptr.add(i * 4);
            let sa = *sp.add(3) as u32;
            if sa != 0 {
                let dp = dst_row_ptr.add(i * 4);
                if sa == 255 {
                    std::ptr::copy_nonoverlapping(sp, dp, 4);
                } else {
                    let inv_sa = 255 - sa;
                    *dp = (((*sp as u32 * sa + *dp as u32 * inv_sa + 128) * 257) >> 16) as u8;
                    *dp.add(1) = (((*sp.add(1) as u32 * sa + *dp.add(1) as u32 * inv_sa + 128) * 257) >> 16) as u8;
                    *dp.add(2) = (((*sp.add(2) as u32 * sa + *dp.add(2) as u32 * inv_sa + 128) * 257) >> 16) as u8;
                    *dp.add(3) = 255;
                }
            }
            i += 1;
        }
    }
}

/// 尝试使用 SSE4.1/AVX2 + 行内无裁剪跨度切分执行轴对齐双线性 `SrcOver` 合成。
/// 若 CPU 不支持 AVX2 返回 `false`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn composite_axis_aligned_bilinear_src_over_simd(
    dst: &mut [u8],
    dw: usize,
    src: &[u8],
    sw: usize,
    sh: usize,
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    inv_a: f32,
    inv_d: f32,
    inv_tx: f32,
    inv_ty: f32,
    opacity: f32,
) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            unsafe {
                composite_axis_aligned_bilinear_src_over_avx2(
                    dst, dw, src, sw, sh, x0, x1, y0, y1, inv_a, inv_d, inv_tx, inv_ty, opacity,
                );
            }
            return true;
        }
    }
    let _ = (dst, dw, src, sw, sh, x0, x1, y0, y1, inv_a, inv_d, inv_tx, inv_ty, opacity);
    false
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn composite_axis_aligned_bilinear_src_over_avx2(
    dst: &mut [u8],
    dw: usize,
    src: &[u8],
    sw: usize,
    sh: usize,
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    inv_a: f32,
    inv_d: f32,
    inv_tx: f32,
    inv_ty: f32,
    opacity: f32,
) {
    let sw_f = sw as f32;
    let sh_f = sh as f32;
    let sw_max = (sw - 1) as i32;
    let sh_max = (sh - 1) as i32;
    let op_u32 = (opacity.clamp(0.0, 1.0) * 256.0 + 0.5) as u32;
    let dx_start = x0 as f32 + 0.5;
    let step_x_fp = (inv_a * 65536.0) as i64;
    let sx_start_f = inv_a * dx_start + inv_tx - 0.5;
    let sx_start_fp = (sx_start_f * 65536.0) as i64;
    let max_sx_fp = ((sw_f - 0.5) * 65536.0) as i64;
    let min_sx_fp = (-0.5 * 65536.0) as i64;
    let interior_max_fp = ((sw_max as i64) << 16) - 1; // 保证 0 <= ix0 && ix0 + 1 <= sw - 1

    // 预计算无裁剪内部跨度 [int_x0, int_x1)（仅当正向步进且 sw >= 2 时启用）
    let (int_x0, int_x1) = if step_x_fp > 0 && sw >= 2 {
        let mut lo = x0;
        let mut cur = sx_start_fp;
        while lo < x1 && cur < 0 {
            lo += 1;
            cur += step_x_fp;
        }
        let mut hi = lo;
        while hi < x1 && cur <= interior_max_fp {
            hi += 1;
            cur += step_x_fp;
        }
        (lo, hi)
    } else {
        (x0, x0)
    };

    let v_128 = _mm_set1_epi16(128);
    let src_ptr = src.as_ptr();
    let dst_ptr = dst.as_mut_ptr();

    #[inline(always)]
    unsafe fn blend_pixel_u32(dst_p: *mut u8, rgba: u32, sa: u32) {
        if sa >= 255 {
            *(dst_p as *mut u32) = rgba | 0xFF00_0000;
            return;
        }
        let sr = rgba & 0xFF;
        let sg = (rgba >> 8) & 0xFF;
        let sb = (rgba >> 16) & 0xFF;
        let da = *dst_p.add(3) as u32;
        if da == 255 {
            let inv_sa = 255 - sa;
            *dst_p = (((sr * sa + *dst_p as u32 * inv_sa + 128) * 257) >> 16) as u8;
            *dst_p.add(1) = (((sg * sa + *dst_p.add(1) as u32 * inv_sa + 128) * 257) >> 16) as u8;
            *dst_p.add(2) = (((sb * sa + *dst_p.add(2) as u32 * inv_sa + 128) * 257) >> 16) as u8;
        } else if da == 0 {
            *(dst_p as *mut u32) = (rgba & 0x00FF_FFFF) | (sa << 24);
        } else {
            let inv_sa = 255 - sa;
            let da_t = ((da * inv_sa + 128) * 257) >> 16;
            let out_a = (sa + da_t).min(255);
            if out_a > 0 {
                *dst_p = ((sr * sa + *dst_p as u32 * da_t + out_a / 2) / out_a).min(255) as u8;
                *dst_p.add(1) = ((sg * sa + *dst_p.add(1) as u32 * da_t + out_a / 2) / out_a).min(255) as u8;
                *dst_p.add(2) = ((sb * sa + *dst_p.add(2) as u32 * da_t + out_a / 2) / out_a).min(255) as u8;
                *dst_p.add(3) = out_a as u8;
            }
        }
    }

    #[inline(always)]
    unsafe fn sample_clamped_scalar(
        src: &[u8],
        row0: usize,
        row1: usize,
        sw_max: i32,
        sx_fp: i64,
        fy: u32,
        inv_fy: u32,
        op_u32: u32,
        dst_p: *mut u8,
    ) {
        let ix0 = (sx_fp >> 16) as i32;
        let x0c = ix0.clamp(0, sw_max) as usize;
        let x1c = (ix0 + 1).clamp(0, sw_max) as usize;
        let i00 = row0 + x0c * 4;
        let i10 = row0 + x1c * 4;
        let i01 = row1 + x0c * 4;
        let i11 = row1 + x1c * 4;
        let a00 = *src.get_unchecked(i00 + 3) as u32;
        let a10 = *src.get_unchecked(i10 + 3) as u32;
        let a01 = *src.get_unchecked(i01 + 3) as u32;
        let a11 = *src.get_unchecked(i11 + 3) as u32;
        if (a00 | a10 | a01 | a11) == 0 {
            return;
        }
        let fx = ((sx_fp & 0xFFFF) >> 8) as u32;
        let inv_fx = 256 - fx;
        let w00 = inv_fx * inv_fy;
        let w10 = fx * inv_fy;
        let w01 = inv_fx * fy;
        let w11 = fx * fy;
        let sa_raw = (a00 * w00 + a10 * w10 + a01 * w01 + a11 * w11 + 32768) >> 16;
        let sa = (sa_raw * op_u32 + 128) >> 8;
        if sa == 0 {
            return;
        }
        let sr = (*src.get_unchecked(i00) as u32 * w00
            + *src.get_unchecked(i10) as u32 * w10
            + *src.get_unchecked(i01) as u32 * w01
            + *src.get_unchecked(i11) as u32 * w11
            + 32768)
            >> 16;
        let sg = (*src.get_unchecked(i00 + 1) as u32 * w00
            + *src.get_unchecked(i10 + 1) as u32 * w10
            + *src.get_unchecked(i01 + 1) as u32 * w01
            + *src.get_unchecked(i11 + 1) as u32 * w11
            + 32768)
            >> 16;
        let sb = (*src.get_unchecked(i00 + 2) as u32 * w00
            + *src.get_unchecked(i10 + 2) as u32 * w10
            + *src.get_unchecked(i01 + 2) as u32 * w01
            + *src.get_unchecked(i11 + 2) as u32 * w11
            + 32768)
            >> 16;
        let rgba = sr | (sg << 8) | (sb << 16) | (sa_raw << 24);
        blend_pixel_u32(dst_p, rgba, sa);
    }

    for y in y0..y1 {
        let sy_f = inv_d * (y as f32 + 0.5) + inv_ty - 0.5;
        if sy_f < -0.5 || sy_f >= sh_f - 0.5 {
            continue;
        }
        let sy_fp = (sy_f * 65536.0) as i64;
        let iy0 = (sy_fp >> 16) as i32;
        let fy = ((sy_fp & 0xFFFF) >> 8) as u32;
        let inv_fy = 256 - fy;
        let y0c = iy0.clamp(0, sh_max) as usize;
        let y1c = (iy0 + 1).clamp(0, sh_max) as usize;
        let row0 = y0c * sw * 4;
        let row1 = y1c * sw * 4;
        let dst_row = y * dw * 4;

        let v_fy = _mm_set1_epi16(fy as i16);
        let v_inv_fy = _mm_set1_epi16(inv_fy as i16);

        let mut sx_fp = sx_start_fp;

        // 1. 左边缘裁剪区
        for x in x0..int_x0 {
            if sx_fp >= min_sx_fp && sx_fp < max_sx_fp {
                sample_clamped_scalar(
                    src,
                    row0,
                    row1,
                    sw_max,
                    sx_fp,
                    fy,
                    inv_fy,
                    op_u32,
                    dst_ptr.add(dst_row + x * 4),
                );
            }
            sx_fp += step_x_fp;
        }

        // 2. 内部零裁剪热路径（64-bit 双像素加载 + 零溢出 u16 可分离双线性）
        let row0_ptr = src_ptr.add(row0);
        let row1_ptr = src_ptr.add(row1);
        let mut dst_p = dst_ptr.add(dst_row + int_x0 * 4);
        for _ in int_x0..int_x1 {
            let ix0 = (sx_fp >> 16) as usize;
            let byte_off = ix0 * 4;
            let q0 = std::ptr::read_unaligned(row0_ptr.add(byte_off) as *const u64);
            let q1 = std::ptr::read_unaligned(row1_ptr.add(byte_off) as *const u64);

            // 2 周期全透明跳过：检查 4 个像素的 alpha 字节
            let a_or = (q0 >> 24) | (q0 >> 56) | (q1 >> 24) | (q1 >> 56);
            if (a_or & 0xFF) != 0 {
                // 解包 8 字节 (p00, p10) 与 (p01, p11) 到 8×u16
                let r0_u16 = _mm_cvtepu8_epi16(_mm_cvtsi64_si128(q0 as i64));
                let r1_u16 = _mm_cvtepu8_epi16(_mm_cvtsi64_si128(q1 as i64));
                // 垂直插值：max = 255*256 + 128 = 65408 <= 65535（零溢出！）
                let v_sum = _mm_add_epi16(
                    _mm_add_epi16(_mm_mullo_epi16(r0_u16, v_inv_fy), _mm_mullo_epi16(r1_u16, v_fy)),
                    v_128,
                );
                let v_interp = _mm_srli_epi16::<8>(v_sum); // 低 4 通道 = v0 (RGBA), 高 4 通道 = v1 (RGBA)

                let fx = ((sx_fp & 0xFFFF) >> 8) as i16;
                let inv_fx = 256 - fx;
                let v1 = _mm_srli_si128::<8>(v_interp);
                let h_sum = _mm_add_epi16(
                    _mm_add_epi16(
                        _mm_mullo_epi16(v_interp, _mm_set1_epi16(inv_fx)),
                        _mm_mullo_epi16(v1, _mm_set1_epi16(fx)),
                    ),
                    v_128,
                );
                let h_interp = _mm_srli_epi16::<8>(h_sum);
                let packed = _mm_packus_epi16(h_interp, h_interp);
                let rgba = _mm_cvtsi128_si32(packed) as u32;

                if op_u32 == 256 && (((q0 >> 24) & (q0 >> 56) & (q1 >> 24) & (q1 >> 56)) & 0xFF) == 255 {
                    *(dst_p as *mut u32) = rgba | 0xFF00_0000;
                } else {
                    let sa_raw = rgba >> 24;
                    let sa = if op_u32 == 256 {
                        sa_raw
                    } else {
                        (sa_raw * op_u32 + 128) >> 8
                    };
                    if sa > 0 {
                        blend_pixel_u32(dst_p, rgba, sa);
                    }
                }
            }
            sx_fp += step_x_fp;
            dst_p = dst_p.add(4);
        }

        // 3. 右边缘裁剪区
        for x in int_x1..x1 {
            if sx_fp >= min_sx_fp && sx_fp < max_sx_fp {
                sample_clamped_scalar(
                    src,
                    row0,
                    row1,
                    sw_max,
                    sx_fp,
                    fy,
                    inv_fy,
                    op_u32,
                    dst_ptr.add(dst_row + x * 4),
                );
            }
            sx_fp += step_x_fp;
        }
    }
}


/// 将 RGBA8 帧直接转换为 BT.709 TV-range (`16..235` / `16..240`) YUV420p 平面缓冲（长度 `w*h*3/2`）。
/// 在 x86_64 上使用显式 AVX2 每轮处理 2×8=16 像素，比经由 FFmpeg `swscale` 管道传输 4bpp RGBA 减少 2.67× 管道带宽。
pub(crate) fn rgba_to_yuv420p_bt709_tv_into(rgba: &[u8], w: usize, h: usize, out: &mut Vec<u8>) {
    let y_len = w * h;
    let uv_len = (w / 2) * (h / 2);
    let need = y_len + uv_len * 2;
    if out.len() != need {
        out.resize(need, 0);
    }
    if w < 2 || h < 2 || (w & 1) != 0 || (h & 1) != 0 || rgba.len() < y_len * 4 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: 已检测 AVX2，且已校验 w, h 为偶数且 rgba 长度充足。
            unsafe {
                rgba_to_yuv420p_bt709_tv_avx2(rgba, w, h, out);
            }
            return;
        }
    }
    rgba_to_yuv420p_bt709_tv_scalar(rgba, w, h, out);
}

#[allow(dead_code)]
pub(crate) fn rgba_to_yuv420p_bt709_tv(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::new();
    rgba_to_yuv420p_bt709_tv_into(rgba, w, h, &mut out);
    out
}

pub(crate) fn rgba_to_yuv420p_bt709_tv_scalar(rgba: &[u8], w: usize, h: usize, out: &mut [u8]) {
    let y_len = w * h;
    let cw = w / 2;
    let uv_len = cw * (h / 2);
    let (y_plane, uv_rest) = out.split_at_mut(y_len);
    let (u_plane, v_plane) = uv_rest.split_at_mut(uv_len);

    for by in 0..(h / 2) {
        let y0 = by * 2;
        let y1 = y0 + 1;
        let r0_off = y0 * w * 4;
        let r1_off = y1 * w * 4;
        let y0_off = y0 * w;
        let y1_off = y1 * w;
        let uv_row = by * cw;
        for bx in 0..cw {
            let x0 = bx * 2;
            let p00 = r0_off + x0 * 4;
            let p10 = p00 + 4;
            let p01 = r1_off + x0 * 4;
            let p11 = p01 + 4;

            let r00 = rgba[p00] as i32;
            let g00 = rgba[p00 + 1] as i32;
            let b00 = rgba[p00 + 2] as i32;
            let r10 = rgba[p10] as i32;
            let g10 = rgba[p10 + 1] as i32;
            let b10 = rgba[p10 + 2] as i32;
            let r01 = rgba[p01] as i32;
            let g01 = rgba[p01 + 1] as i32;
            let b01 = rgba[p01 + 2] as i32;
            let r11 = rgba[p11] as i32;
            let g11 = rgba[p11 + 1] as i32;
            let b11 = rgba[p11 + 2] as i32;

            y_plane[y0_off + x0] = (((47 * r00 + 157 * g00 + 16 * b00 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_plane[y0_off + x0 + 1] = (((47 * r10 + 157 * g10 + 16 * b10 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_plane[y1_off + x0] = (((47 * r01 + 157 * g01 + 16 * b01 + 128) >> 8) + 16).clamp(16, 235) as u8;
            y_plane[y1_off + x0 + 1] = (((47 * r11 + 157 * g11 + 16 * b11 + 128) >> 8) + 16).clamp(16, 235) as u8;

            let ra = (r00 + r10 + r01 + r11 + 2) >> 2;
            let ga = (g00 + g10 + g01 + g11 + 2) >> 2;
            let ba = (b00 + b10 + b01 + b11 + 2) >> 2;
            u_plane[uv_row + bx] = (((-26 * ra - 87 * ga + 112 * ba + 128) >> 8) + 128).clamp(16, 240) as u8;
            v_plane[uv_row + bx] = (((112 * ra - 102 * ga - 10 * ba + 128) >> 8) + 128).clamp(16, 240) as u8;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn rgba_to_yuv420p_bt709_tv_avx2(rgba: &[u8], w: usize, h: usize, out: &mut [u8]) {
    let y_len = w * h;
    let cw = w / 2;
    let uv_len = cw * (h / 2);
    let (y_plane, uv_rest) = out.split_at_mut(y_len);
    let (u_plane, v_plane) = uv_rest.split_at_mut(uv_len);

    let v_mask_ff = _mm256_set1_epi32(0xFF);
    let v_yr = _mm256_set1_epi32(47);
    let v_yg = _mm256_set1_epi32(157);
    let v_yb = _mm256_set1_epi32(16);
    let v_128 = _mm256_set1_epi32(128);
    let v_16 = _mm256_set1_epi32(16);
    let v_235 = _mm256_set1_epi32(235);

    let v_ur = _mm_set1_epi32(-26);
    let v_ug = _mm_set1_epi32(-87);
    let v_ub = _mm_set1_epi32(112);
    let v_vr = _mm_set1_epi32(112);
    let v_vg = _mm_set1_epi32(-102);
    let v_vb = _mm_set1_epi32(-10);
    let v_128_128 = _mm_set1_epi32(128);
    let v_16_128 = _mm_set1_epi32(16);
    let v_240_128 = _mm_set1_epi32(240);
    let v_2_128 = _mm_set1_epi32(2);

    // 将 8×i32 的低字节打包为前 8 字节的 shuffle 掩码
    let pack8_lo = _mm_setr_epi8(0, 4, 8, 12, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1);

    let simd_w = w & !7;
    let src_ptr = rgba.as_ptr();
    let y_ptr = y_plane.as_mut_ptr();
    let u_ptr = u_plane.as_mut_ptr();
    let v_ptr = v_plane.as_mut_ptr();

    for by in 0..(h / 2) {
        let y0 = by * 2;
        let y1 = y0 + 1;
        let r0_ptr = src_ptr.add(y0 * w * 4);
        let r1_ptr = src_ptr.add(y1 * w * 4);
        let y0_ptr = y_ptr.add(y0 * w);
        let y1_ptr = y_ptr.add(y1 * w);
        let u_row_ptr = u_ptr.add(by * cw);
        let v_row_ptr = v_ptr.add(by * cw);

        let mut x = 0usize;
        while x < simd_w {
            let p0 = _mm256_loadu_si256(r0_ptr.add(x * 4) as *const __m256i);
            let p1 = _mm256_loadu_si256(r1_ptr.add(x * 4) as *const __m256i);

            let r0 = _mm256_and_si256(p0, v_mask_ff);
            let g0 = _mm256_and_si256(_mm256_srli_epi32::<8>(p0), v_mask_ff);
            let b0 = _mm256_and_si256(_mm256_srli_epi32::<16>(p0), v_mask_ff);

            let r1 = _mm256_and_si256(p1, v_mask_ff);
            let g1 = _mm256_and_si256(_mm256_srli_epi32::<8>(p1), v_mask_ff);
            let b1 = _mm256_and_si256(_mm256_srli_epi32::<16>(p1), v_mask_ff);

            // 计算 8 像素 Y（行 0 与行 1）
            let yv0 = _mm256_add_epi32(
                _mm256_srli_epi32::<8>(_mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(r0, v_yr), _mm256_mullo_epi32(g0, v_yg)),
                    _mm256_add_epi32(_mm256_mullo_epi32(b0, v_yb), v_128),
                )),
                v_16,
            );
            let yv0 = _mm256_min_epi32(_mm256_max_epi32(yv0, v_16), v_235);
            let yv1 = _mm256_add_epi32(
                _mm256_srli_epi32::<8>(_mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(r1, v_yr), _mm256_mullo_epi32(g1, v_yg)),
                    _mm256_add_epi32(_mm256_mullo_epi32(b1, v_yb), v_128),
                )),
                v_16,
            );
            let yv1 = _mm256_min_epi32(_mm256_max_epi32(yv1, v_16), v_235);

            // 打包 8×i32 到 8×u8 并写入 y0_ptr / y1_ptr
            let y0_lo = _mm_shuffle_epi8(_mm256_castsi256_si128(yv0), pack8_lo);
            let y0_hi = _mm_shuffle_epi8(_mm256_extracti128_si256::<1>(yv0), pack8_lo);
            let y0_8 = _mm_unpacklo_epi32(y0_lo, y0_hi);
            std::ptr::write_unaligned(y0_ptr.add(x) as *mut u64, _mm_cvtsi128_si64(y0_8) as u64);

            let y1_lo = _mm_shuffle_epi8(_mm256_castsi256_si128(yv1), pack8_lo);
            let y1_hi = _mm_shuffle_epi8(_mm256_extracti128_si256::<1>(yv1), pack8_lo);
            let y1_8 = _mm_unpacklo_epi32(y1_lo, y1_hi);
            std::ptr::write_unaligned(y1_ptr.add(x) as *mut u64, _mm_cvtsi128_si64(y1_8) as u64);

            // 2×2 块均值：行和 -> 水平相邻对相加 -> (+2)>>2，得到 4 个色度样本
            let r_sum = _mm256_add_epi32(r0, r1);
            let g_sum = _mm256_add_epi32(g0, g1);
            let b_sum = _mm256_add_epi32(b0, b1);

            let r_h = _mm256_hadd_epi32(r_sum, r_sum);
            let g_h = _mm256_hadd_epi32(g_sum, g_sum);
            let b_h = _mm256_hadd_epi32(b_sum, b_sum);
            // hadd 在 128-bit 通道内产生 [s01, s23, s01, s23 | s45, s67, s45, s67]
            let r4 = _mm_srai_epi32::<2>(_mm_add_epi32(
                _mm_unpacklo_epi64(_mm256_castsi256_si128(r_h), _mm256_extracti128_si256::<1>(r_h)),
                v_2_128,
            ));
            let g4 = _mm_srai_epi32::<2>(_mm_add_epi32(
                _mm_unpacklo_epi64(_mm256_castsi256_si128(g_h), _mm256_extracti128_si256::<1>(g_h)),
                v_2_128,
            ));
            let b4 = _mm_srai_epi32::<2>(_mm_add_epi32(
                _mm_unpacklo_epi64(_mm256_castsi256_si128(b_h), _mm256_extracti128_si256::<1>(b_h)),
                v_2_128,
            ));

            let u4 = _mm_add_epi32(
                _mm_srai_epi32::<8>(_mm_add_epi32(
                    _mm_add_epi32(_mm_mullo_epi32(r4, v_ur), _mm_mullo_epi32(g4, v_ug)),
                    _mm_add_epi32(_mm_mullo_epi32(b4, v_ub), v_128_128),
                )),
                v_128_128,
            );
            let u4 = _mm_min_epi32(_mm_max_epi32(u4, v_16_128), v_240_128);
            let u4_b = _mm_shuffle_epi8(u4, pack8_lo);
            std::ptr::write_unaligned(u_row_ptr.add(x / 2) as *mut u32, _mm_cvtsi128_si32(u4_b) as u32);

            let v4 = _mm_add_epi32(
                _mm_srai_epi32::<8>(_mm_add_epi32(
                    _mm_add_epi32(_mm_mullo_epi32(r4, v_vr), _mm_mullo_epi32(g4, v_vg)),
                    _mm_add_epi32(_mm_mullo_epi32(b4, v_vb), v_128_128),
                )),
                v_128_128,
            );
            let v4 = _mm_min_epi32(_mm_max_epi32(v4, v_16_128), v_240_128);
            let v4_b = _mm_shuffle_epi8(v4, pack8_lo);
            std::ptr::write_unaligned(v_row_ptr.add(x / 2) as *mut u32, _mm_cvtsi128_si32(v4_b) as u32);

            x += 8;
        }

        // 尾部 < 8 像素标量收尾（w 为偶数）
        while x < w {
            let bx = x / 2;
            let p00 = (y0 * w + x) * 4;
            let p10 = p00 + 4;
            let p01 = (y1 * w + x) * 4;
            let p11 = p01 + 4;
            let r00 = *src_ptr.add(p00) as i32;
            let g00 = *src_ptr.add(p00 + 1) as i32;
            let b00 = *src_ptr.add(p00 + 2) as i32;
            let r10 = *src_ptr.add(p10) as i32;
            let g10 = *src_ptr.add(p10 + 1) as i32;
            let b10 = *src_ptr.add(p10 + 2) as i32;
            let r01 = *src_ptr.add(p01) as i32;
            let g01 = *src_ptr.add(p01 + 1) as i32;
            let b01 = *src_ptr.add(p01 + 2) as i32;
            let r11 = *src_ptr.add(p11) as i32;
            let g11 = *src_ptr.add(p11 + 1) as i32;
            let b11 = *src_ptr.add(p11 + 2) as i32;

            *y0_ptr.add(x) = (((47 * r00 + 157 * g00 + 16 * b00 + 128) >> 8) + 16).clamp(16, 235) as u8;
            *y0_ptr.add(x + 1) = (((47 * r10 + 157 * g10 + 16 * b10 + 128) >> 8) + 16).clamp(16, 235) as u8;
            *y1_ptr.add(x) = (((47 * r01 + 157 * g01 + 16 * b01 + 128) >> 8) + 16).clamp(16, 235) as u8;
            *y1_ptr.add(x + 1) = (((47 * r11 + 157 * g11 + 16 * b11 + 128) >> 8) + 16).clamp(16, 235) as u8;

            let ra = (r00 + r10 + r01 + r11 + 2) >> 2;
            let ga = (g00 + g10 + g01 + g11 + 2) >> 2;
            let ba = (b00 + b10 + b01 + b11 + 2) >> 2;
            *u_row_ptr.add(bx) = (((-26 * ra - 87 * ga + 112 * ba + 128) >> 8) + 128).clamp(16, 240) as u8;
            *v_row_ptr.add(bx) = (((112 * ra - 102 * ga - 10 * ba + 128) >> 8) + 128).clamp(16, 240) as u8;
            x += 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_post_process_simd_matches_scalar() {
        let wi = 37usize;
        let hi = 13usize;
        let mut buf_simd = vec![0u8; wi * hi * 4];
        for (i, b) in buf_simd.iter_mut().enumerate() {
            *b = ((i * 73 + 19) % 256) as u8;
        }
        let mut buf_scalar = buf_simd.clone();

        let cx = wi as f32 * 0.5;
        let cy = hi as f32 * 0.5;
        let inv_cx = 1.0 / cx;
        let inv_cy = 1.0 / cy;
        let nx2_lut: Vec<f32> = (0..wi)
            .map(|x| {
                let nx = (x as f32 + 0.5 - cx) * inv_cx;
                nx * nx
            })
            .collect();

        let contrast = 1.18f32;
        let sat = 0.72f32;
        let warmth = -0.15f32;
        let filmic = true;
        let fl = 0.12f32;
        let vig_r0 = 0.35f32;
        let vig_s = 0.42f32;
        let vig_inv_span = 1.0 / (0.65f32 * 1.15);
        let grain = 0.04f32;
        let seed_mix = 123456789u32;

        let params = SimpleFilmGradeParams::new(
            true, contrast, true, sat, true, warmth, filmic, true, fl, true, vig_r0, vig_s,
            vig_inv_span, true, grain, seed_mix,
        );

        let ran = post_process_simple_film_grade_simd(
            &mut buf_simd, wi, 0, cy, inv_cy, &nx2_lut, &params,
        );
        if !ran {
            return;
        }

        // 标量参考实现
        const INV_255: f32 = 1.0 / 255.0;
        let vig_r0_sq = vig_r0 * vig_r0;
        for y in 0..hi {
            let ny = (y as f32 + 0.5 - cy) * inv_cy;
            let ny2 = ny * ny;
            let row_grain_mix = (y as u32).wrapping_mul(668_265_263) ^ seed_mix;
            for x in 0..wi {
                let off = (y * wi + x) * 4;
                let mut r = buf_scalar[off] as f32 * INV_255;
                let mut g = buf_scalar[off + 1] as f32 * INV_255;
                let mut b = buf_scalar[off + 2] as f32 * INV_255;
                r = (r - 0.5) * contrast + 0.5;
                g = (g - 0.5) * contrast + 0.5;
                b = (b - 0.5) * contrast + 0.5;
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                r = luma + (r - luma) * sat;
                g = luma + (g - luma) * sat;
                b = luma + (b - luma) * sat;
                r += warmth * 0.10;
                g += warmth * 0.02;
                b -= warmth * 0.10;
                let f = |v: f32| {
                    let v = v.max(0.0);
                    ((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14)).clamp(0.0, 1.0)
                };
                r = f(r);
                g = f(g);
                b = f(b);
                r += fl * (1.0 - r);
                g += fl * (1.0 - g);
                b += fl * (1.0 - b);
                let r2 = nx2_lut[x] + ny2;
                if r2 > vig_r0_sq {
                    let dist = r2.sqrt();
                    let t = ((dist - vig_r0) * vig_inv_span).clamp(0.0, 1.0);
                    let fall = 1.0 - vig_s * (t * t * (3.0 - 2.0 * t));
                    r *= fall;
                    g *= fall;
                    b *= fall;
                }
                let mut h = (x as u32).wrapping_mul(374_761_393) ^ row_grain_mix;
                h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
                let n = (((h ^ (h >> 16)) & 0xFFFF) as f32 * (2.0 / 65535.0) - 1.0) * grain;
                r += n;
                g += n;
                b += n;
                buf_scalar[off] = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                buf_scalar[off + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                buf_scalar[off + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }

        for i in 0..buf_simd.len() {
            let diff = (buf_simd[i] as i32 - buf_scalar[i] as i32).abs();
            assert!(
                diff <= 1,
                "post_process SIMD mismatch at byte {i}: simd={} scalar={}",
                buf_simd[i],
                buf_scalar[i]
            );
        }
    }

    #[test]
    fn test_int_translate_src_over_simd_matches_scalar() {
        let dw = 29usize;
        let dh = 11usize;
        let sw = 23usize;
        let sh = 9usize;
        let mut src = vec![0u8; sw * sh * 4];
        for p in 0..(sw * sh) {
            src[p * 4] = ((p * 37) % 256) as u8;
            src[p * 4 + 1] = ((p * 59) % 256) as u8;
            src[p * 4 + 2] = ((p * 97) % 256) as u8;
            src[p * 4 + 3] = match p % 5 {
                0 => 0,
                1 => 255,
                _ => ((p * 43) % 254 + 1) as u8,
            };
        }
        let mut dst_simd = vec![255u8; dw * dh * 4];
        for p in 0..(dw * dh) {
            dst_simd[p * 4] = ((p * 17) % 256) as u8;
            dst_simd[p * 4 + 1] = ((p * 29) % 256) as u8;
            dst_simd[p * 4 + 2] = ((p * 41) % 256) as u8;
            dst_simd[p * 4 + 3] = 255;
        }
        let mut dst_scalar = dst_simd.clone();

        let ran = composite_int_translate_src_over_simd(
            &mut dst_simd, dw, &src, sw, 2, 25, 1, 10, 2, 1,
        );
        if !ran {
            return;
        }

        for y in 1..10usize {
            let sy = y - 1;
            for x in 2..25usize {
                let sx = x - 2;
                let soff = (sy * sw + sx) * 4;
                let sa = src[soff + 3] as u32;
                if sa == 0 {
                    continue;
                }
                let doff = (y * dw + x) * 4;
                if sa == 255 {
                    dst_scalar[doff..doff + 4].copy_from_slice(&src[soff..soff + 4]);
                } else {
                    let inv_sa = 255 - sa;
                    dst_scalar[doff] = (((src[soff] as u32 * sa + dst_scalar[doff] as u32 * inv_sa + 128) * 257) >> 16) as u8;
                    dst_scalar[doff + 1] = (((src[soff + 1] as u32 * sa + dst_scalar[doff + 1] as u32 * inv_sa + 128) * 257) >> 16) as u8;
                    dst_scalar[doff + 2] = (((src[soff + 2] as u32 * sa + dst_scalar[doff + 2] as u32 * inv_sa + 128) * 257) >> 16) as u8;
                    dst_scalar[doff + 3] = 255;
                }
            }
        }
        assert_eq!(dst_simd, dst_scalar);
    }

    #[test]
    fn test_rgba_to_yuv420p_bt709_tv_simd_matches_scalar() {
        let w = 38usize;
        let h = 14usize;
        let mut rgba = vec![0u8; w * h * 4];
        for (i, b) in rgba.iter_mut().enumerate() {
            *b = ((i * 53 + 11) % 256) as u8;
        }
        let simd_out = rgba_to_yuv420p_bt709_tv(&rgba, w, h);
        let mut scalar_out = vec![0u8; w * h * 3 / 2];
        rgba_to_yuv420p_bt709_tv_scalar(&rgba, w, h, &mut scalar_out);
        assert_eq!(simd_out, scalar_out);
    }
}
