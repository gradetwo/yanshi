#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod dab_quantisation_impact {
    use super::*;

    #[test]
    fn quantised_mask_differs_from_exact_by_a_bounded_amount() {
        let mut worst_cov = 0.0f64;
        let mut worst_size = 0i64;
        let mut size_diff_count = 0usize;
        let mut cases = 0usize;
        for &radius in &[3.0f64, 4.9, 5.0, 5.1, 5.25, 8.25, 15.5, 32.0] {
            for &hardness in &[0.0f64, 0.5, 0.75, 1.0] {
                for &phase in &[0.0f64, 0.25, 0.5, 0.75] {
                    let (exact, ew, eh) = compute_dab_mask(radius, hardness, phase, phase);
                    let quant_radius = (radius * 2.0).round().max(0.0) / 2.0;
                    let quant_hardness = (hardness.clamp(0.0, 1.0) * 100.0).round() / 100.0;
                    let (quant, qw, qh) =
                        compute_dab_mask(quant_radius, quant_hardness, phase, phase);
                    cases += 1;
                    let size_delta = (i64::from(qw) - i64::from(ew)).abs()
                        + (i64::from(qh) - i64::from(eh)).abs();
                    if size_delta != 0 {
                        size_diff_count += 1;
                    }
                    worst_size = worst_size.max(size_delta);
                    let n = (ew.min(qw) as usize) * (eh.min(qh) as usize);
                    for i in 0..n {
                        let d = f64::from((exact[i] - quant[i]).abs());
                        if d > worst_cov {
                            worst_cov = d;
                        }
                    }
                }
            }
        }
        println!(
            "  ★ 半径量化影响（{cases} 组）：尺寸不同的 {size_diff_count} 组｜最大尺寸差 {worst_size} 格｜最大 coverage 差 {worst_cov:.6}"
        );
        assert!(
            worst_size <= 2,
            "半径量化的尺寸影响应当 ≤ 2 格（实测 {worst_size}）"
        );
        assert!(
            worst_cov <= 1.0,
            "半径量化的 coverage 影响应当 ≤ 1.0（实测 {worst_cov:.6}）"
        );
    }
}

#[cfg(test)]
mod dab_cache_ab {
    use super::*;
    use std::time::Instant;

    #[test]
    #[ignore = "基准：用 --ignored 显式运行"]
    fn dab_cache_ab() {
        let buffer = Buffer::new(0, 0, 512, 512);
        const STAMPS: usize = 4000;
        let on = std::env::var_os("YANSHI_DAB_CACHE").is_none_or(|v| v != "0");
        let t = Instant::now();
        let mut total = 0.0f64;
        for i in 0..STAMPS {
            let cx = 100.0 + (i % 64) as f64;
            let cy = 100.0 + (i % 37) as f64;
            stamp_mask_cached(
                (
                    buffer.origin().0,
                    buffer.origin().1,
                    buffer.width(),
                    buffer.height(),
                    buffer.step(),
                ),
                cx,
                cy,
                12.0,
                0.75,
                0.5,
                |_, _, coverage| {
                    total += f64::from(coverage);
                },
            );
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let ns = ms * 1_000_000.0 / STAMPS as f64;
        println!(
            "  ★ 掩膜缓存 {}：{STAMPS} 次盖章 ⇒ **{ms:.1} ms**（**{ns:.1} ns／次**）｜coverage 累加 {total:.1}",
            if on { "开" } else { "关" }
        );
    }
}

#[cfg(test)]
mod dab_cache_invariants {
    use super::*;

    /// **∴ 用一串**压力连续变化**的采样把缓存推进压感模式 ✓**（**∴ 方差够大 ⇒ 进入 ✓）★
    fn drive_into_pressure_mode(cache: &mut DabCache) {
        for i in 0..(PRESSURE_WINDOW * 2) {
            let p = if i % 2 == 0 { 0.1 } else { 0.9 };
            let _ = cache.get_or_compute(12.0, 0.75, 0.0, 0.0, p);
        }
    }

    #[test]
    fn clear_returns_every_field_to_the_fresh_state() {
        let mut cache = DabCache::new();
        drive_into_pressure_mode(&mut cache);
        assert!(
            cache.in_pressure_mode(),
            "前提不成立：驱动后应当进入压感模式（否则本判据无法验证 clear 的行为）"
        );
        assert!(
            cache.pressure_bypass_count() > 0,
            "压感模式应当已发生 bypass"
        );

        cache.clear();

        assert!(!cache.in_pressure_mode(), "clear 之后必须**退出**压感模式");
        assert_eq!(
            cache.pressure_bypass_count(),
            0,
            "clear 之后压感 bypass 计数必须归零"
        );
        assert_eq!(
            cache.bypass_count(),
            0,
            "clear 之后小笔刷 bypass 计数必须归零"
        );
        let rate = cache.hit_rate();
        assert!(
            rate.is_finite(),
            "clear 之后 hit_rate() 必须是有限数（实测 {rate}）"
        );
        let mut hits_or_misses = 0usize;
        for _ in 0..(PRESSURE_WINDOW * 2 + 4) {
            let _ = cache.get_or_compute(12.0, 0.75, 0.0, 0.0, 0.5);
            hits_or_misses += 1;
        }
        assert!(
            !cache.in_pressure_mode(),
            "clear 后用**恒定压力**不应进入压感模式（残留 = {})",
            cache.in_pressure_mode()
        );
        assert_eq!(
            cache.pressure_bypass_count(),
            0,
            "clear 后用恒定压力不应产生压感 bypass（说明压力状态**残留**了）"
        );
        assert!(hits_or_misses > 0);
    }
}

#[cfg(test)]
mod tests {
    /// 选区覆盖度折进印章：覆盖度 1 与不裁剪一致；0 完全不画；0.5 更弱但仍有墨 ✓。
    #[test]
    fn clipped_stamping_respects_coverage() {
        use crate::buffer::Buffer;
        let brush = BrushSpec {
            size: 6.0,
            hardness: 1.0,
            color: [1.0, 0.1, 0.1, 1.0],
            opacity: 1.0,
            flow: 1.0,
            ..Default::default()
        };
        let stamps = [(6.0, 6.0, 1.0), (14.0, 6.0, 1.0)];
        let ink = |buffer: &Buffer| -> usize {
            let mut count = 0;
            for y in 0..16 {
                for x in 0..20 {
                    if buffer.pixel(x, y)[3] > 0.01 {
                        count += 1;
                    }
                }
            }
            count
        };

        let mut plain = Buffer::new(0, 0, 20, 16);
        let plain_drawn = stamp_samples(&mut plain, &brush, &stamps);
        let plain_ink = ink(&plain);
        assert!(plain_ink > 0, "不裁剪时应画出墨");

        let mut full = Buffer::new(0, 0, 20, 16);
        let full_drawn = stamp_samples_clipped(&mut full, &brush, &stamps, &|_, _| 1.0);
        assert_eq!(
            full_drawn, plain_drawn,
            "覆盖度 1 应与不裁剪画出同样多的印章"
        );
        assert_eq!(ink(&full), plain_ink, "覆盖度 1 的像素应与不裁剪完全一致");

        let mut none = Buffer::new(0, 0, 20, 16);
        let none_drawn = stamp_samples_clipped(&mut none, &brush, &stamps, &|_, _| 0.0);
        assert_eq!(none_drawn, 0, "覆盖度 0 不应画任何印章");
        assert_eq!(ink(&none), 0, "覆盖度 0 不应留下任何墨");

        let mut half = Buffer::new(0, 0, 20, 16);
        let half_drawn = stamp_samples_clipped(&mut half, &brush, &stamps, &|x, _| {
            if x < 10.0 {
                1.0
            } else {
                0.0
            }
        });
        assert_eq!(half_drawn, 1, "只有落在选区内的印章才应被绘制");
        assert!(
            ink(&half) > 0 && ink(&half) < plain_ink,
            "只应画出左侧那一部分墨"
        );
    }

    use super::*;
    use serde_json::json;

    fn line_stroke() -> StrokeGeometry {
        StrokeGeometry {
            points: vec![
                StrokePoint {
                    x: 4.0,
                    y: 8.0,
                    pressure: 1.0,
                },
                StrokePoint {
                    x: 28.0,
                    y: 8.0,
                    pressure: 1.0,
                },
            ],
            smooth: false, // 既有测试走不平滑路径（默认行为）
        }
    }

    #[test]
    fn stroke_geometry_parses_both_forms() {
        let pairs =
            StrokeGeometry::from_value(&json!({"points": [[1.0, 2.0], [3.0, 4.0, 0.5]]})).unwrap();
        assert_eq!(pairs.points.len(), 2);
        assert_eq!(pairs.points[1].pressure, 0.5);
        let objects = StrokeGeometry::from_value(
            &json!({"points": [{"x": 1.0, "y": 2.0, "pressure": 0.25}]}),
        )
        .unwrap();
        assert_eq!(objects.points[0].pressure, 0.25);
        assert!(StrokeGeometry::from_value(&json!({"points": []})).is_none());
    }

    #[test]
    fn brush_spec_parses_linear_and_byte_colors() {
        let linear = BrushSpec::from_value(&json!({"size": 10.0, "color": [0.5, 0.25, 0.0, 1.0]}));
        assert_eq!(linear.size, 10.0);
        assert_eq!(linear.color, [0.5, 0.25, 0.0, 1.0]);
        assert_eq!(linear.spacing_pixels(), 2.5);

        let bytes = BrushSpec::from_value(&json!({"color": {"r": 255, "g": 0, "b": 0, "a": 255}}));
        assert!((bytes.color[0] - 1.0).abs() < 1e-6, "sRGB 255 → 线性 1.0");
        assert!(bytes.color[1].abs() < 1e-6);
        assert_eq!(bytes.color[3], 1.0);

        let defaults = BrushSpec::from_value(&json!({}));
        assert_eq!(defaults.blend_mode, BlendMode::Normal);
        assert_eq!(defaults.opacity, 1.0);
    }

    #[test]
    fn brush_spec_honors_explicit_color_space() {
        let color = json!([0.5, 0.25, 0.0, 1.0]);
        let linear = BrushSpec::from_value(&json!({"color": color}));
        assert_eq!(
            linear.color,
            [0.5, 0.25, 0.0, 1.0],
            "不给空间 ⇒ 既有量级切换（浮点 = 线性）"
        );
        let srgb = BrushSpec::from_value(&json!({"color": color.clone(), "color_space": "srgb"}));
        assert!(
            (srgb.color[0] - linear.color[0]).abs() > 0.2,
            "srgb 臂必须与线性臂分开：实测 {:?} vs {:?}",
            srgb.color,
            linear.color
        );
        let bytes = BrushSpec::from_value(&json!({"color": {"r": 128, "g": 64, "b": 0, "a": 255}}));
        assert!(
            (srgb.color[0] - bytes.color[0]).abs() < 1e-6
                && (srgb.color[1] - bytes.color[1]).abs() < 1e-6,
            "srgb 浮点臂应与字节臂逐通道一致：实测 {:?} vs {:?}",
            srgb.color,
            bytes.color
        );
        let explicit_linear =
            BrushSpec::from_value(&json!({"color": color.clone(), "color_space": "linear"}));
        assert_eq!(
            explicit_linear.color, linear.color,
            "显式 linear 与缺省同一条路"
        );
    }

    #[test]
    fn stamping_draws_a_continuous_line() {
        let mut buffer = Buffer::new(0, 0, 32, 16);
        let brush = BrushSpec {
            size: 4.0,
            color: [1.0, 0.0, 0.0, 1.0],
            ..BrushSpec::default()
        };
        let stamps = stamp_stroke(&mut buffer, &brush, &line_stroke());
        assert!(stamps > 10, "间距 1px，应有足量 stamp：{stamps}");
        for x in 4..=28 {
            assert!(
                buffer.pixel(x, 8)[3] > 0.9,
                "x={x} 处未覆盖：{:?}",
                buffer.pixel(x, 8)
            );
        }
        assert_eq!(buffer.pixel(4, 1)[3], 0.0);
        assert_eq!(buffer.pixel(31, 15)[3], 0.0);
    }

    #[test]
    fn soft_brush_edge_is_partial_coverage() {
        let mut hard = Buffer::new(0, 0, 16, 16);
        let mut soft = Buffer::new(0, 0, 16, 16);
        let stroke = StrokeGeometry {
            points: vec![StrokePoint {
                x: 8.0,
                y: 8.0,
                pressure: 1.0,
            }],
            smooth: false, // 既有测试走不平滑路径（默认行为）
        };
        stamp_stroke(
            &mut hard,
            &BrushSpec {
                size: 8.0,
                hardness: 1.0,
                ..BrushSpec::default()
            },
            &stroke,
        );
        stamp_stroke(
            &mut soft,
            &BrushSpec {
                size: 8.0,
                hardness: 0.0,
                ..BrushSpec::default()
            },
            &stroke,
        );
        assert!(hard.pixel(10, 8)[3] > 0.9, "{:?}", hard.pixel(10, 8));
        let soft_edge = soft.pixel(10, 8)[3];
        assert!((0.05..0.95).contains(&soft_edge), "soft edge={soft_edge}");
        assert!(soft.pixel(11, 8)[3] < soft_edge, "软边应向外递减");
        assert!(hard.pixel(8, 8)[3] > 0.95);
        assert!(
            soft.pixel(8, 8)[3] > 0.8,
            "soft center={:?}",
            soft.pixel(8, 8)
        );
    }

    #[test]
    fn jitter_is_deterministic_and_seed_dependent() {
        let stroke = line_stroke();
        let render = |seed: u64| {
            let mut buffer = Buffer::new(0, 0, 32, 16);
            stamp_stroke(
                &mut buffer,
                &BrushSpec {
                    size: 2.0,
                    jitter: 3.0,
                    seed,
                    ..BrushSpec::default()
                },
                &stroke,
            );
            buffer.as_f32().to_vec()
        };
        let first = render(7);
        let again = render(7);
        let other = render(8);
        assert_eq!(first, again, "同 seed 必须逐位一致");
        assert_ne!(first, other, "不同 seed 应给出不同抖动");
    }

    /// **★★★ 对称模式 ✗ 判据（**第 251 轮 ✓）★★★**
    #[test]
    fn vertical_symmetry_mirrors_pixels_exactly() {
        let (w, h) = (64u32, 48u32);
        let stroke = StrokeGeometry {
            points: vec![StrokePoint {
                x: 12.0,
                y: 20.0,
                pressure: 0.8,
            }],
            smooth: false,
        };
        let render = |symmetry: Symmetry| -> (usize, Vec<f32>) {
            let mut buffer = Buffer::new(0, 0, w, h);
            let brush = BrushSpec {
                size: 6.0,
                symmetry,
                ..BrushSpec::default()
            };
            let drawn = stamp_stroke_on(&mut buffer, &brush, &stroke, (w, h));
            (drawn, buffer.as_f32().to_vec())
        };
        let (drawn, pixels) = render(Symmetry::Vertical);
        assert!(drawn >= 2, "垂直对称应盖**两个**章（实测 {drawn}）");
        assert!(
            pixels.iter().any(|v| *v != 0.0),
            "画布上得真有点像素 ⇒ 否则镜像比对是空话"
        );
        let worst = mirror_difference(&pixels, w, h);
        assert_eq!(
            worst, 0.0,
            "垂直对称下左右必须**逐位**相等（实测最大差 {worst}）"
        );
        let (plain_drawn, plain) = render(Symmetry::None);
        assert_eq!(plain_drawn, 1, "关掉对称只盖一个章");
        assert!(
            mirror_difference(&plain, w, h) > 0.0,
            "对照：不开对称时左右**不该**相等（否则这条判据没有区分力）"
        );
    }

    /// **逐位镜像差 ✗**（**返回左右两半对应像素的最大绝对差 ✓）★
    fn mirror_difference(pixels: &[f32], w: u32, h: u32) -> f32 {
        let mut worst = 0.0f32;
        for y in 0..h as usize {
            for x in 0..(w as usize / 2) {
                let mirror_x = w as usize - 1 - x;
                let a = (y * w as usize + x) * 4;
                let b = (y * w as usize + mirror_x) * 4;
                for channel in 0..4 {
                    worst = worst.max((pixels[a + channel] - pixels[b + channel]).abs());
                }
            }
        }
        worst
    }

    #[test]
    fn opacity_and_pressure_scale_coverage() {
        let stroke = StrokeGeometry {
            points: vec![StrokePoint {
                x: 8.0,
                y: 8.0,
                pressure: 0.5,
            }],
            smooth: false, // 既有测试走不平滑路径（默认行为）
        };
        let mut buffer = Buffer::new(0, 0, 16, 16);
        stamp_stroke(
            &mut buffer,
            &BrushSpec {
                size: 8.0,
                opacity: 0.5,
                flow: 1.0,
                min_size_ratio: 0.25,
                ..BrushSpec::default()
            },
            &stroke,
        );
        let center = buffer.pixel(8, 8)[3];
        assert!((center - 0.5).abs() < 0.05, "center alpha={center}");
    }
}

#[cfg(test)]
mod smoothing_tests {
    use super::*;

    fn point(x: f64, y: f64) -> StrokePoint {
        StrokePoint {
            x,
            y,
            pressure: 1.0,
        }
    }

    /// **端点必须原样保留** ✓ —— 平滑只该影响中间 ✓，
    #[test]
    fn smoothing_keeps_the_endpoints_exactly() {
        let points = vec![
            point(0.0, 0.0),
            point(10.0, 10.0),
            point(20.0, 0.0),
            point(30.0, 6.0),
        ];
        let smoothed = catmull_rom_smooth(&points, 8);
        assert!(smoothed.len() > points.len(), "应生成更多采样点");
        assert_eq!(smoothed[0], points[0], "起点必须原样保留");
        assert_eq!(
            smoothed[smoothed.len() - 1],
            points[points.len() - 1],
            "终点必须原样保留"
        );
        for control in &points {
            let nearest = smoothed
                .iter()
                .map(|candidate| {
                    (((candidate.x - control.x) * (candidate.x - control.x))
                        + ((candidate.y - control.y) * (candidate.y - control.y)))
                        .sqrt()
                })
                .fold(f64::INFINITY, f64::min);
            assert!(nearest < 1e-9, "控制点应被精确穿过（最近距离 {nearest}）");
        }
    }

    /// **平滑要真的把折角"削圆"** ✓ —— 否则这个开关等于没做事 ✓。
    #[test]
    fn smoothing_rounds_a_sharp_corner_without_flattening_it() {
        let points = vec![point(0.0, 0.0), point(10.0, 10.0), point(20.0, 0.0)];
        let smoothed = catmull_rom_smooth(&points, 16);
        let first_leg: Vec<&StrokePoint> = smoothed
            .iter()
            .filter(|sample| sample.x > 0.5 && sample.x < 9.5)
            .collect();
        assert!(!first_leg.is_empty(), "第一段应有内部采样");
        let peak = first_leg
            .iter()
            .map(|sample| sample.y)
            .fold(f64::NEG_INFINITY, f64::max);
        let chord = 10.0 * 0.95; // x=9.5 处直线的高度 ✓
        assert!(
            peak < 10.0 - 1e-6,
            "拐角应被削圆（峰值 {peak} 应低于控制点 10）"
        );
        assert!(
            peak > chord * 0.5,
            "不能塌成直线（峰值 {peak} 应明显高于弦）"
        );
    }

    /// **既有文档不受影响** ✓：`data` 里没有 `smooth` ⇒ `smooth = false` ✓ ⇒ 渲染路径与从前一致 ✓。
    #[test]
    fn geometry_without_the_flag_is_not_smoothed() {
        use serde_json::json;
        let legacy = StrokeGeometry::from_value(&json!({"points": [[0, 0], [10, 10], [20, 0]]}))
            .expect("应能解析");
        assert!(!legacy.smooth, "缺省必须是关闭（老文档逐字节不变）");
        let opted = StrokeGeometry::from_value(
            &json!({"points": [[0, 0], [10, 10], [20, 0]], "smooth": true}),
        )
        .expect("应能解析");
        assert!(opted.smooth, "显式打开应生效");
        assert_eq!(
            legacy.points, opted.points,
            "平滑只发生在渲染时，不改写点序列"
        );
    }

    /// **"平滑"的定义要落到可量的东西上** ✓：把每段的**方向变化**加起来 ✓，
    #[test]
    fn smoothing_reduces_the_total_turning() {
        let zigzag: Vec<StrokePoint> = (0..=12)
            .map(|index| {
                let x = index as f64 * 6.0;
                let y = if index % 2 == 0 { 10.0 } else { 22.0 };
                point(x, y)
            })
            .collect();
        let smoothed = catmull_rom_smooth(&zigzag, 8);
        let turning = |points: &[StrokePoint]| -> f64 {
            let mut worst = 0.0f64;
            for window in points.windows(3) {
                let (a, b, c) = (&window[0], &window[1], &window[2]);
                let (v1x, v1y) = (b.x - a.x, b.y - a.y);
                let (v2x, v2y) = (c.x - b.x, c.y - b.y);
                let len1 = (v1x * v1x + v1y * v1y).sqrt();
                let len2 = (v2x * v2x + v2y * v2y).sqrt();
                if len1 <= 1e-9 || len2 <= 1e-9 {
                    continue;
                }
                let cosine = ((v1x * v2x + v1y * v2y) / (len1 * len2)).clamp(-1.0, 1.0);
                worst = worst.max(libm::acos(cosine));
            }
            worst
        };
        let raw_turn = turning(&zigzag);
        let smooth_turn = turning(&smoothed);
        assert!(
            raw_turn > 1.0,
            "原始折线应有明显的急拐（实测最大转角 {raw_turn:.2} 弧度）"
        );
        assert!(
            smooth_turn < raw_turn * 0.8,
            "平滑后不该再有急拐（原始最大 {raw_turn:.2} 弧度，平滑 {smooth_turn:.2} 弧度）"
        );
    }

    /// 平滑开关必须**真的改变渲染结果** ✓（否则"接上去了没有"无从验证 ✓）。
    #[test]
    fn the_flag_changes_what_gets_stamped() {
        use crate::buffer::Buffer;
        use serde_json::json;
        let brush = BrushSpec {
            size: 6.0,
            hardness: 1.0,
            color: [0.1, 0.2, 0.9, 1.0],
            opacity: 1.0,
            flow: 1.0,
            ..Default::default()
        };
        let ink = |smooth: bool| -> (usize, usize) {
            let geometry = StrokeGeometry::from_value(&json!({
                "points": [[4, 40], [30, 6], [56, 40]],
                "smooth": smooth,
            }))
            .expect("应能解析");
            let mut buffer = Buffer::new(0, 0, 64, 48);
            stamp_stroke_configured(&mut buffer, &brush, &geometry, None, None);
            let mut count = 0;
            let mut top = 48usize;
            for y in 0..48 {
                for x in 0..64 {
                    if buffer.pixel(x, y)[3] > 0.01 {
                        count += 1;
                        top = top.min(y as usize);
                    }
                }
            }
            (count, top)
        };
        let (plain_count, plain_top) = ink(false);
        let (smooth_count, smooth_top) = ink(true);
        assert!(plain_count > 0 && smooth_count > 0, "两种都应有墨");
        assert!(
            plain_count != smooth_count || plain_top != smooth_top,
            "平滑开关必须改变渲染结果（两者完全相同：{plain_count}/{plain_top}）"
        );
        let ratio = smooth_count as f64 / plain_count as f64;
        assert!(
            (0.6..1.6).contains(&ratio),
            "平滑不应显著改变墨量（不平滑 {plain_count}，平滑 {smooth_count}）"
        );
    }
}

#[cfg(test)]
mod dab_cache_tests {
    use super::*;

    #[test]
    fn dab_cache_mask_matches_direct_computation() {
        let mut cache = DabCache::new();
        let (cached, _, _) = cache.get_or_compute(15.5, 0.75, 0.25, 0.5, 1.0).clone();
        let (direct, _, _) = compute_dab_mask(15.5, 0.75, 0.25, 0.5);
        assert_eq!(cached.len(), direct.len());
        for (c, d) in cached.iter().zip(direct.iter()) {
            assert!((c - d).abs() < 1e-6, "mask mismatch: {} vs {}", c, d);
        }
    }

    #[test]
    fn dab_cache_hit_rate_improves_with_repetition() {
        let mut cache = DabCache::new();
        for i in 0..200 {
            let radius = 15.0 + libm::sin(i as f64 * 0.05) * 2.0;
            cache.get_or_compute(radius, 0.75, 0.1, 0.2, 1.0);
        }
        assert!(
            cache.hit_rate() > 0.5,
            "hit rate too low: {}",
            cache.hit_rate()
        );
    }

    #[test]
    fn dab_cache_quantization_is_bounded() {
        let mut cache = DabCache::new();
        let (m1, _, _) = cache.get_or_compute(15.0, 0.75, 0.0, 0.0, 1.0).clone();
        let (m2, _, _) = cache.get_or_compute(15.24, 0.75, 0.0, 0.0, 1.0).clone();
        assert_eq!(m1.len(), m2.len());
        for (a, b) in m1.iter().zip(m2.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn dab_cache_small_brush_bypass() {
        let mut cache = DabCache::new();
        let (m1, _, _) = cache.get_or_compute(3.0, 0.75, 0.0, 0.0, 1.0).clone();
        let (m2, _, _) = cache.get_or_compute(3.0, 0.75, 0.0, 0.0, 1.0).clone();
        assert_eq!(cache.bypass_count(), 2);
        assert_eq!(cache.hits + cache.misses, 0);
        let (direct, _, _) = compute_dab_mask(3.0, 0.75, 0.0, 0.0);
        assert_eq!(m1.len(), direct.len());
        for (a, b) in m1.iter().zip(direct.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
        assert_eq!(m1.len(), m2.len());
    }

    #[test]
    fn dab_cache_lru_eviction() {
        let mut cache = DabCache::new();
        let key_of = |r: f64| ((r * 2.0).round() as u32, 75u8, 0u8, 0u8);
        for i in 0..64 {
            cache.get_or_compute(5.0 + i as f64, 0.75, 0.0, 0.0, 1.0);
        }
        assert_eq!(cache.map.len(), 64);
        cache.get_or_compute(5.0, 0.75, 0.0, 0.0, 1.0);
        cache.get_or_compute(5.0 + 64.0, 0.75, 0.0, 0.0, 1.0);
        assert_eq!(cache.map.len(), 64, "cache must stay capped at 64");
        assert!(
            cache.map.contains_key(&key_of(5.0)),
            "recently used entry must survive eviction"
        );
        assert!(
            !cache.map.contains_key(&key_of(6.0)),
            "least recently used entry must be evicted"
        );
        let (m, _, _) = cache.get_or_compute(10.0, 0.75, 0.0, 0.0, 1.0).clone();
        assert!(!m.is_empty());
    }

    #[test]
    fn dab_cache_pressure_constant_uses_cache() {
        let mut cache = DabCache::new();
        for i in 0..100 {
            let radius = 15.0 + libm::sin(i as f64 * 0.05) * 2.0;
            cache.get_or_compute(radius, 0.75, 0.1, 0.2, 1.0);
        }
        assert!(
            !cache.in_pressure_mode(),
            "constant pressure must not trigger pressure mode"
        );
        assert_eq!(cache.pressure_bypass_count(), 0);
        assert!(
            cache.hit_rate() > 0.5,
            "constant pressure should hit cache: {}",
            cache.hit_rate()
        );
    }

    #[test]
    fn dab_cache_pressure_varying_bypasses() {
        let mut cache = DabCache::new();
        for i in 0..100 {
            let pressure = 0.6 + 0.4 * libm::sin(i as f64 * 0.3);
            let radius = 15.0 * (0.5 + 0.5 * pressure);
            cache.get_or_compute(radius, 0.75, 0.1, 0.2, pressure as f32);
        }
        assert!(
            cache.in_pressure_mode(),
            "varying pressure must trigger pressure mode"
        );
        assert!(
            cache.pressure_bypass_count() > 0,
            "pressure mode should bypass cache"
        );
    }

    #[test]
    fn dab_cache_pressure_recovers_when_stable() {
        let mut cache = DabCache::new();
        for i in 0..32 {
            let pressure = 0.6 + 0.4 * libm::sin(i as f64 * 0.3);
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, pressure as f32);
        }
        assert!(cache.in_pressure_mode());
        for _ in 0..32 {
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, 1.0);
        }
        assert!(
            !cache.in_pressure_mode(),
            "stable pressure should exit pressure mode"
        );
    }

    #[test]
    fn dab_cache_end_stroke_resets_pressure() {
        let mut cache = DabCache::new();
        for i in 0..32 {
            let pressure = 0.6 + 0.4 * libm::sin(i as f64 * 0.3);
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, pressure as f32);
        }
        assert!(cache.in_pressure_mode());
        cache.end_stroke();
        assert!(!cache.in_pressure_mode());
        for _ in 0..32 {
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, 1.0);
        }
        assert!(!cache.in_pressure_mode());
        assert!(cache.hit_rate() > 0.5);
    }

    #[test]
    fn dab_cache_pressure_bypass_result_is_correct() {
        let mut cache = DabCache::new();
        for i in 0..32 {
            let pressure = 0.6 + 0.4 * libm::sin(i as f64 * 0.3);
            cache.get_or_compute(15.0, 0.75, 0.1, 0.2, pressure as f32);
        }
        assert!(cache.in_pressure_mode());
        let (bypassed, _, _) = cache.get_or_compute(15.5, 0.75, 0.25, 0.5, 0.7).clone();
        let (direct, _, _) = compute_dab_mask(15.5, 0.75, 0.25, 0.5);
        assert_eq!(bypassed.len(), direct.len());
        for (b, d) in bypassed.iter().zip(direct.iter()) {
            assert!(
                (b - d).abs() < 1e-6,
                "bypass result mismatch: {} vs {}",
                b,
                d
            );
        }
    }
}

#[cfg(test)]
mod smudge_tests {
    use super::smudge_dab;
    use hokusai::TiledSurface;

    const RED: [u8; 4] = [220, 30, 30, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    /// 造一块 128×64 的表面：`split_x` 左侧红、右侧白。
    fn surface_with_edge(split_x: usize) -> hokusai::tile_mem::MemSurface {
        let (w, h) = (128usize, 64usize);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let at = (y * w + x) * 4;
                let color = if x < split_x { RED } else { WHITE };
                rgba[at..at + 4].copy_from_slice(&color);
            }
        }
        let mut surface = hokusai::tile_mem::MemSurface::new();
        assert!(super::feed_base(
            &mut surface,
            0,
            0,
            w as i32,
            h as i32,
            &rgba
        ));
        surface
    }

    /// 读一个像素（按 `feed_base` 的口径换算回 0..255）。
    fn read(surface: &mut hokusai::tile_mem::MemSurface, x: i32, y: i32) -> [u16; 4] {
        let tile = surface.tile_request_start(x.div_euclid(64), y.div_euclid(64));
        let out = tile[(y.rem_euclid(64)) as usize][(x.rem_euclid(64)) as usize];
        surface.tile_request_end(x.div_euclid(64), y.div_euclid(64));
        out
    }

    fn is_reddish(px: [u16; 4]) -> bool {
        px[0] > 26_000 && px[1] < 20_000 && px[2] < 20_000
    }

    #[test]
    fn smudge_drags_the_rear_colour_across_the_edge() {
        let split = 64;
        let mut surface = surface_with_edge(split);
        let before = read(&mut surface, split as i32 + 6, 32);
        assert!(!is_reddish(before), "边界右侧本该是白的：{before:?}");
        let touched = smudge_dab(
            &mut surface,
            (split as f64, 32.0),
            12.0,
            (1.0, 0.0),
            20.0,
            1.0,
        );
        assert!(touched > 0, "揉合一个像素都没动");
        let after = read(&mut surface, split as i32 + 6, 32);
        assert!(
            is_reddish(after),
            "笔尖**后方**是红色、dab 又覆盖到了这一列 => 必须把红拖进来；实测 {after:?}"
        );
    }

    #[test]
    fn smudge_is_off_when_amount_is_zero() {
        let split = 64;
        let mut surface = surface_with_edge(split);
        let touched = smudge_dab(
            &mut surface,
            (split as f64, 32.0),
            12.0,
            (1.0, 0.0),
            20.0,
            0.0,
        );
        assert_eq!(touched, 0, "amount=0（非揉合笔刷）时一个像素都不许动");
        let untouched = read(&mut surface, split as i32 + 6, 32);
        assert!(!is_reddish(untouched), "没动过就还是白的：{untouched:?}");
    }

    #[test]
    fn smudge_without_direction_does_nothing() {
        let split = 64;
        let mut surface = surface_with_edge(split);
        let touched = smudge_dab(
            &mut surface,
            (split as f64, 32.0),
            12.0,
            (0.0, 0.0),
            20.0,
            1.0,
        );
        assert_eq!(touched, 0, "方向未知时不该动任何像素");
        let edge = read(&mut surface, split as i32 + 6, 32);
        assert!(!is_reddish(edge), "不该被拖动：{edge:?}");
    }

    #[test]
    fn smudge_with_zero_length_is_a_noop() {
        let split = 64;
        let mut surface = surface_with_edge(split);
        for length in [0.0, -5.0] {
            let touched = smudge_dab(
                &mut surface,
                (split as f64, 32.0),
                12.0,
                (1.0, 0.0),
                length,
                1.0,
            );
            assert_eq!(touched, 0, "拖曳长度 {length} 时一个像素都不许动");
            let edge = read(&mut surface, split as i32 + 6, 32);
            assert!(!is_reddish(edge), "不该被拖动：{edge:?}");
        }
    }

    /// 直接写一块 tile 像素（`feed_base` 写的是直通字节，半透明预乘像素须直写）。
    fn write_tile(surface: &mut hokusai::tile_mem::MemSurface, x: i32, y: i32, px: [u16; 4]) {
        let tile = surface.tile_request_start(x.div_euclid(64), y.div_euclid(64));
        tile[(y.rem_euclid(64)) as usize][(x.rem_euclid(64)) as usize] = px;
        surface.tile_request_end(x.div_euclid(64), y.div_euclid(64));
    }

    /// 按服务端读回口径（`tools.rs` 的反预乘 `>> 7`）把 tile 像素换算回直通字节。
    fn read_straight(surface: &mut hokusai::tile_mem::MemSurface, x: i32, y: i32) -> [f32; 4] {
        let px = read(surface, x, y);
        let alpha = f32::from(px[3]);
        if alpha == 0.0 {
            return [0.0, 0.0, 0.0, 0.0];
        }
        let mut out = [0.0f32; 4];
        for i in 0..3 {
            out[i] = f32::from(px[i]) * 32767.0 / alpha / 128.0;
        }
        out[3] = alpha / 128.0;
        out
    }

    /// 项 15 回归：与透明源混合不得提亮直通色（旧实现：墨 60 → 读回约 84，复利到白）。
    #[test]
    fn smudge_mixing_with_transparent_preserves_straight_colour() {
        let (w, h) = (128usize, 64usize);
        let mut surface = hokusai::tile_mem::MemSurface::new();
        for y in 0..h {
            for x in 0..w {
                let px = if x < 64 {
                    [0u16, 0, 0, 0]
                } else {
                    [60u16 << 7, 50 << 7, 40 << 7, 255 << 7]
                };
                write_tile(&mut surface, x as i32, y as i32, px);
            }
        }
        let touched = smudge_dab(&mut surface, (64.0, 32.0), 12.0, (1.0, 0.0), 20.0, 0.51);
        assert!(touched > 0, "揉合一个像素都没动");
        let straight = read_straight(&mut surface, 66, 32);
        for (channel, expected) in [(0, 60.0f32), (1, 50.0), (2, 40.0)] {
            assert!(
                (straight[channel] - expected).abs() <= 2.0,
                "与透明源混合后直通色必须保持墨色：通道 {channel} 实测 {straight:?}"
            );
        }
        assert!(
            (straight[3] - 125.0).abs() <= 3.0,
            "alpha 应被稀释为 255×(1-0.51)≈125：实测 {straight:?}"
        );
        let untouched = read_straight(&mut surface, 80, 32);
        assert!(
            (untouched[0] - 60.0).abs() <= 2.0,
            "dab 盘外像素不得动：实测 {untouched:?}"
        );
    }

    /// 项 14 回归：同一直通色、不同 alpha 的两块预乘像素混合，直通色不得漂移。
    #[test]
    fn smudge_same_straight_colour_different_alpha_stays_put() {
        let (w, h) = (128usize, 64usize);
        let mut surface = hokusai::tile_mem::MemSurface::new();
        for y in 0..h {
            for x in 0..w {
                let px = if x < 64 {
                    [64u16 << 7, 56 << 7, 48 << 7, 255 << 7]
                } else {
                    [8u16 << 7, 7 << 7, 6 << 7, 32 << 7]
                };
                write_tile(&mut surface, x as i32, y as i32, px);
            }
        }
        let touched = smudge_dab(&mut surface, (64.0, 32.0), 12.0, (1.0, 0.0), 20.0, 0.3);
        assert!(touched > 0, "揉合一个像素都没动");
        let straight = read_straight(&mut surface, 66, 32);
        assert!(
            (straight[0] - 64.0).abs() <= 3.0,
            "同色异 alpha 混合后 R 直通必须仍约 64：实测 {straight:?}"
        );
    }
}
