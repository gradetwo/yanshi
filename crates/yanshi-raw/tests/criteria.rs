//! 设计 v3 的判据测试：每条都对着两份实证报告（VERIFY-Q1Q5／VERIFY-Q2Q3Q4）

use yanshi_raw::develop::{
    apply_wb, composite_color_matrix, demosaic, normalize_mosaic, renormalized_wb_multipliers,
};
use yanshi_raw::frame::{CalibrationMatrix, RecordContext};
use yanshi_raw::{
    develop, CfaGrid, CfaPattern, Channel, Demosaic, DevelopOptions, RawError, RawFrame,
};

/// 现实量纲的双标定（与合成 DNG 夹具同源数值，D65／A 两端）。
fn realistic_calibrations() -> Vec<CalibrationMatrix> {
    vec![
        CalibrationMatrix {
            illuminant_kelvin: Some(2856.0),
            xyz_to_cam: [
                [0.5844, -0.0506, -0.1067],
                [-0.6724, 1.5265, 0.2291],
                [-0.0837, 0.1436, 0.6759],
            ],
        },
        CalibrationMatrix {
            illuminant_kelvin: Some(6504.0),
            xyz_to_cam: [
                [0.7355, -0.1828, -0.0836],
                [-0.4262, 1.2845, 0.2576],
                [-0.0698, 0.1123, 0.7846],
            ],
        },
    ]
}

fn base_frame(width: usize, height: usize) -> RawFrame {
    RawFrame {
        width,
        height,
        mosaic: vec![0.0; width * height],
        cfa: CfaGrid::from_bayer(CfaPattern::Rggb),
        black_levels: vec![512.0; 4],
        white_levels: vec![16383.0; 4],
        wb_multipliers: Some([1.72, 1.0, 1.39]),
        as_shot_neutral: None,
        color_matrices: realistic_calibrations(),
        baseline_exposure_ev: None,
        orientation: 1,
    }
}

fn median(values: &mut [f32]) -> f32 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    values[values.len() / 2]
}

const T_W: usize = 48;
const T_H: usize = 48;

/// 已知场 E（二次曲面 ⇒ 轴向拉普拉斯为解析常数）：
fn known_field(x: usize, y: usize) -> f32 {
    let u = x as f32 / 47.0;
    let v = y as f32 / 47.0;
    0.25 + 0.08 * u + 0.06 * v + 0.30 * (u * u + v * v)
}

fn lap_e_axial() -> f32 {
    let q = 0.30f32 / (47.0 * 47.0);
    -2.0 * (q + q)
}

/// 钨丝灯原生响应（R=1.9E、G=1.0E、B=0.45E）采样出的马赛克平面。
fn tungsten_native_plane() -> Vec<f32> {
    let mut plane = vec![0.0f32; T_W * T_H];
    for y in 0..T_H {
        for x in 0..T_W {
            let response = match CfaPattern::Rggb.channel_at(x, y) {
                Channel::R => 1.9,
                Channel::G => 1.0,
                Channel::B => 0.45,
            };
            plane[y * T_W + x] = response * known_field(x, y);
        }
    }
    plane
}

/// 量 (MHC − Bilinear) 在指定通道／指定采样位上除以 lapE 的中位比。
fn correction_ratio(
    plane: &[f32],
    channel: Channel,
    site: Channel,
    post_gains: Option<[f32; 3]>,
) -> f32 {
    let mhc = demosaic(
        plane,
        T_W,
        T_H,
        CfaGrid::from_bayer(CfaPattern::Rggb),
        Demosaic::MalvarHeCutler,
    );
    let bilin = demosaic(
        plane,
        T_W,
        T_H,
        CfaGrid::from_bayer(CfaPattern::Rggb),
        Demosaic::Bilinear,
    );
    let mut ratios = Vec::new();
    for y in 3..T_H - 3 {
        for x in 3..T_W - 3 {
            if CfaPattern::Rggb.channel_at(x, y) != site {
                continue;
            }
            let o = (y * T_W + x) * 3 + channel.index();
            let mut diff = mhc[o] - bilin[o];
            if let Some(gains) = post_gains {
                diff *= gains[channel.index()];
            }
            ratios.push(diff / lap_e_axial());
        }
    }
    median(&mut ratios)
}

#[test]
fn tungsten_post_wb_control_reproduces_the_tear() {
    let plane = tungsten_native_plane();
    let gains = [1.0 / 1.9, 1.0, 1.0 / 0.45];
    let g_at_r = correction_ratio(&plane, Channel::G, Channel::R, Some(gains));
    let g_at_b = correction_ratio(&plane, Channel::G, Channel::B, Some(gains));
    let b_at_r = correction_ratio(&plane, Channel::B, Channel::R, Some(gains));
    assert!(
        (g_at_r - 0.95).abs() < 0.095,
        "后置路 G@R 应 ≈0.95，实得 {g_at_r}"
    );
    assert!(
        (g_at_b - 0.225).abs() < 0.0225,
        "后置路 G@B 应 ≈0.225，实得 {g_at_b}"
    );
    assert!(
        ((g_at_r / g_at_b) - 4.2222).abs() < 0.43,
        "后置路撕裂比应 ≈4.22，实得 {}",
        g_at_r / g_at_b
    );
    assert!(
        (b_at_r - 3.1667).abs() < 0.32,
        "后置路 B@R 系数应 ≈3.17，实得 {b_at_r}"
    );
}

#[test]
fn tungsten_pre_wb_pipeline_has_no_tear() {
    let native = tungsten_native_plane();
    let mut frame = base_frame(T_W, T_H);
    frame.black_levels = vec![0.0; 4];
    frame.white_levels = vec![20000.0; 4];
    frame.mosaic = native.iter().map(|&v| v * 10000.0).collect();
    frame.wb_multipliers = Some([1.0 / 1.9, 1.0, 1.0 / 0.45]);
    let mut plane = normalize_mosaic(&frame).unwrap();
    let multipliers = renormalized_wb_multipliers(&frame).unwrap();
    apply_wb(&mut plane, &frame, multipliers);
    let g_at_r = correction_ratio(&plane, Channel::G, Channel::R, None);
    let g_at_b = correction_ratio(&plane, Channel::G, Channel::B, None);
    let b_at_r = correction_ratio(&plane, Channel::B, Channel::R, None);
    let r_at_b = correction_ratio(&plane, Channel::R, Channel::B, None);
    let s = 1.9f32 * 10000.0 / 20000.0;
    assert!(
        (g_at_r - 0.5 * s).abs() < 0.03,
        "前置路 G@R 应 ≈{}，实得 {g_at_r}",
        0.5 * s
    );
    assert!(
        (g_at_b - 0.5 * s).abs() < 0.03,
        "前置路 G@B 应 ≈{}（无撕裂），实得 {g_at_b}",
        0.5 * s
    );
    let tear = g_at_r / g_at_b;
    assert!(
        (0.95..=1.05).contains(&tear),
        "前置路撕裂比应 ≈1，实得 {tear}"
    );
    assert!(
        (b_at_r - 0.75 * s).abs() < 0.04,
        "前置路 B@R 应 ≈{}，实得 {b_at_r}",
        0.75 * s
    );
    assert!(
        (r_at_b - 0.75 * s).abs() < 0.04,
        "前置路 R@B 应 ≈{}，实得 {r_at_b}",
        0.75 * s
    );
}

#[test]
fn neutral_constant_field_survives_full_develop() {
    let mut frame = base_frame(16, 16);
    let n = [1.0f32 / 1.72, 1.0, 1.0 / 1.39];
    let v = 0.3458f32;
    for y in 0..16 {
        for x in 0..16 {
            let channel = CfaPattern::Rggb.channel_at(x, y);
            frame.mosaic[y * 16 + x] = 512.0 + v * n[channel.index()] * (16383.0 - 512.0);
        }
    }
    let out = develop(
        &frame,
        &DevelopOptions::default(),
        &RecordContext::default(),
    )
    .unwrap();
    for (i, pixel) in out.rgb_linear.chunks_exact(3).enumerate() {
        for (c, &value) in pixel.iter().enumerate() {
            assert!(
                (value - v).abs() < 1e-5,
                "像素 {i} 通道 {c} 应为中性 {v}，实得 {value}"
            );
        }
    }
    assert!(out.record.color_alpha.is_some(), "双标定应产生插值权重 α");
    assert_eq!(out.record.cfa, "RGGB");
    assert_eq!(out.record.version, 1);
}

#[test]
fn four_phase_black_levels_stay_independent() {
    let mut frame = base_frame(16, 16);
    frame.black_levels = vec![512.0, 544.0, 512.0, 512.0]; // 相位 1（G 位之一）+32
    frame.white_levels = vec![16383.0; 4];
    frame.mosaic = vec![3000.0; 16 * 16];
    let plane = normalize_mosaic(&frame).unwrap();
    let mut per_phase = [f32::NAN; 4];
    for y in 0..16 {
        for x in 0..16 {
            let phase = CfaPattern::phase_at(x, y);
            let value = plane[y * 16 + x];
            if per_phase[phase].is_nan() {
                per_phase[phase] = value;
            } else {
                assert_eq!(per_phase[phase], value, "同相位内必须恒定");
            }
        }
    }
    for (phase, &actual) in per_phase.iter().enumerate() {
        let black = frame.black_levels[phase];
        let expected = (3000.0f32 - black) / (16383.0 - black);
        assert!(
            (actual - expected).abs() < 1e-6,
            "相位 {phase} 应为解析值 {expected}，实得 {actual}"
        );
    }
    let modulation = (per_phase[1] - per_phase[2]).abs();
    let expected_modulation =
        ((3000.0f32 - 512.0) / (16383.0 - 512.0) - (3000.0f32 - 544.0) / (16383.0 - 544.0)).abs();
    assert!(
        (modulation - expected_modulation).abs() < 1e-6 && modulation > 0.001,
        "G 相位调制应为 {expected_modulation}，实得 {modulation}（合并黑电平会让它归零）"
    );
}

#[test]
fn exit_has_no_negatives_and_nan_never_leaves() {
    let mut frame = base_frame(16, 16);
    for y in 0..16 {
        for x in 0..16 {
            frame.mosaic[y * 16 + x] = if (x + y) % 2 == 0 { 16000.0 } else { 600.0 };
        }
    }
    frame.mosaic[0] = f32::NAN;
    frame.mosaic[37] = f32::INFINITY;
    let out = develop(
        &frame,
        &DevelopOptions::default(),
        &RecordContext::default(),
    )
    .unwrap();
    assert!(
        out.rgb_linear.iter().all(|&v| v.is_finite()),
        "出口不许有 NaN/Inf"
    );
    assert!(out.rgb_linear.iter().all(|&v| v >= 0.0), "出口不许有负值");
}

fn mat_vec(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

#[test]
fn composite_chain_applies_bradford_for_non_d65_white() {
    let cm = [
        [0.7355, -0.1828, -0.0836],
        [-0.4262, 1.2845, 0.2576],
        [-0.0698, 0.1123, 0.7846],
    ];
    let w_d50 = [0.9642f32, 1.0, 0.8251]; // 场景白（D50），明显不是 D65
    let neutral = mat_vec(&cm, w_d50); // n = CM · w ⇒ CM⁻¹ · n = w
    let cals = [CalibrationMatrix {
        illuminant_kelvin: Some(5000.0),
        xyz_to_cam: cm,
    }];
    let mut notes = Vec::new();
    let composite = composite_color_matrix(&cals, neutral, &mut notes).unwrap();
    let (m_total, alpha, w_xyz) = (composite.matrix, composite.alpha, composite.white_xyz);
    assert!(alpha.is_none(), "单标定不应有插值权重");
    for i in 0..3 {
        assert!(
            (w_xyz[i] - w_d50[i]).abs() < 1e-4,
            "链应还原场景白点：w_xyz={w_xyz:?}，期望 {w_d50:?}"
        );
    }
    let c = [0.30f32, 0.12, 0.02];
    let cam = mat_vec(&cm, c);
    let u = [
        cam[0] / neutral[0],
        cam[1] / neutral[1],
        cam[2] / neutral[2],
    ];
    let got = mat_vec(&m_total, u);
    const BRADFORD: [[f32; 3]; 3] = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    const BRADFORD_INV: [[f32; 3]; 3] = [
        [0.9869929, -0.1470543, 0.1599627],
        [0.4323053, 0.5183603, 0.0492912],
        [-0.0085287, 0.0400428, 0.9684867],
    ];
    const SRGB: [[f32; 3]; 3] = [
        [3.2404542, -1.5371385, -0.4985314],
        [-0.969266, 1.8760108, 0.0415560],
        [0.0556434, -0.2040259, 1.0572252],
    ];
    let d65 = [0.95047f32, 1.0, 1.08883];
    let cone_src = mat_vec(&BRADFORD, w_d50);
    let cone_dst = mat_vec(&BRADFORD, d65);
    let cone_c = mat_vec(&BRADFORD, c);
    let adapted = mat_vec(
        &BRADFORD_INV,
        [
            cone_c[0] * cone_dst[0] / cone_src[0],
            cone_c[1] * cone_dst[1] / cone_src[1],
            cone_c[2] * cone_dst[2] / cone_src[2],
        ],
    );
    let expected = mat_vec(&SRGB, adapted);
    let no_bradford = mat_vec(&SRGB, c);
    for i in 0..3 {
        assert!(
            (got[i] - expected[i]).abs() < 3e-3,
            "通道 {i} 应与 Bradford 期望 {expected:?} 一致，实得 {got:?}"
        );
    }
    let tear = (0..3)
        .map(|i| (expected[i] - no_bradford[i]).abs())
        .fold(0.0f32, f32::max);
    assert!(
        tear > 0.02,
        "本场景下 Bradford 不可或缺（与无适应之差应 >0.02，实得 {tear}）"
    );
}

#[test]
fn constant_color_field_is_exact_for_every_pattern_and_kind() {
    for pattern in [
        CfaPattern::Rggb,
        CfaPattern::Bggr,
        CfaPattern::Grbg,
        CfaPattern::Gbrg,
    ] {
        let mut plane = vec![0.0f32; 12 * 12];
        for y in 0..12 {
            for x in 0..12 {
                plane[y * 12 + x] = match pattern.channel_at(x, y) {
                    Channel::R => 0.8,
                    Channel::G => 0.5,
                    Channel::B => 0.3,
                };
            }
        }
        for kind in [Demosaic::MalvarHeCutler, Demosaic::Bilinear] {
            let out = demosaic(&plane, 12, 12, CfaGrid::from_bayer(pattern), kind);
            for pixel in out.chunks_exact(3) {
                assert!(
                    (pixel[0] - 0.8).abs() < 1e-6
                        && (pixel[1] - 0.5).abs() < 1e-6
                        && (pixel[2] - 0.3).abs() < 1e-6,
                    "{pattern:?}/{kind:?} 恒色场应逐像素 [0.8, 0.5, 0.3]，实得 {pixel:?}"
                );
            }
        }
    }
}

#[test]
fn wb_renormalization_locks_min_to_one() {
    let mut frame = base_frame(4, 4);
    frame.wb_multipliers = Some([0.5, 0.25, 1.0]);
    assert_eq!(
        renormalized_wb_multipliers(&frame).unwrap(),
        [2.0, 1.0, 4.0]
    );
    frame.wb_multipliers = Some([2.0, 1.0, 4.0]);
    assert_eq!(
        renormalized_wb_multipliers(&frame).unwrap(),
        [2.0, 1.0, 4.0]
    );
    frame.wb_multipliers = None;
    frame.as_shot_neutral = Some([0.5, 1.0, 0.25]);
    assert_eq!(
        renormalized_wb_multipliers(&frame).unwrap(),
        [2.0, 1.0, 4.0]
    );
}

#[test]
fn pre_exposure_gain_and_contract_range() {
    let mut frame = base_frame(8, 8);
    frame.mosaic = vec![6000.0; 64];
    let base = develop(
        &frame,
        &DevelopOptions::default(),
        &RecordContext::default(),
    )
    .unwrap();
    let mut options = DevelopOptions {
        pre_exposure_ev: 1.0,
        ..Default::default()
    };
    let doubled = develop(&frame, &options, &RecordContext::default()).unwrap();
    let ratio = doubled.rgb_linear[0] / base.rgb_linear[0];
    assert!((ratio - 2.0).abs() < 1e-5, "+1EV 应恰好 ×2，实得 {ratio}");
    frame.baseline_exposure_ev = Some(-0.5);
    let based = develop(
        &frame,
        &DevelopOptions::default(),
        &RecordContext::default(),
    )
    .unwrap();
    let ratio = based.rgb_linear[0] / base.rgb_linear[0];
    assert!(
        (ratio - 0.70710677).abs() < 1e-6,
        "Baseline −0.5EV 应 ×0.7071，实得 {ratio}"
    );
    assert_eq!(based.record.baseline_exposure_ev, -0.5);
    options.pre_exposure_ev = 4.5;
    assert!(develop(&frame, &options, &RecordContext::default()).is_err());
    options.pre_exposure_ev = -4.0;
    assert!(develop(&frame, &options, &RecordContext::default()).is_ok());
}

#[test]
fn invalid_levels_are_rejected_not_divided_through() {
    let mut frame = base_frame(8, 8);
    frame.white_levels[2] = frame.black_levels[2];
    let error = develop(
        &frame,
        &DevelopOptions::default(),
        &RecordContext::default(),
    )
    .expect_err("white ≤ black 必须报错");
    assert!(
        matches!(error, RawError::InvalidLevels { phase: 2, .. }),
        "实得 {error:?}"
    );
}

#[test]
fn tiny_images_never_panic() {
    for (w, h) in [(1usize, 1usize), (2, 2), (3, 3), (1, 7), (7, 1)] {
        let plane = vec![0.5f32; w * h];
        for kind in [Demosaic::MalvarHeCutler, Demosaic::Bilinear] {
            let out = demosaic(&plane, w, h, CfaGrid::from_bayer(CfaPattern::Rggb), kind);
            assert_eq!(out.len(), w * h * 3);
            assert!(out.iter().all(|v| v.is_finite()));
        }
    }
}
