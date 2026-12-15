#[allow(unused_imports)]
use super::simd_color_adjust::*;
#[allow(unused_imports)]
use super::simd_filters::*;
#[allow(unused_imports)]
use super::simd_raster::*;
use super::*;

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
