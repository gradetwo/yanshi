#[allow(unused_imports)]
use super::simd_color_adjust::*;
#[allow(unused_imports)]
use super::*;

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

pub(super) fn noise_row_scalar(
    row: &mut [f32],
    amount: f32,
    seed: u64,
    row_hash: u64,
    origin_x: i64,
) {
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

pub(super) fn film_grain_row_scalar(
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

pub(super) fn collect_unit_bucket_single_scalar(
    values: &[f32],
    target_b: usize,
    out: &mut Vec<f32>,
) {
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

pub(super) fn collect_unit_bucket_multi_scalar(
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

pub(super) fn liquify_row_unclipped_scalar(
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

pub(super) fn linear_gradient_mask_span_scalar(
    span: &mut [f32],
    t_start: f64,
    dt: f64,
    invert: bool,
) {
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
pub(super) fn radial_gradient_mask_span_scalar(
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

pub(super) fn rgba8_to_premul_f32_row_scalar(src: &[u8], dst: &mut [f32]) {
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

pub(super) fn premul_f32_to_rgba8_row_scalar(src: &[f32], dst: &mut [u8]) {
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
pub(super) fn rgb_ssd_u8_row_scalar(a: &[u8], b: &[u8], px_count: usize) -> u64 {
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
pub(super) fn sample_affine_rgba8_interior_span_scalar(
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
pub(super) fn u8_alpha_lut() -> &'static [f32; 256] {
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
pub(super) fn blit_rgba8_row_scalar(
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
pub(super) fn blit_linear_row_scalar(
    dst_row: &mut [f32],
    src_row: &[f32],
    factor: f32,
    count: usize,
) {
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
pub(super) fn rgba8_to_u16_shl7_row_scalar(dst: &mut [[u16; 4]], src: &[u8], count: usize) {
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
pub(super) fn sample_affine_linear_interior_span_scalar(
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
pub(super) fn min_poly_edge_dist_sq_row_scalar(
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
pub(super) fn find_next_ms_active_col_scalar(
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
pub(super) fn mark_stroke_edge_row_scalar(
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
