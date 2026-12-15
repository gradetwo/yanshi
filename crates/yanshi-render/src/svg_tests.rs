use super::*;
use crate::brush::StrokePoint;
use serde_json::json;

fn brush_with(size: f64, spacing: f64, opacity: f64) -> BrushSpec {
    BrushSpec {
        size,
        spacing,
        opacity,
        hardness: 1.0,
        flow: 1.0,
        color: [0.0, 0.0, 0.0, 1.0],
        pressure_size: false,
        ..BrushSpec::default()
    }
}

fn line_geometry(x0: f64, y0: f64, x1: f64, y1: f64) -> StrokeGeometry {
    StrokeGeometry {
        points: vec![
            StrokePoint {
                x: x0,
                y: y0,
                pressure: 1.0,
            },
            StrokePoint {
                x: x1,
                y: y1,
                pressure: 1.0,
            },
        ],
        smooth: false,
    }
}

/// 引擎实测中心线 alpha（校准实验的同款量法 ✓）。
fn measured_center_alpha(brush: &BrushSpec) -> f32 {
    let mut buffer = Buffer::new(0, 0, 600, 100);
    let stroke = line_geometry(60.0, 50.0, 540.0, 50.0);
    crate::brush::stamp_stroke(&mut buffer, brush, &stroke);
    (296..301).map(|x| buffer.pixel(x, 50)[3]).sum::<f32>() / 5.0
}

#[test]
fn fmt_num_is_fixed_point_and_deterministic() {
    assert_eq!(fmt_num(0.0), "0");
    assert_eq!(fmt_num(-0.0001), "0"); // -0 归一 ✓
    assert_eq!(fmt_num(12.0), "12");
    assert_eq!(fmt_num(0.5), ".5");
    assert_eq!(fmt_num(-0.5), "-.5");
    assert_eq!(fmt_num(12.34), "12.34");
    assert_eq!(fmt_num(0.05), ".05");
    assert_eq!(fmt_num(100.1), "100.1");
    assert_eq!(fmt_num(3.999), "4");
    for v in [0.001, 1.234, 57.891, 300.005, 4096.99] {
        let parsed: f64 = fmt_num(v).parse().unwrap();
        assert!((parsed - v).abs() <= 0.0050001, "{v} → {parsed}");
    }
}

/// 往返自检：序列化出的 path 文本按 SVG 语义重新解析、采样，
#[test]
fn path_data_round_trips_geometry() {
    let contour = FittedContour {
        start: (365.5, 50.0),
        cubics: vec![Cubic {
            p1: (257.9, 49.77),
            p2: (150.3, 49.53),
            p3: (42.7, 49.3),
        }],
    };
    let d = contours_path_data(&[contour]);
    let mut nums: Vec<f64> = Vec::new();
    let mut cur = String::new();
    for ch in d.chars() {
        if ch.is_ascii_digit() || ch == '.' || (ch == '-' && cur.is_empty()) {
            cur.push(ch);
        } else {
            if !cur.is_empty() {
                nums.push(cur.parse().unwrap());
                cur.clear();
            }
            if ch == '-' {
                cur.push(ch);
            }
        }
    }
    if !cur.is_empty() {
        nums.push(cur.parse().unwrap());
    }
    assert_eq!(nums.len(), 8, "M(2) + c(6) 应共 8 个数：{d}");
    let (sx, sy) = (nums[0], nums[1]);
    let (c1, c2, en) = (
        (sx + nums[2], sy + nums[3]),
        (sx + nums[4], sy + nums[5]),
        (sx + nums[6], sy + nums[7]),
    );
    assert!((en.0 - 42.7).abs() < 0.011, "终点 x={} d={d}", en.0);
    assert!((en.1 - 49.3).abs() < 0.011, "终点 y={} d={d}", en.1);
    assert!((c1.0 - 257.9).abs() < 0.011, "c1 x={} d={d}", c1.0);
    assert!((c2.0 - 150.3).abs() < 0.011, "c2 x={} d={d}", c2.0);
    let mid_x = 0.125 * sx + 0.375 * c1.0 + 0.375 * c2.0 + 0.125 * en.0;
    assert!((mid_x - 204.1).abs() < 0.05, "中点 x={mid_x} d={d}");
}

#[test]
fn srgb_hex_known_values() {
    assert_eq!(srgb_hex([0.0, 0.0, 0.0]), "#000");
    assert_eq!(srgb_hex([1.0, 1.0, 1.0]), "#fff");
    assert_eq!(srgb_hex([0.5, 0.5, 0.5]), "#bcbcbc");
}

#[test]
fn blend_mapping_covers_all_but_unmapped_modes() {
    let mut mapped = 0;
    for mode in BlendMode::ALL {
        match blend_css(mode) {
            Some(_) => mapped += 1,
            None => assert!(matches!(
                mode,
                BlendMode::Add | BlendMode::Subtract | BlendMode::LinearLight | BlendMode::PinLight
            )),
        }
    }
    assert_eq!(mapped, 16);
    assert_eq!(BlendMode::ALL.len(), 20);
    assert_eq!(blend_css_name("multiply"), Some("multiply"));
    assert_eq!(blend_css_name("add"), None);
    assert_eq!(blend_css_name("linear_dodge"), None);
    assert_eq!(blend_css_name("soft_light"), Some("soft-light"));
    assert_eq!(blend_css_name("linear_light"), None);
}

/// **校准恒等式**：`effective_alpha` 的公式必须与引擎实测一致（≤ 0.01）✓。
#[test]
fn effective_alpha_matches_engine_measurement() {
    for (spacing, opacity) in [
        (0.05, 0.2),
        (0.05, 0.5),
        (0.1, 0.35),
        (0.25, 0.2),
        (0.25, 0.5),
        (0.5, 0.35),
        (0.5, 0.8),
        (1.0, 0.5),
        (2.0, 0.5),
    ] {
        let brush = brush_with(40.0, spacing, opacity);
        let measured = f64::from(measured_center_alpha(&brush));
        let formula = effective_alpha(&brush);
        assert!(
            (measured - formula).abs() <= 0.01,
            "spacing={spacing} opacity={opacity}：实测 {measured:.4} vs 公式 {formula:.4}"
        );
        assert!(formula >= dab_alpha(&brush) - 1e-12);
    }
    let brush = brush_with(40.0, 0.05, 0.2);
    assert!(
        effective_alpha(&brush) > 0.9,
        "实测 {}",
        effective_alpha(&brush)
    );
}

#[test]
fn dab_clusters_match_engine_sampling() {
    let brush = brush_with(10.0, 0.25, 1.0);
    let clusters = stroke_dab_clusters(&brush, &line_geometry(0.0, 0.0, 100.0, 0.0), (200, 100));
    assert_eq!(clusters.len(), 1);
    assert_eq!(clusters[0].len(), 41);
    assert!(clusters[0].iter().all(|d| (d.radius - 5.0).abs() < 1e-9));
    let mut brush2 = brush_with(10.0, 0.25, 1.0);
    brush2.pressure_size = true;
    let geometry = StrokeGeometry {
        points: vec![
            StrokePoint {
                x: 0.0,
                y: 0.0,
                pressure: 0.0,
            },
            StrokePoint {
                x: 100.0,
                y: 0.0,
                pressure: 1.0,
            },
        ],
        smooth: false,
    };
    let clusters = stroke_dab_clusters(&brush2, &geometry, (200, 100));
    let radii: Vec<f64> = clusters[0].iter().map(|d| d.radius).collect();
    assert!((radii[0] - 1.25).abs() < 1e-9, "首半径 {}", radii[0]);
    assert!((radii[radii.len() - 1] - 5.0).abs() < 1e-9);
    assert!(radii.windows(2).all(|w| w[1] >= w[0] - 1e-12));
    let mut dash_brush = brush_with(10.0, 0.25, 1.0);
    dash_brush.dash = Some(10.0);
    let clusters = stroke_dab_clusters(
        &dash_brush,
        &line_geometry(0.0, 0.0, 100.0, 0.0),
        (200, 100),
    );
    assert!(clusters.len() >= 3, "虚线簇数 {}", clusters.len());
}

#[test]
fn envelope_of_constant_radius_line_is_capsule() {
    let dabs: Vec<SvgDab> = (0..=40)
        .map(|i| SvgDab {
            x: f64::from(i) * 2.5,
            y: 0.0,
            radius: 5.0,
        })
        .collect();
    let contour = envelope_contour(&dabs);
    let area = signed_area(&contour).abs();
    let expected = 1000.0 + std::f64::consts::PI * 25.0;
    assert!(
        (area - expected).abs() / expected < 0.02,
        "面积 {area} vs {expected}"
    );
    let (mut min_x, mut max_x, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY, 0.0f64);
    for p in &contour {
        min_x = min_x.min(p.0);
        max_x = max_x.max(p.0);
        max_y = max_y.max(p.1.abs());
    }
    assert!((min_x + 5.0).abs() < 0.6 && (max_x - 105.0).abs() < 0.6 && (max_y - 5.0).abs() < 0.3);
}

#[test]
fn marching_squares_circle_and_ring() {
    let (w, h) = (40usize, 40usize);
    let mut field = vec![0.0f32; w * h];
    for j in 0..h {
        for i in 0..w {
            let di = i as f64 - 19.5;
            let dj = j as f64 - 19.5;
            let d = (di * di + dj * dj).sqrt();
            if d <= 10.0 {
                field[j * w + i] = 1.0;
            }
        }
    }
    let loops = marching_squares(&field, w, h, (0, 0), 0.5);
    assert_eq!(loops.len(), 1);
    let area = signed_area(&loops[0]).abs();
    let expected = std::f64::consts::PI * 100.0;
    assert!(
        (area - expected).abs() / expected < 0.06,
        "圆面积 {area} vs {expected}"
    );
    let mut ring = vec![0.0f32; w * h];
    for j in 0..h {
        for i in 0..w {
            let di = i as f64 - 19.5;
            let dj = j as f64 - 19.5;
            let d = (di * di + dj * dj).sqrt();
            if (6.0..=10.0).contains(&d) {
                ring[j * w + i] = 1.0;
            }
        }
    }
    let loops = marching_squares(&ring, w, h, (0, 0), 0.5);
    assert_eq!(loops.len(), 2, "环轮廓数 {}", loops.len());
    assert!(
        signed_area(&loops[0]) * signed_area(&loops[1]) < 0.0,
        "外环与孔方向应相反"
    );
    let total: f64 = loops.iter().map(|l| signed_area(l)).sum();
    let expected = std::f64::consts::PI * (100.0 - 36.0);
    assert!(
        (total.abs() - expected).abs() / expected < 0.08,
        "环面积 {} vs {expected}",
        total.abs()
    );
}

#[test]
fn rdp_and_fit_preserve_shape() {
    let circle: Vec<Pt> = (0..128)
        .map(|i| {
            let a = f64::from(i) * std::f64::consts::TAU / 128.0;
            (50.0 + 20.0 * libm::cos(a), 50.0 + 20.0 * libm::sin(a))
        })
        .collect();
    let fitted = fit_closed_contour(&circle, &[]).expect("圆应可拟合");
    let flat = flatten_contour(&fitted);
    let area = signed_area(&flat).abs();
    let expected = std::f64::consts::PI * 400.0;
    assert!(
        (area - expected).abs() / expected < 0.035,
        "拟合圆面积 {area} vs {expected}"
    );
    for p in &flat {
        let r = dist(*p, (50.0, 50.0));
        assert!((r - 20.0).abs() <= 0.75, "展平点半径 {r}");
    }
    assert!(fitted.cubics.len() <= 12, "圆段数 {}", fitted.cubics.len());
    let rect: Vec<Pt> = vec![(0.0, 0.0), (40.0, 0.0), (40.0, 20.0), (0.0, 20.0)];
    let mut dense: Vec<Pt> = Vec::new();
    for w in 0..4 {
        let (a, b) = (rect[w], rect[(w + 1) % 4]);
        for k in 0..10 {
            let t = f64::from(k) / 10.0;
            dense.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
        }
    }
    let fitted = fit_closed_contour(&dense, &[]).expect("矩形应可拟合");
    let flat = flatten_contour(&fitted);
    let area = signed_area(&flat).abs();
    assert!((area - 800.0).abs() / 800.0 < 0.01, "矩形面积 {area}");
    for corner in rect {
        let nearest = flat
            .iter()
            .map(|p| dist(*p, corner))
            .fold(f64::INFINITY, f64::min);
        assert!(nearest < 0.7, "角 {corner:?} 最近展平点 {nearest}");
    }
    let line: Vec<Pt> = (0..50).map(|i| (f64::from(i), 0.0)).collect();
    assert_eq!(rdp(&line, 0.2).len(), 2);
    let contours = vec![fit_closed_contour(&circle, &[]).unwrap()];
    assert_eq!(contours_path_data(&contours), contours_path_data(&contours));
    assert!(contours_path_data(&contours).starts_with("M "));
}

#[test]
fn rasterize_and_metrics_identities() {
    let rect_loop = vec![vec![(0.0, 0.0), (40.0, 0.0), (40.0, 20.0), (0.0, 20.0)]];
    let black = [0.0f32, 0.0, 0.0];
    let img = rasterize_filled(&[(&rect_loop, black, 1.0)], (0, 0), 50, 30);
    assert_eq!(img.rgba[10 * 50 + 20][3], 1.0);
    assert_eq!(img.rgba[5 * 50 + 45][3], 0.0);
    let same = stroke_metrics(&img, &img);
    assert_eq!(same.e_interior, 0.0);
    assert_eq!(same.e_geom, 0.0);
    assert!(same.passes());
    let shifted = vec![vec![(2.0, 0.0), (42.0, 0.0), (42.0, 20.0), (2.0, 20.0)]];
    let img2 = rasterize_filled(&[(&shifted, black, 1.0)], (0, 0), 50, 30);
    let diff = stroke_metrics(&img, &img2);
    assert!(diff.e_geom > 0.05, "平移后 E_geom {}", diff.e_geom);
    let donut = vec![
        vec![(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)],
        vec![(15.0, 15.0), (15.0, 25.0), (25.0, 25.0), (25.0, 15.0)],
    ];
    let img = rasterize_filled(&[(&donut, black, 1.0)], (0, 0), 40, 40);
    assert_eq!(img.rgba[20 * 40 + 20][3], 0.0, "孔中心应为空");
    assert_eq!(img.rgba[5 * 40 + 5][3], 1.0);
}

#[test]
fn export_stroke_classification_and_validation() {
    let canvas = (300, 200);
    let brush = brush_with(12.0, 0.25, 1.0);
    let geometry = line_geometry(30.0, 100.0, 270.0, 100.0);
    let appearance = StrokeAppearance::default();
    match export_stroke(&brush, &geometry, &appearance, canvas) {
        StrokeExport::Vector { layers, .. } => {
            assert_eq!(layers.len(), 1);
            let refs: Vec<(&[FittedContour], f64)> = layers
                .iter()
                .map(|l| (l.contours.as_slice(), l.fill_opacity))
                .collect();
            let metrics = validate_stroke(&brush, &geometry, Some(&appearance), canvas, &refs)
                .expect("应能验收");
            assert!(metrics.passes(), "直线验收 {metrics:?}");
        }
        other => panic!("硬边直线应转矢量，得到 {other:?}"),
    }
    let textured = StrokeAppearance::from_data(&json!({
        "appearance": { "texture": { "kind": "grain", "strength": 0.8 } }
    }));
    assert!(textured.active, "纹理外观应为 active");
    assert_eq!(
        export_stroke(&brush, &geometry, &textured, canvas),
        StrokeExport::Raster {
            reason: "appearance"
        }
    );
    let mut add_brush = brush_with(12.0, 0.25, 1.0);
    add_brush.blend_mode = BlendMode::Add;
    assert_eq!(
        export_stroke(&add_brush, &geometry, &appearance, canvas),
        StrokeExport::Raster {
            reason: "blend_mode"
        }
    );
    let mut soft = brush_with(60.0, 0.25, 1.0);
    soft.hardness = 0.3;
    assert_eq!(
        export_stroke(&soft, &geometry, &appearance, canvas),
        StrokeExport::Raster {
            reason: "soft_edge"
        }
    );
    let mut jittery = brush_with(12.0, 0.25, 1.0);
    jittery.jitter = 1.5;
    match export_stroke(&jittery, &geometry, &appearance, canvas) {
        StrokeExport::Vector { layers, .. } => assert_eq!(layers.len(), 1),
        other => panic!("抖动笔应走路线 C 转矢量，得到 {other:?}"),
    }
    let faint = brush_with(14.0, 0.5, 0.5);
    let cross_geometry = StrokeGeometry {
        points: vec![
            StrokePoint {
                x: 60.0,
                y: 60.0,
                pressure: 1.0,
            },
            StrokePoint {
                x: 240.0,
                y: 140.0,
                pressure: 1.0,
            },
            StrokePoint {
                x: 240.0,
                y: 60.0,
                pressure: 1.0,
            },
            StrokePoint {
                x: 60.0,
                y: 140.0,
                pressure: 1.0,
            },
        ],
        smooth: false,
    };
    match export_stroke(&faint, &cross_geometry, &appearance, canvas) {
        StrokeExport::Vector { layers, .. } => {
            assert_eq!(layers.len(), 3, "半透明自交应三级等值层（环/平台/深层）");
            let opacities: Vec<f64> = layers.iter().map(|l| l.fill_opacity).collect();
            assert_eq!(opacities, vec![0.5, 0.5, 0.75], "三级 opacity 恒等式");
            let refs: Vec<(&[FittedContour], f64)> = layers
                .iter()
                .map(|l| (l.contours.as_slice(), l.fill_opacity))
                .collect();
            let metrics =
                validate_stroke(&faint, &cross_geometry, Some(&appearance), canvas, &refs)
                    .expect("应能验收");
            assert!(metrics.passes(), "三级层验收 {metrics:?}");
        }
        other => panic!("半透明自交应转三级等值层矢量，得到 {other:?}"),
    }
}

#[test]
fn fit_tolerances_scale_with_radius_and_clamp_to_legacy() {
    let near =
        |(a, b): (f64, f64), (c, d): (f64, f64)| (a - c).abs() < 1e-9 && (b - d).abs() < 1e-9;
    assert!(near(fit_tolerances(3.5), (0.14, 0.245)));
    assert!(near(fit_tolerances(0.5), (0.05, 0.10)));
    assert!(near(fit_tolerances(0.0), (0.05, 0.10)));
    assert!(near(fit_tolerances(9.0), (0.20, 0.60)));
    assert!(near(fit_tolerances(20.0), (0.20, 0.60)));
}

#[test]
fn fit_closed_contour_r_matches_legacy_for_large_radius() {
    let circle: Vec<Pt> = (0..128)
        .map(|i| {
            let a = f64::from(i) * std::f64::consts::TAU / 128.0;
            (50.0 + 20.0 * libm::cos(a), 50.0 + 20.0 * libm::sin(a))
        })
        .collect();
    assert_eq!(
        fit_closed_contour_r(&circle, &[], 20.0),
        fit_closed_contour(&circle, &[])
    );
}

#[test]
fn small_stroke_support_error_and_normal_p95_within_limits() {
    let canvas = (120, 90);
    let brush = brush_with(7.0, 0.25, 1.0);
    let geometry = line_geometry(30.0, 45.0, 64.0, 52.0);
    let appearance = StrokeAppearance::default();
    match export_stroke(&brush, &geometry, &appearance, canvas) {
        StrokeExport::Vector { layers, .. } => {
            let refs: Vec<(&[FittedContour], f64)> = layers
                .iter()
                .map(|l| (l.contours.as_slice(), l.fill_opacity))
                .collect();
            let metrics = validate_stroke(&brush, &geometry, Some(&appearance), canvas, &refs)
                .expect("应能验收");
            eprintln!("  小笔（size 7）验收度量：{metrics:?}");
            assert!(
                (metrics.radius - 3.5).abs() < 1e-9,
                "有效半径应为 dab 半径中位数 3.5：{metrics:?}"
            );
            assert!(
                metrics.e_support <= 0.20,
                "E_support {} 未从 0.297 的基线显著下降",
                metrics.e_support
            );
            assert!(
                metrics.normal_p95 <= 0.35,
                "法向偏差 P95 {} 超过 0.35px",
                metrics.normal_p95
            );
            assert!(metrics.passes(), "小笔验收 {metrics:?}");
        }
        other => panic!("小硬笔应转矢量，得到 {other:?}"),
    }
}
