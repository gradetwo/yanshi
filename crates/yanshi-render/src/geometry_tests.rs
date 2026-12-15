#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod cursor_tests {
    use super::*;

    /// 变间距采样在 scale 恒 1 时必须与等间距采样逐点相同（回归锁）。
    #[test]
    fn variable_spacing_with_unit_scale_matches_dashed_line() {
        let points: Vec<(f64, f64, f64)> = (0..8)
            .map(|i| (i as f64 * 11.0, (i as f64 * 3.0).min(20.0), 1.0))
            .collect();
        let plain = dashed_line(&points, 3.25, None);
        let variable = dashed_line_variable(&points, 3.25, None, &|_| 1.0);
        assert_eq!(plain, variable);
    }

    /// scale 恒 0.5 ⇒ 步长减半 ⇒ stamp 更多（结构量断言，不数像素）。
    #[test]
    fn variable_spacing_with_half_scale_densifies() {
        let points = vec![(0.0, 0.0, 1.0), (100.0, 0.0, 1.0)];
        let plain = dashed_line(&points, 10.0, None);
        let dense = dashed_line_variable(&points, 10.0, None, &|_| 0.5);
        assert!(
            dense.len() > plain.len(),
            "半步长应更密（{} vs {}）",
            dense.len(),
            plain.len()
        );
    }

    /// 13.3 的关键不变量：携带游标逐段采样，必须与一次性整段采样**逐点相同**。
    #[test]
    fn incremental_sampling_matches_single_shot_exactly() {
        let points: Vec<(f64, f64, f64)> = (0..12)
            .map(|i| {
                (
                    10.0 + i as f64 * 7.3,
                    20.0 + libm::sin(i as f64 * 1.7) * 9.0,
                    1.0,
                )
            })
            .collect();
        let spacing = 1.7;
        let one_shot = dashed_line(&points, spacing, None);

        let mut cursor = StrokeCursor::start(spacing);
        let mut incremental = Vec::new();
        for count in 1..=points.len() {
            incremental.extend(dashed_line_from(&points[..count], None, &mut cursor));
        }

        assert_eq!(
            incremental.len(),
            one_shot.len(),
            "逐段与一次性产出的 stamp 数必须相同"
        );
        for (index, (a, b)) in incremental.iter().zip(one_shot.iter()).enumerate() {
            assert!(
                (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9,
                "第 {index} 个 stamp 位置不同：{a:?} vs {b:?}"
            );
        }
    }

    #[test]
    fn cursor_keeps_dash_phase_across_frames() {
        let points: Vec<(f64, f64, f64)> = (0..8).map(|i| (i as f64 * 5.0, 0.0, 1.0)).collect();
        let spacing = 1.0;
        let dashed = dashed_line(&points, spacing, Some(3.0));
        let mut cursor = StrokeCursor::start(spacing);
        let mut incremental = Vec::new();
        for count in 2..=points.len() {
            incremental.extend(dashed_line_from(&points[..count], Some(3.0), &mut cursor));
        }
        assert_eq!(incremental.len(), dashed.len(), "虚线相位也必须连续");
        for (a, b) in incremental.iter().zip(dashed.iter()) {
            assert!((a.0 - b.0).abs() < 1e-9, "{a:?} vs {b:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_coverage_is_analytic() {
        let coverage = rect_coverage(Bbox::new(1.0, 1.0, 2.0, 2.0));
        assert_eq!((coverage.width, coverage.height), (2, 2));
        for value in &coverage.data {
            assert!((value - 1.0).abs() < 1e-6);
        }

        let half = rect_coverage(Bbox::new(0.5, 0.0, 1.0, 1.0));
        assert_eq!(half.at(0, 0), 0.5);
        assert_eq!(half.at(1, 0), 0.5);
    }

    #[test]
    fn rect_coverage_clips_outside_pixels() {
        let coverage = rect_coverage(Bbox::new(-0.25, -0.25, 0.5, 0.5));
        assert_eq!((coverage.width, coverage.height), (2, 2));
        let total: f32 = coverage.data.iter().sum();
        assert!((total - 0.25).abs() < 1e-6, "total={total}");
        for value in &coverage.data {
            assert!((value - 0.0625).abs() < 1e-6);
        }
        assert_eq!(rect_coverage(Bbox::new(0.0, 0.0, 0.0, 5.0)).width, 0);
    }

    #[test]
    fn ellipse_coverage_is_centered_and_normalized() {
        let coverage = ellipse_coverage(Bbox::new(0.0, 0.0, 8.0, 8.0), DEFAULT_SUPERSAMPLE);
        assert_eq!((coverage.width, coverage.height), (8, 8));
        assert!(coverage.at(4, 4) > 0.9);
        assert_eq!(coverage.at(0, 0), 0.0);
        assert_eq!(coverage.at(7, 7), 0.0);
        let total: f32 = coverage.data.iter().sum();
        assert!((total - 50.27).abs() < 1.5, "total={total}");
    }

    #[test]
    fn polygon_coverage_matches_area() {
        let triangle = [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)];
        let coverage = polygon_coverage(&triangle, DEFAULT_SUPERSAMPLE);
        let total: f32 = coverage.data.iter().sum();
        assert!((total - 50.0).abs() < 1.5, "total={total}");
        assert_eq!(polygon_coverage(&[(0.0, 0.0), (1.0, 1.0)], 4).width, 0);
    }

    #[test]
    fn polygon_hole_is_produced_by_subtracting_inner_shape() {
        let outer = polygon_coverage(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], 4);
        let inner = polygon_coverage(&[(3.0, 3.0), (7.0, 3.0), (7.0, 7.0), (3.0, 7.0)], 4);
        assert_eq!(outer.at_doc(1.0, 1.0), 1.0, "外框内");
        assert_eq!(outer.at_doc(5.0, 5.0), 1.0, "外框内（中心）");
        assert_eq!(inner.at_doc(5.0, 5.0), 1.0, "内框覆盖中心");
        assert_eq!(inner.at_doc(1.0, 1.0), 0.0, "内框之外");
        assert_eq!(outer.at_doc(1.0, 1.0) - inner.at_doc(1.0, 1.0), 1.0);
        assert_eq!(outer.at_doc(5.0, 5.0) - inner.at_doc(5.0, 5.0), 0.0);
    }

    #[test]
    fn stamp_spacing_is_uniform() {
        let stamps = dashed_line(&[(0.0, 0.0, 1.0), (10.0, 0.0, 0.0)], 2.0, None);
        assert_eq!(stamps.len(), 6);
        assert_eq!(stamps[0], (0.0, 0.0, 1.0));
        assert!((stamps[1].0 - 2.0).abs() < 1e-6);
        assert!((stamps.last().unwrap().0 - 10.0).abs() < 1e-6);
        assert!((stamps[1].2 - 0.8).abs() < 1e-6, "压力线性插值");
    }

    #[test]
    fn dash_pattern_skips_segments() {
        let stamps = dashed_line(&[(0.0, 0.0, 1.0), (12.0, 0.0, 1.0)], 1.0, Some(2.0));
        assert!(!stamps.is_empty());
        assert!(stamps.len() < 13, "虚线应少于实线 stamp 数");
    }

    #[test]
    fn rings_coverage_single_ring_matches_polygon_bitwise() {
        let ring: Vec<(f64, f64)> = vec![(2.5, 1.5), (30.25, 4.75), (25.5, 28.5), (6.0, 22.25)];
        let clip = Bbox::new(0.0, 0.0, 40.0, 35.0);
        let old = polygon_coverage_clipped(&ring, 4, &clip);
        let new = rings_coverage_clipped(&[&ring[..]], 4, &clip, crate::path::FillRule::EvenOdd);
        assert_eq!((old.width, old.height), (new.width, new.height));
        assert_eq!(old.data.len(), new.data.len());
        for (a, b) in old.data.iter().zip(new.data.iter()) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
    }

    #[test]
    fn rings_coverage_fill_rules_on_nested_squares() {
        let outer: Vec<(f64, f64)> = vec![(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)];
        let inner: Vec<(f64, f64)> = vec![(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0)];
        let inner_rev: Vec<(f64, f64)> =
            vec![(10.0, 10.0), (10.0, 30.0), (30.0, 30.0), (30.0, 10.0)];
        let clip = Bbox::new(0.0, 0.0, 40.0, 40.0);
        let eo = rings_coverage_clipped(
            &[&outer[..], &inner[..]],
            4,
            &clip,
            crate::path::FillRule::EvenOdd,
        );
        let nz = rings_coverage_clipped(
            &[&outer[..], &inner[..]],
            4,
            &clip,
            crate::path::FillRule::NonZero,
        );
        assert_eq!(eo.at_doc(20.0, 20.0), 0.0, "evenodd 同向嵌套中心应挖洞");
        assert_eq!(nz.at_doc(20.0, 20.0), 1.0, "nonzero 同向嵌套中心应叠加");
        assert_eq!(eo.at_doc(5.0, 5.0), 1.0);
        assert_eq!(nz.at_doc(5.0, 5.0), 1.0);
        let nz_rev = rings_coverage_clipped(
            &[&outer[..], &inner_rev[..]],
            4,
            &clip,
            crate::path::FillRule::NonZero,
        );
        assert_eq!(nz_rev.at_doc(20.0, 20.0), 0.0, "nonzero 反向嵌套中心应抵消");
        let total_eo: f32 = eo.data.iter().sum();
        assert!(
            (total_eo - 1200.0).abs() < 20.0,
            "环形覆盖总量异常：{total_eo}"
        );
        let total_nz: f32 = nz.data.iter().sum();
        assert!(
            (total_nz - 1600.0).abs() < 20.0,
            "nonzero 叠加总量异常：{total_nz}"
        );
    }
}

#[cfg(test)]
mod feather_blur_tests {
    use super::box_blur_2d;

    /// **32×32 画布 + 中心 12×12 方块**（x,y ∈ 10..22）✓ ⇒ **四周留 10 像素** ✓，
    fn block_on_canvas() -> (Vec<f32>, usize, usize) {
        let (w, h) = (32usize, 32usize);
        let mut data = vec![0.0f32; w * h];
        for y in 10..22 {
            for x in 10..22 {
                data[y * w + x] = 1.0;
            }
        }
        (data, w, h)
    }

    /// 半径 0 ⇒ **一模一样** ✓。
    #[test]
    fn zero_radius_changes_nothing() {
        let (data, w, h) = block_on_canvas();
        assert_eq!(box_blur_2d(&data, w, h, 0), data);
    }

    /// **外侧**：紧贴方块之外收到扩散 ✓（>0 且 <1 ✓）—— 羽化**向外发生**的证据 ✓。
    #[test]
    fn a_hard_edge_gains_values_outside_it() {
        let (data, w, h) = block_on_canvas();
        let blurred = box_blur_2d(&data, w, h, 2);
        let outside = blurred[16 * w + 9]; // 方块左边（x=10）之外 1 像素 ✓
        assert!(outside > 0.0, "紧邻外侧应收扩散 ⇒ {outside}");
        assert!(outside < 1.0, "紧邻外侧不该满覆盖 ⇒ {outside}");
    }

    /// **内部**：中心离边 6 像素 > `2·radius` = 4 ⇒ **应接近满覆盖** ✓。
    #[test]
    fn the_interior_stays_nearly_full() {
        let (data, w, h) = block_on_canvas();
        let blurred = box_blur_2d(&data, w, h, 2);
        let center = blurred[16 * w + 16];
        assert!(center > 0.9, "中心应接近满覆盖 ⇒ {center}");
    }

    /// **有界**：离方块 **> `2·radius` = 4** 像素处**严格为 0** ✓
    #[test]
    fn the_falloff_stays_bounded() {
        let (data, w, h) = block_on_canvas();
        let blurred = box_blur_2d(&data, w, h, 2);
        assert_eq!(blurred[2 * w + 2], 0.0, "离方块 8 像素 > 4 ⇒ 必须为 0");
        assert_eq!(blurred[29 * w + 29], 0.0, "离方块 8 像素 > 4 ⇒ 必须为 0");
    }

    /// **守恒**：边距 10 > 4 ⇒ 扩散**够不到画布边界** ✓ ⇒ 总覆盖量不变 ✓。
    #[test]
    fn blur_conserves_total_coverage_away_from_edges() {
        let (data, w, h) = block_on_canvas();
        let before: f32 = data.iter().sum();
        let after: f32 = box_blur_2d(&data, w, h, 2).iter().sum();
        assert!(
            (before - after).abs() < 0.01,
            "覆盖率不该凭空增减 ⇒ {before} vs {after}"
        );
    }

    /// **参照实现（语义金标准）** ✓：本轮性能改动**之前**的朴素内层循环 ✓，
    fn box_blur_2d_reference(data: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
        if radius == 0 || width == 0 || height == 0 {
            return data.to_vec();
        }
        let win = (2 * radius + 1) as f32;
        let mut cur = data.to_vec();
        for _ in 0..2 {
            let mut tmp = vec![0.0f32; cur.len()];
            for y in 0..height {
                for x in 0..width {
                    let mut sum = 0.0f32;
                    for k in 0..(2 * radius + 1) {
                        let xi = x as isize + k as isize - radius as isize;
                        if xi >= 0 && (xi as usize) < width {
                            sum += cur[y * width + xi as usize];
                        }
                    }
                    tmp[y * width + x] = sum / win;
                }
            }
            for x in 0..width {
                for y in 0..height {
                    let mut sum = 0.0f32;
                    for k in 0..(2 * radius + 1) {
                        let yi = y as isize + k as isize - radius as isize;
                        if yi >= 0 && (yi as usize) < height {
                            sum += tmp[yi as usize * width + x];
                        }
                    }
                    cur[y * width + x] = sum / win;
                }
            }
        }
        cur
    }

    /// **非对称**测试数据（宽高不同、逐像素不同 ✓）—— 转置 / 轴混用 / 窗口错位都会被它抓住 ✓。
    fn asymmetric_pattern(width: usize, height: usize) -> Vec<f32> {
        (0..width * height)
            .map(|index| {
                let value = (index as u64).wrapping_mul(2_654_435_761) % 1_001;
                value as f32 / 1_000.0
            })
            .collect()
    }

    /// **核心正确性判据**：可分离前缀和实现 == 朴素二维参照（同一容差内 ✓）。
    #[test]
    fn separable_blur_matches_the_naive_reference() {
        for (w, h) in [(37usize, 23usize), (16, 16), (1, 64), (64, 1)] {
            let data = asymmetric_pattern(w, h);
            for radius in [1usize, 2, 3, 5, 8] {
                let fast = box_blur_2d(&data, w, h, radius);
                let reference = box_blur_2d_reference(&data, w, h, radius);
                assert_eq!(fast.len(), reference.len());
                let worst = fast
                    .iter()
                    .zip(&reference)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                assert!(
                    worst < 1e-4,
                    "({w}×{h}, radius {radius}) 与朴素参照的最大偏差 {worst} 超容差"
                );
            }
        }
    }

    /// **★ 多带 ＋ 大半径** ✗ ★（2026-11-05 ✓）：带高随半径涨之后，**长图会被切成多条带** ✓
    #[test]
    fn multi_band_blur_matches_the_reference() {
        for (w, h, radius) in [(23usize, 200usize, 20usize), (17, 257, 33), (64, 300, 50)] {
            let band = (4 * radius)
                .max(64)
                .min(1024usize.saturating_sub(2 * radius).max(64));
            assert!(
                band < h,
                "({w}×{h}, radius {radius}) 带高 {band} ≥ 图高 ⇒ 还是只有一条带，测不到边界"
            );
            let data = asymmetric_pattern(w, h);
            let fast = box_blur_2d(&data, w, h, radius);
            let reference = box_blur_2d_reference(&data, w, h, radius);
            let worst = fast
                .iter()
                .zip(&reference)
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            assert!(
                worst < 1e-4,
                "({w}×{h}, radius {radius}, {band} 行一带) 与朴素参照的最大偏差 {worst} 超容差"
            );
        }
    }

    /// **边界半径 1**：窗口只有 3 个样本 ⇒ 任何 off-by-one 都会立刻显现 ✓。
    #[test]
    fn radius_one_matches_the_reference() {
        let (w, h) = (5usize, 4usize);
        let data = asymmetric_pattern(w, h);
        let fast = box_blur_2d(&data, w, h, 1);
        let reference = box_blur_2d_reference(&data, w, h, 1);
        for (index, (a, b)) in fast.iter().zip(&reference).enumerate() {
            assert!(
                (a - b).abs() < 1e-5,
                "下标 {index}：{a} vs 参照 {b}（半径 1）"
            );
        }
    }

    /// **边界半径 >> 图像**：窗口比图像还大 ⇒ 每个输出的窗口都覆盖**整幅图** ✓
    #[test]
    fn radius_larger_than_the_image_matches_the_reference() {
        let (w, h) = (6usize, 5usize);
        let data = asymmetric_pattern(w, h);
        let radius = 40usize;
        let fast = box_blur_2d(&data, w, h, radius);
        let reference = box_blur_2d_reference(&data, w, h, radius);
        let worst = fast
            .iter()
            .zip(&reference)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-5, "半径 40 超小图的最大偏差 {worst}");
        let first = fast[0];
        for (index, value) in fast.iter().enumerate() {
            assert!(
                value.is_finite() && (*value - first).abs() < 1e-5,
                "下标 {index}：{value} 与首元素 {first} 不等（窗口应覆盖整幅图）"
            );
        }
    }

    /// **语义判据（复杂度）**：同一张图、**同一次运行**里比较 `radius = 8` 与 `radius = 128`
    #[test]
    fn blur_work_does_not_grow_with_radius() {
        let (w, h) = (192usize, 192usize);
        let data = asymmetric_pattern(w, h);
        std::hint::black_box(box_blur_2d(&data, w, h, 8));
        std::hint::black_box(box_blur_2d(&data, w, h, 128));
        let mut best_small = f64::MAX;
        let mut best_large = f64::MAX;
        for _ in 0..3 {
            let started = crate::probe::ProbeClock::now();
            std::hint::black_box(box_blur_2d(&data, w, h, 8));
            best_small = best_small.min(started.elapsed().as_secs_f64());
            let started = crate::probe::ProbeClock::now();
            std::hint::black_box(box_blur_2d(&data, w, h, 128));
            best_large = best_large.min(started.elapsed().as_secs_f64());
        }
        let ratio = best_large / best_small.max(1e-9);
        assert!(
            ratio < 4.0,
            "radius 128 与 radius 8 的耗时比 {ratio:.2}（可分离前缀和应 ≈1；O(r) 朴素实现 ≈15）\
             ⇒ small={best_small:.6}s large={best_large:.6}s"
        );
    }
}

#[cfg(test)]
mod feather_coverage_tests {
    use super::*;

    fn square() -> Coverage {
        Coverage {
            bbox: Bbox {
                x: 100.0,
                y: 200.0,
                w: 8.0,
                h: 8.0,
            },
            width: 8,
            height: 8,
            data: vec![1.0f32; 64],
        }
    }

    /// 半径 0 ⇒ **逐字节不变** ✓（`feather` 缺省时的行为 ✓）。
    #[test]
    fn zero_radius_is_inert() {
        let c = square();
        let f = feather_coverage(&c, 0.0);
        assert_eq!(f.bbox.x, c.bbox.x);
        assert_eq!(f.bbox.w, c.bbox.w);
        assert_eq!(f.width, c.width);
        assert_eq!(f.data, c.data);
    }

    /// **最小非零羽化（半径 1）**：外扩 `2 × 1` ✓、紧贴形状外的一格出现中间值 ✓
    #[test]
    fn the_smallest_feather_is_radius_one() {
        let f = feather_coverage(&square(), 1.0);
        assert_eq!(f.width, 8 + 4, "半径 1 ⇒ 外扩 2×1 ✓");
        assert_eq!(f.bbox.x, 100.0 - 2.0);
        let (ow, grow) = (f.width as usize, 2usize);
        let outside = f.data[(grow - 1) * ow + (grow - 1)];
        assert!(outside > 0.0, "形状外一格应收到溢出 ⇒ {outside}");
        assert!(outside < 1.0, "溢出处不该满覆盖 ⇒ {outside}");
        let centre = f.data[(grow + 4) * ow + (grow + 4)];
        assert!(centre > 0.9, "中心应接近满覆盖 ⇒ {centre}");
    }

    /// **半径远大于网格**：不得 panic ✓、尺寸按 `2 × radius` 外扩 ✓、结果有限且非负 ✓。
    #[test]
    fn a_radius_larger_than_the_grid_is_handled() {
        let f = feather_coverage(&square(), 64.0);
        assert_eq!(f.width, 8 + 4 * 64);
        assert_eq!(f.height, 8 + 4 * 64);
        assert_eq!(f.data.len(), f.width as usize * f.height as usize);
        assert!(
            f.data
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0),
            "超大半径下所有输出都必须有限且非负"
        );
    }

    /// **bbox 四周各外扩 `2 × radius`** ✓ —— **这是"外半边不会被切掉"的几何证据** ✓
    #[test]
    fn the_box_grows_by_twice_the_radius() {
        let f = feather_coverage(&square(), 2.0);
        assert_eq!(f.bbox.x, 100.0 - 4.0, "左边要外扩 2×2 ⇒ {}", f.bbox.x);
        assert_eq!(f.bbox.y, 200.0 - 4.0, "上边要外扩 2×2 ⇒ {}", f.bbox.y);
        assert_eq!(f.bbox.w, 8.0 + 8.0, "宽要加两个 2×2 ⇒ {}", f.bbox.w);
        assert_eq!(f.width, 16, "像素宽同理 ⇒ {}", f.width);
    }

    /// **外侧确实出现了非零** ✓ —— 羽化**溢出到形状之外**的直接证据 ✓
    #[test]
    fn paint_spills_outside_the_original_box() {
        let f = feather_coverage(&square(), 2.0);
        let (ow, grow) = (f.width as usize, 4usize);
        let outside = f.data[(grow - 1) * ow + (grow - 1)];
        assert!(outside > 0.0, "形状之外应收到溢出 ⇒ {outside}");
        assert!(outside < 1.0, "溢出处不该是满覆盖 ⇒ {outside}");
    }

    /// **中心仍是满覆盖** ✓（没把内部糊掉 ✓）。
    #[test]
    fn the_centre_stays_full() {
        let f = feather_coverage(&square(), 2.0);
        let (ow, grow) = (f.width as usize, 4usize);
        let centre = f.data[(grow + 4) * ow + (grow + 4)];
        assert!(centre > 0.9, "中心应接近满覆盖 ⇒ {centre}");
    }
}

#[cfg(test)]
mod box_blur_golden_tests {
    use super::*;
    use std::hash::{Hash, Hasher};

    /// **★ `box_blur_2d` 的黄金哈希探针（2026-10-15 ✓）★**
    #[test]
    fn box_blur_2d_output_is_pinned() {
        let (w, h) = (96usize, 64usize);
        let data: Vec<f32> = (0..w * h)
            .map(|i| ((i * 37 % 251) as f32) / 251.0)
            .collect();
        let nonzero = data.iter().filter(|v| **v != 0.0).count();
        assert!(
            nonzero > data.len() / 2,
            "前提：输入必须非平凡（否则判据空洞 ✗）"
        );
        let out = box_blur_2d(&data, w, h, 5);
        assert_eq!(out.len(), data.len(), "长度应当不变 ✓");
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for v in &out {
            v.to_bits().hash(&mut hasher);
        }

        assert_eq!(
            hasher.finish(),
            17018078154328031022,
            "box_blur_2d 的输出字节变了 ✗ ⇒ 改成「按带处理」时必须**逐字节一致** ✓（§49 之补八十六 ✓）"
        );
    }
    /// **★ 带处理与整幅**逐字节等价**（2026-10-15 ✓）★**
    #[test]
    fn box_blur_2d_banded_matches_whole_frame() {
        let (w, h) = (37usize, 135usize);
        let data: Vec<f32> = (0..w * h)
            .map(|i| ((i * 53 % 199) as f32) / 199.0)
            .collect();
        let nonzero = data.iter().filter(|v| **v != 0.0).count();
        assert!(
            nonzero > data.len() / 2,
            "前提：输入必须非平凡（否则判据空洞 ✗）"
        );
        assert!(
            h > 64,
            "前提：输入高度必须**跨过 BAND_ROWS（64）** ✗，否则判据对带边界是瞎的 ✗"
        );
        let radius = 3usize;
        let reference = naive_box_blur_2d(&data, w, h, radius);
        let got = box_blur_2d(&data, w, h, radius);
        assert_eq!(got.len(), reference.len(), "长度必须一致 ✓");
        for (i, (a, b)) in got.iter().zip(reference.iter()).enumerate() {
            assert!(
                (a - b).abs() <= 1e-6,
                "第 {i} 个元素不一致 ✗：带处理 {a} vs 朴素 {b}（带边界可能取错 halo ✗）"
            );
        }
    }

    /// **朴素参照实现** ✓（**只用于判据** ✗，不参与产品路径 ✓）：
    fn naive_box_blur_2d(data: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
        let mut cur = data.to_vec();
        let mut tmp = vec![0.0f32; cur.len()];
        let win = (2 * radius + 1) as f32;
        for _ in 0..2 {
            for y in 0..height {
                for x in 0..width {
                    let mut sum = 0.0f32;
                    let x0 = x.saturating_sub(radius);
                    let x1 = (x + radius).min(width - 1);
                    for xx in x0..=x1 {
                        sum += cur[y * width + xx];
                    }
                    tmp[y * width + x] = sum / win;
                }
            }
            for y in 0..height {
                for x in 0..width {
                    let mut sum = 0.0f32;
                    let y0 = y.saturating_sub(radius);
                    let y1 = (y + radius).min(height - 1);
                    for yy in y0..=y1 {
                        sum += tmp[yy * width + x];
                    }
                    cur[y * width + x] = sum / win;
                }
            }
        }
        cur
    }
}
