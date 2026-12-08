//! 第五包判据（真色度恢复）：单通道饱和残粉的色度修复、高光层次

use yanshi_raw::develop::{highlight_chroma_recover, highlight_recover};
use yanshi_raw::frame::CalibrationMatrix;
use yanshi_raw::{
    develop, CfaGrid, CfaPattern, DevelopOptions, HighlightMode, RawFrame, RecordContext,
};

/// 与第三包判据同一套日光 WB（重归一化口径）：天花板 T = 0.98·w。
const WB_DAY: [f32; 3] = [2.0, 1.0, 1.6];

fn realistic_calibrations() -> Vec<CalibrationMatrix> {
    vec![
        CalibrationMatrix {
            illuminant_kelvin: Some(2856.0),
            xyz_to_cam: [
                [0.7683, -0.3276, 0.0299],
                [-0.3630, 1.0892, 0.3161],
                [-0.0162, 0.0671, 0.7133],
            ],
        },
        CalibrationMatrix {
            illuminant_kelvin: Some(6504.0),
            xyz_to_cam: [
                [0.6640, -0.1847, -0.0503],
                [-0.5238, 1.3010, 0.2474],
                [-0.0993, 0.1673, 0.6527],
            ],
        },
    ]
}

/// 传感器口径的观测：逐通道硬钳到 WB 天花板（与第三包判据同口径）。
fn observe(truth: [f32; 3]) -> [f32; 3] {
    [
        truth[0].min(WB_DAY[0]),
        truth[1].min(WB_DAY[1]),
        truth[2].min(WB_DAY[2]),
    ]
}

#[test]
fn single_channel_residual_pink_is_repaired_by_local_chroma() {
    let (w, h) = (48usize, 48usize);
    let ratio = [1.0f32, 0.419, 0.305];
    let mut img = vec![0.0f32; w * h * 3];
    let mut truth_r = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let l = if x < w / 2 { 0.8 } else { 2.03 };
            let truth = [l * ratio[0], l * ratio[1], l * ratio[2]];
            truth_r[y * w + x] = truth[0];
            let obs = observe(truth);
            img[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&obs);
        }
    }
    let mut floor = img.clone();
    highlight_recover(&mut floor, w, h, WB_DAY, None).unwrap();
    let mut chroma = floor.clone();
    highlight_chroma_recover(&mut chroma, w, h, WB_DAY, None).unwrap();
    let mut err_floor = 0.0f32;
    let mut err_chroma = 0.0f32;
    let mut n = 0f32;
    for y in 4..h - 4 {
        for x in w / 2 + 6..w - 4 {
            let i = y * w + x;
            err_floor += (floor[i * 3] - truth_r[i]).abs();
            err_chroma += (chroma[i * 3] - truth_r[i]).abs();
            n += 1.0;
        }
    }
    let (ef, ec) = (err_floor / n, err_chroma / n);
    assert!(
        ec < ef * 0.4,
        "真色度恢复的 R 误差应显著小于保底：chroma {ec} vs floor {ef}"
    );
    assert!(ec < 0.03, "恢复值应贴近真值 2.03，平均误差 {ec}");
    for y in 0..h {
        for x in 0..w / 2 - 2 {
            let i = (y * w + x) * 3;
            assert_eq!(chroma[i..i + 3], img[i..i + 3], "锚点区被改动");
        }
    }
}

#[test]
fn highlight_gradation_is_restored_not_flat() {
    let (w, h) = (64usize, 32usize);
    let ratio = [1.02f32, 1.0, 0.96];
    let mut img = vec![0.0f32; w * h * 3];
    let mut truth_g = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let l = 0.5 + (x as f32 / (w - 1) as f32) * 1.5; // 0.5 → 2.0
            let truth = [l * ratio[0], l * ratio[1], l * ratio[2]];
            truth_g[y * w + x] = truth[1];
            let obs = observe(truth);
            img[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&obs);
        }
    }
    let mut floor = img.clone();
    highlight_recover(&mut floor, w, h, WB_DAY, None).unwrap();
    let mut chroma = floor.clone();
    highlight_chroma_recover(&mut chroma, w, h, WB_DAY, None).unwrap();
    let mut sum_floor = 0.0f32;
    let mut sum_chroma = 0.0f32;
    let mut sum_truth = 0.0f32;
    let mut err_floor = 0.0f32;
    let mut err_chroma = 0.0f32;
    let mut n = 0f32;
    for x in 16..=30usize {
        let i = (16 * w + x) * 3 + 1;
        sum_floor += floor[i];
        sum_chroma += chroma[i];
        sum_truth += truth_g[16 * w + x];
        err_floor += (floor[i] - truth_g[16 * w + x]).abs();
        err_chroma += (chroma[i] - truth_g[16 * w + x]).abs();
        n += 1.0;
    }
    assert!(
        sum_chroma > sum_floor + 0.5,
        "渐变区 G 总量应被抬回：chroma {sum_chroma} vs floor {sum_floor}（真值 {sum_truth}）"
    );
    assert!(
        err_chroma / n < (err_floor / n) * 0.5,
        "渐变区 G 误差应至少减半：chroma {} vs floor {}",
        err_chroma / n,
        err_floor / n
    );
    let first = chroma[(16 * w + 17) * 3 + 1];
    let last = chroma[(16 * w + 29) * 3 + 1];
    assert!(last > first + 0.05, "恢复应呈渐变：{first} → {last}");
}

#[test]
fn no_anchor_and_no_saturation_are_bitwise_unchanged() {
    let (w, h) = (16usize, 16usize);
    let mut saturated = vec![0.0f32; w * h * 3];
    for i in 0..w * h {
        saturated[i * 3..i * 3 + 3].copy_from_slice(&WB_DAY);
    }
    let mut floor = saturated.clone();
    highlight_recover(&mut floor, w, h, WB_DAY, None).unwrap();
    let mut chroma = floor.clone();
    highlight_chroma_recover(&mut chroma, w, h, WB_DAY, None).unwrap();
    assert_eq!(chroma, floor, "无锚点时不许编造色度，必须保留保底结果");
    let mut calm = vec![0.0f32; w * h * 3];
    for i in 0..w * h {
        calm[i * 3..i * 3 + 3].copy_from_slice(&[0.4, 0.3, 0.2]);
    }
    let before = calm.clone();
    highlight_chroma_recover(&mut calm, w, h, WB_DAY, None).unwrap();
    assert_eq!(calm, before);
}

#[test]
fn develop_chroma_differs_only_in_saturated_region() {
    let (w, h) = (48usize, 32usize);
    let mut frame = RawFrame {
        width: w,
        height: h,
        mosaic: vec![0.0; w * h],
        cfa: CfaGrid::from_bayer(CfaPattern::Rggb),
        black_levels: vec![512.0; 4],
        white_levels: vec![16383.0; 4],
        wb_multipliers: Some([2.0, 1.0, 1.6]),
        as_shot_neutral: None,
        color_matrices: realistic_calibrations(),
        baseline_exposure_ev: None,
        orientation: 1,
    };
    for y in 0..h {
        for x in 0..w {
            frame.mosaic[y * w + x] = 3000.0 + (x as f32) * (16383.0 - 3000.0) / (w - 1) as f32;
        }
    }
    let floor_options = DevelopOptions {
        highlight: HighlightMode::Floor,
        ..DevelopOptions::default()
    };
    let chroma_options = DevelopOptions {
        highlight: HighlightMode::Chroma,
        ..DevelopOptions::default()
    };
    let floor = develop(&frame, &floor_options, &RecordContext::default()).unwrap();
    let chroma = develop(&frame, &chroma_options, &RecordContext::default()).unwrap();
    assert_eq!(floor.record.highlight_recovery, HighlightMode::Floor);
    assert_eq!(chroma.record.highlight_recovery, HighlightMode::Chroma);
    for y in 0..h {
        for x in 0..16usize {
            let i = (y * w + x) * 3;
            assert_eq!(
                floor.rgb_linear[i..i + 3],
                chroma.rgb_linear[i..i + 3],
                "暗区 ({x},{y}) 不许被真色度恢复改动"
            );
        }
    }
    let mut changed = 0usize;
    for y in 0..h {
        for x in 28..w {
            let i = (y * w + x) * 3;
            if floor.rgb_linear[i..i + 3] != chroma.rgb_linear[i..i + 3] {
                changed += 1;
            }
        }
    }
    assert!(changed > 0, "过渡带内真色度恢复应实际改变像素");
}

/// reflect-101（与 develop.rs 的 `reflect_index` 同式：周期 2n−2，
fn reflect_101(i: isize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let period = (2 * n - 2) as isize;
    let m = i.rem_euclid(period);
    if m >= n as isize {
        (period - m) as usize
    } else {
        m as usize
    }
}

/// 旧全幅实现的逐字复刻（测试专用参照）。
fn highlight_chroma_recover_full_frame_ref(
    rgb: &mut [f32],
    width: usize,
    height: usize,
    wb: [f32; 3],
    vig: Option<&[f32]>,
) {
    use yanshi_raw::develop::{
        highlight_softness, CHROMA_DIFFUSION_STRIDES, CHROMA_MIN_ANCHOR_WEIGHT, HIGHLIGHT_TAU_CLIP,
    };
    let npix = width * height;
    let ceiling_at = |i: usize| -> [f32; 3] {
        let g = vig.map_or(1.0, |field| field[i]);
        [
            HIGHLIGHT_TAU_CLIP * g * wb[0],
            HIGHLIGHT_TAU_CLIP * g * wb[1],
            HIGHLIGHT_TAU_CLIP * g * wb[2],
        ]
    };
    let mut soft = vec![0.0f32; npix * 3];
    let mut any_clipped = false;
    for i in 0..npix {
        let t = ceiling_at(i);
        for c in 0..3 {
            let s = highlight_softness(rgb[i * 3 + c], t[c]);
            soft[i * 3 + c] = s;
            any_clipped |= s > 0.0;
        }
    }
    if !any_clipped {
        return;
    }
    let mut field = vec![0.0f32; npix * 5];
    let mut anchors = 0usize;
    for i in 0..npix {
        if soft[i * 3] == 0.0 && soft[i * 3 + 1] == 0.0 && soft[i * 3 + 2] == 0.0 {
            let (r, g, b) = (rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]);
            let l = r.max(g).max(b);
            if l > 0.0 {
                field[i * 5] = r / l;
                field[i * 5 + 1] = g / l;
                field[i * 5 + 2] = b / l;
                field[i * 5 + 3] = l;
                field[i * 5 + 4] = 1.0;
                anchors += 1;
            }
        }
    }
    if anchors == 0 {
        return;
    }
    let mut next = vec![0.0f32; npix * 5];
    for &stride in CHROMA_DIFFUSION_STRIDES.iter() {
        let s = stride as isize;
        for y in 0..height {
            let ym = reflect_101(y as isize - s, height);
            let yp = reflect_101(y as isize + s, height);
            for x in 0..width {
                let xm = reflect_101(x as isize - s, width);
                let xp = reflect_101(x as isize + s, width);
                let mut acc = [0.0f32; 5];
                for sy in [ym, y, yp] {
                    for sx in [xm, x, xp] {
                        let src = (sy * width + sx) * 5;
                        for k in 0..5 {
                            acc[k] += field[src + k];
                        }
                    }
                }
                let dst = (y * width + x) * 5;
                for k in 0..5 {
                    next[dst + k] = acc[k] / 9.0;
                }
            }
        }
        std::mem::swap(&mut field, &mut next);
    }
    for i in 0..npix {
        let s = [soft[i * 3], soft[i * 3 + 1], soft[i * 3 + 2]];
        if s[0] == 0.0 && s[1] == 0.0 && s[2] == 0.0 {
            continue;
        }
        let w = field[i * 5 + 4];
        if w <= CHROMA_MIN_ANCHOR_WEIGHT {
            continue;
        }
        let q = [
            (field[i * 5] / w).max(0.0),
            (field[i * 5 + 1] / w).max(0.0),
            (field[i * 5 + 2] / w).max(0.0),
        ];
        let value = [rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]];
        let mut l_est: Option<f32> = None;
        for c in 0..3 {
            if s[c] < 1.0 && q[c] > 1e-6 {
                let candidate = value[c] / q[c];
                l_est = Some(l_est.map_or(candidate, |l: f32| l.max(candidate)));
            }
        }
        let l = match l_est {
            Some(l) => l,
            None => field[i * 5 + 3] / w,
        };
        if !l.is_finite() || l <= 0.0 {
            continue;
        }
        for c in 0..3 {
            if s[c] <= 0.0 {
                continue;
            }
            let estimate = value[c].max(l * q[c]);
            rgb[i * 3 + c] = (1.0 - s[c]) * value[c] + s[c] * estimate;
        }
    }
}

#[test]
fn tiled_matches_full_frame() {
    let (w, h) = (64usize, 600usize);
    let ratio = [1.0f32, 0.419, 0.305];
    let mut img = vec![0.0f32; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let l = if x < w / 2 {
                0.8
            } else {
                0.9 + ((y % 100) as f32 / 99.0) * 1.4
            };
            let truth = [l * ratio[0], l * ratio[1], l * ratio[2]];
            let obs = observe(truth);
            img[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&obs);
        }
    }
    let mut floor = img.clone();
    highlight_recover(&mut floor, w, h, WB_DAY, None).unwrap();
    let clipped = |y: usize| img[(y * w + w - 1) * 3] >= WB_DAY[0];
    assert!((0..h).any(clipped), "测试图右半应有饱和行（R 触顶）");
    assert!(
        (0..256).any(clipped) && (256..h).any(clipped),
        "饱和带应横跨 y=256 块边界"
    );
    assert!(
        (0..512).any(clipped) && (512..h).any(clipped),
        "饱和带应横跨 y=512 块边界"
    );
    let mut tiled = floor.clone();
    highlight_chroma_recover(&mut tiled, w, h, WB_DAY, None).unwrap();
    let mut reference = floor.clone();
    highlight_chroma_recover_full_frame_ref(&mut reference, w, h, WB_DAY, None);
    assert_eq!(
        tiled, reference,
        "分块实现必须与全幅实现逐位一致（块边界/晕边处最先露馅）"
    );
}
