use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};
    use serde_json::json;

    fn filled(color: [f32; 4]) -> Buffer {
        let mut buffer = Buffer::new(0, 0, 4, 4);
        buffer.fill(color);
        buffer
    }

    /// 期 3 A1 改写（原 `brightness_and_contrast_are_linear_in_straight_space`
    #[test]
    fn brightness_contrast_uses_display_pivot_semantics() {
        let mut buffer = filled([1.8, 0.4, -0.2, 1.0]);
        brightness_contrast(&mut buffer, 0.0, 1.0);
        let pixel = buffer.pixel(0, 0);
        assert!(
            (pixel[0] - 1.8).abs() < 1e-5 && (pixel[2] + 0.2).abs() < 1e-5,
            "{pixel:?}"
        );
        let mut buffer = filled([0.214_041_14, 0.214_041_14, 0.214_041_14, 1.0]);
        brightness_contrast(&mut buffer, 0.5, 1.0);
        let shown = srgb_encode_extended(buffer.pixel(0, 0)[0]);
        assert!((shown - 0.75).abs() < 0.01, "中灰显示应 +0.25：{shown}");
        let mut buffer = filled([0.214_041_14, 0.214_041_14, 0.214_041_14, 1.0]);
        brightness_contrast(&mut buffer, 0.0, 2.0);
        let shown = srgb_encode_extended(buffer.pixel(0, 0)[0]);
        assert!((shown - 0.5).abs() < 0.01, "枢轴 0.5 应不动：{shown}");
        let mut buffer = filled([0.522_521_74, 0.522_521_74, 0.522_521_74, 1.0]);
        brightness_contrast(&mut buffer, 0.0, 0.5);
        let shown = srgb_encode_extended(buffer.pixel(0, 0)[0]);
        assert!(
            (shown - 0.625).abs() < 0.01,
            "0.75 绕枢轴减半应得 0.625：{shown}"
        );
        let mut buffer = filled([4.0, 1.0, 0.25, 1.0]);
        brightness_contrast(&mut buffer, 0.0, 1.5);
        let pixel = buffer.pixel(0, 0);
        assert!(pixel[0] > 4.5, "HDR 高光不得被钳到 1：{pixel:?}");
        assert!(
            (pixel[1] / pixel[0] - 0.25).abs() < 1e-3
                && (pixel[2] / pixel[0] - 0.0625).abs() < 1e-3,
            "亮度比回写应保持通道比（色相不扭）：{pixel:?}"
        );
    }

    /// A1 双路一致：调整路径与滤镜路径同参数必须逐像素一致（同一函数）。
    #[test]
    fn brightness_contrast_adjustment_and_filter_paths_agree() {
        let mut via_adjustment = filled([0.3, 0.6, 1.4, 1.0]);
        let mut via_filter = filled([0.3, 0.6, 1.4, 1.0]);
        let params = json!({"brightness": 0.3, "contrast": 1.4});
        apply_adjustment(
            &mut via_adjustment,
            "brightness_contrast",
            &params,
            1.0,
            (4.0, 4.0),
        );
        apply_filter(
            &mut via_filter,
            "brightness_contrast",
            &params,
            1.0,
            (4.0, 4.0),
        );
        assert_eq!(via_adjustment.pixel(0, 0), via_filter.pixel(0, 0));
    }

    #[test]
    fn transparency_is_preserved_by_adjustments() {
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, [0.5, 0.0, 0.0, 0.5]);
        brightness_contrast(&mut buffer, 0.5, 1.0);
        assert_eq!(buffer.pixel(0, 0)[3], 0.5, "alpha 不变");
        assert_eq!(buffer.pixel(1, 0), [0.0; 4], "全透明像素保持全透明");
    }

    #[test]
    fn saturation_zero_is_luma_preserving() {
        let mut buffer = filled([1.0, 0.0, 0.0, 1.0]);
        saturation(&mut buffer, 0.0);
        let pixel = buffer.pixel(0, 0);
        assert!((pixel[0] - 0.2126).abs() < 1e-5, "{pixel:?}");
        assert!((pixel[1] - 0.2126).abs() < 1e-5);
        assert!((pixel[2] - 0.2126).abs() < 1e-5);

        let mut unchanged = filled([0.3, 0.6, 0.9, 1.0]);
        let before = unchanged.pixel(0, 0);
        saturation(&mut unchanged, 1.0);
        let after = unchanged.pixel(0, 0);
        for channel in 0..3 {
            assert!((before[channel] - after[channel]).abs() < 1e-5);
        }
    }

    #[test]
    fn invert_is_involution() {
        let mut buffer = filled([0.2, 0.4, 0.6, 1.0]);
        invert(&mut buffer);
        assert!((buffer.pixel(0, 0)[0] - 0.8).abs() < 1e-5);
        invert(&mut buffer);
        assert!((buffer.pixel(0, 0)[0] - 0.2).abs() < 1e-5);
    }

    /// 新增调整：曝光/白平衡/曲线都必须真的改变像素，且保持预乘不变量 rgb ≤ alpha。
    #[test]
    fn new_adjustments_change_pixels_and_keep_premultiplied() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 2, 1);
            buffer.set_pixel(0, 0, [0.25, 0.25, 0.25, 0.5]);
            buffer.set_pixel(1, 0, [0.1, 0.2, 0.3, 0.4]);
            buffer
        };
        for (name, params) in [
            ("exposure", json!({"ev": 1.0})),
            ("white_balance", json!({"temperature": 0.6, "tint": -0.3})),
            (
                "curves",
                json!({"points": [[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]]}),
            ),
            (
                "curves",
                json!({"points": [[0.0, 0.0], [0.5, 0.2], [1.0, 1.0]], "channel": "r"}),
            ),
        ] {
            let mut buffer = make();
            let before = buffer.pixel(0, 0);
            assert!(
                apply_adjustment(&mut buffer, name, &params, 1.0, (2.0, 1.0)),
                "{name} 应被识别"
            );
            assert_ne!(before, buffer.pixel(0, 0), "{name} 必须改变像素");
            for (x, y) in [(0u32, 0u32), (1, 0)] {
                let pixel = buffer.pixel(x, y);
                assert!(
                    pixel[0] <= pixel[3] + 1e-3
                        && pixel[1] <= pixel[3] + 1e-3
                        && pixel[2] <= pixel[3] + 1e-3,
                    "{name} 破坏预乘不变量：{pixel:?}"
                );
                assert!(pixel.iter().all(|v| v.is_finite()), "{name} 产出非法值");
            }
        }
        let mut buffer = make();
        apply_adjustment(
            &mut buffer,
            "exposure",
            &json!({"ev": 1.0}),
            1.0,
            (2.0, 1.0),
        );
        assert!(
            (buffer.pixel(0, 0)[0] - 0.5).abs() < 1e-4,
            "{:?}",
            buffer.pixel(0, 0)
        );
    }

    /// 新增滤镜：动感模糊/锐化/噪点/暗角都要改变像素，噪点必须**由 seed 决定**（可复现）。
    #[test]
    fn new_filters_change_pixels_and_noise_is_seeded() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 4, 1);
            for x in 0..4 {
                buffer.set_pixel(
                    x,
                    0,
                    if x < 2 {
                        [0.2, 0.2, 0.2, 0.5]
                    } else {
                        [0.45, 0.05, 0.05, 0.5]
                    },
                );
            }
            buffer
        };
        for (name, params) in [
            ("motion_blur", json!({"angle": 0.0, "distance": 3.0})),
            ("sharpen", json!({"amount": 1.5, "radius": 1})),
            ("noise", json!({"amount": 0.4, "seed": 7})),
            ("vignette", json!({"strength": 0.8, "radius": 0.1})),
            (
                "glow",
                json!({"threshold": 0.2, "radius": 2, "intensity": 1.0}),
            ),
        ] {
            let mut buffer = make();
            let before: Vec<_> = (0..4).map(|x| buffer.pixel(x, 0)).collect();
            assert!(
                apply_filter(&mut buffer, name, &params, 1.0, (4.0, 1.0)),
                "{name} 应被识别"
            );
            let after: Vec<_> = (0..4).map(|x| buffer.pixel(x, 0)).collect();
            assert_ne!(before, after, "{name} 必须改变像素");
            for pixel in &after {
                assert!(pixel.iter().all(|v| v.is_finite()));
                assert!(
                    pixel[0] <= pixel[3] + 1e-3 && pixel[1] <= pixel[3] + 1e-3,
                    "{name} 破坏预乘不变量：{pixel:?}"
                );
            }
        }
        let run = |seed: u64| {
            let mut buffer = make();
            apply_filter(
                &mut buffer,
                "noise",
                &json!({"amount": 0.6, "seed": seed}),
                1.0,
                (4.0, 1.0),
            );
            (0..4).map(|x| buffer.pixel(x, 0)).collect::<Vec<_>>()
        };
        assert_eq!(run(11), run(11), "同 seed 必须逐位一致");
        assert_ne!(run(11), run(12), "不同 seed 应产生不同噪点");
    }

    /// 动感模糊必须**只沿角度方向**扩散：单个亮点只应沿该方向拉出能量。
    #[test]
    fn motion_blur_spreads_only_along_its_angle() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 16, 16);
            buffer.set_pixel(8, 8, [1.0, 1.0, 1.0, 1.0]);
            buffer
        };
        let blur = |angle: f64| {
            let mut buffer = make();
            apply_filter(
                &mut buffer,
                "motion_blur",
                &json!({"angle": angle, "distance": 8.0, "samples": 8}),
                1.0,
                (16.0, 16.0),
            );
            buffer
        };
        let horizontal = blur(0.0);
        let vertical = blur(90.0);
        assert!(horizontal.pixel(4, 8)[3] > 0.05, "水平模糊应沿 x 扩散");
        assert!(horizontal.pixel(12, 8)[3] > 0.05, "水平模糊应沿 x 扩散");
        assert!(horizontal.pixel(8, 4)[3] < 0.01, "水平模糊不应沿 y 扩散");
        assert!(vertical.pixel(8, 4)[3] > 0.05, "竖直模糊应沿 y 扩散");
        assert!(vertical.pixel(8, 12)[3] > 0.05, "竖直模糊应沿 y 扩散");
        assert!(vertical.pixel(4, 8)[3] < 0.01, "竖直模糊不应沿 x 扩散");
        let sum = |buffer: &Buffer| {
            let mut total = 0.0;
            for y in 0..16 {
                for x in 0..16 {
                    total += buffer.pixel(x, y)[3];
                }
            }
            total
        };
        assert!(
            (sum(&horizontal) - 1.0).abs() < 1e-3,
            "模糊应保持总能量：{}",
            sum(&horizontal)
        );
    }

    /// 辉光：亮点应把光晕扩散到邻近暗部，纯暗区域不应被改动，且保持预乘不变量。
    #[test]
    fn glow_bleeds_light_into_neighbours_only() {
        let mut buffer = Buffer::new(0, 0, 16, 16);
        buffer.set_pixel(8, 8, [1.0, 1.0, 1.0, 1.0]);
        let before_corner = buffer.pixel(0, 0);
        glow(&mut buffer, 0.5, 3, 1.0);
        let spark = buffer.pixel(8, 8);
        let around = buffer.pixel(10, 8);
        let corner = buffer.pixel(0, 0);
        assert!(spark[0] > 0.9, "亮点本身应保留：{spark:?}");
        assert!(around[0] > 0.005, "邻近像素应收到光晕：{around:?}");
        assert!(
            around[3] > 0.005,
            "辉光应同时增加 alpha（否则无法扩散到笔迹外）"
        );
        assert_eq!(corner, before_corner, "远处暗部不应被改动：{corner:?}");
        for y in 0..16 {
            for x in 0..16 {
                let pixel = buffer.pixel(x, y);
                assert!(
                    pixel[0] <= pixel[3] + 1e-3 && pixel[0] >= 0.0 && pixel[0].is_finite(),
                    "辉光破坏预乘不变量：{pixel:?}"
                );
            }
        }
    }

    /// HSL：色相旋转 120° 应把红转到绿；饱和度 0 应变灰；明度偏移不该跳出色域。
    #[test]
    fn hsl_rotates_hue_and_desaturates() {
        let red = || {
            let mut buffer = Buffer::new(0, 0, 1, 1);
            buffer.set_pixel(0, 0, [1.0, 0.0, 0.0, 1.0]);
            buffer
        };
        let mut rotated = red();
        hsl(&mut rotated, 120.0, 1.0, 0.0);
        let pixel = rotated.pixel(0, 0);
        assert!(
            pixel[1] > 0.9 && pixel[0] < 0.1,
            "红转 120° 应为绿：{pixel:?}"
        );

        let mut grey = red();
        hsl(&mut grey, 0.0, 0.0, 0.0);
        let pixel = grey.pixel(0, 0);
        assert!(
            (pixel[0] - pixel[1]).abs() < 1e-3 && (pixel[1] - pixel[2]).abs() < 1e-3,
            "饱和度 0 应为中性灰：{pixel:?}"
        );

        for (hue, sat, light) in [(0.0, 1.0, 0.9), (200.0, 3.0, -0.5), (359.0, 0.2, 0.4)] {
            let mut buffer = red();
            hsl(&mut buffer, hue, sat, light);
            let pixel = buffer.pixel(0, 0);
            assert!(
                pixel
                    .iter()
                    .all(|v| v.is_finite() && *v >= 0.0 && *v <= 1.0),
                "hsl({hue},{sat},{light}) 越界：{pixel:?}"
            );
        }
    }

    /// 噪点必须**与分块无关**：同一像素在整幅渲染与偏移区域渲染里必须得到同一值。
    #[test]
    fn noise_is_independent_of_the_rendered_region() {
        let full = {
            let mut buffer = Buffer::new(0, 0, 32, 32);
            for y in 0..32 {
                for x in 0..32 {
                    buffer.set_pixel(x, y, [0.5, 0.5, 0.5, 1.0]);
                }
            }
            noise(&mut buffer, 0.5, 99);
            buffer
        };
        let mut tile = Buffer::new(16, 16, 16, 16);
        for y in 0..16 {
            for x in 0..16 {
                tile.set_pixel(x, y, [0.5, 0.5, 0.5, 1.0]);
            }
        }
        noise(&mut tile, 0.5, 99);
        for y in 0..16 {
            for x in 0..16 {
                let expected = full.pixel(x + 16, y + 16);
                let actual = tile.pixel(x, y);
                assert!(
                    (expected[0] - actual[0]).abs() < 1e-6,
                    "({x},{y}) 分块噪声 {actual:?} != 整幅 {expected:?}"
                );
            }
        }
    }

    /// 暗角：用**文档尺寸**计算，因此分块渲染与整幅渲染的角落亮度一致，且角落明显暗于中心。
    #[test]
    fn vignette_darkens_corners_and_is_tile_independent() {
        let mut full = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                full.set_pixel(x, y, [1.0, 1.0, 1.0, 1.0]);
            }
        }
        let params = json!({"strength": 0.9, "radius": 0.2, "softness": 0.6});
        vignette(&mut full, 0.9, 0.2, 0.6, (32.0, 32.0));
        let center = full.pixel(16, 16)[0];
        let corner = full.pixel(0, 0)[0];
        assert!(
            corner < center * 0.5,
            "角落应明显暗于中心：{corner} vs {center}"
        );

        let mut tile = Buffer::new(16, 16, 16, 16);
        for y in 0..16 {
            for x in 0..16 {
                tile.set_pixel(x, y, [1.0, 1.0, 1.0, 1.0]);
            }
        }
        vignette(&mut tile, 0.9, 0.2, 0.6, (32.0, 32.0));
        assert!(
            (tile.pixel(0, 0)[0] - full.pixel(16, 16)[0]).abs() < 1e-6,
            "分块渲染的左上像素应与整幅渲染的 (16,16) 一致"
        );
        assert!(
            (tile.pixel(15, 15)[0] - full.pixel(31, 31)[0]).abs() < 1e-6,
            "分块渲染的右下像素应与整幅渲染的 (31,31) 一致"
        );
        let _ = params;
    }

    /// A4-2 显示刻度探针（设计 §2 A4-2）：乘子在显示空间施加——均匀
    #[test]
    fn vignette_multiplies_in_display_space() {
        let mut buffer = Buffer::new(0, 0, 4, 4);
        let lin = srgb_to_linear(0.5);
        for y in 0..4 {
            for x in 0..4 {
                buffer.set_pixel(x, y, [lin, lin, lin, 1.0]);
            }
        }
        vignette(&mut buffer, 0.3, 0.2, 0.6, (4.0, 4.0));
        let corner = srgb_encode_extended(buffer.pixel(0, 0)[0]);
        assert!(
            (corner - 0.35).abs() < 0.01,
            "角落显示输出应 = 0.35（显示乘子 0.7）：{corner}"
        );
        let center = buffer.pixel(2, 2);
        assert_eq!(center, [lin, lin, lin, 1.0], "中心 t=0 应逐位不动");
    }

    /// 运动模糊：结果必须等于「按角度/距离/采样数取样的源像素均值」——
    #[test]
    fn motion_blur_matches_an_independent_average() {
        let mut source = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let value = ((x * 7 + y * 13) % 29) as f32 / 29.0;
                source.set_pixel(x, y, [value, value * 0.5, value * 0.25, 1.0]);
            }
        }
        let (angle, distance, samples) = (30.0f32, 6.0f32, 8u32);
        let mut blurred = source.clone();
        motion_blur(&mut blurred, angle, distance, samples);

        let radians = angle.to_radians();
        let (dx, dy) = (libm::cosf(radians), libm::sinf(radians));
        for y in 0..32u32 {
            for x in 0..32u32 {
                let mut sum = [0.0f32; 4];
                for i in 0..samples {
                    let t = (i as f32 / (samples - 1) as f32 - 0.5) * distance;
                    let sx = (x as f32 + dx * t).round().clamp(0.0, 31.0) as u32;
                    let sy = (y as f32 + dy * t).round().clamp(0.0, 31.0) as u32;
                    let pixel = source.pixel(sx, sy);
                    for channel in 0..4 {
                        sum[channel] += pixel[channel];
                    }
                }
                let scale = 1.0 / samples as f32;
                let expected = [
                    sum[0] * scale,
                    sum[1] * scale,
                    sum[2] * scale,
                    sum[3] * scale,
                ];
                let actual = blurred.pixel(x, y);
                for channel in 0..4 {
                    assert!(
                        (actual[channel] - expected[channel]).abs() < 1e-6,
                        "({x},{y}) 通道 {channel}: 实际 {:?} 与独立重算 {:?} 不符",
                        actual,
                        expected
                    );
                }
            }
        }
    }

    /// 胶片颗粒：同 seed 可复现、不同 seed 不同、块内一致、**与缓冲分块无关**（文档坐标决定）。
    #[test]
    fn film_grain_is_deterministic_seeded_and_tile_independent() {
        let make = |origin_x: i64| {
            let mut buffer = Buffer::new(origin_x, 0, 32, 8);
            buffer.fill([0.5, 0.5, 0.5, 1.0]);
            buffer
        };
        let mut first = make(0);
        film_grain(&mut first, 0.5, 2, 7);
        let mut second = make(0);
        film_grain(&mut second, 0.5, 2, 7);
        for y in 0..8 {
            for x in 0..32 {
                assert_eq!(
                    first.pixel(x, y),
                    second.pixel(x, y),
                    "同 seed 必须逐位一致"
                );
            }
        }
        let mut other = make(0);
        film_grain(&mut other, 0.5, 2, 8);
        assert_ne!(
            first.pixel(0, 0),
            other.pixel(0, 0),
            "不同 seed 应产生不同颗粒"
        );
        assert_eq!(
            first.pixel(4, 4),
            first.pixel(5, 4),
            "size=2 时同一块内应共享颗粒值"
        );
        assert_eq!(first.pixel(4, 4), first.pixel(4, 5));

        let mut whole = make(0);
        film_grain(&mut whole, 0.5, 2, 11);
        let mut right = make(16);
        film_grain(&mut right, 0.5, 2, 11);
        for y in 0..8 {
            for x in 0..16 {
                assert_eq!(
                    whole.pixel(x + 16, y),
                    right.pixel(x, y),
                    "颗粒必须只由文档坐标决定（分块渲染不得改变结果）"
                );
            }
        }
        let mut zero = make(0);
        let before = zero.pixel(3, 3);
        film_grain(&mut zero, 0.0, 99, 1);
        assert_eq!(before, zero.pixel(3, 3));
        let mut extremes = Buffer::new(0, 0, 8, 8);
        extremes.fill([0.2, 0.2, 0.2, 0.5]);
        film_grain(&mut extremes, 9.0, 0, u64::MAX);
        for y in 0..8 {
            for x in 0..8 {
                let pixel = extremes.pixel(x, y);
                assert!(
                    pixel.iter().all(|v| v.is_finite() && *v >= 0.0) && pixel[0] <= pixel[3] + 1e-3,
                    "越界参数不得破坏预乘不变量：{pixel:?}"
                );
            }
        }
    }

    /// 去雾：雾化（与大气光混合）的图像经去雾后对比度应回升；平坦雾区保持不变。
    #[test]
    fn dehaze_restores_contrast_on_a_foggy_image() {
        let air = [0.85f32, 0.88, 0.9];
        let scene = |x: u32| -> [f32; 3] {
            if x < 16 {
                [0.08, 0.08, 0.10]
            } else {
                [0.60, 0.25, 0.20]
            }
        };
        let mut buffer = Buffer::new(0, 0, 32, 8);
        for y in 0..8 {
            for x in 0..32 {
                let base = scene(x);
                buffer.set_pixel(
                    x,
                    y,
                    [
                        base[0] * 0.5 + air[0] * 0.5,
                        base[1] * 0.5 + air[1] * 0.5,
                        base[2] * 0.5 + air[2] * 0.5,
                        1.0,
                    ],
                );
            }
        }
        let before_diff = buffer.pixel(28, 4)[0] - buffer.pixel(4, 4)[0];
        dehaze(&mut buffer, air, 0.9, 0.1);
        let after_diff = buffer.pixel(28, 4)[0] - buffer.pixel(4, 4)[0];
        assert!(
            after_diff > before_diff,
            "去雾应提升对比度：{before_diff} → {after_diff}"
        );
        let mut flat = Buffer::new(0, 0, 16, 16);
        for y in 0..16 {
            for x in 0..16 {
                flat.set_pixel(x, y, [air[0], air[1], air[2], 1.0]);
            }
        }
        let flat_before = flat.pixel(8, 8)[0];
        dehaze(&mut flat, air, 0.9, 0.1);
        assert!(
            (flat.pixel(8, 8)[0] - flat_before).abs() < 0.05,
            "纯大气光区域不应被大幅改动：{flat_before} → {}",
            flat.pixel(8, 8)[0]
        );
        let mut extremes = Buffer::new(0, 0, 8, 8);
        for y in 0..8 {
            for x in 0..8 {
                extremes.set_pixel(x, y, [0.2, 0.2, 0.2, 0.4]);
            }
        }
        dehaze(&mut extremes, [9.0, -9.0, 0.5], 9.0, -9.0);
        for y in 0..8 {
            for x in 0..8 {
                let pixel = extremes.pixel(x, y);
                assert!(
                    pixel.iter().all(|v| v.is_finite() && *v >= 0.0) && pixel[0] <= pixel[3] + 1e-3,
                    "越界参数不得破坏预乘不变量：{pixel:?}"
                );
            }
        }
        let mut rgba8 = Vec::with_capacity(32 * 8 * 4);
        for _ in 0..8 {
            for x in 0..32 {
                let value = if x < 16 { 0.55f32 } else { 0.8 };
                let byte = (value * 255.0) as u8;
                rgba8.extend_from_slice(&[byte, byte, byte, 255]);
            }
        }
        let (estimated, dark_mean) = estimate_atmospheric_light(32, 8, &rgba8).expect("估计应成功");
        assert!(dark_mean > 0.4, "雾图暗通道均值应偏高：{dark_mean}");
        assert!(estimated[0] > 0.7, "大气光应接近亮部：{estimated:?}");
    }

    /// A4-3 中性灰反例（专家 Q5 的回归）：大面积暗中性前景 + 小块亮暖色
    #[test]
    fn dehaze_neutral_foreground_is_not_cast_blue() {
        let air_true = [0.85f32, 0.85, 0.85];
        let mut buffer = Buffer::new(0, 0, 32, 8);
        for y in 0..8 {
            for x in 0..32 {
                let scene = if x < 24 {
                    [0.10, 0.10, 0.10] // 暗中性前景
                } else {
                    [0.90, 0.80, 0.60] // 亮暖色块（误导估计）
                };
                buffer.set_pixel(
                    x,
                    y,
                    [
                        scene[0] * 0.5 + air_true[0] * 0.5,
                        scene[1] * 0.5 + air_true[1] * 0.5,
                        scene[2] * 0.5 + air_true[2] * 0.5,
                        1.0,
                    ],
                );
            }
        }
        dehaze_adjustment(&mut buffer, 1.0);
        let out = buffer.pixel(4, 4);
        assert!(
            out[0] > 0.15 && out[2] > 0.15,
            "暗前景不应被压到近 0（旧实现 R 通道 ≈0）：{out:?}"
        );
        let ratio = out[0] / out[2];
        assert!(
            (0.95..=1.05).contains(&ratio),
            "中性前景恢复后 R/B 应回到 [0.95, 1.05]：{ratio}（{out:?}）"
        );
    }

    /// A4-3 修正一的直接断言：dehaze 内部先阻尼大气光 ⇒ 传原始色度
    #[test]
    fn dehaze_damps_air_chromaticity_internally() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 32, 8);
            for y in 0..8 {
                for x in 0..32 {
                    let v = if x < 16 { 0.45f32 } else { 0.62 };
                    buffer.set_pixel(x, y, [v, v, v, 1.0]);
                }
            }
            buffer
        };
        let air_raw = [0.90, 0.80, 0.625];
        let air_damped = [0.849_056, 0.80, 0.768_194];
        let mut via_raw = make();
        dehaze(&mut via_raw, air_raw, 0.9, 0.1);
        let mut via_damped = make();
        dehaze(&mut via_damped, air_damped, 0.9, 0.1);
        for x in [4u32, 28] {
            let a = via_raw.pixel(x, 4);
            let b = via_damped.pixel(x, 4);
            for channel in 0..3 {
                assert!(
                    (a[channel] - b[channel]).abs() < 2e-3,
                    "内部阻尼应使两路一致（x={x} 通道 {channel}）：{a:?} vs {b:?}"
                );
            }
        }
    }

    /// 局部对比度：软边变陡、平坦区不变、极暗处抑制（中间调加权）。
    #[test]
    fn clarity_steepens_soft_edges_and_spares_flats() {
        let mut buffer = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let value = if (12..20).contains(&x) { 0.6 } else { 0.4 };
                buffer.set_pixel(x, y, [value, value, value, 1.0]);
            }
        }
        let before_left = buffer.pixel(11, 16)[0];
        let before_right = buffer.pixel(16, 16)[0];
        clarity(&mut buffer, 1.0, 8);
        let after_left = buffer.pixel(11, 16)[0];
        let after_right = buffer.pixel(16, 16)[0];
        assert!(
            (after_right - after_left) > (before_right - before_left),
            "局部对比度应拉大边缘差：{before_left}/{before_right} → {after_left}/{after_right}"
        );
        let flat_before = 0.4f32;
        let flat_after = buffer.pixel(2, 2)[0];
        assert!(
            (flat_after - flat_before).abs() < 0.02,
            "平坦区不应被改动：{flat_after}"
        );

        let mut dark = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let value = if (12..20).contains(&x) { 0.08 } else { 0.02 };
                dark.set_pixel(x, y, [value, value, value, 1.0]);
            }
        }
        let dark_before = dark.pixel(11, 16)[0];
        clarity(&mut dark, 1.0, 8);
        let dark_delta = (dark.pixel(11, 16)[0] - dark_before).abs();
        let mid_delta = (after_left - before_left).abs();
        assert!(
            dark_delta < mid_delta,
            "极暗处的提升应弱于中间调：{dark_delta} vs {mid_delta}"
        );

        let mut extremes = Buffer::new(0, 0, 8, 8);
        for y in 0..8 {
            for x in 0..8 {
                extremes.set_pixel(x, y, [0.3, 0.3, 0.3, 0.5]);
            }
        }
        clarity(&mut extremes, 9.0, 999);
        for y in 0..8 {
            for x in 0..8 {
                let pixel = extremes.pixel(x, y);
                assert!(
                    pixel.iter().all(|v| v.is_finite())
                        && pixel[0] <= pixel[3] + 1e-3
                        && pixel[0] >= 0.0,
                    "越界参数不得破坏预乘不变量：{pixel:?}"
                );
            }
        }
    }

    /// 自然饱和度：低饱和像素提升更强；灰色不变；已饱和颜色几乎不动。
    #[test]
    fn vibrance_boosts_low_saturation_more() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 3, 1);
            buffer.set_pixel(0, 0, [0.5, 0.5, 0.5, 1.0]);
            buffer.set_pixel(1, 0, [0.45, 0.5, 0.55, 1.0]);
            buffer.set_pixel(2, 0, [0.9, 0.1, 0.1, 1.0]);
            buffer
        };
        let before = make();
        let mut after = make();
        vibrance(&mut after, 1.0);
        assert_eq!(
            before.pixel(0, 0),
            after.pixel(0, 0),
            "灰色不应产生色偏（权重为 0 且差值为 0）"
        );
        let before_low = before.pixel(1, 0);
        let after_low = after.pixel(1, 0);
        assert!(
            (after_low[2] - after_low[0]).abs() > (before_low[2] - before_low[0]).abs(),
            "低饱和像素应被拉开：{before_low:?} → {after_low:?}"
        );
        let before_high = before.pixel(2, 0);
        let after_high = after.pixel(2, 0);
        let low_base = (before_low[2] - before_low[0]).abs();
        let high_base = (before_high[0] - before_high[1]).abs();
        let low_relative = ((after_low[2] - after_low[0]).abs() - low_base) / low_base;
        let high_relative = ((after_high[0] - after_high[1]).abs() - high_base) / high_base;
        assert!(
            high_relative < low_relative * 0.5,
            "已饱和颜色的**相对**提升应明显更弱：low={low_relative} high={high_relative}"
        );
        let mut zero = make();
        let snapshot = zero.pixel(1, 0);
        vibrance(&mut zero, 0.0);
        assert_eq!(snapshot, zero.pixel(1, 0));
        let mut extremes = make();
        vibrance(&mut extremes, 9.0);
        for x in 0..3 {
            let pixel = extremes.pixel(x, 0);
            assert!(
                pixel
                    .iter()
                    .all(|v| (0.0..=1.0).contains(v) && v.is_finite()),
                "越界 amount 不得产出非法值：{pixel:?}"
            );
        }
    }

    /// **名字路由**（2026-10-21）：`apply_adjustment("vibrance")` 必须走 Vibrance、
    #[test]
    fn vibrance_name_routes_to_vibrance_not_saturation() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 1, 1);
            buffer.set_pixel(0, 0, [0.45, 0.5, 0.55, 1.0]);
            buffer
        };
        let original = make().pixel(0, 0);
        let mut via_canonical = make();
        assert!(apply_adjustment(
            &mut via_canonical,
            "vibrance",
            &json!({"amount": 1.0}),
            1.0,
            (1.0, 1.0)
        ));
        assert_ne!(
            via_canonical.pixel(0, 0),
            original,
            "vibrance(amount=1) 对低饱和像素应非恒等（若与原图相同，多半又被偷换成 saturation 恒等）"
        );
        let mut via_alias = make();
        assert!(apply_adjustment(
            &mut via_alias,
            "vibrance_natural",
            &json!({"amount": 1.0}),
            1.0,
            (1.0, 1.0)
        ));
        assert_eq!(
            via_canonical.pixel(0, 0),
            via_alias.pixel(0, 0),
            "规范名 vibrance 与别名 vibrance_natural 必须逐位一致"
        );
        let mut via_saturation = make();
        assert!(apply_adjustment(
            &mut via_saturation,
            "saturation",
            &json!({"amount": 1.0}),
            1.0,
            (1.0, 1.0)
        ));
        assert_eq!(
            via_saturation.pixel(0, 0),
            original,
            "saturation(amount=1) 应恒等（对照基线）"
        );
    }

    /// 分离色调：暗部取阴影色、亮部取高光色；`balance` 移动分界。
    #[test]
    fn split_toning_tints_shadows_and_highlights() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 3, 1);
            buffer.set_pixel(0, 0, [0.05, 0.05, 0.05, 1.0]);
            buffer.set_pixel(1, 0, [0.5, 0.5, 0.5, 1.0]);
            buffer.set_pixel(2, 0, [0.6, 0.6, 0.6, 1.0]);
            buffer
        };
        let luma = |px: [f32; 4]| 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
        let mut toned = make();
        split_toning(&mut toned, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], 0.0, 1.0);
        let dark = toned.pixel(0, 0);
        let bright = toned.pixel(2, 0);
        assert!(dark[2] > dark[0], "暗部应偏蓝：{dark:?}");
        assert!(
            (luma(dark) - 0.05).abs() < 0.005,
            "暗部亮度应恢复：{} vs 0.05",
            luma(dark)
        );
        assert!(bright[0] > bright[2] + 0.1, "亮部应偏黄：{bright:?}");
        assert!(
            (luma(bright) - 0.6).abs() < 0.005,
            "亮部亮度应恢复：{} vs 0.6",
            luma(bright)
        );

        let mut shifted = make();
        split_toning(&mut shifted, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], 1.0, 1.0);
        let neutral = shifted.pixel(1, 0);
        assert!(
            neutral[2] > neutral[0],
            "balance=+1 把分界推高，中间灰应取阴影色：{neutral:?}"
        );
        let mut back = make();
        split_toning(&mut back, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], -1.0, 1.0);
        let neutral_back = back.pixel(1, 0);
        assert!(
            neutral_back[0] > neutral_back[2],
            "balance=-1 把分界压低，中间灰应取高光色：{neutral_back:?}"
        );

        let mut zero = make();
        let before = zero.pixel(1, 0);
        split_toning(&mut zero, [1.0; 3], [1.0; 3], 0.0, 0.0);
        assert_eq!(before, zero.pixel(1, 0));
        let mut extremes = make();
        split_toning(&mut extremes, [9.0; 3], [-9.0; 3], 9.0, 9.0);
        for x in 0..3 {
            let pixel = extremes.pixel(x, 0);
            assert!(
                pixel
                    .iter()
                    .all(|v| (0.0..=1.0).contains(v) && v.is_finite()),
                "越界参数不得产出非法值：{pixel:?}"
            );
        }
    }

    /// 期 5 Q1-c：权重取自 sRGB Y' 而非线性亮度——线性中灰 0.5（Y' ≈ 0.735）
    #[test]
    fn split_toning_weights_follow_display_luma() {
        let mut buffer = Buffer::new(0, 0, 1, 1);
        buffer.set_pixel(0, 0, [0.5, 0.5, 0.5, 1.0]);
        split_toning(&mut buffer, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], 0.0, 1.0);
        let px = buffer.pixel(0, 0);
        assert!(px[0] > px[2] + 0.05, "Y' 权重下中灰应取高光黄：{px:?}");
    }

    /// 期 5 Q1-c：亮度恢复——纯黑像素着色后仍为黑（亮度 0 乘任何比仍为 0）。
    #[test]
    fn split_toning_black_stays_black() {
        let mut buffer = Buffer::new(0, 0, 1, 1);
        buffer.set_pixel(0, 0, [0.0, 0.0, 0.0, 1.0]);
        split_toning(&mut buffer, [0.0, 0.0, 0.3], [0.3, 0.3, 0.0], 0.0, 1.0);
        let px = buffer.pixel(0, 0);
        assert_eq!(
            [px[0], px[1], px[2]],
            [0.0, 0.0, 0.0],
            "黑像素不应被着色：{px:?}"
        );
    }

    /// 色彩平衡（期 3 A2 改写：期望按新显示口径公式重算；旧断言钉的是
    #[test]
    fn color_balance_affects_tone_bands_separately() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 3, 1);
            buffer.set_pixel(0, 0, [0.05, 0.05, 0.05, 1.0]); // 暗
            buffer.set_pixel(1, 0, [0.5, 0.5, 0.5, 1.0]); // 中
            buffer.set_pixel(2, 0, [0.95, 0.95, 0.95, 1.0]); // 亮
            buffer
        };
        let mut shadows = make();
        color_balance(&mut shadows, [0.3, 0.0, 0.0], [0.0; 3], [0.0; 3], 1.0);
        let dark_delta = shadows.pixel(0, 0)[0] - 0.05;
        let mid_delta = shadows.pixel(1, 0)[0] - 0.5;
        let bright_delta = shadows.pixel(2, 0)[0] - 0.95;
        assert!(dark_delta > 0.012, "暗部应被显著提升：{dark_delta}");
        assert!(
            dark_delta > mid_delta && mid_delta > bright_delta,
            "阴影档增量应随亮度递减：{dark_delta}/{mid_delta}/{bright_delta}"
        );
        assert!(bright_delta < 0.002, "亮部几乎不变：{bright_delta}");

        let mut highlights = make();
        color_balance(&mut highlights, [0.0; 3], [0.0; 3], [0.0, 0.0, 0.3], 1.0);
        let bright_blue = highlights.pixel(2, 0)[2];
        let dark_blue_delta = highlights.pixel(0, 0)[2] - 0.05;
        assert!(
            bright_blue > 1.05,
            "亮部高光档蓝应越过 1.0 保留 HDR（旧实现钳到 1.0）：{bright_blue}"
        );
        assert!(dark_blue_delta < 0.005, "暗部几乎不变：{dark_blue_delta}");

        let mut extremes = make();
        color_balance(
            &mut extremes,
            [9.0, -9.0, 0.0],
            [1.0; 3],
            [0.0, 0.0, -9.0],
            1.0,
        );
        for x in 0..3 {
            let pixel = extremes.pixel(x, 0);
            assert!(
                pixel
                    .iter()
                    .all(|v| (0.0..=1.0).contains(v) && v.is_finite()),
                "越界参数不得产出非法值：{pixel:?}"
            );
        }
    }

    /// A2 amount：显示域偏移随 amount 线性缩放（0.5 ⇒ 显示位移恰半），
    #[test]
    fn color_balance_amount_scales_display_offset_and_defaults_to_one() {
        let mut full = filled([0.05, 0.05, 0.05, 1.0]);
        let mut half = filled([0.05, 0.05, 0.05, 1.0]);
        color_balance(&mut full, [0.3, 0.0, 0.0], [0.0; 3], [0.0; 3], 1.0);
        color_balance(&mut half, [0.3, 0.0, 0.0], [0.0; 3], [0.0; 3], 0.5);
        let base = srgb_encode_extended(0.05);
        let full_shift = srgb_encode_extended(full.pixel(0, 0)[0]) - base;
        let half_shift = srgb_encode_extended(half.pixel(0, 0)[0]) - base;
        assert!(
            (half_shift - full_shift * 0.5).abs() < 1e-4,
            "amount 0.5 的显示位移应恰为全量一半：{half_shift} vs {full_shift}"
        );
        let mut zero = filled([0.05, 0.4, 0.9, 1.0]);
        color_balance(&mut zero, [0.3, 0.0, 0.0], [0.0; 3], [0.0; 3], 0.0);
        assert_eq!(zero.pixel(0, 0), [0.05, 0.4, 0.9, 1.0], "amount=0 必须恒等");
        let mut implicit = filled([0.2, 0.5, 0.8, 1.0]);
        let mut explicit = filled([0.2, 0.5, 0.8, 1.0]);
        apply_adjustment(
            &mut implicit,
            "color_balance",
            &json!({"shadows": [0.3, 0.0, 0.0]}),
            1.0,
            (4.0, 4.0),
        );
        apply_adjustment(
            &mut explicit,
            "color_balance",
            &json!({"shadows": [0.3, 0.0, 0.0], "amount": 1.0}),
            1.0,
            (4.0, 4.0),
        );
        assert_eq!(
            implicit.pixel(0, 0),
            explicit.pixel(0, 0),
            "缺省 amount 必须 = 1.0"
        );
    }

    /// A2 HDR：显示值 > 1 的通道偏移按显示刻度足额施加（旧实现先钳 1.0
    #[test]
    fn color_balance_applies_full_offset_to_hdr_pixels() {
        let mut buffer = filled([0.8, 0.8, 3.0, 1.0]);
        color_balance(&mut buffer, [0.0; 3], [0.0; 3], [0.0, 0.0, -0.4], 1.0);
        let blue = buffer.pixel(0, 0)[2];
        assert!(
            blue > 2.0,
            "HDR 蓝减偏移后应仍为 HDR（新公式 ≈2.70）：{blue}"
        );
    }

    /// 分通道色阶只影响指定通道；色调分离把通道量化到有限台阶。
    #[test]
    fn levels_channel_and_posterize() {
        let make = || {
            let mut buffer = Buffer::new(0, 0, 1, 1);
            buffer.set_pixel(0, 0, [0.25, 0.5, 0.75, 1.0]);
            buffer
        };
        let mut red_only = make();
        levels_channel(&mut red_only, 0.0, 1.0, 1.0, "r");
        let pixel = red_only.pixel(0, 0);
        assert!(
            (pixel[1] - 0.5).abs() < 1e-3 && (pixel[2] - 0.75).abs() < 1e-3,
            "只应改红通道：{pixel:?}"
        );

        let mut quantized = Buffer::new(0, 0, 1, 1);
        quantized.set_pixel(0, 0, [0.2, 0.5, 0.8, 1.0]);
        posterize(&mut quantized, 3);
        let pixel = quantized.pixel(0, 0);
        assert!((pixel[0] - 0.0).abs() < 1e-3, "0.2 应量化到 0：{pixel:?}");
        assert!((pixel[1] - 0.5).abs() < 1e-3, "0.5 应保持：{pixel:?}");
        assert!((pixel[2] - 1.0).abs() < 1e-3, "0.8 应量化到 1：{pixel:?}");
        for levels in [2u32, 4, 64, 1000] {
            let mut buffer = make();
            posterize(&mut buffer, levels);
            let pixel = buffer.pixel(0, 0);
            assert!(
                pixel.iter().all(|v| (0.0..=1.0).contains(v)),
                "levels={levels} 越界：{pixel:?}"
            );
        }
    }

    /// 期 2 A1 改写：黑白点是**显示空间**值——输入以显示值 0.25/0.5/0.75
    #[test]
    fn levels_maps_black_and_white_points() {
        let gray = |display: f32| {
            let linear = srgb_to_linear(display);
            [linear, linear, linear, 1.0]
        };
        let mut buffer = Buffer::new(0, 0, 3, 1);
        buffer.set_pixel(0, 0, gray(0.25));
        buffer.set_pixel(1, 0, gray(0.5));
        buffer.set_pixel(2, 0, gray(0.75));
        levels(&mut buffer, 0.25, 0.75, 1.0);
        assert!(buffer.pixel(0, 0)[0].abs() < 1e-5);
        assert!((buffer.pixel(1, 0)[0] - srgb_to_linear(0.5)).abs() < 1e-5);
        assert!((buffer.pixel(2, 0)[0] - 1.0).abs() < 1e-5);
    }

    /// **作用空间（回归，期 2 A1）**：显示意图 `black=0.06` 必须把显示 0.06
    #[test]
    fn levels_black_point_is_in_display_space() {
        let gray = |display: f32| {
            let linear = srgb_to_linear(display);
            [linear, linear, linear, 1.0]
        };
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, gray(0.06));
        buffer.set_pixel(1, 0, gray(0.27));
        levels(&mut buffer, 0.06, 1.0, 1.0);
        assert!(
            buffer.pixel(0, 0)[0].abs() < 1e-5,
            "显示黑点 0.06 应压成黑，实得 {:?}",
            buffer.pixel(0, 0)
        );
        let expected = srgb_to_linear((0.27 - 0.06) / (1.0 - 0.06));
        assert!(
            (buffer.pixel(1, 0)[0] - expected).abs() < 1e-4,
            "显示 0.27 过 black=0.06 应为线性 {expected:.4}，实得 {:?}",
            buffer.pixel(1, 0)
        );
    }

    /// HDR/负值边界与旧线性版一致：高于白点 ⇒ 白点、低于黑点 ⇒ 黑点
    #[test]
    fn levels_clamps_out_of_range_display_values() {
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, [2.0, 2.0, 2.0, 1.0]);
        buffer.set_pixel(1, 0, [-0.5, -0.5, -0.5, 1.0]);
        levels(&mut buffer, 0.0, 1.0, 1.0);
        assert!(
            (buffer.pixel(0, 0)[0] - 1.0).abs() < 1e-5,
            "HDR 高光应钳到白点，实得 {:?}",
            buffer.pixel(0, 0)
        );
        assert!(
            buffer.pixel(1, 0)[0].abs() < 1e-5,
            "负值应钳到黑点，实得 {:?}",
            buffer.pixel(1, 0)
        );
    }

    #[test]
    fn box_blur_distributes_energy_and_keeps_alpha() {
        let mut buffer = Buffer::new(0, 0, 8, 1);
        buffer.set_pixel(4, 0, [1.0, 0.0, 0.0, 1.0]);
        box_blur(&mut buffer, 1, 1);
        assert!(buffer.pixel(4, 0)[0] < 1.0);
        assert!(buffer.pixel(3, 0)[0] > 0.0);
        assert!(buffer.pixel(5, 0)[0] > 0.0);
        let total_alpha: f32 = (0..8).map(|x| buffer.pixel(x, 0)[3]).sum();
        assert!((total_alpha - 1.0).abs() < 0.3, "alpha 总能量近似守恒");

        for x in 0..8 {
            let pixel = buffer.pixel(x, 0);
            assert!(pixel[0] >= 0.0 && pixel[3] >= 0.0);
        }
    }

    #[test]
    fn gaussian_blur_is_symmetric_and_normalized() {
        let mut buffer = Buffer::new(0, 0, 9, 1);
        buffer.set_pixel(4, 0, [1.0, 1.0, 1.0, 1.0]);
        gaussian_blur(&mut buffer, 1.0);
        let center = buffer.pixel(4, 0);
        assert!(center[3] > 0.2 && center[3] < 0.6, "center={center:?}");
        for offset in 1..=3u32 {
            let left = buffer.pixel(4 - offset, 0);
            let right = buffer.pixel(4 + offset, 0);
            assert!((left[3] - right[3]).abs() < 1e-6, "对称性");
        }
        assert_eq!(box_blur_padding(), 0);
    }

    fn box_blur_padding() -> u32 {
        FilterKind::BoxBlur.padding(&json!({"radius": 0}))
    }

    #[test]
    fn adjustment_and_filter_dispatch_by_name() {
        let mut buffer = filled([0.5, 0.5, 0.5, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "brightness_contrast",
            &json!({"brightness": 0.1, "contrast": 1.0}),
            1.0,
            (4.0, 4.0)
        ));
        assert!((buffer.pixel(0, 0)[0] - 0.579_5).abs() < 1e-3);
        assert!(!apply_adjustment(
            &mut buffer,
            "unknown",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        assert!(apply_filter(
            &mut buffer,
            "invert",
            &json!({}),
            1.0,
            (2.0, 1.0)
        ));
        assert!((buffer.pixel(0, 0)[0] - 0.420_5).abs() < 1e-3);
        assert!(!apply_filter(
            &mut buffer,
            "unknown",
            &json!({}),
            1.0,
            (2.0, 1.0)
        ));

        let mut buffer = filled([0.0, 0.0, 0.0, 1.0]);
        apply_filter(&mut buffer, "invert", &json!({}), 0.5, (2.0, 1.0));
        assert!((buffer.pixel(0, 0)[0] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn filter_padding_reports_neighborhood_needs() {
        assert_eq!(
            FilterKind::BoxBlur.padding(&json!({"radius": 3, "passes": 2})),
            6
        );
        assert_eq!(FilterKind::GaussianBlur.padding(&json!({"sigma": 2.0})), 6);
        assert_eq!(FilterKind::Invert.padding(&json!({})), 0);
    }

    /// **超大滤镜参数必须被夹到上限** ✓（2026-10-28，审计 Batch 2）：
    #[test]
    fn oversized_filter_params_are_clamped_to_the_declared_caps() {
        let mut huge = filled([0.25, 0.5, 0.75, 1.0]);
        huge.set_pixel(1, 1, [1.0, 1.0, 1.0, 1.0]);
        let mut capped = huge.clone();
        assert!(apply_filter(
            &mut huge,
            "box_blur",
            &json!({"radius": u64::MAX, "passes": 999}),
            1.0,
            (4.0, 4.0)
        ));
        assert!(apply_filter(
            &mut capped,
            "box_blur",
            &json!({"radius": MAX_BLUR_RADIUS, "passes": MAX_BLUR_PASSES}),
            1.0,
            (4.0, 4.0)
        ));
        assert_eq!(huge.pixels, capped.pixels, "超限半径／趟数必须夹到上限");

        let mut huge = filled([0.5, 0.5, 0.5, 1.0]);
        huge.set_pixel(1, 1, [1.0, 1.0, 1.0, 1.0]);
        let mut capped = huge.clone();
        assert!(apply_filter(
            &mut huge,
            "gaussian_blur",
            &json!({"sigma": f64::MAX}),
            1.0,
            (4.0, 4.0)
        ));
        assert!(apply_filter(
            &mut capped,
            "gaussian_blur",
            &json!({"sigma": MAX_BLUR_SIGMA}),
            1.0,
            (4.0, 4.0)
        ));
        assert_eq!(huge.pixels, capped.pixels, "超限 sigma 必须夹到上限");
    }

    /// **夹取函数本身就是上限** ✓（2026-10-28，审计 Batch 2）：
    #[test]
    fn blur_param_clamps_are_the_declared_constants() {
        assert_eq!(clamp_blur_radius(u32::MAX), MAX_BLUR_RADIUS);
        assert_eq!(clamp_blur_radius(MAX_BLUR_RADIUS - 1), MAX_BLUR_RADIUS - 1);
        assert_eq!(clamp_blur_passes(0), 1);
        assert_eq!(clamp_blur_passes(u32::MAX), MAX_BLUR_PASSES);
    }

    /// **padding 与实现同口径** ✓（2026-10-28，审计 Batch 2）：超限参数下声明值
    #[test]
    fn oversized_params_padding_matches_the_caps() {
        assert_eq!(
            FilterKind::BoxBlur.padding(&json!({"radius": 1e30, "passes": 1000})),
            MAX_BLUR_RADIUS * MAX_BLUR_PASSES
        );
        assert_eq!(
            FilterKind::GaussianBlur.padding(&json!({"sigma": 1e30})),
            (MAX_BLUR_SIGMA * 3.0).ceil() as u32
        );
        assert_eq!(
            FilterKind::MotionBlur.padding(&json!({"distance": 1e30})),
            (MAX_MOTION_DISTANCE / 2.0).ceil() as u32
        );
    }

    #[test]
    fn curves_lightness_channel_brightens_without_hue_shift() {
        let mut buffer = filled([0.4, 0.25, 0.15, 1.0]);
        let before = crate::color::linear_to_lab([0.4, 0.25, 0.15]);
        curves(&mut buffer, &[(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)], "l");
        let p = buffer.pixel(0, 0);
        let after = crate::color::linear_to_lab([p[0], p[1], p[2]]);
        assert!(
            after[0] > before[0] + 10.0,
            "L 应明显提高：{before:?} → {after:?}"
        );
        assert!(
            (after[1] - before[1]).abs() < 1.0 && (after[2] - before[2]).abs() < 1.0,
            "a/b 应基本不动（色相守恒）：{before:?} → {after:?}"
        );
    }

    #[test]
    fn curves_hue_channel_rotates_hue() {
        let mut buffer = filled([0.0, 0.5, 0.5, 1.0]);
        curves(&mut buffer, &[(0.0, 0.0), (0.5, 0.25), (1.0, 1.0)], "h");
        let p = buffer.pixel(0, 0);
        let (h_after, ..) = super::hsl_decompose(&[p[0], p[1], p[2]]);
        assert!(
            (h_after - 0.25).abs() < 1e-3,
            "色相应为 1/4：{p:?}（h={h_after}）"
        );
    }

    #[test]
    fn curves_saturation_channel_desaturates_to_gray() {
        let mut buffer = filled([0.8, 0.2, 0.1, 1.0]);
        let (.., l_before) = super::hsl_decompose(&[0.8, 0.2, 0.1]);
        curves(&mut buffer, &[(0.0, 0.0), (1.0, 0.0)], "s");
        let p = buffer.pixel(0, 0);
        assert!(
            (p[0] - p[1]).abs() < 1e-3 && (p[1] - p[2]).abs() < 1e-3,
            "应成灰：{p:?}"
        );
        assert!(
            (p[0] - l_before).abs() < 1e-3,
            "明度应守恒：{p:?} vs {l_before}"
        );
    }

    #[test]
    fn curves_unknown_channel_still_hits_rgb_fallback() {
        let mut buffer = filled([0.2, 0.4, 0.6, 1.0]);
        curves(&mut buffer, &[(0.0, 0.0), (1.0, 1.0)], "nope");
        let p = buffer.pixel(0, 0);
        assert!((p[0] - 0.2).abs() < 1e-4 && (p[2] - 0.6).abs() < 1e-4);
    }

    #[test]
    fn hsl_helpers_are_inverse_of_each_other() {
        for color in [
            [1.0, 0.0, 0.0],
            [0.2, 0.5, 0.8],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        ] {
            let (h, s, l) = super::hsl_decompose(&color);
            let back = super::hsl_compose(h, s, l);
            for channel in 0..3 {
                assert!(
                    (back[channel] - color[channel]).abs() < 1e-5,
                    "{color:?} 往返：{back:?}"
                );
            }
        }
    }

    #[test]
    fn red_eye_corrects_red_eye_pixel_only() {
        let mut buffer = filled([0.85, 0.08, 0.06, 1.0]);
        red_eye(&mut buffer, 1.0, 2.0);
        let p = buffer.pixel(0, 0);
        assert!((p[0] - 0.08).abs() < 0.01, "「R 应压到 0.08：{p:?}」");
        assert_eq!(p[1], 0.08, "「G 不动」");
        assert_eq!(p[2], 0.06, "「B 不动」");
        for color in [[0.76, 0.57, 0.45], [0.6, 0.25, 0.15], [0.75, 0.2, 0.25]] {
            let mut buffer = filled([color[0], color[1], color[2], 1.0]);
            red_eye(&mut buffer, 1.0, 2.0);
            assert_eq!(
                buffer.pixel(0, 0)[..3],
                color,
                "「非红眼红色应原样：{color:?} → {:?}」",
                buffer.pixel(0, 0)
            );
        }
    }

    #[test]
    fn red_eye_strength_zero_is_identity_and_half_is_halfway() {
        let mut buffer = filled([0.85, 0.08, 0.06, 1.0]);
        red_eye(&mut buffer, 0.0, 2.0);
        assert_eq!(buffer.pixel(0, 0)[0], 0.85, "「strength=0 应恒等」");
        let mut buffer = filled([0.85, 0.08, 0.06, 1.0]);
        red_eye(&mut buffer, 0.5, 2.0);
        let p = buffer.pixel(0, 0);
        assert!(
            (p[0] - (0.85 + 0.5 * (0.08 - 0.85))).abs() < 0.01,
            "「半强度应走一半：{p:?}」"
        );
    }

    #[test]
    fn adjustment_kind_names_roundtrip_with_red_eye() {
        assert_eq!(
            AdjustmentKind::from_name("red_eye"),
            Some(AdjustmentKind::RedEye),
            "「red_eye 应解析为 RedEye」"
        );
        assert_eq!(
            AdjustmentKind::RedEye.as_str(),
            "red_eye",
            "「RedEye.as_str 应为 red_eye」"
        );
        assert!(
            ADJUSTMENT_NAMES.contains(&"red_eye"),
            "「ADJUSTMENT_NAMES 应包含 red_eye」"
        );
    }

    /// P2-14：并行高斯卷积与串行逐位相同（分带/快照不改任何字节）。
    #[test]
    fn gaussian_blur_parallel_matches_serial_bitwise() {
        let (width, height) = (256u32, 192u32);
        let mut source = Buffer::new(0, 0, width, height);
        for y in 0..height {
            for x in 0..width {
                let edge = if (x / 32) % 2 == 0 { 1.6 } else { 0.05 };
                let alpha = if (y / 48) % 2 == 0 { 1.0 } else { 0.5 };
                source.set_pixel(
                    x,
                    y,
                    [
                        (x as f32 / width as f32) * edge,
                        (y as f32 / height as f32) * 0.9,
                        0.3 + 0.2 * ((x + y) % 7) as f32,
                        alpha,
                    ],
                );
            }
        }
        let sigma = 8.0f32;
        let kernel = gaussian_kernel(sigma).expect("sigma=8 应有核");
        let radius = ((kernel.len() - 1) / 2) as i32;
        let mut via_entry = source.clone();
        gaussian_blur(&mut via_entry, sigma);
        let mut via_serial = source.clone();
        convolve_horizontal_serial(&mut via_serial, &kernel, radius);
        convolve_vertical_serial(&mut via_serial, &kernel, radius);
        assert_eq!(
            via_entry.pixels(),
            via_serial.pixels(),
            "并行高斯模糊必须与串行逐位相同"
        );
        let mut via_bands = source.clone();
        let row_len = width as usize * 4;
        let split_row = height as usize / 2;
        {
            let pixels = via_bands.pixels_mut();
            let (top, bottom) = pixels.split_at_mut(split_row * row_len);
            convolve_horizontal_band(top, width as usize, &kernel, radius);
            convolve_horizontal_band(bottom, width as usize, &kernel, radius);
        }
        let snapshot = via_bands.pixels().to_vec();
        {
            let pixels = via_bands.pixels_mut();
            let (top, bottom) = pixels.split_at_mut(split_row * row_len);
            convolve_vertical_band(
                top,
                &snapshot,
                width as usize,
                height as usize,
                0,
                &kernel,
                radius,
            );
            convolve_vertical_band(
                bottom,
                &snapshot,
                width as usize,
                height as usize,
                split_row,
                &kernel,
                radius,
            );
        }
        assert_eq!(
            via_bands.pixels(),
            via_serial.pixels(),
            "手动两带卷积必须与串行逐位相同"
        );
    }
}

#[cfg(test)]
mod relief_tests {
    use super::relief;
    use crate::buffer::Buffer;

    /// 中间隆起的"厚涂堆"：alpha 呈钟形，颜色恒为中性灰。
    fn bump(w: u32, h: u32) -> Buffer {
        let mut buffer = Buffer::new(0, 0, w, h);
        let pixels = buffer.pixels_mut();
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                let dx = x as f32 / (w - 1).max(1) as f32 - 0.5;
                let dy = y as f32 / (h - 1).max(1) as f32 - 0.5;
                let bell = (1.0 - (dx * dx + dy * dy) * 8.0).clamp(0.0, 1.0);
                pixels[at] = 0.5;
                pixels[at + 1] = 0.5;
                pixels[at + 2] = 0.5;
                pixels[at + 3] = bell;
            }
        }
        buffer
    }

    /// 某一侧坡面的平均亮度（只看有颜料的像素）：`left = true` 取左半边靠外的一带。
    fn flank_luma(buffer: &Buffer, left: bool) -> f32 {
        let (w, h) = (buffer.width(), buffer.height());
        let pixels = buffer.pixels();
        let mut sum: f32 = 0.0;
        let mut n: f32 = 0.0;
        for y in 0..h {
            for x in 0..w {
                let in_band = if left {
                    x >= w / 4 && x < w / 2
                } else {
                    x >= w / 2 && x < w * 3 / 4
                };
                if !in_band {
                    continue;
                }
                let at = ((y * w + x) * 4) as usize;
                if pixels[at + 3] > 0.05 {
                    sum += (pixels[at] + pixels[at + 1] + pixels[at + 2]) / 3.0;
                    n += 1.0;
                }
            }
        }
        sum / n.max(1.0)
    }

    fn mean_luma(buffer: &Buffer) -> f32 {
        let pixels = buffer.pixels();
        let mut sum: f32 = 0.0;
        let mut n: f32 = 0.0;
        for chunk in pixels.chunks_exact(4) {
            if chunk[3] > 0.05 {
                sum += (chunk[0] + chunk[1] + chunk[2]) / 3.0;
                n += 1.0;
            }
        }
        sum / n.max(1.0)
    }

    #[test]
    fn relief_needs_light_direction_and_is_off_by_default() {
        let base = bump(64, 32);
        let mut untouched = base.clone();
        relief(&mut untouched, 0.0, 45.0, 0.0, 30.0);
        assert_eq!(untouched.pixels(), base.pixels(), "strength=0 不许动像素");
        let mut from_right = base.clone();
        relief(&mut from_right, 0.0, 45.0, 0.8, 30.0);
        let mut from_left = base.clone();
        relief(&mut from_left, 180.0, 45.0, 0.8, 30.0);
        let right_light = flank_luma(&from_right, false) - flank_luma(&from_right, true);
        let left_light = flank_luma(&from_left, false) - flank_luma(&from_left, true);
        assert!(
            right_light > 0.0,
            "光从右侧来时**右坡（迎光）**应当更亮（右坡−左坡 = {right_light}）"
        );
        assert!(
            left_light < 0.0,
            "光从左侧来时右坡应当更暗（右坡−左坡 = {left_light}）"
        );
        assert!(
            right_light * left_light < 0.0,
            "换光源方向必须让明暗对比**反号**（右光 {right_light} / 左光 {left_light}）"
        );
        let pixels = from_right.pixels();
        assert!(pixels[3] <= 1e-6, "左上角空白不该被上色");
        let mut again = base.clone();
        relief(&mut again, 0.0, 45.0, 0.8, 30.0);
        assert_eq!(again.pixels(), from_right.pixels(), "同参数必须逐位相同");
        assert!(
            (mean_luma(&from_right) - mean_luma(&base)).abs() < 0.25,
            "浮雕不该把整体亮度抬走（{} vs {}）",
            mean_luma(&from_right),
            mean_luma(&base)
        );
    }
}

#[cfg(test)]
mod relief_ambient_tests {
    use super::relief;
    use crate::buffer::Buffer;

    /// 中间隆起的厚涂堆（与 `relief_tests::bump` 同一套几何 ✓）。
    fn bump(w: u32, h: u32) -> Buffer {
        let mut buffer = Buffer::new(0, 0, w, h);
        let pixels = buffer.pixels_mut();
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                let dx = x as f32 / (w - 1).max(1) as f32 - 0.5;
                let dy = y as f32 / (h - 1).max(1) as f32 - 0.5;
                let bell = (1.0 - (dx * dx + dy * dy) * 8.0).clamp(0.0, 1.0);
                pixels[at] = 0.5;
                pixels[at + 1] = 0.5;
                pixels[at + 2] = 0.5;
                pixels[at + 3] = bell;
            }
        }
        buffer
    }

    fn stats(buffer: &Buffer) -> (f32, f32) {
        let pixels = buffer.pixels();
        let mut sum = 0.0f32;
        let mut sum_sq = 0.0f32;
        let mut n = 0.0f32;
        for chunk in pixels.chunks_exact(4) {
            if chunk[3] > 0.05 {
                let luma = (chunk[0] + chunk[1] + chunk[2]) / 3.0;
                sum += luma;
                sum_sq += luma * luma;
                n += 1.0;
            }
        }
        let mean = sum / n.max(1.0);
        let variance = (sum_sq / n.max(1.0) - mean * mean).max(0.0);
        (mean, variance.sqrt())
    }

    #[test]
    fn relief_strength_must_not_brighten_the_whole_picture() {
        let base = bump(64, 32);
        let (base_mean, base_sd) = stats(&base);
        let mut strong = base.clone();
        relief(&mut strong, 135.0, 45.0, 5.0, 24.0);
        let (strong_mean, strong_sd) = stats(&strong);
        assert!(
            (strong_mean - base_mean).abs() <= 0.05,
            "`strength = 5` 把整幅提亮了（均值 {base_mean:.4} ⇒ {strong_mean:.4}，容差 0.05）—— \
             `n·l` 里的常数环境项 `light[2]` 必须减掉，否则 `strength` 一大就过曝 ✗"
        );
        let base = bump(64, 32);
        let mut mid = base.clone();
        relief(&mut mid, 135.0, 45.0, 1.0, 24.0);
        let changed = mid
            .pixels()
            .chunks_exact(4)
            .zip(base.pixels().chunks_exact(4))
            .filter(|(a, b)| a[3] > 0.05 && (a[0] - b[0]).abs() > 1e-4)
            .count();
        assert!(
            changed > 0,
            "`strength = 1` 一个像素都没改 ⇒ 那「均值不漂」是假的（什么都没做当然不漂 ✗）"
        );
        assert!(
            strong_sd > base_sd,
            "`strength = 5` 之后**对比没有增长**（标准差 {base_sd:.4} ⇒ {strong_sd:.4}）             —— 浮雕应当**增强**局部明暗（修复后实测 +1.4）✗"
        );
    }
}

#[cfg(test)]
mod relief_height_source_tests {
    use super::{apply_filter, relief, HeightSource};
    use crate::buffer::Buffer;
    use serde_json::json;

    /// 全不透明层上的亮度隆起：alpha 处处为 1，颜色（= 亮度）呈钟形。
    fn opaque_luma_bump(w: u32, h: u32) -> Buffer {
        let mut buffer = Buffer::new(0, 0, w, h);
        let pixels = buffer.pixels_mut();
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                let dx = x as f32 / (w - 1).max(1) as f32 - 0.5;
                let dy = y as f32 / (h - 1).max(1) as f32 - 0.5;
                let bell = (1.0 - (dx * dx + dy * dy) * 8.0).clamp(0.0, 1.0);
                let luma = 0.2 + 0.6 * bell;
                pixels[at] = luma;
                pixels[at + 1] = luma;
                pixels[at + 2] = luma;
                pixels[at + 3] = 1.0;
            }
        }
        buffer
    }

    fn changed_pixels(after: &Buffer, before: &Buffer) -> usize {
        after
            .pixels()
            .chunks_exact(4)
            .zip(before.pixels().chunks_exact(4))
            .filter(|(a, b)| (a[0] - b[0]).abs() > 1e-4 || (a[1] - b[1]).abs() > 1e-4)
            .count()
    }

    fn flank_luma(buffer: &Buffer, left: bool) -> f32 {
        let (w, h) = (buffer.width(), buffer.height());
        let pixels = buffer.pixels();
        let mut sum = 0.0f32;
        let mut n = 0.0f32;
        for y in 0..h {
            for x in 0..w {
                let in_band = if left {
                    x >= w / 4 && x < w / 2
                } else {
                    x >= w / 2 && x < w * 3 / 4
                };
                if !in_band {
                    continue;
                }
                let at = ((y * w + x) * 4) as usize;
                sum += (pixels[at] + pixels[at + 1] + pixels[at + 2]) / 3.0;
                n += 1.0;
            }
        }
        sum / n.max(1.0)
    }

    #[test]
    fn height_source_parses_only_alpha_and_luminance() {
        assert_eq!(HeightSource::from_name("alpha"), Some(HeightSource::Alpha));
        assert_eq!(
            HeightSource::from_name("luminance"),
            Some(HeightSource::Luminance)
        );
        assert_eq!(HeightSource::from_name("depth"), None);
        assert_eq!(HeightSource::from_name(""), None);
        assert_eq!(HeightSource::Alpha.as_str(), "alpha");
        assert_eq!(HeightSource::Luminance.as_str(), "luminance");
    }

    #[test]
    fn alpha_default_is_unchanged_on_opaque_layer_and_matches_old_signature() {
        let base = opaque_luma_bump(64, 32);
        let mut via_default = base.clone();
        assert!(
            apply_filter(&mut via_default, "relief", &json!({}), 1.0, (64.0, 32.0)),
            "缺省参数的 relief 必须被识别"
        );
        let mut via_default_strong = base.clone();
        assert!(apply_filter(
            &mut via_default_strong,
            "relief",
            &json!({"strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        assert_eq!(
            changed_pixels(&via_default_strong, &base),
            0,
            "缺省 alpha 模式在全不透明层上必须仍是零效果（改前根因原样保留）"
        );
        let mut via_explicit = base.clone();
        assert!(apply_filter(
            &mut via_explicit,
            "relief",
            &json!({"height_source": "alpha", "strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        assert_eq!(
            via_explicit.pixels(),
            via_default_strong.pixels(),
            "显式 alpha 必须与缺省逐位相同"
        );
        let mut via_old = base.clone();
        relief(&mut via_old, 135.0, 45.0, 1.0, 24.0);
        assert_eq!(
            via_old.pixels(),
            via_default_strong.pixels(),
            "apply_filter 缺省必须与旧签名 relief() 逐位相同（缺省 azimuth 135/elevation 45）"
        );
    }

    #[test]
    fn luminance_turns_opaque_layer_from_zero_effect_to_gradient_effect() {
        let base = opaque_luma_bump(64, 32);
        let mut via_alpha = base.clone();
        assert!(apply_filter(
            &mut via_alpha,
            "relief",
            &json!({"height_source": "alpha", "strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        assert_eq!(changed_pixels(&via_alpha, &base), 0);
        let mut from_right = base.clone();
        assert!(apply_filter(
            &mut from_right,
            "relief",
            &json!({"height_source": "luminance", "azimuth": 0.0, "strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        let changed = changed_pixels(&from_right, &base);
        assert!(
            changed >= 100,
            "亮度模式在全不透明层上应有可见梯度效果，改动像素只有 {changed}"
        );
        let mut from_left = base.clone();
        assert!(apply_filter(
            &mut from_left,
            "relief",
            &json!({"height_source": "luminance", "azimuth": 180.0, "strength": 1.0, "height_gain": 24.0}),
            1.0,
            (64.0, 32.0)
        ));
        let right_light = flank_luma(&from_right, false) - flank_luma(&from_right, true);
        let left_light = flank_luma(&from_left, false) - flank_luma(&from_left, true);
        assert!(
            right_light * left_light < 0.0,
            "换光源方向必须让明暗对比反号（右光 {right_light} / 左光 {left_light}），否则只是均匀缩放"
        );
    }

    #[test]
    fn invalid_height_source_is_not_silently_applied() {
        let base = opaque_luma_bump(16, 16);
        let mut buffer = base.clone();
        assert!(
            !apply_filter(
                &mut buffer,
                "relief",
                &json!({"height_source": "depth"}),
                1.0,
                (16.0, 16.0)
            ),
            "非法 height_source 在内核层必须返回未识别，不许静默按 alpha 算"
        );
        assert_eq!(
            buffer.pixels(),
            base.pixels(),
            "非法值被拒时像素必须一动不动"
        );
        let mut buffer = base.clone();
        assert!(
            !apply_filter(
                &mut buffer,
                "relief",
                &json!({"height_source": 123}),
                1.0,
                (16.0, 16.0)
            ),
            "非字符串 height_source 同样不得静默回落"
        );
    }
}

#[cfg(test)]
mod coloradj_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};
    use serde_json::json;

    fn filled(color: [f32; 4]) -> Buffer {
        let mut buffer = Buffer::new(0, 0, 4, 4);
        buffer.fill(color);
        buffer
    }

    fn px(buffer: &Buffer) -> [f32; 3] {
        let pixel = buffer.pixel(0, 0);
        [pixel[0], pixel[1], pixel[2]]
    }

    fn assert_rgb_close(actual: [f32; 3], expected: [f32; 3], label: &str) {
        for channel in 0..3 {
            assert!(
                (actual[channel] - expected[channel]).abs() < 1e-5,
                "{label} 通道 {channel}：期望 {}，实得 {}",
                expected[channel],
                actual[channel]
            );
        }
    }

    /// 权重 [1,0,0] ⇒ 输出是红通道值的灰阶（三通道同值且等于输入红通道）。
    #[test]
    fn black_and_white_red_only_weights_extract_the_red_channel() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [1.0, 0.0, 0.0], None, 1.0);
        let out = px(&buffer);
        assert_eq!(out[0], out[1], "输出必须三通道同值");
        assert_eq!(out[1], out[2], "输出必须三通道同值");
        assert!(
            (out[0] - 0.7).abs() < 1e-6,
            "输出应等于红通道值，实得 {out:?}"
        );
    }

    /// 恒等式：灰像素在**任意**权重（和为 1）下不变——含默认 Rec709。
    #[test]
    fn black_and_white_gray_pixels_are_fixed_points_for_any_unit_sum_weights() {
        for weights in [[0.2126, 0.7152, 0.0722], [1.0, 0.0, 0.0], [0.5, 0.25, 0.25]] {
            let mut buffer = filled([0.42, 0.42, 0.42, 1.0]);
            black_and_white(&mut buffer, weights, None, 1.0);
            assert_rgb_close(px(&buffer), [0.42, 0.42, 0.42], "灰像素应不变");
        }
    }

    /// tint 把灰阶按比例着色：白（灰阶 1）配 tint ⇒ 输出 = tint 本身。
    #[test]
    fn black_and_white_tint_scales_the_gray() {
        let mut buffer = filled([1.0, 1.0, 1.0, 1.0]);
        black_and_white(
            &mut buffer,
            [0.2126, 0.7152, 0.0722],
            Some([0.5, 0.25, 0.0]),
            1.0,
        );
        assert_rgb_close(px(&buffer), [0.5, 0.25, 0.0], "白经 tint 后应等于 tint");
    }

    /// **amount = 0 逐位恒等**（期 4 D2-2）：混合方向反了 ⇒ 这里给黑白值而非输入 ⇒ 红。
    #[test]
    fn bw_amount_zero_is_identity() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, 0.0);
        assert_eq!(px(&buffer), [0.7, 0.2, 0.1], "amount=0 必须逐位等于输入");
    }

    /// **amount = 1 逐位等于现行实现输出**（期 4 D2-2 金样本）：
    #[test]
    fn bw_amount_one_matches_legacy() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, 1.0);
        assert_rgb_close(
            px(&buffer),
            [0.29908, 0.29908, 0.29908],
            "amount=1 应等于旧输出",
        );
    }

    /// **amount = 0.5 为中点**（期 4 D2-2）：输出 = (输入 + 旧输出) / 2 ± 浮点容差。
    #[test]
    fn bw_amount_half_is_midpoint() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, 0.5);
        assert_rgb_close(
            px(&buffer),
            [0.49954, 0.24954, 0.19954],
            "amount=0.5 应为输入与黑白结果的中点",
        );
    }

    /// **amount 越界钳制**（期 4 D2-2）：2.0 ⇒ 1.0、−1.0 ⇒ 0.0。
    #[test]
    fn bw_amount_out_of_range_is_clamped() {
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, 2.0);
        assert_rgb_close(
            px(&buffer),
            [0.29908, 0.29908, 0.29908],
            "amount=2 应钳为 1",
        );
        let mut buffer = filled([0.7, 0.2, 0.1, 1.0]);
        black_and_white(&mut buffer, [0.2126, 0.7152, 0.0722], None, -1.0);
        assert_eq!(px(&buffer), [0.7, 0.2, 0.1], "amount=−1 应钳为 0");
    }

    /// **无 `ranges` 键 ⇒ 走现行三权路，逐位不变**（D2-2b 金样本回归）：
    #[test]
    fn bw_ranges_absent_bit_identical() {
        let mut via_direct = filled([0.31, 0.57, 0.83, 1.0]);
        black_and_white(&mut via_direct, [0.2126, 0.7152, 0.0722], None, 1.0);
        let mut via_dispatch = filled([0.31, 0.57, 0.83, 1.0]);
        let applied = apply_adjustment(
            &mut via_dispatch,
            "black_and_white",
            &json!({"weights": [0.2126, 0.7152, 0.0722]}),
            1.0,
            (4.0, 4.0),
        );
        assert!(applied, "black_and_white 调整必须被分发识别");
        assert_eq!(
            via_dispatch.pixel(0, 0),
            via_direct.pixel(0, 0),
            "无 ranges 时分发路径必须逐位等于现行三权路"
        );
        assert_eq!(
            via_dispatch.pixel(3, 3),
            via_direct.pixel(3, 3),
            "无 ranges 时分发路径必须逐位等于现行三权路（角像素）"
        );
    }

    /// **reds 档只动红块**（D2-2b）：红块（编码色相 0°）灰度被压、绿块
    #[test]
    fn bw_range_reds_only_moves_reds() {
        let mut ranges = [1.0f32; 8];
        ranges[0] = 0.0; // reds
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, [0.6, 0.05, 0.05, 1.0]);
        buffer.set_pixel(1, 0, [0.05, 0.6, 0.05, 1.0]);
        black_and_white_with_ranges(&mut buffer, [0.2126, 0.7152, 0.0722], None, 1.0, &ranges);
        let red = buffer.pixel(0, 0);
        assert!(
            (red[0] - 0.071).abs() < 0.01,
            "红块灰度应压到约 0.071，实得 {red:?}"
        );
        assert_eq!(red[0], red[1], "红块输出必须三通道同值");
        assert_eq!(red[1], red[2], "红块输出必须三通道同值");
        let mut legacy = Buffer::new(0, 0, 1, 1);
        legacy.set_pixel(0, 0, [0.05, 0.6, 0.05, 1.0]);
        black_and_white(&mut legacy, [0.2126, 0.7152, 0.0722], None, 1.0);
        assert_eq!(
            buffer.pixel(1, 0),
            legacy.pixel(0, 0),
            "绿块在 reds=0 下必须逐位等于现行输出"
        );
        let mut via_dispatch = Buffer::new(0, 0, 2, 1);
        via_dispatch.set_pixel(0, 0, [0.6, 0.05, 0.05, 1.0]);
        via_dispatch.set_pixel(1, 0, [0.05, 0.6, 0.05, 1.0]);
        let applied = apply_adjustment(
            &mut via_dispatch,
            "black_and_white",
            &json!({"ranges": {"reds": 0.0}}),
            1.0,
            (2.0, 1.0),
        );
        assert!(applied, "black_and_white 调整必须被分发识别");
        assert_eq!(
            via_dispatch.pixel(0, 0),
            buffer.pixel(0, 0),
            "分发 reds=0 必须与直接调用逐位一致"
        );
        assert_eq!(
            via_dispatch.pixel(1, 0),
            buffer.pixel(1, 0),
            "分发 reds=0 必须与直接调用逐位一致（绿块）"
        );
    }

    /// **档间边界混合**（D2-2b）：编码色相 15°（红/橙正中）的像素，
    #[test]
    fn bw_range_boundary_blends() {
        let mut buffer = Buffer::new(0, 0, 1, 1);
        buffer.set_pixel(0, 0, [1.0, 0.05087, 0.0, 1.0]);
        let mut ranges = [1.0f32; 8];
        ranges[0] = 0.0; // reds（oranges 保持 1.0）
        black_and_white_with_ranges(&mut buffer, [0.2126, 0.7152, 0.0722], None, 1.0, &ranges);
        let out = buffer.pixel(0, 0);
        assert!(
            (out[0] - 0.124).abs() < 0.01,
            "边界像素灰度应为基础灰的一半（约 0.124），实得 {out:?}"
        );
    }

    /// **灰像素对任意 ranges 不动**（D2-2b）：灰像素饱和度为 0 ⇒ 乘子恒 1。
    #[test]
    fn bw_ranges_gray_pixels_unaffected() {
        let mut ranges = [1.0f32; 8];
        ranges[0] = 0.0; // reds
        ranges[3] = 2.0; // greens
        ranges[5] = 0.0; // blues
        let mut buffer = filled([0.42, 0.42, 0.42, 1.0]);
        black_and_white_with_ranges(&mut buffer, [0.2126, 0.7152, 0.0722], None, 1.0, &ranges);
        assert_eq!(
            px(&buffer),
            [0.42, 0.42, 0.42],
            "灰像素在任意 ranges 下都必须逐位不动"
        );
    }

    /// **全档 1.0 ⇒ 与现行输出在 1e-5 内一致**（D2-2b）：档混合恒 1、
    #[test]
    fn bw_ranges_all_ones_near_identical() {
        let mut via_ranges = filled([0.31, 0.57, 0.83, 1.0]);
        black_and_white_with_ranges(
            &mut via_ranges,
            [0.2126, 0.7152, 0.0722],
            None,
            1.0,
            &[1.0; 8],
        );
        let mut via_legacy = filled([0.31, 0.57, 0.83, 1.0]);
        black_and_white(&mut via_legacy, [0.2126, 0.7152, 0.0722], None, 1.0);
        assert_rgb_close(
            px(&via_ranges),
            px(&via_legacy),
            "全档 1.0 应与现行输出一致（1e-5 内）",
        );
    }

    /// **ranges 路的 tint 与 amount 顺序与现行一致**（D2-2b，收尾共用）：
    #[test]
    fn bw_ranges_compose_with_tint_and_amount() {
        let mut ranges = [1.0f32; 8];
        ranges[0] = 0.0; // reds
        let mut buffer = filled([0.6, 0.05, 0.05, 1.0]);
        black_and_white_with_ranges(
            &mut buffer,
            [0.2126, 0.7152, 0.0722],
            Some([0.5, 1.0, 0.5]),
            0.5,
            &ranges,
        );
        let out = px(&buffer);
        let expected = [0.3177, 0.0604, 0.0427];
        for channel in 0..3 {
            assert!(
                (out[channel] - expected[channel]).abs() < 0.001,
                "tint + amount 在 ranges 路应与现行同顺序，通道 {channel}：期望 {}，实得 {}",
                expected[channel],
                out[channel]
            );
        }
    }

    /// **无 `ranges` 键 ⇒ 走现行标量路，逐位不变**（期 4 D2-3 金样本回归）：
    #[test]
    fn hsl_ranges_absent_bit_identical() {
        let mut via_scalar = filled([0.31, 0.57, 0.83, 1.0]);
        hsl(&mut via_scalar, 20.0, 1.3, 0.1);
        let mut via_dispatch = filled([0.31, 0.57, 0.83, 1.0]);
        let applied = apply_adjustment(
            &mut via_dispatch,
            "hsl",
            &json!({"hue": 20.0, "saturation": 1.3, "lightness": 0.1}),
            1.0,
            (4.0, 4.0),
        );
        assert!(applied, "hsl 调整必须被分发识别");
        assert_eq!(
            via_dispatch.pixel(0, 0),
            via_scalar.pixel(0, 0),
            "无 ranges 时分发路径必须逐位等于标量路"
        );
        assert_eq!(
            via_dispatch.pixel(3, 3),
            via_scalar.pixel(3, 3),
            "无 ranges 时分发路径必须逐位等于标量路（角像素）"
        );
    }

    /// **reds 档只动红块**（期 4 D2-3）：红块（编码色相 0°）饱和上升、
    #[test]
    fn hsl_range_reds_only_moves_reds() {
        let mut buffer = Buffer::new(0, 0, 2, 1);
        buffer.set_pixel(0, 0, [0.6, 0.05, 0.05, 1.0]);
        buffer.set_pixel(1, 0, [0.05, 0.6, 0.05, 1.0]);
        let mut ranges = [HslRangeOffset::default(); 8];
        ranges[0] = HslRangeOffset {
            hue: 0.0,
            saturation: 50.0,
            lightness: 0.0,
        };
        hsl_with_ranges(&mut buffer, 0.0, 1.0, 0.0, &ranges);
        let red = buffer.pixel(0, 0);
        let red_enc = [
            srgb_encode_extended(red[0]),
            srgb_encode_extended(red[1]),
            srgb_encode_extended(red[2]),
        ];
        let (_, red_s, _) = hsl_decompose(&red_enc);
        assert!(
            (red_s - 0.863).abs() < 0.02,
            "红块饱和度应升到约 0.863，实测 {red_s}"
        );
        assert_eq!(
            buffer.pixel(1, 0),
            [0.05, 0.6, 0.05, 1.0],
            "绿块在 reds 档下必须逐位不变"
        );
    }

    /// **档间边界混合**（期 4 D2-3）：编码色相 15°（红/橙正中）的像素，
    #[test]
    fn hsl_range_boundary_blends() {
        let mut buffer = Buffer::new(0, 0, 1, 1);
        buffer.set_pixel(0, 0, [1.0, 0.05087, 0.0, 1.0]);
        let mut ranges = [HslRangeOffset::default(); 8];
        ranges[0] = HslRangeOffset {
            hue: 30.0,
            saturation: 0.0,
            lightness: 0.0,
        };
        ranges[1] = HslRangeOffset {
            hue: 10.0,
            saturation: 0.0,
            lightness: 0.0,
        };
        hsl_with_ranges(&mut buffer, 0.0, 1.0, 0.0, &ranges);
        let out = buffer.pixel(0, 0);
        let out_enc = [
            srgb_encode_extended(out[0]),
            srgb_encode_extended(out[1]),
            srgb_encode_extended(out[2]),
        ];
        let (hue, _, _) = hsl_decompose(&out_enc);
        let hue_deg = hue * 360.0;
        assert!(
            (hue_deg - 35.0).abs() < 2.0,
            "边界像素色相应为 35°±2°，实测 {hue_deg}°"
        );
    }

    /// 单位阵 + 零常数 ⇔ 恒等（封住行列写反／漏加常数两类错）。
    #[test]
    fn channel_mixer_identity_matrix_is_a_fixed_point() {
        let mut buffer = filled([0.31, 0.57, 0.83, 1.0]);
        channel_mixer(
            &mut buffer,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0, 0.0, 0.0],
        );
        assert_rgb_close(px(&buffer), [0.31, 0.57, 0.83], "单位阵应恒等");
    }

    /// 交换 r/b 两行 ⇒ 红蓝互换、绿不动。
    #[test]
    fn channel_mixer_swapping_rows_swaps_channels() {
        let mut buffer = filled([0.2, 0.5, 0.9, 1.0]);
        channel_mixer(
            &mut buffer,
            [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
            [0.0, 0.0, 0.0],
        );
        assert_rgb_close(px(&buffer), [0.9, 0.5, 0.2], "红蓝应互换");
    }

    /// 零矩阵 + 常数 ⇒ 每个像素都等于常数（与输入无关）。
    #[test]
    fn channel_mixer_zero_matrix_yields_the_constants() {
        let mut buffer = filled([0.77, 0.11, 0.55, 1.0]);
        channel_mixer(&mut buffer, [[0.0; 3]; 3], [0.2, 0.3, 0.4]);
        assert_rgb_close(px(&buffer), [0.2, 0.3, 0.4], "零矩阵输出应等于常数");
    }

    /// 文档值断言的容差：设计文档 §2.4/§4 的钉死值是 3 位小数（原型 f64 算出），
    fn assert_rgb_close_doc(actual: [f32; 3], expected: [f32; 3], label: &str) {
        for channel in 0..3 {
            assert!(
                (actual[channel] - expected[channel]).abs() < 2e-3,
                "{label} 通道 {channel}：期望 {}，实得 {}",
                expected[channel],
                actual[channel]
            );
        }
    }

    /// 全零参数 ⇒ 逐位单位阵（短路；恒等渲染的根基）。
    #[test]
    fn calibrate_primaries_zero_params_is_exact_identity() {
        let matrix = calibrate_primaries_matrix(&json!({}));
        assert_eq!(
            matrix,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "全零参数必须逐位单位阵"
        );
        let matrix = calibrate_primaries_matrix(&json!({
            "red_hue": 0.0,
            "red_sat": 0.0,
            "green_hue": 0.0,
            "green_sat": 0.0,
            "blue_hue": 0.0,
            "blue_sat": 0.0,
        }));
        assert_eq!(
            matrix,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "显式全零也必须逐位单位阵"
        );
    }

    /// 只动色相 ⇒ 每行行和 = 1（白精确守恒），含全部 ±100 档与组合极端；
    #[test]
    fn calibrate_primaries_hue_only_preserves_white() {
        for params in [
            json!({"red_hue": 100.0}),
            json!({"blue_hue": -100.0}),
            json!({"red_hue": 25.0, "blue_hue": -100.0}),
            json!({"red_hue": 100.0, "green_hue": 100.0, "blue_hue": 100.0}),
            json!({"red_hue": -100.0, "green_hue": -100.0, "blue_hue": -100.0}),
        ] {
            let matrix = calibrate_primaries_matrix(&params);
            for (row, values) in matrix.iter().enumerate() {
                let sum: f32 = values.iter().sum();
                assert!(
                    (sum - 1.0).abs() < 1e-3,
                    "只动色相时第 {row} 行行和应为 1，实得 {sum}（{params:?}）"
                );
                for value in values {
                    assert!(value.is_finite(), "矩阵元必须有限：{value}（{params:?}）");
                    assert!(value.abs() <= 3.0, "矩阵元应有界 ≤3：{value}（{params:?}）");
                }
            }
        }
    }

    /// 只动饱和度 ⇒ 蓝 sat −100 时纯蓝变亮度灰、纯红/纯绿不动；白出钉死文档值。
    #[test]
    fn calibrate_primaries_blue_sat_minus_100_grays_blue() {
        let matrix = calibrate_primaries_matrix(&json!({"blue_sat": -100.0}));
        let white_out: [f32; 3] = [
            matrix[0].iter().sum(),
            matrix[1].iter().sum(),
            matrix[2].iter().sum(),
        ];
        assert_rgb_close_doc(white_out, [1.298, 1.299, 0.298], "蓝 sat −100 的白出");
        let mut blue = filled([0.0, 0.0, 1.0, 1.0]);
        channel_mixer(&mut blue, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&blue), [0.298, 0.298, 0.298], "纯蓝应变亮度灰");
        let mut red = filled([1.0, 0.0, 0.0, 1.0]);
        channel_mixer(&mut red, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&red), [1.0, 0.0, 0.0], "纯红应不动");
        let mut green = filled([0.0, 1.0, 0.0, 1.0]);
        channel_mixer(&mut green, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&green), [0.0, 1.0, 0.0], "纯绿应不动");
        let matrix = calibrate_primaries_matrix(&json!({"blue_sat": -50.0}));
        let white_out: [f32; 3] = [
            matrix[0].iter().sum(),
            matrix[1].iter().sum(),
            matrix[2].iter().sum(),
        ];
        assert_rgb_close_doc(white_out, [1.274, 1.275, 0.502], "蓝 sat −50 的白出");
    }

    /// 红/绿 sat −100 同理：纯红塌到 enc(0.2126) 灰、纯绿塌到 enc(0.7152) 灰
    #[test]
    fn calibrate_primaries_red_and_green_sat_minus_100_gray_their_primary() {
        let matrix = calibrate_primaries_matrix(&json!({"red_sat": -100.0}));
        let mut red = filled([1.0, 0.0, 0.0, 1.0]);
        channel_mixer(&mut red, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&red), [0.4984, 0.4984, 0.4984], "纯红应变亮度灰");
        let matrix = calibrate_primaries_matrix(&json!({"green_sat": -100.0}));
        let mut green = filled([0.0, 1.0, 0.0, 1.0]);
        channel_mixer(&mut green, matrix, [0.0; 3]);
        assert_rgb_close_doc(px(&green), [0.8625, 0.8625, 0.8625], "纯绿应变亮度灰");
    }

    /// 色相方向（sat = 0）：蓝 hue −100 ⇒ 蓝列 XYZ 色度角 ≈188.7°；
    #[test]
    fn calibrate_primaries_hue_direction_matches_lr_convention() {
        const RGB_TO_XYZ: [[f64; 3]; 3] = [
            [0.4124, 0.3576, 0.1805],
            [0.2126, 0.7152, 0.0722],
            [0.0193, 0.1192, 0.9505],
        ];
        let col_angle = |matrix: [[f32; 3]; 3], col: usize| -> f64 {
            let c = [
                matrix[0][col] as f64,
                matrix[1][col] as f64,
                matrix[2][col] as f64,
            ];
            let xyz = [
                RGB_TO_XYZ[0][0] * c[0] + RGB_TO_XYZ[0][1] * c[1] + RGB_TO_XYZ[0][2] * c[2],
                RGB_TO_XYZ[1][0] * c[0] + RGB_TO_XYZ[1][1] * c[1] + RGB_TO_XYZ[1][2] * c[2],
                RGB_TO_XYZ[2][0] * c[0] + RGB_TO_XYZ[2][1] * c[1] + RGB_TO_XYZ[2][2] * c[2],
            ];
            let sum = xyz[0] + xyz[1] + xyz[2];
            let (x, y) = (xyz[0] / sum, xyz[1] / sum);
            let degrees = libm::atan2(y - 0.3290, x - 0.3127) * 180.0 / std::f64::consts::PI;
            (degrees + 360.0) % 360.0
        };
        let blue = calibrate_primaries_matrix(&json!({"blue_hue": -100.0}));
        let angle = col_angle(blue, 2);
        assert!(
            (angle - 188.7).abs() < 2.0,
            "蓝 hue −100 的色度角应为 188.7°±2°，实测 {angle}°"
        );
        let red = calibrate_primaries_matrix(&json!({"red_hue": 25.0}));
        let angle = col_angle(red, 0);
        assert!(
            (angle - 12.8).abs() < 2.0,
            "红 hue +25 的色度角应为 12.8°±2°，实测 {angle}°"
        );
    }

    /// 黑白两 stop：输出 = Rec709 明度的灰（纯红 ⇒ 0.2126 的灰，三通道同值）。
    #[test]
    fn gradient_map_black_white_stops_reduce_to_luma() {
        let stops = [(0.0, [0.0, 0.0, 0.0]), (1.0, [1.0, 1.0, 1.0])];
        let mut buffer = filled([1.0, 0.0, 0.0, 1.0]);
        gradient_map(&mut buffer, &stops);
        let out = px(&buffer);
        assert!(
            (out[0] - 0.2126).abs() < 1e-5,
            "纯红的明度应为 0.2126，实得 {out:?}"
        );
        assert_eq!(out[0], out[1]);
        assert_eq!(out[1], out[2]);
    }

    /// 端点精确：明度 0 的像素精确命中第一个 stop 色、明度 1 的精确命中最后一个。
    #[test]
    fn gradient_map_endpoints_hit_the_stop_colours_exactly() {
        let stops = [(0.0, [0.1, 0.2, 0.3]), (1.0, [0.9, 0.8, 0.7])];
        let mut dark = filled([0.0, 0.0, 0.0, 1.0]);
        gradient_map(&mut dark, &stops);
        assert_eq!(px(&dark), [0.1, 0.2, 0.3], "黑应精确等于首色标");
        let mut bright = filled([1.0, 1.0, 1.0, 1.0]);
        gradient_map(&mut bright, &stops);
        assert_eq!(px(&bright), [0.9, 0.8, 0.7], "白应精确等于末色标");
    }

    /// 中点 stop 也精确：灰 0.5 三段色带 ⇒ 精确命中中间 stop。
    #[test]
    fn gradient_map_middle_stop_is_hit_exactly_at_its_position() {
        let stops = [
            (0.0, [0.0, 0.0, 0.0]),
            (0.5, [0.25, 0.5, 0.75]),
            (1.0, [1.0, 1.0, 1.0]),
        ];
        let mut buffer = filled([0.5, 0.5, 0.5, 1.0]);
        gradient_map(&mut buffer, &stops);
        assert_eq!(px(&buffer), [0.25, 0.5, 0.75], "明度 0.5 应命中中间色标");
    }

    /// 显示亮度（Rec.709 权重，与 `shadows_highlights` 内同一口径）。
    fn display_luma(px: [f32; 3]) -> f32 {
        0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2]
    }

    /// 相对饱和 `(max−min)/mean`（与 `shadows_highlights_preserves_chroma_ratios` 同口径）。
    fn rel_sat_of(px: [f32; 3]) -> f32 {
        let max = px[0].max(px[1]).max(px[2]);
        let min = px[0].min(px[1]).min(px[2]);
        (max - min) / ((px[0] + px[1] + px[2]) / 3.0)
    }

    /// 合成色卡像素（显示空间）：给定显示亮度与相对饱和，构造 R 高 B 低、
    fn card_pixel(luma: f32, rel_sat: f32) -> [f32; 3] {
        let p = rel_sat / 2.0;
        let m = luma / (1.0 + 0.1404 * p);
        [(1.0 + p) * m, m, (1.0 - p) * m]
    }

    /// 对单个显示空间像素跑 `shadows_highlights`，返回显示空间输出。
    fn run_sh_display(display: [f32; 3], shadows: f32, highlights: f32) -> [f32; 3] {
        let linear = [
            srgb_to_linear(display[0]),
            srgb_to_linear(display[1]),
            srgb_to_linear(display[2]),
        ];
        let mut buffer = filled([linear[0], linear[1], linear[2], 1.0]);
        shadows_highlights(&mut buffer, shadows, highlights);
        let out = px(&buffer);
        [
            linear_to_srgb(out[0]),
            linear_to_srgb(out[1]),
            linear_to_srgb(out[2]),
        ]
    }

    /// 旧亮度比回写（期 2 A2 原式，供剂量矩阵对照）：显示空间等比缩放。
    fn ratio_scaled(display: [f32; 3], shadows: f32, highlights: f32) -> [f32; 3] {
        let luma = display_luma(display);
        let shadow_weight = (1.0 - luma) * (1.0 - luma);
        let highlight_weight = luma * luma;
        let target = (luma
            + toward(shadows, shadow_weight, luma)
            + toward(highlights, highlight_weight, luma))
        .clamp(0.0, 1.0);
        if luma > 0.0 {
            let ratio = target / luma;
            [
                (display[0] * ratio).clamp(0.0, 1.0),
                (display[1] * ratio).clamp(0.0, 1.0),
                (display[2] * ratio).clamp(0.0, 1.0),
            ]
        } else {
            let mut out = display;
            for value in out.iter_mut() {
                let current = *value;
                let mut next = current + toward(shadows, shadow_weight, current);
                next += toward(highlights, highlight_weight, current);
                *value = next.clamp(0.0, 1.0);
            }
            out
        }
    }

    /// 软拐点回写（magenta-fix P6 现行式，供品红调制对照）：显示空间按
    fn soft_knee_scaled(display: [f32; 3], shadows: f32, highlights: f32) -> [f32; 3] {
        let luma = display_luma(display);
        let shadow_weight = (1.0 - luma) * (1.0 - luma);
        let highlight_weight = luma * luma;
        let target = (luma
            + toward(shadows, shadow_weight, luma)
            + toward(highlights, highlight_weight, luma))
        .clamp(0.0, 1.0);
        if luma > 0.0 {
            let ratio = target / luma;
            let gap = soft_knee_gap(ratio);
            [
                (target + (display[0] - luma) * gap).clamp(0.0, 1.0),
                (target + (display[1] - luma) * gap).clamp(0.0, 1.0),
                (target + (display[2] - luma) * gap).clamp(0.0, 1.0),
            ]
        } else {
            let mut out = display;
            for value in out.iter_mut() {
                let current = *value;
                let mut next = current + toward(shadows, shadow_weight, current);
                next += toward(highlights, highlight_weight, current);
                *value = next.clamp(0.0, 1.0);
            }
            out
        }
    }

    /// 0/0 ⇒ 恒等（任意像素）。
    #[test]
    fn shadows_highlights_zero_is_identity() {
        let mut buffer = filled([0.23, 0.61, 0.05, 1.0]);
        shadows_highlights(&mut buffer, 0.0, 0.0);
        assert_rgb_close(px(&buffer), [0.23, 0.61, 0.05], "0/0 应恒等");
    }

    /// shadows>0：白色**恰好**不动（权重为 0）、暗部被提亮；
    #[test]
    fn shadows_lift_shadows_only() {
        let mut white = filled([1.0, 1.0, 1.0, 1.0]);
        shadows_highlights(&mut white, 1.0, 0.0);
        assert_eq!(px(&white), [1.0, 1.0, 1.0], "白色在 shadows 下必须恰好不动");

        let mut dark = filled([0.1, 0.1, 0.1, 1.0]);
        shadows_highlights(&mut dark, 1.0, 0.0);
        let dark_out = px(&dark)[0];
        assert!(dark_out > 0.1, "暗部应被提亮，实得 {dark_out}");

        let mut bright = filled([0.9, 0.9, 0.9, 1.0]);
        shadows_highlights(&mut bright, 1.0, 0.0);
        let bright_lift = px(&bright)[0] - 0.9;
        assert!(
            dark_out - 0.1 > bright_lift,
            "暗部提升量（{}）应大于亮部（{bright_lift}）",
            dark_out - 0.1
        );
    }

    /// highlights<0：黑色**恰好**不动、高光被压暗。
    #[test]
    fn highlights_press_highlights_only() {
        let mut black = filled([0.0, 0.0, 0.0, 1.0]);
        shadows_highlights(&mut black, 0.0, -1.0);
        assert_eq!(
            px(&black),
            [0.0, 0.0, 0.0],
            "黑色在 highlights 下必须恰好不动"
        );

        let mut bright = filled([0.9, 0.9, 0.9, 1.0]);
        shadows_highlights(&mut bright, 0.0, -1.0);
        assert!(px(&bright)[0] < 0.9, "高光应被压暗，实得 {:?}", px(&bright));
    }

    /// **作用空间（回归）**：缓冲是线性光、本函数的数学按显示值标定 ⇒
    #[test]
    fn shadows_highlights_math_is_in_display_space() {
        let linear = srgb_to_linear(0.5);
        let mut buffer = filled([linear, linear, linear, 1.0]);
        shadows_highlights(&mut buffer, 0.6, 0.0);
        let display = linear_to_srgb(px(&buffer)[0]);
        assert!(
            (display - 0.5375).abs() <= 0.004,
            "显示值应为单次公式 0.5375，实得 {display}"
        );
    }

    /// **亮度比回写（回归，期 2 A2）**：彩色像素过 s_h 后通道比与相对饱和
    #[test]
    fn shadows_highlights_preserves_chroma_ratios() {
        let display = [0.5f32, 0.2, 0.1];
        let linear = [
            srgb_to_linear(display[0]),
            srgb_to_linear(display[1]),
            srgb_to_linear(display[2]),
        ];
        let rel_sat = |px: [f32; 3]| {
            let max = px[0].max(px[1]).max(px[2]);
            let min = px[0].min(px[1]).min(px[2]);
            (max - min) / ((px[0] + px[1] + px[2]) / 3.0)
        };
        let mut buffer = filled([linear[0], linear[1], linear[2], 1.0]);
        shadows_highlights(&mut buffer, 0.6, -0.6);
        let out = px(&buffer);
        let out_display = [
            linear_to_srgb(out[0]),
            linear_to_srgb(out[1]),
            linear_to_srgb(out[2]),
        ];
        assert!(
            (out_display[0] / out_display[2] - 5.0).abs() < 1e-3,
            "R:B 应守恒为 5，实得 {:?}",
            out_display
        );
        assert!(
            (out_display[1] / out_display[2] - 2.0).abs() < 1e-3,
            "G:B 应守恒为 2，实得 {:?}",
            out_display
        );
        assert!(
            (rel_sat(out_display) - 1.5).abs() < 1e-3,
            "相对饱和应守恒为 1.5，实得 {}（{:?}）",
            rel_sat(out_display),
            out_display
        );
        let luma = |px: [f32; 3]| 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
        assert!(
            (luma(out_display) - 0.3748).abs() < 1e-3,
            "显示亮度应提到约 0.3748，实得 {}",
            luma(out_display)
        );
    }

    /// **软拐点 gap 四档钉死（magenta-fix，设计文档 §4.3(a)）**：
    #[test]
    fn shadows_highlights_soft_knee_gap_four_grades() {
        for (ratio, expected) in [
            (1.5f32, 1.5f32),
            (2.0, 1.7917),
            (2.456, 1.9041),
            (4.429, 2.0650),
        ] {
            let got = soft_knee_gap(ratio);
            assert!(
                (got - expected).abs() < 1e-3,
                "r={ratio} 时 gap 应为 {expected}，实得 {got}"
            );
        }
    }

    /// **拐点以下逐位一致**：ratio ≤ 1.5 时 gap 恒等于 ratio（同一值返回），
    #[test]
    fn shadows_highlights_soft_knee_gap_is_identity_below_knee() {
        for ratio in [0.0f32, 0.3, 0.9, 1.0, 1.2, 1.5] {
            assert_eq!(
                soft_knee_gap(ratio),
                ratio,
                "r={ratio} ≤ 1.5 时 gap 必须恒等于 ratio"
            );
        }
    }

    /// **C¹ 连续（magenta-fix，设计文档 §2.5）**：ratio=1.5 处左导数应为 1.0
    #[test]
    fn shadows_highlights_soft_knee_is_c1_at_knee() {
        let h = 1e-3f32;
        let left = (soft_knee_gap(1.5) - soft_knee_gap(1.5 - h)) / h;
        assert!(
            (left - 1.0).abs() < 1e-4,
            "左导数应为 1.0（容差 1e-4，f32 表示误差），实得 {left}"
        );
        let right = (soft_knee_gap(1.5 + h) - soft_knee_gap(1.5)) / h;
        assert!(
            (right - 1.0).abs() < 2e-3,
            "右割线（h=1e-3）应在 1.0 附近（实得 {right}）；极限 1.0"
        );
    }

    /// **品红调制因子值（A2 后续 ③）**：t(m) 在 m ≤ 0 时恒为 1、m = M0 处恰为 0.5、
    #[test]
    fn shadows_highlights_magenta_gap_factor_values() {
        let m0 = SHADOWS_HIGHLIGHTS_MAGENTA_M0;
        for (m, expected) in [
            (-0.01f32, 1.0f32),
            (0.0, 1.0),
            (m0, 0.5),
            (2.0 * m0, 0.2),
            (10.0 * m0, 1.0 / 101.0),
        ] {
            let got = magenta_gap_factor(m);
            assert!(
                (got - expected).abs() < 1e-6,
                "t({m}) 应为 {expected}，实得 {got}"
            );
        }
    }

    /// **m ≤ 0 逐位一致（A2 后续 ③）**：红/灰像素（m ≤ 0）在 ratio > 1.5 的提亮侧，
    #[test]
    fn shadows_highlights_magenta_modulation_is_identity_for_nonpositive_m() {
        let probes = [
            [0.05f32, 0.03, 0.02],
            [0.06, 0.03, 0.02],
            [0.05, 0.05, 0.05],
            [0.10, 0.04, 0.02],
        ];
        let mut checked = 0;
        for display in probes {
            let luma = display_luma(display);
            let shadow_weight = (1.0 - luma) * (1.0 - luma);
            let target = (luma + toward(0.4, shadow_weight, luma)).clamp(0.0, 1.0);
            let ratio = target / luma;
            assert!(ratio > 1.5, "探针像素 ratio 应 > 1.5，实得 {ratio}");
            let magenta = (display[0] - display[1]).min(display[2] - display[1]);
            assert!(magenta <= 0.0, "探针像素 m 应 ≤ 0，实得 {magenta}");
            let got = run_sh_display(display, 0.4, 0.0);
            let want = soft_knee_scaled(display, 0.4, 0.0);
            for channel in 0..3 {
                assert!(
                    (got[channel] - want[channel]).abs() < 1e-5,
                    "像素 {display:?}：m≤0 时应与软拐点回写逐位一致，通道 {channel} 实得 {} 期望 {}",
                    got[channel],
                    want[channel]
                );
            }
            checked += 1;
        }
        assert!(checked > 0, "一个像素都没对照上 ⇒ 测试恒真无效");
    }

    /// **品红像素增益收回（A2 后续 ③）**：品红向像素 [0.10, 0.05, 0.09]
    #[test]
    fn shadows_highlights_magenta_pixel_lift_reduced() {
        let display = [0.10f32, 0.05, 0.09];
        let luma = display_luma(display);
        let shadow_weight = (1.0 - luma) * (1.0 - luma);
        let target = (luma + toward(0.4, shadow_weight, luma)).clamp(0.0, 1.0);
        let ratio = target / luma;
        assert!(ratio > 1.5, "探针像素 ratio 应 > 1.5，实得 {ratio}");
        let got = run_sh_display(display, 0.4, 0.0);
        let want = soft_knee_scaled(display, 0.4, 0.0);
        let spread = |px: [f32; 3]| px[0].max(px[1]).max(px[2]) - px[0].min(px[1]).min(px[2]);
        assert!(
            spread(got) < 0.6 * spread(want),
            "品红像素离差应不到对照的六成，实得 {}（对照 {}）",
            spread(got),
            spread(want)
        );
        let out_luma = display_luma(got);
        assert!(
            (out_luma - target).abs() < 1e-3,
            "输出亮度应等于 target_luma {target}，实得 {out_luma}"
        );
    }

    /// **提亮量守恒（magenta-fix §4.2 的单元层）**：ratio>R0 的暗彩像素，
    #[test]
    fn shadows_highlights_luma_conserved_above_knee() {
        let display = [0.06f32, 0.03, 0.02];
        let luma = display_luma(display);
        let shadow_weight = (1.0 - luma) * (1.0 - luma);
        let target = (luma + toward(0.4, shadow_weight, luma)).clamp(0.0, 1.0);
        let ratio = target / luma;
        assert!(ratio > 1.5, "探针像素 ratio 应 > 1.5，实得 {ratio}");
        let out = run_sh_display(display, 0.4, 0.0);
        assert!(
            out.iter().all(|v| (0.0..=1.0).contains(v)),
            "探针像素不得触顶钳制，实得 {out:?}"
        );
        let out_luma = display_luma(out);
        assert!(
            (out_luma - target).abs() < 1e-3,
            "输出亮度应等于 target_luma {target}，实得 {out_luma}"
        );
    }

    /// **shadows≤0 逐位一致（magenta-fix §4.3(a)）**：shadows≤0 时 ratio≤1，
    #[test]
    fn shadows_highlights_nonpositive_shadows_matches_main() {
        for display in [
            [0.5f32, 0.2, 0.1],
            [0.05, 0.03, 0.02],
            [0.9, 0.7, 0.5],
            [0.2, 0.2, 0.2],
        ] {
            for (shadows, highlights) in [(-0.4f32, 0.0), (-1.0, 0.0), (0.0, -0.5), (-0.2, -0.2)] {
                let got = run_sh_display(display, shadows, highlights);
                let want = ratio_scaled(display, shadows, highlights);
                for channel in 0..3 {
                    assert!(
                        (got[channel] - want[channel]).abs() < 1e-5,
                        "({shadows},{highlights}) 像素 {display:?}：shadows≤0 应与现行逐位一致，\
                         通道 {channel} 实得 {} 期望 {}",
                        got[channel],
                        want[channel]
                    );
                }
            }
        }
    }

    /// **剂量矩阵（magenta-fix §4.3(a) Q6）**：六组 (shadows, highlights)，
    #[test]
    fn shadows_highlights_dose_matrix_below_knee_matches_main() {
        let probes = [
            [0.2f32, 0.2, 0.2],
            [0.5, 0.5, 0.5],
            [0.8, 0.8, 0.8],
            [0.5, 0.2, 0.1],
            [0.05, 0.03, 0.02],
            [0.9, 0.7, 0.5],
        ];
        for (shadows, highlights) in [
            (0.2f32, 0.0),
            (0.4, -0.35),
            (0.8, 0.0),
            (-0.4, 0.0),
            (0.0, 0.5),
            (0.0, -0.5),
        ] {
            let mut checked = 0;
            for display in probes {
                let luma = display_luma(display);
                if luma == 0.0 {
                    continue;
                }
                let shadow_weight = (1.0 - luma) * (1.0 - luma);
                let highlight_weight = luma * luma;
                let target = (luma
                    + toward(shadows, shadow_weight, luma)
                    + toward(highlights, highlight_weight, luma))
                .clamp(0.0, 1.0);
                let ratio = target / luma;
                if ratio > 1.5 {
                    continue;
                }
                let got = run_sh_display(display, shadows, highlights);
                let want = ratio_scaled(display, shadows, highlights);
                for channel in 0..3 {
                    assert!(
                        (got[channel] - want[channel]).abs() < 1e-5,
                        "({shadows},{highlights}) 像素 {display:?} ratio={ratio:.4}：\
                         r≤1.5 时应与现行一致，通道 {channel} 实得 {} 期望 {}",
                        got[channel],
                        want[channel]
                    );
                }
                checked += 1;
            }
            assert!(
                checked > 0,
                "({shadows},{highlights}) 组一个像素都没对照上 ⇒ 测试恒真无效"
            );
        }
    }

    /// **判据 A（magenta-fix §4.3(b)）**：无噪合成色卡，shadows=+0.4，
    #[test]
    fn shadows_highlights_color_card_retention() {
        for (luma_in, floor) in [(0.25f32, 0.98f32), (0.10, 0.75), (0.05, 0.40)] {
            let display = card_pixel(luma_in, 0.40);
            let rel_in = rel_sat_of(display);
            assert!(
                (rel_in - 0.40).abs() < 1e-3,
                "色卡 L={luma_in} 的 rel_sat 应为 0.40，实得 {rel_in}"
            );
            let out = run_sh_display(display, 0.4, 0.0);
            let retention = rel_sat_of(out) / rel_in;
            assert!(
                retention >= floor,
                "色卡 L={luma_in} 保持率应 ≥ {floor}，实得 {retention:.4}"
            );
        }
    }

    /// **渐变带一阶差分（magenta-fix §4.3(a) Q6-1）**：L∈[0,0.35]、
    #[test]
    fn shadows_highlights_gradient_slope_has_no_hard_kink() {
        let n = 71usize;
        let mut buffer = Buffer::new(0, 0, n as u32, 1);
        let mut lumas = Vec::with_capacity(n);
        for x in 0..n {
            let luma = 0.35 * (x as f32) / ((n - 1) as f32);
            lumas.push(luma);
            let display = card_pixel(luma, 0.30);
            let linear = [
                srgb_to_linear(display[0]),
                srgb_to_linear(display[1]),
                srgb_to_linear(display[2]),
            ];
            buffer.set_pixel(x as u32, 0, [linear[0], linear[1], linear[2], 1.0]);
        }
        shadows_highlights(&mut buffer, 0.4, 0.0);
        let mut rel_sats = Vec::with_capacity(n);
        for x in 0..n {
            let p = buffer.pixel(x as u32, 0);
            let display = [
                linear_to_srgb(p[0]),
                linear_to_srgb(p[1]),
                linear_to_srgb(p[2]),
            ];
            rel_sats.push(rel_sat_of(display));
        }
        let slope = |lo: f32, hi: f32| -> f32 {
            let pts: Vec<(f32, f32)> = lumas
                .iter()
                .zip(rel_sats.iter())
                .filter(|(l, _)| **l >= lo && **l < hi)
                .map(|(l, r)| (*l, *r))
                .collect();
            assert!(pts.len() >= 3, "窗口 [{lo},{hi}) 内点太少");
            let (count, sx, sy, sxx, sxy) = pts.iter().fold(
                (0f32, 0f32, 0f32, 0f32, 0f32),
                |(count, sx, sy, sxx, sxy), (x, y)| {
                    (count + 1.0, sx + x, sy + y, sxx + x * x, sxy + x * y)
                },
            );
            (count * sxy - sx * sy) / (count * sxx - sx * sx)
        };
        let s_low = slope(0.08, 0.12);
        let s_mid = slope(0.14, 0.18);
        let s_high = slope(0.18, 0.22);
        assert!(
            s_mid > 0.1,
            "中间窗斜率应 > 0.1（硬钳制塌到 ≈0.01），实得 {s_mid:.3}（低窗 {s_low:.3}，高窗 {s_high:.3}）"
        );
        assert!(
            s_low > s_mid && s_mid > s_high,
            "斜率应连续递减（低 {s_low:.3} > 中 {s_mid:.3} > 高 {s_high:.3}），无单步塌陷"
        );
    }

    /// **luma→0 连续性（magenta-fix §4.3(a) Q6）**：luma=1e-6 的近黑彩像素
    #[test]
    fn shadows_highlights_luma_zero_continuity() {
        let near_black = run_sh_display([2e-6, 1e-6, 0.5e-6], 0.4, 0.0);
        let black = run_sh_display([0.0, 0.0, 0.0], 0.4, 0.0);
        for channel in 0..3 {
            assert!(
                (near_black[channel] - black[channel]).abs() < 1e-3,
                "近黑与纯黑输出应在 1e-3 内连续，通道 {channel}：近黑 {}，纯黑 {}",
                near_black[channel],
                black[channel]
            );
        }
        assert!(
            (black[0] - 0.2).abs() < 1e-3,
            "纯黑输出应为 0.2，实得 {}",
            black[0]
        );
    }

    fn ranges_with(index: usize, offset: [f32; 4]) -> [[f32; 4]; 9] {
        let mut ranges = [[0.0f32; 4]; 9];
        ranges[index] = offset;
        ranges
    }

    /// 全零偏移 ⇒ CMYK 往返恒等（含黑/白/灰/纯色）。
    #[test]
    fn selective_color_zero_offsets_are_identity() {
        for color in [
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            [0.5, 0.5, 0.5, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [0.13, 0.47, 0.91, 1.0],
        ] {
            let mut buffer = filled(color);
            selective_color(&mut buffer, &[[0.0; 4]; 9]);
            assert_rgb_close(
                px(&buffer),
                [color[0], color[1], color[2]],
                "全零偏移应恒等",
            );
        }
    }

    /// reds 加 cyan ⇒ 纯红的 R 被大幅吃掉；纯绿在 reds 档权重为 0 ⇒ 不动。
    #[test]
    fn selective_color_reds_cyan_affects_red_not_green() {
        let ranges = ranges_with(0, [1.0, 0.0, 0.0, 0.0]);
        let mut red = filled([1.0, 0.0, 0.0, 1.0]);
        selective_color(&mut red, &ranges);
        let out = px(&red);
        assert!(
            out[0] < 0.05,
            "纯红加满 cyan 后红通道应被吃到 ≈0.03（差值权重 0.66），实得 {out:?}"
        );
        let mut green = filled([0.0, 1.0, 0.0, 1.0]);
        selective_color(&mut green, &ranges);
        assert_eq!(px(&green), [0.0, 1.0, 0.0], "纯绿不属于 reds，必须恰好不动");
    }

    /// 色类路由（设计探针）：**显示**明度 0.4 的近灰入 neutrals——动
    #[test]
    fn selective_color_gray_routes_to_neutrals_not_whites() {
        let gray = srgb_to_linear(0.4);
        let mut via_neutrals = filled([gray, gray, gray, 1.0]);
        selective_color(&mut via_neutrals, &ranges_with(7, [0.0, 0.0, 0.0, 1.0]));
        let out = px(&via_neutrals);
        assert!(
            out.iter().all(|v| *v < 0.01),
            "显示 0.4 灰加满 neutrals 的 k 应近黑，实得 {out:?}"
        );
        for index in [6usize, 8] {
            let mut untouched = filled([gray, gray, gray, 1.0]);
            selective_color(&mut untouched, &ranges_with(index, [0.0, 0.0, 0.0, 1.0]));
            assert_eq!(
                px(&untouched),
                [gray, gray, gray],
                "显示 0.4 灰不入档 {index}（6=whites/8=blacks），必须恰好不动"
            );
        }
    }

    /// A3 Melissa 往返：矩阵对（含 HDR 与负值）往返 ≈ 恒等；白点 (1,1,1)
    #[test]
    fn selective_color_melissa_round_trip_is_identity() {
        let inverse = mat3_inverse(&SRGB_TO_PROPHOTO).expect("常量矩阵可逆");
        let white = mat3_apply(&SRGB_TO_PROPHOTO, [1.0, 1.0, 1.0]);
        for (i, v) in white.iter().enumerate() {
            assert!((v - 1.0).abs() < 0.002, "白点第 {i} 分量应 ≈1：{white:?}");
        }
        for color in [
            [0.13, 0.47, 0.91],
            [1.0, 0.0, 0.0],
            [2.0, 0.5, 0.1],
            [0.4, -0.1, 0.2],
            [0.0, 0.0, 0.0],
        ] {
            let back = melissa_decode(melissa_encode(color), &inverse);
            for (a, b) in back.iter().zip(color.iter()) {
                assert!(
                    (a - b).abs() < 2e-3,
                    "Melissa 往返应恒等：{color:?} → {back:?}"
                );
            }
        }
    }

    /// A3 路由探针：33–36° 暖黄（显示 (0.85, 0.55, 0.15)）在新口径下
    #[test]
    fn selective_color_warm_yellow_routes_mainly_to_yellows() {
        let pixel = [
            srgb_to_linear(0.85),
            srgb_to_linear(0.55),
            srgb_to_linear(0.15),
            1.0,
        ];
        let effect = |index: usize| {
            let mut buffer = filled(pixel);
            selective_color(&mut buffer, &ranges_with(index, [0.0, 0.0, -0.3, 0.0]));
            let out = melissa_encode(px(&buffer));
            let base = melissa_encode([pixel[0], pixel[1], pixel[2]]);
            (out[0] - base[0]).abs() + (out[1] - base[1]).abs() + (out[2] - base[2]).abs()
        };
        let via_yellows = effect(1);
        let via_reds = effect(0);
        assert!(
            via_yellows > 0.02 && via_yellows >= via_reds * 1.2,
            "暖黄应以 yellows 为主：yellows {via_yellows} vs reds {via_reds}"
        );
    }

    /// A3 均匀探针：显示 0.35 与 0.65 两灰（关于 0.5 对称 ⇒ neutrals
    #[test]
    fn selective_color_neutrals_offset_is_uniform_across_lightness() {
        let delta_c = |display_gray: f32| {
            let lin = srgb_to_linear(display_gray);
            let mut buffer = filled([lin, lin, lin, 1.0]);
            selective_color(&mut buffer, &ranges_with(7, [0.4, 0.0, 0.0, 0.0]));
            let before = rgb_to_cmyk(melissa_encode([lin, lin, lin]))[0];
            let after = rgb_to_cmyk(melissa_encode(px(&buffer)))[0];
            after - before
        };
        let dark = delta_c(0.35);
        let bright = delta_c(0.65);
        assert!(dark > 0.2, "位移必须非空（防安慰剂）：{dark}");
        assert!(
            (dark - bright).abs() < 0.02,
            "同 neutrals 偏移在两亮度下 Δc 应相等：{dark} vs {bright}"
        );
    }

    /// A3 参照带：同参数（reds c +0.3）在 Melissa 口径下的 Δ 应小于
    #[test]
    fn selective_color_prophoto_round_trip_damps_delta_into_reference_band() {
        let ranges = ranges_with(0, [0.3, 0.0, 0.0, 0.0]);
        let lin = [
            srgb_to_linear(0.72),
            srgb_to_linear(0.45),
            srgb_to_linear(0.32),
        ];
        let via_melissa = selective_apply_display(melissa_encode(lin), &ranges);
        let base_melissa = melissa_encode(lin);
        let delta_melissa = (via_melissa[0] - base_melissa[0]).abs()
            + (via_melissa[1] - base_melissa[1]).abs()
            + (via_melissa[2] - base_melissa[2]).abs();
        let display = [0.72, 0.45, 0.32];
        let via_srgb = selective_apply_display(display, &ranges);
        let delta_srgb = (via_srgb[0] - display[0]).abs()
            + (via_srgb[1] - display[1]).abs()
            + (via_srgb[2] - display[2]).abs();
        let ratio = delta_melissa / delta_srgb;
        assert!(
            (0.55..=0.85).contains(&ratio),
            "Melissa/sRGB 的 Δ 比值应落在参照带 [0.55, 0.85]：{ratio}（{delta_melissa} vs {delta_srgb}）"
        );
    }

    /// 白档保底（O4）：亮饱和像素的 whites 权重不再被门控精确截到零。
    #[test]
    fn selective_color_whites_floor_reaches_bright_saturated_pixels() {
        let w = selective_weights([0.95, 0.75, 0.60]);
        assert!(
            (w[6] - 0.20).abs() < 1e-6,
            "亮饱和像素的 whites 权重应被保底到 ε=0.20，实得 w[6]={}",
            w[6]
        );
        let w = selective_weights([0.85, 0.70, 0.60]);
        assert!(
            (w[6] - 0.16).abs() < 1e-6,
            "whites 0.8 的亮饱和像素 w[6] 应为 0.16，实得 {}",
            w[6]
        );
        let w = selective_weights([0.82, 0.80, 0.78]);
        assert!(
            (w[6] - 0.50).abs() < 1e-6,
            "门下像素的 whites 权重应仍为 (1−q)=0.5，实得 {}",
            w[6]
        );
    }

    /// 九档权重和恒为 1（O4 仍须保的不变量；保底多出来的权重从色相
    #[test]
    fn selective_color_weights_sum_to_one() {
        for d in [
            [0.4, 0.4, 0.4],
            [0.1, 0.08, 0.05],
            [0.95, 0.75, 0.60],
            [0.85, 0.70, 0.60],
            [0.30, 0.55, 0.90],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        ] {
            let w = selective_weights(d);
            let sum: f32 = w.iter().sum();
            assert!(
                (sum - 1.0).abs() < 1e-6,
                "九档权重和应为 1，像素 {d:?} 实得 {sum}（{w:?}）"
            );
            assert!(
                w.iter().all(|v| *v >= 0.0),
                "权重不许为负，像素 {d:?} 实得 {w:?}"
            );
        }
    }

    /// 白档保底的功能证明：whites M+ 现在能动亮饱和像素。现行门控
    #[test]
    fn selective_color_whites_magnet_moves_bright_saturated_pixel() {
        let d = [0.95, 0.75, 0.60];
        let ranges = ranges_with(6, [0.0, 1.0, 0.0, 0.0]);
        let out = selective_apply_display(d, &ranges);
        assert_ne!(out, d, "whites M+ 应动亮饱和像素，输出却逐位等于输入");
        assert!(
            out[1] < d[1],
            "whites M+（品红 +1）应压下绿通道，实得 {out:?} vs {d:?}"
        );
    }

    /// 恒等 LUT（size=2）：格点值 = 格点坐标 ⇒ 任意颜色原样返回（含中点三线性）。
    fn identity_table(size: usize) -> Vec<f32> {
        let mut table = Vec::new();
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let denom = (size - 1) as f32;
                    table.extend_from_slice(&[
                        r as f32 / denom,
                        g as f32 / denom,
                        b as f32 / denom,
                    ]);
                }
            }
        }
        table
    }

    #[test]
    fn color_lut_identity_table_is_a_fixed_point() {
        let table = identity_table(2);
        for color in [
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            [0.5, 0.5, 0.5, 1.0],
            [0.25, 0.6, 0.9, 1.0],
        ] {
            let mut buffer = filled(color);
            color_lut(&mut buffer, 2, &table);
            assert_rgb_close(
                px(&buffer),
                [color[0], color[1], color[2]],
                "恒等 LUT 应不动颜色",
            );
        }
    }

    /// 角点精确：反相 LUT 下输入纯红（格点）⇒ 精确输出该格点值 (0,1,1)。
    #[test]
    fn color_lut_corner_values_are_hit_exactly() {
        let mut table = identity_table(2);
        for value in table.iter_mut() {
            *value = 1.0 - *value;
        }
        let mut buffer = filled([1.0, 0.0, 0.0, 1.0]);
        color_lut(&mut buffer, 2, &table);
        assert_eq!(px(&buffer), [0.0, 1.0, 1.0], "角点输入应精确命中角点输出");
    }

    /// 表形状不符 ⇒ 原样返回（渲染层对坏参数不许动像素）。
    #[test]
    fn color_lut_malformed_table_leaves_pixels_untouched() {
        let mut buffer = filled([0.3, 0.4, 0.5, 1.0]);
        color_lut(&mut buffer, 2, &[0.0, 0.0, 0.0]);
        assert_rgb_close(px(&buffer), [0.3, 0.4, 0.5], "坏表不应改像素");
    }

    /// 6 个新名字都能被 apply_adjustment 认出来（返回 true），且空参数不改像素的期望：
    #[test]
    fn apply_adjustment_recognises_the_seven_new_names() {
        for name in [
            "black_and_white",
            "channel_mixer",
            "gradient_map",
            "shadows_highlights",
            "selective_color",
            "color_lut",
            "calibrate_primaries",
        ] {
            let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
            assert!(
                apply_adjustment(&mut buffer, name, &json!({}), 1.0, (4.0, 4.0)),
                "{name} 未被 apply_adjustment 识别"
            );
        }
        let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "channel_mixer",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        assert_rgb_close(px(&buffer), [0.5, 0.3, 0.1], "channel_mixer 缺省应恒等");
        let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "calibrate_primaries",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        assert_rgb_close(
            px(&buffer),
            [0.5, 0.3, 0.1],
            "calibrate_primaries 缺省应恒等",
        );
        let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "shadows_highlights",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        assert_rgb_close(
            px(&buffer),
            [0.5, 0.3, 0.1],
            "shadows_highlights 缺省应恒等",
        );
        let mut buffer = filled([0.5, 0.3, 0.1, 1.0]);
        assert!(apply_adjustment(
            &mut buffer,
            "black_and_white",
            &json!({}),
            1.0,
            (4.0, 4.0)
        ));
        let out = px(&buffer);
        assert_eq!(out[0], out[1], "black_and_white 缺省输出应为灰阶");
        assert_eq!(out[1], out[2], "black_and_white 缺省输出应为灰阶");
    }

    /// 名字往返：ALL 与 ADJUSTMENT_NAMES 恰好同长且一一对应（两张清单不许漂移）。
    #[test]
    fn adjustment_kind_names_roundtrip() {
        assert_eq!(
            AdjustmentKind::ALL.len(),
            ADJUSTMENT_NAMES.len(),
            "AdjustmentKind::ALL 与 ADJUSTMENT_NAMES 长度必须一致"
        );
        for kind in AdjustmentKind::ALL {
            assert_eq!(
                AdjustmentKind::from_name(kind.as_str()),
                Some(kind),
                "{} 的 from_name/as_str 不往返",
                kind.as_str()
            );
            assert!(
                ADJUSTMENT_NAMES.contains(&kind.as_str()),
                "{} 不在 ADJUSTMENT_NAMES 里",
                kind.as_str()
            );
        }
        assert_eq!(
            AdjustmentKind::from_name("vibrance"),
            Some(AdjustmentKind::Vibrance),
            "vibrance 必须解析为 Vibrance（此前被偷换成 Saturation）"
        );
        assert_eq!(
            AdjustmentKind::from_name("vibrance_natural"),
            Some(AdjustmentKind::Vibrance),
            "vibrance_natural 别名必须保留为 Vibrance"
        );
        assert_eq!(
            AdjustmentKind::from_name("saturation"),
            Some(AdjustmentKind::Saturation),
            "saturation 必须解析为 Saturation"
        );
        assert_eq!(AdjustmentKind::Vibrance.as_str(), "vibrance");
    }
}

#[cfg(test)]
mod photoretouch_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};

    fn gradient() -> Buffer {
        let mut buffer = Buffer::new(0, 0, 8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let v = (x * 8 + y) as f32 / 63.0;
                buffer.set_pixel(x, y, [v, 1.0 - v, v * 0.5, 1.0]);
            }
        }
        buffer
    }

    #[test]
    fn warp_identity_map_is_exact() {
        let before = gradient();
        let mut after = before.clone();
        warp_buffer(&mut after, |x, y| (x, y));
        assert_eq!(before.pixels(), after.pixels());
    }

    #[test]
    fn catmull_clamp_kills_ringing() {
        let mut buffer = Buffer::new(0, 0, 5, 5);
        buffer.set_pixel(1, 2, [2.0, 2.0, 2.0, 1.0]);
        buffer.set_pixel(2, 2, [2.0, 2.0, 2.0, 1.0]);
        let p = sample_catmull_rom(&buffer, 1.5, 2.0);
        assert!(
            p[0] <= 2.0 + 1e-6,
            "超调未被 2×2 钳制剪掉（原值 2.25）：{p:?}"
        );
        assert!(p[0] > 1.9, "应在内圈 max 附近：{p:?}");
    }

    #[test]
    fn heckbert_rectangle_is_identity() {
        let w = 8.0f32;
        let q = [[0.0, 0.0], [w, 0.0], [w, w], [0.0, w]];
        let hom = unit_square_to_quad(q).expect("矩形不应退化");
        for iy in 0..=4 {
            for ix in 0..=4 {
                let (u, v) = (ix as f32 / 4.0, iy as f32 / 4.0);
                let (sx, sy) = hom.map(u, v);
                assert!(
                    (sx - u * w).abs() < 1e-4 && (sy - v * w).abs() < 1e-4,
                    "({u},{v}) → ({sx},{sy})，期望 ({},{})",
                    u * w,
                    v * w
                );
            }
        }
    }

    #[test]
    fn heckbert_matches_independent_dlt() {
        let q = [[1.0, 0.0], [9.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let heck = unit_square_to_quad(q).expect("梯形不应退化");
        let dlt = dlt_solve(q);
        let h = [
            heck.a, heck.b, heck.c, heck.d, heck.e, heck.f, heck.g, heck.h,
        ];
        for (i, (a, b)) in h.iter().zip(dlt.iter()).enumerate() {
            assert!((a - b).abs() < 1e-3, "系数 {i} 漂移：Heckbert={a} DLT={b}");
        }
    }

    /// 测试内独立 DLT（8 参数，高斯消元；与 Heckbert 闭式是不同的算法 ✓）。
    fn dlt_solve(q: [[f32; 2]; 4]) -> [f32; 8] {
        let src = [(0.0f64, 0.0f64), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let mut m = [[0.0f64; 9]; 8];
        for (i, ((u, v), p)) in src.iter().zip(q.iter()).enumerate() {
            let (x, y) = (p[0] as f64, p[1] as f64);
            m[2 * i] = [*u, *v, 1.0, 0.0, 0.0, 0.0, -x * u, -x * v, x];
            m[2 * i + 1] = [0.0, 0.0, 0.0, *u, *v, 1.0, -y * u, -y * v, y];
        }
        for col in 0..8 {
            let mut pivot = col;
            for row in col..8 {
                if m[row][col].abs() > m[pivot][col].abs() {
                    pivot = row;
                }
            }
            m.swap(col, pivot);
            assert!(m[col][col].abs() > 1e-12, "DLT 退化");
            let pivot = m[col];
            for (row, mrow) in m.iter_mut().enumerate() {
                if row != col {
                    let f = mrow[col] / pivot[col];
                    for (cell, &p) in mrow.iter_mut().zip(pivot.iter()).skip(col) {
                        *cell -= f * p;
                    }
                }
            }
        }
        let mut out = [0.0f32; 8];
        for i in 0..8 {
            out[i] = (m[i][8] / m[i][i]) as f32;
        }
        out
    }

    #[test]
    fn convex_rejects_concave_quad() {
        let dart = [[0.0, 0.0], [4.0, 4.0], [8.0, 0.0], [4.0, 1.0]];
        assert!(!quad_is_convex(dart), "箭镞四边形应判为凹");
        let before = gradient();
        let mut after = before.clone();
        assert!(!perspective_warp(
            &mut after,
            dart,
            0.0,
            0.0,
            true,
            (8.0, 8.0)
        ));
        assert_eq!(before.pixels(), after.pixels());
        let rect = [[0.0, 0.0], [8.0, 0.0], [8.0, 8.0], [0.0, 8.0]];
        assert!(quad_is_convex(rect));
    }

    #[test]
    fn radial_distort_grid_matches_f64_reference() {
        let (k1, k2) = (0.15f64, -0.05f64);
        for iy in 0..10 {
            for ix in 0..10 {
                let (nx, ny) = (ix as f32 * 0.2 - 0.9, iy as f32 * 0.2 - 0.9);
                let (dx, dy) = radial_distort(nx, ny, k1 as f32, k2 as f32);
                let (nx64, ny64) = (nx as f64, ny as f64);
                let r2 = nx64 * nx64 + ny64 * ny64;
                let f = 1.0 + k1 * r2 + k2 * r2 * r2;
                let (ex, ey) = (nx64 * f, ny64 * f);
                assert!(
                    (dx as f64 - ex).abs() < 1e-5 && (dy as f64 - ey).abs() < 1e-5,
                    "({nx},{ny}) → ({dx},{dy})，期望 ({ex},{ey})"
                );
            }
        }
    }

    #[test]
    fn perspective_identity_quad_is_exact() {
        let before = gradient();
        let mut after = before.clone();
        let rect = [[0.0, 0.0], [8.0, 0.0], [8.0, 8.0], [0.0, 8.0]];
        assert!(perspective_warp(
            &mut after,
            rect,
            0.0,
            0.0,
            true,
            (8.0, 8.0)
        ));
        assert_eq!(before.pixels(), after.pixels());
    }

    /// 窗口图案：按**文档坐标**生成的可区分纹理（整幅与子缓冲同源 ⇒ 可逐位比 ✓）。
    fn pattern_window(ox: i64, oy: i64, w: u32, h: u32) -> Buffer {
        let mut buffer = Buffer::new(ox, oy, w, h);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = ((ox + i64::from(x)) as u32, (oy + i64::from(y)) as u32);
                buffer.set_pixel(
                    x,
                    y,
                    [
                        ((dx * 31 + dy * 17) % 251) as f32 / 251.0,
                        ((dx * 13 + dy * 29) % 241) as f32 / 241.0,
                        ((dx * 7 + dy * 11) % 233) as f32 / 233.0,
                        1.0,
                    ],
                );
            }
        }
        buffer
    }

    #[test]
    fn perspective_on_window_matches_full_frame() {
        let quad = [[0.0, 8.0], [64.0, 4.0], [64.0, 48.0], [0.0, 48.0]];
        let canvas = (64.0, 48.0);
        let mut full = pattern_window(0, 0, 64, 48);
        assert!(perspective_warp(&mut full, quad, 0.0, 0.0, true, canvas));
        let mut win = pattern_window(0, 8, 64, 40);
        assert!(perspective_warp(&mut win, quad, 0.0, 0.0, true, canvas));
        for y in 16..44u32 {
            for x in 0..64u32 {
                assert_eq!(
                    win.pixel(x, y - 8),
                    full.pixel(x, y),
                    "({x},{y}) 窗口与整幅不一致"
                );
            }
        }
    }

    #[test]
    fn perspective_identity_on_window_is_exact() {
        let canvas = (64.0, 48.0);
        let quad = [[0.0, 0.0], [64.0, 0.0], [64.0, 48.0], [0.0, 48.0]];
        let before = pattern_window(0, 16, 64, 32);
        let mut after = before.clone();
        assert!(perspective_warp(&mut after, quad, 0.0, 0.0, true, canvas));
        for y in 4..28u32 {
            for x in 0..64u32 {
                assert_eq!(
                    after.pixel(x, y),
                    before.pixel(x, y),
                    "恒等透视在窗口 ({x},{}) 不应改动",
                    y + 16
                );
            }
        }
    }

    #[test]
    fn lens_on_window_matches_full_frame() {
        let canvas = (64.0, 64.0);
        let mut full = pattern_window(0, 0, 64, 64);
        lens_correction(&mut full, 0.25, 0.0, 1.0, 1.0, 0.0, false, canvas);
        let mut win = pattern_window(0, 12, 64, 52);
        lens_correction(&mut win, 0.25, 0.0, 1.0, 1.0, 0.0, false, canvas);
        for y in 26..50u32 {
            for x in 0..64u32 {
                assert_eq!(
                    win.pixel(x, y - 12),
                    full.pixel(x, y),
                    "({x},{y}) 窗口与整幅不一致"
                );
            }
        }
    }

    #[test]
    fn adjustment_padding_covers_geometry_and_denoise() {
        let frame = (200.0, 150.0);
        let identity = AdjustmentKind::Perspective.padding(
            &serde_json::json!({"quad": [[0, 0], [200, 0], [200, 150], [0, 150]]}),
            frame,
        );
        let shifted = AdjustmentKind::Perspective.padding(
            &serde_json::json!({"quad": [[0, 20], [200, 16], [200, 150], [0, 150]]}),
            frame,
        );
        assert!(
            shifted >= 20,
            "顶边下拉 20px 的透视 padding 应 ≥ 20，实测 {shifted}"
        );
        assert!(
            shifted > identity,
            "非恒等透视的 padding 应大于恒等：{shifted} vs {identity}"
        );
        let lens_off = AdjustmentKind::Lens.padding(&serde_json::json!({"k1": 0.0}), frame);
        let lens_barrel = AdjustmentKind::Lens
            .padding(&serde_json::json!({"k1": 0.35, "auto_crop": false}), frame);
        assert!(
            lens_barrel >= 40,
            "k1=0.35 在 200×150 上角点位移 ~35+余量，padding 应 ≥ 40，实测 {lens_barrel}"
        );
        assert!(
            lens_barrel > lens_off,
            "畸变越大 padding 越大：{lens_barrel} vs {lens_off}"
        );
        let denoise_full = AdjustmentKind::Denoise.padding(
            &serde_json::json!({"luminance": 1.0, "detail": 1.0, "color": 1.0}),
            frame,
        );
        let denoise_off = AdjustmentKind::Denoise.padding(
            &serde_json::json!({"luminance": 0.0, "detail": 1.0, "color": 0.0}),
            frame,
        );
        assert_eq!(denoise_off, 0, "降噪两路都关 ⇒ 无邻域需求");
        assert!(
            denoise_full >= 18,
            "降噪满档 padding 应 ≥ 18，实测 {denoise_full}"
        );
        assert_eq!(
            AdjustmentKind::Invert.padding(&serde_json::json!({}), frame),
            0,
            "逐像素调整不需要外扩"
        );
    }

    #[test]
    fn lens_identity_params_do_nothing() {
        let before = gradient();
        let mut after = before.clone();
        lens_correction(&mut after, 0.0, 0.0, 1.0, 1.0, 0.0, true, (8.0, 8.0));
        assert_eq!(before.pixels(), after.pixels());
    }

    #[test]
    fn lens_distortion_moves_edge_pixel_outward() {
        let mut buffer = Buffer::new(0, 0, 16, 16);
        buffer.set_pixel(8, 2, [1.0, 1.0, 1.0, 1.0]);
        lens_correction(&mut buffer, 0.5, 0.0, 1.0, 1.0, 0.0, false, (16.0, 16.0));
        let p = buffer.pixel(8, 2);
        assert!(
            p[0] < 0.5,
            "桶形畸变后 (8,2) 应变暗（亮点被推向上方）：{p:?}"
        );
    }

    #[test]
    fn denoise_zero_params_is_exact_identity() {
        let before = gradient();
        let mut after = before.clone();
        denoise(&mut after, 0.0, 0.5, 0.0);
        assert_eq!(before.pixels(), after.pixels());
    }

    #[test]
    fn denoise_flat_noise_is_smoothed() {
        let mut buffer = Buffer::filled(0, 0, 32, 32, [0.5, 0.5, 0.5, 1.0]);
        buffer.set_pixel(16, 16, [0.9, 0.9, 0.9, 1.0]);
        denoise(&mut buffer, 1.0, 0.5, 0.0);
        let spike = buffer.pixel(16, 16);
        assert!(spike[0] < 0.7, "脉冲噪点应被拉向平坦值：{spike:?}");
        let flat = buffer.pixel(0, 0);
        assert!((flat[0] - 0.5).abs() < 1e-4, "平坦区不应动：{flat:?}");
    }

    #[test]
    fn denoise_preserves_step_edge() {
        let mut buffer = Buffer::new(0, 0, 8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let v = if x < 4 { 0.2 } else { 0.8 };
                buffer.set_pixel(x, y, [v, v, v, 1.0]);
            }
        }
        denoise(&mut buffer, 1.0, 0.5, 0.0);
        let (l, r) = (buffer.pixel(3, 4)[0], buffer.pixel(4, 4)[0]);
        assert!(r - l > 0.4, "台阶边应保持：左 {l} 右 {r}");
    }
}

#[cfg(test)]
mod presence_tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::color::{srgb_decode_extended, srgb_encode_extended};

    fn pattern_buffer() -> Buffer {
        let mut buffer = Buffer::new(0, 0, 16, 16);
        for y in 0..16u32 {
            for x in 0..16u32 {
                let v = ((x * 31 + y * 17) % 251) as f32 / 251.0;
                buffer.set_pixel(x, y, [v, 1.0 - v, v * 0.5, 1.0]);
            }
        }
        buffer.set_pixel(3, 3, [0.2, 0.1, 0.05, 0.5]);
        buffer
    }

    fn std_of(buffer: &Buffer, channel: usize) -> f32 {
        let values: Vec<f32> = buffer
            .pixels()
            .chunks_exact(4)
            .map(|pixel| pixel[channel])
            .collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let var = values.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / values.len() as f32;
        var.sqrt()
    }

    /// 带通能量：`mean((blur_small(I) − blur_large(I))²)`（R 通道；用方框模糊实现，
    fn band_energy(buffer: &Buffer, small: u32, large: u32) -> f32 {
        let mut lo = buffer.clone();
        box_blur(&mut lo, small, 2);
        let mut hi = buffer.clone();
        box_blur(&mut hi, large, 2);
        let mut sum = 0.0f32;
        let mut count = 0usize;
        for (a, b) in lo.pixels().chunks_exact(4).zip(hi.pixels().chunks_exact(4)) {
            let d = a[0] - b[0];
            sum += d * d;
            count += 1;
        }
        sum / count as f32
    }

    #[test]
    fn presence_zero_amount_is_exact_identity() {
        let before = pattern_buffer();
        for apply in [
            dehaze_adjustment as fn(&mut Buffer, f32),
            clarity_adjustment,
            texture_adjustment,
        ] {
            let mut after = before.clone();
            apply(&mut after, 0.0);
            assert_eq!(before.pixels(), after.pixels(), "amount=0 必须逐位恒等");
        }
        for name in ["dehaze", "clarity", "texture"] {
            for params in [serde_json::json!({"amount": 0.0}), serde_json::json!({})] {
                let mut after = before.clone();
                assert!(
                    apply_adjustment(&mut after, name, &params, 1.0, (16.0, 16.0)),
                    "{name} 应被 apply_adjustment 识别"
                );
                assert_eq!(
                    before.pixels(),
                    after.pixels(),
                    "{name} 缺省/零参数必须逐位恒等"
                );
            }
        }
    }

    #[test]
    fn presence_names_agree_in_all_four_places() {
        let cases = [
            (AdjustmentKind::Dehaze, "dehaze"),
            (AdjustmentKind::Clarity, "clarity"),
            (AdjustmentKind::Texture, "texture"),
        ];
        assert_eq!(AdjustmentKind::ALL.len(), 26);
        assert_eq!(ADJUSTMENT_NAMES.len(), 26);
        for (kind, name) in cases {
            assert_eq!(kind.as_str(), name);
            assert_eq!(
                AdjustmentKind::from_name(kind.as_str()),
                Some(kind),
                "{name} 的 from_name/as_str 必须往返"
            );
            assert!(
                ADJUSTMENT_NAMES.contains(&name),
                "{name} 必须在 ADJUSTMENT_NAMES（服务端校验名单）里"
            );
            assert!(AdjustmentKind::ALL.contains(&kind), "{name} 必须在 ALL 里");
        }
    }

    #[test]
    fn presence_padding_is_declared_and_zero_when_off() {
        let frame = (200.0, 150.0);
        let off = serde_json::json!({"amount": 0.0});
        let on = serde_json::json!({"amount": 1.0});
        for kind in [
            AdjustmentKind::Dehaze,
            AdjustmentKind::Clarity,
            AdjustmentKind::Texture,
        ] {
            assert_eq!(
                kind.padding(&off, frame),
                0,
                "{} 关时不应外扩",
                kind.as_str()
            );
            assert!(
                kind.padding(&on, frame) > 0,
                "{} 开时必须外扩",
                kind.as_str()
            );
        }
        assert!(
            AdjustmentKind::Clarity.padding(&on, frame)
                > AdjustmentKind::Texture.padding(&on, frame),
            "clarity 半径大于 texture ⇒ padding 应更大"
        );
    }

    /// 合成雾图：上部天空 = 纯雾色（大气光可估 ✓），下部场景两色块被 50% 雾混合。
    fn foggy_scene() -> Buffer {
        let air = [0.85f32, 0.88, 0.90];
        let mut buffer = Buffer::new(0, 0, 32, 16);
        for y in 0..16u32 {
            for x in 0..32u32 {
                let pixel = if y < 4 {
                    [air[0], air[1], air[2], 1.0]
                } else if x < 16 {
                    [
                        0.08 * 0.5 + air[0] * 0.5,
                        0.08 * 0.5 + air[1] * 0.5,
                        0.10 * 0.5 + air[2] * 0.5,
                        1.0,
                    ]
                } else {
                    [
                        0.60 * 0.5 + air[0] * 0.5,
                        0.25 * 0.5 + air[1] * 0.5,
                        0.20 * 0.5 + air[2] * 0.5,
                        1.0,
                    ]
                };
                buffer.set_pixel(x, y, pixel);
            }
        }
        buffer
    }

    #[test]
    fn dehaze_amount_monotonically_restores_fog_contrast() {
        let base = foggy_scene();
        let c0 = std_of(&base, 0);
        let mut previous = c0;
        for amount in [0.35f32, 0.7, 1.0] {
            let mut after = base.clone();
            dehaze_adjustment(&mut after, amount);
            let contrast = std_of(&after, 0);
            assert!(
                contrast > previous,
                "dehaze {amount} 后对比度应单调上升：{previous} → {contrast}（原始 {c0}）"
            );
            previous = contrast;
        }
        let mut hazed = base.clone();
        dehaze_adjustment(&mut hazed, -0.6);
        assert!(
            std_of(&hazed, 0) < c0,
            "dehaze 负值应加雾降对比：{} vs 原始 {c0}",
            std_of(&hazed, 0)
        );
    }

    /// 中频样本：8px 方块波（周期 16px），中间调 0.45/0.55。
    fn midband_sample() -> Buffer {
        let mut buffer = Buffer::new(0, 0, 64, 64);
        for y in 0..64u32 {
            for x in 0..64u32 {
                let v = if (x / 8) % 2 == 0 { 0.45 } else { 0.55 };
                buffer.set_pixel(x, y, [v, v, v, 1.0]);
            }
        }
        buffer
    }

    #[test]
    fn clarity_amount_monotonically_raises_midband_energy() {
        let base = midband_sample();
        let e0 = band_energy(&base, 2, 16);
        let mut previous = e0;
        for amount in [0.5f32, 1.0] {
            let mut after = base.clone();
            clarity_adjustment(&mut after, amount);
            let energy = band_energy(&after, 2, 16);
            assert!(
                energy > previous,
                "clarity {amount} 后中频能量应上升：{previous} → {energy}（原始 {e0}）"
            );
            previous = energy;
        }
        let mut softened = base.clone();
        clarity_adjustment(&mut softened, -0.8);
        assert!(
            band_energy(&softened, 2, 16) < e0,
            "clarity 负值应压中频能量：{} vs 原始 {e0}",
            band_energy(&softened, 2, 16)
        );
        let flat = Buffer::filled(0, 0, 32, 32, [0.5, 0.5, 0.5, 1.0]);
        let mut after = flat.clone();
        clarity_adjustment(&mut after, 1.0);
        assert_eq!(flat.pixels(), after.pixels(), "平坦区 clarity 不应改动");
    }

    /// 高频样本：平滑大块底 + 小幅细纹理（±0.04 的确定性hash纹理，无三角函数 ✓）。
    fn highband_sample() -> Buffer {
        let mut buffer = Buffer::new(0, 0, 64, 64);
        for y in 0..64u32 {
            for x in 0..64u32 {
                let base = if x < 32 { 0.45 } else { 0.55 };
                let grain = (((x * 7 + y * 13) % 5) as f32 - 2.0) * 0.02;
                let v = base + grain;
                buffer.set_pixel(x, y, [v, v, v, 1.0]);
            }
        }
        buffer
    }

    #[test]
    fn texture_amount_monotonically_raises_highband_energy() {
        let base = highband_sample();
        let e0 = band_energy(&base, 1, 4);
        let mut previous = e0;
        for amount in [0.5f32, 1.0] {
            let mut after = base.clone();
            texture_adjustment(&mut after, amount);
            let energy = band_energy(&after, 1, 4);
            assert!(
                energy > previous,
                "texture {amount} 后高频能量应上升：{previous} → {energy}（原始 {e0}）"
            );
            previous = energy;
        }
        let mut smoothed = base.clone();
        texture_adjustment(&mut smoothed, -0.8);
        assert!(
            band_energy(&smoothed, 1, 4) < e0,
            "texture 负值应压高频能量：{} vs 原始 {e0}",
            band_energy(&smoothed, 1, 4)
        );
        let mid0 = band_energy(&base, 2, 16);
        let mut after = base.clone();
        texture_adjustment(&mut after, 1.0);
        let high_gain = band_energy(&after, 1, 4) / e0;
        let mid_gain = band_energy(&after, 2, 16) / mid0.max(1e-9);
        assert!(
            high_gain > mid_gain,
            "texture 应更偏向高频：高频增益 {high_gain} vs 中频增益 {mid_gain}"
        );
    }

    /// 显示灰阶对（左/右两半）的 clarity 总响应（Σ|ΔY'|）。
    fn clarity_step_response(dark: f32, bright: f32) -> f32 {
        let mut buffer = Buffer::new(0, 0, 32, 16);
        for y in 0..16u32 {
            for x in 0..32u32 {
                let d = if x < 16 { dark } else { bright };
                let lin = srgb_to_linear(d);
                buffer.set_pixel(x, y, [lin, lin, lin, 1.0]);
            }
        }
        let before: Vec<f32> = buffer
            .pixels()
            .chunks_exact(4)
            .map(|p| srgb_encode_extended(p[0]))
            .collect();
        clarity_adjustment(&mut buffer, 1.0);
        buffer
            .pixels()
            .chunks_exact(4)
            .zip(before.iter())
            .map(|(p, b)| (srgb_encode_extended(p[0]) - b).abs())
            .sum()
    }

    /// A4-1 掩模中心探针：小落差（0.04 显示）灰阶对，中心在显示 0.5 的
    #[test]
    fn clarity_midtone_mask_is_centered_on_display_midgray() {
        let mid = clarity_step_response(0.48, 0.52);
        let high = clarity_step_response(0.73, 0.77);
        assert!(
            mid > high,
            "掩模中心应在显示中灰：中间对响应 {mid} 应大于高光对 {high}"
        );
    }

    /// A4-1 HDR 探针：线性 0.8（Y' ≈ 0.906）/ 2.0（Y' ≈ 1.354）灰阶对——
    #[test]
    fn clarity_responds_in_hdr_without_clamping() {
        let mut buffer = Buffer::new(0, 0, 32, 16);
        for y in 0..16u32 {
            for x in 0..32u32 {
                let v = if x < 16 { 0.8 } else { 2.0 };
                buffer.set_pixel(x, y, [v, v, v, 1.0]);
            }
        }
        let before = buffer.clone();
        clarity_adjustment(&mut buffer, 1.0);
        assert_ne!(
            before.pixel(12, 8),
            buffer.pixel(12, 8),
            "边界低侧（Y'≈0.906、掩模权重 ≈0.34）必须有响应"
        );
        let deep = buffer.pixel(28, 8);
        assert!(
            (deep[0] - 2.0).abs() < 1e-4,
            "HDR 高侧应原样保留 2.0（掩模抑制 ≠ 钳到 1.0）：{deep:?}"
        );
    }

    /// A4-1 参照能量带：平滑正弦 Y' 图案（周期 32、幅 0.2）上，生产实现
    #[test]
    fn clarity_energy_matches_gaussian_reference_within_band() {
        let (w, h) = (64u32, 64u32);
        let plane = |x: u32| 0.5 + 0.2 * libm::sinf(2.0 * std::f32::consts::PI * x as f32 / 32.0);
        let mut buffer = Buffer::new(0, 0, w, h);
        for y in 0..h {
            for x in 0..w {
                let lin = srgb_to_linear(plane(x));
                buffer.set_pixel(x, y, [lin, lin, lin, 1.0]);
            }
        }
        let mut prod = buffer.clone();
        clarity_adjustment(&mut prod, 1.0);
        let energy = |buf: &Buffer| -> f64 {
            buf.pixels()
                .chunks_exact(4)
                .enumerate()
                .map(|(i, p)| {
                    let d = srgb_encode_extended(p[0]) - plane((i as u32) % w);
                    (d * d) as f64
                })
                .sum()
        };
        let e_prod = energy(&prod);
        let sigma = 3.63f32;
        let radius = (3.0 * sigma).ceil() as i32;
        let kernel: Vec<f32> = (-radius..=radius)
            .map(|t| libm::expf(-(t as f32) * (t as f32) / (2.0 * sigma * sigma)))
            .collect();
        let ksum: f32 = kernel.iter().sum();
        let src: Vec<f32> = (0..w * h).map(|i| plane(i % w)).collect();
        let mut blurred = vec![0.0f32; (w * h) as usize];
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let mut acc = 0.0f32;
                for (ki, t) in (-radius..=radius).enumerate() {
                    let cx = (x + t).clamp(0, w as i32 - 1);
                    acc += kernel[ki] * src[(y * w as i32 + cx) as usize];
                }
                blurred[(y * w as i32 + x) as usize] = acc / ksum;
            }
        }
        let mut e_ref = 0.0f64;
        for (i, yv) in src.iter().enumerate() {
            let detail = yv - blurred[i];
            let centered = 2.0 * yv - 1.0;
            let weight = (1.0 - centered * centered).clamp(0.0, 1.0);
            let new_y = yv + detail * weight;
            let lin = srgb_to_linear(*yv) * (new_y / yv);
            let d = srgb_encode_extended(lin) - yv;
            e_ref += (d * d) as f64;
        }
        let ratio = e_prod / e_ref;
        assert!(
            (0.9..=1.1).contains(&ratio),
            "clarity ΔY' 能量与高斯参照之比应在 ±10% 内：{ratio}（prod {e_prod} vs ref {e_ref}）"
        );
    }
}

#[cfg(test)]
mod audit_lock_tests_1440 {
    use super::{denoise, FilterKind};
    use crate::buffer::Buffer;
    use serde_json::json;

    /// **relief 的邻域是 ±1**（`alpha_at(x±1, y±1)` ✓），但 padding 的 match
    #[test]
    fn relief_declares_the_neighbourhood_it_reads() {
        assert_eq!(
            FilterKind::Relief.padding(&json!({})),
            1,
            "relief 读 ±1 邻域 ⇒ padding 必须申报 1"
        );
    }

    /// **预乘不变量 `rgb ≤ alpha`**：√ 空间 YCbCr 逆变换对高色度跳变能推出 rr > 1
    #[test]
    fn denoise_keeps_premultiplied_invariant() {
        let mut buffer = Buffer::new(0, 0, 32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let color = if x < 16 {
                    [0.95, 0.05, 0.05]
                } else {
                    [0.05, 0.95, 0.95]
                };
                buffer.set_pixel(x, y, [color[0], color[1], color[2], 0.6]);
            }
        }
        denoise(&mut buffer, 0.5, 0.5, 1.0);
        for chunk in buffer.pixels().chunks_exact(4) {
            let a = chunk[3];
            for channel in 0..3 {
                assert!(
                    chunk[channel] <= a + 1e-6,
                    "预乘不变量被破：rgb={} > alpha={a}（像素 {:?}）",
                    chunk[channel],
                    chunk
                );
            }
        }
    }

    #[test]
    fn fg07_new_filters_execute_cleanly() {
        for (name, params) in [
            ("pixelate", serde_json::json!({"block_size": 4})),
            ("threshold", serde_json::json!({"level": 0.5})),
            ("high_pass", serde_json::json!({"radius": 2})),
            ("edge_detect", serde_json::json!({"strength": 1.5})),
            (
                "radial_blur",
                serde_json::json!({"strength": 0.2, "samples": 6}),
            ),
        ] {
            let mut buf = Buffer::new(0, 0, 16, 16);
            for y in 0..16 {
                for x in 0..16 {
                    let v = if x < 8 { 0.2 } else { 0.8 };
                    buf.set_pixel(x, y, [v, v * 0.5, 0.1, 1.0]);
                }
            }
            assert!(crate::filter::apply_filter(
                &mut buf,
                name,
                &params,
                1.0,
                (16.0, 16.0)
            ));
            assert!(buf.pixels().iter().all(|v| v.is_finite()));
        }
    }
}
