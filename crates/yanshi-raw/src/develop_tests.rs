use super::*;

#[test]
fn reflect_index_mirrors_without_repeating_edge() {
    let cases = [
        (-4, 2usize),
        (-3, 3),
        (-2, 2),
        (-1, 1),
        (0, 0),
        (3, 3),
        (4, 2),
        (5, 1),
        (6, 0),
        (7, 1),
    ];
    for (input, expected) in cases {
        assert_eq!(reflect_index(input, 4), expected, "reflect({input})");
    }
    assert_eq!(reflect_index(-7, 1), 0);
    assert_eq!(reflect_index(9, 2), 1);
}

#[test]
fn mccamy_calibration_points() {
    let d65 = cct_mccamy(0.31271, 0.32902);
    assert!((d65 - 6504.0).abs() < 25.0, "D65 算得 {d65}K");
    let a = cct_mccamy(0.44757, 0.40745);
    assert!((a - 2857.0).abs() < 25.0, "光源 A 算得 {a}K");
}

#[test]
fn clamp_exit_zeroes_negatives_and_nan_but_rejects_inf() {
    let mut values = [-0.25, 0.5, f32::NAN, 2.0];
    clamp_exit(&mut values).unwrap();
    assert_eq!(values, [0.0, 0.5, 0.0, 2.0]);
    let mut with_inf = [1.0, f32::INFINITY];
    assert!(clamp_exit(&mut with_inf).is_err());
}

fn xtrans_grid_for_test() -> CfaGrid {
    let pattern = "GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG";
    let cells: Vec<Channel> = pattern
        .chars()
        .map(|c| match c {
            'R' => Channel::R,
            'G' => Channel::G,
            'B' => Channel::B,
            other => panic!("pattern 含未知字符 {other}"),
        })
        .collect();
    CfaGrid::new(6, cells, pattern.to_string()).expect("6×6 网格必须可构造")
}

fn random_plane(w: usize, h: usize, seed: u32) -> Vec<f32> {
    let mut state = seed.max(1);
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state % 10_000) as f32 / 10_000.0
    };
    (0..w * h).map(|_| next()).collect()
}

fn demosaic_grid_reference(plane: &[f32], width: usize, height: usize, cfa: &CfaGrid) -> Vec<f32> {
    let radius = cfa.period().div_ceil(2) as isize;
    let sample = |x: isize, y: isize| -> f32 {
        plane[reflect_index(y, height) * width + reflect_index(x, width)]
    };
    let chan = |x: isize, y: isize| -> Channel {
        cfa.channel_at(reflect_index(x, width), reflect_index(y, height))
    };
    let weighted =
        |x: isize, y: isize, want: Channel, value: &dyn Fn(isize, isize) -> f32| -> f32 {
            let mut sum = 0.0f32;
            let mut wsum = 0.0f32;
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    if chan(x + dx, y + dy) == want {
                        let w = 1.0 / (1.0 + (dx * dx + dy * dy) as f32);
                        sum += w * value(x + dx, y + dy);
                        wsum += w;
                    }
                }
            }
            if wsum > 0.0 {
                sum / wsum
            } else {
                0.0
            }
        };
    let mut green = vec![0.0f32; width * height];
    for y in 0..height as isize {
        for x in 0..width as isize {
            green[y as usize * width + x as usize] = if chan(x, y) == Channel::G {
                sample(x, y)
            } else {
                weighted(x, y, Channel::G, &|sx, sy| sample(sx, sy))
            };
        }
    }
    let g_at = |x: isize, y: isize| -> f32 {
        green[reflect_index(y, height) * width + reflect_index(x, width)]
    };
    let mut out = vec![0.0f32; width * height * 3];
    for y in 0..height as isize {
        for x in 0..width as isize {
            let here = chan(x, y);
            let g = g_at(x, y);
            let mut rgb = [0.0f32; 3];
            rgb[Channel::G.index()] = g;
            for target in [Channel::R, Channel::B] {
                rgb[target.index()] = if here == target {
                    sample(x, y)
                } else {
                    g + weighted(x, y, target, &|sx, sy| sample(sx, sy) - g_at(sx, sy))
                };
            }
            rgb[here.index()] = sample(x, y);
            let o = (y as usize * width + x as usize) * 3;
            out[o..o + 3].copy_from_slice(&rgb);
        }
    }
    out
}

#[test]
fn demosaic_grid_phase_table_bit_identical() {
    let grid = xtrans_grid_for_test();
    for (w, h, seed) in [
        (7usize, 5usize, 11u32),
        (13, 11, 22),
        (36, 24, 33),
        (61, 47, 44),
    ] {
        let plane = random_plane(w, h, seed);
        let reference = demosaic_grid_reference(&plane, w, h, &grid);
        let tabled = demosaic_grid_impl(&plane, w, h, &grid, GridTapSet::Full, 1);
        assert_eq!(
            tabled, reference,
            "相位表路径与旧实现必须逐位一致（{w}×{h}）"
        );
        let via_entry = demosaic_grid(&plane, w, h, &grid);
        assert_eq!(via_entry, reference, "公开入口必须逐位一致（{w}×{h}）");
    }
}

#[test]
fn demosaic_grid_parallel_bit_identical() {
    let grid = xtrans_grid_for_test();
    let (w, h) = (120usize, 90usize);
    let plane = random_plane(w, h, 77);
    let reference = demosaic_grid_reference(&plane, w, h, &grid);
    for bands in [1usize, 2, 4, 7] {
        let out = demosaic_grid_impl(&plane, w, h, &grid, GridTapSet::Full, bands);
        assert_eq!(out, reference, "带数 {bands} 必须与标量旧实现逐位一致");
    }
}

#[test]
fn demosaic_grid_quick_keeps_constant_field_and_differs_on_texture() {
    let grid = xtrans_grid_for_test();
    let (w, h) = (24usize, 18usize);
    let mut plane = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            plane[y * w + x] = match grid.channel_at(x, y) {
                Channel::R => 0.8,
                Channel::G => 0.5,
                Channel::B => 0.3,
            };
        }
    }
    let quick = demosaic_grid_impl(&plane, w, h, &grid, GridTapSet::Quick, 2);
    for pixel in quick.chunks_exact(3) {
        assert!(
            (pixel[0] - 0.8).abs() < 1e-6
                && (pixel[1] - 0.5).abs() < 1e-6
                && (pixel[2] - 0.3).abs() < 1e-6,
            "快速档恒色场应逐像素 ≈ [0.8, 0.5, 0.3]，实得 {pixel:?}"
        );
    }
    let plane = random_plane(48, 36, 99);
    let full = demosaic_grid_impl(&plane, 48, 36, &grid, GridTapSet::Full, 1);
    let quick = demosaic_grid_impl(&plane, 48, 36, &grid, GridTapSet::Quick, 1);
    assert_ne!(quick, full, "快速档在纹理上应与全档不同（过滤未生效？）");
}

#[test]
fn tone_curve_is_monotone_anchored() {
    assert_eq!(tone_curve_value(0.0, 1.0).to_bits(), 0.0f32.to_bits());
    for (x, y) in TONE_CURVE_POINTS {
        let got = tone_curve_value(*x, 1.0);
        assert!(
            (got - y).abs() < 1e-6,
            "控制点 ({x}, {y}) 处应 ≈ {y}，实得 {got}"
        );
    }
    let mut prev = tone_curve_value(0.0, 1.0);
    for i in 1..=1000 {
        let x = i as f32 / 1000.0;
        let y = tone_curve_value(x, 1.0);
        assert!(y + 1e-6 >= prev, "曲线在 x={x} 处回落：{prev} → {y}");
        prev = y;
    }
    for x in [
        -0.0f32,
        -1.5,
        0.0,
        0.18,
        0.5,
        1.0,
        2.0,
        f32::NAN,
        f32::INFINITY,
    ] {
        assert_eq!(
            tone_curve_value(x, 0.0).to_bits(),
            x.to_bits(),
            "强度 0 时 x={x} 应逐位直通"
        );
    }
    let pts = TONE_CURVE_POINTS;
    assert_eq!(pts.first(), Some(&(0.0, 0.0)));
    assert_eq!(pts.last(), Some(&(1.0, 1.0)));
    for w in pts.windows(2) {
        assert!(
            w[1].0 > w[0].0 && w[1].1 >= w[0].1,
            "控制点表必须单调：{w:?}"
        );
    }
    let y_at = |x: f32| tone_curve_value(x, 1.0);
    assert!(y_at(0.02) >= 0.01, "toe 不许把近黑压成 0");
    assert!(y_at(0.9) >= 0.85, "肩部滚降不许吃掉一档以上");
}

#[test]
fn tone_preserves_signed_passthrough() {
    let mut buf = [-0.5f32, -0.0, 0.25, f32::NAN, f32::INFINITY];
    let before = buf;
    apply_baseline_tone(&mut buf, 1.0);
    assert_eq!(buf[0].to_bits(), before[0].to_bits(), "负值须直通");
    assert_eq!(buf[1].to_bits(), before[1].to_bits(), "-0.0 须直通");
    assert!(buf[3].is_nan(), "NaN 须直通");
    assert_eq!(buf[4], f32::INFINITY, "+Inf 须直通");
    let mut out = buf.to_vec();
    assert!(
        clamp_exit(&mut out).is_err(),
        "+Inf 到出口应报错，实得 {out:?}"
    );
    let mut nan_only = [f32::NAN];
    clamp_exit(&mut nan_only).unwrap();
    assert_eq!(nan_only[0], 0.0);
}

#[test]
fn tone_extrapolates_above_one() {
    let v15 = tone_curve_value(1.5, 1.0);
    let v20 = tone_curve_value(2.0, 1.0);
    assert!((v15 - 1.575).abs() < 1e-6, "x=1.5 应 ≈ 1.575，实得 {v15}");
    assert!((v20 - 2.15).abs() < 1e-6, "x=2.0 应 ≈ 2.15，实得 {v20}");
    assert!((v20 - v15 - 0.575).abs() < 1e-6, "外推斜率应为 1.15");
    assert!(v15.is_finite() && v20.is_finite(), "有限输入 ⇒ 有限输出");
    assert!(v15 > 1.0, "外推值不许钳到 1");
}

#[test]
fn tone_strength_is_continuous() {
    let mut prev = tone_curve_value(0.4, 0.0);
    for i in 1..=100 {
        let s = i as f32 / 100.0;
        let y = tone_curve_value(0.4, s);
        assert!((y - prev).abs() < 0.01, "强度 {s} 处跳变：{prev} → {y}");
        prev = y;
    }
    let mut prev = tone_curve_value(0.0, 1.0);
    for i in 1..=1000 {
        let y = tone_curve_value(i as f32 / 1000.0, 1.0);
        assert!(
            (y - prev).abs() < 0.005,
            "x={} 处跳变：{prev} → {y}",
            i as f32 / 1000.0
        );
        prev = y;
    }
}

#[test]
fn tone_evaluator_matches_its_control_table() {
    let mut buf: Vec<f32> = (0..=20).map(|i| i as f32 / 20.0).collect();
    let mut expected = buf.clone();
    for v in expected.iter_mut() {
        *v = tone_curve_value(*v, 1.0);
    }
    apply_baseline_tone(&mut buf, 1.0);
    assert_eq!(buf, expected, "⑧′ 步必须与 tone_curve_value 逐位一致");
}

#[test]
fn developed_dimensions_applies_orientation_then_preview_edge() {
    assert_eq!(developed_dimensions(24, 16, 1, None), (24, 16));
    assert_eq!(developed_dimensions(24, 16, 8, None), (16, 24));
    assert_eq!(developed_dimensions(24, 16, 5, None), (16, 24));
    assert_eq!(developed_dimensions(24, 16, 3, None), (24, 16));
    assert_eq!(developed_dimensions(24, 16, 9, None), (24, 16));
    assert_eq!(developed_dimensions(24, 16, 1, Some(12)), (12, 8));
    assert_eq!(developed_dimensions(24, 16, 8, Some(12)), (8, 12));
    assert_eq!(developed_dimensions(24, 16, 1, Some(64)), (24, 16));
}
