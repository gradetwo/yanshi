#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 三点曲线（0.0→0.2、0.5→1.0、1.0→0.0），期望值写死。
    fn three_point() -> Curve {
        Curve::from_value(Some(&json!([[0.0, 0.2], [0.5, 1.0], [1.0, 0.0]])))
    }

    #[test]
    fn flow_and_spacing_curves_parse_from_appearance() {
        let curves = StrokeCurves::from_appearance(&json!({
            "flow_curve": [[0.0, 1.0], [1.0, 0.0]],
            "spacing_curve": [[0.0, 1.0], [1.0, 0.5]],
        }));
        assert!((curves.flow_scale(0.0) - 1.0).abs() < 1e-6);
        assert!((curves.flow_scale(1.0) - 0.0).abs() < 1e-6);
        assert!((curves.spacing_scale(0.0) - 1.0).abs() < 1e-6);
        assert!((curves.spacing_scale(1.0) - 0.5).abs() < 1e-6);
        let defaults = StrokeCurves::default();
        assert!((defaults.flow_scale(0.37) - 1.0).abs() < 1e-6);
        assert!((defaults.spacing_scale(0.37) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn spacing_scale_never_reaches_zero() {
        let curves = StrokeCurves::from_appearance(&json!({
            "spacing_curve": [[0.0, 0.0], [1.0, 0.0]],
        }));
        assert!(curves.spacing_scale(0.5) >= 0.05);
    }

    #[test]
    fn constant_curve_evaluates_to_one_everywhere() {
        let curve = Curve::constant(1.0);
        for t in [-5.0f32, -0.5, 0.0, 0.37, 0.5, 1.0, 2.0, 100.0] {
            assert!((curve.eval(t) - 1.0).abs() < 1e-6, "t={t} 应恒为 1.0");
        }
        assert!(curve.is_identity_or_constant());
        assert!((curve.eval(f32::NAN) - 1.0).abs() < 1e-6);
        assert!((curve.eval(f32::INFINITY) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn three_point_curve_has_exact_expected_values() {
        let curve = three_point();
        assert!(!curve.is_identity_or_constant());
        assert!((curve.eval(0.0) - 0.2).abs() < 1e-6);
        assert!((curve.eval(0.25) - 0.7).abs() < 1e-6);
        assert!((curve.eval(0.5) - 1.0).abs() < 1e-6);
        assert!((curve.eval(0.75) - 0.625).abs() < 1e-6);
        assert!((curve.eval(1.0) - 0.0).abs() < 1e-6);
        assert!((curve.eval(-1.0) - 0.2).abs() < 1e-6);
        assert!((curve.eval(3.0) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn control_points_are_sorted_by_t() {
        let curve = Curve::from_value(Some(&json!([[1.0, 0.0], [0.0, 0.2], [0.5, 1.0]])));
        assert!((curve.eval(0.25) - 0.7).abs() < 1e-6);
        assert!((curve.eval(0.75) - 0.625).abs() < 1e-6);
        assert_eq!(curve, three_point());
    }

    #[test]
    fn values_are_clamped_into_unit_range() {
        let curve = Curve::from_value(Some(&json!([[0.0, 1.5], [1.0, -0.5]])));
        assert!((curve.eval(0.0) - 1.0).abs() < 1e-6);
        assert!((curve.eval(0.5) - 0.5).abs() < 1e-6);
        assert!((curve.eval(1.0) - 0.0).abs() < 1e-6);
        assert!((Curve::constant(1.5).eval(0.4) - 1.0).abs() < 1e-6);
        assert!((Curve::constant(-0.5).eval(0.4) - 0.0).abs() < 1e-6);
        assert!((Curve::constant(f32::NAN).eval(0.4) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn single_point_curve_is_constant() {
        let curve = Curve::from_value(Some(&json!([[0.7, 0.3]])));
        assert!((curve.eval(0.0) - 0.3).abs() < 1e-6);
        assert!((curve.eval(1.0) - 0.3).abs() < 1e-6);
        assert!(curve.is_identity_or_constant());
    }

    #[test]
    fn equal_values_curve_is_constant() {
        let curve = Curve::from_value(Some(&json!([[0.0, 0.4], [0.5, 0.4], [1.0, 0.4]])));
        assert!(curve.is_identity_or_constant());
        assert!((curve.eval(0.25) - 0.4).abs() < 1e-6);
    }

    #[test]
    fn illegal_and_empty_inputs_degrade_to_identity_without_panic() {
        let cases: Vec<Option<Value>> = vec![
            None,
            Some(json!({})),
            Some(json!("size_curve")),
            Some(Value::Null),
            Some(json!([])),
            Some(json!([[0.0]])),
            Some(json!([[0.0, 1.0, 2.0]])),
            Some(json!([[0.0, "high"]])),
            Some(json!([[0.0, null]])),
            Some(json!([["a", "b"]])),
            Some(json!([[0.0, 0.5], "tail"])),
            Some(json!([0.0, 0.5])),
            Some(json!([[0.0, 0.5], [1.0, f64::NAN]])),
            Some(json!([[0.0, 0.5], [1.0, f64::INFINITY]])),
        ];
        for case in cases {
            let curve = Curve::from_value(case.as_ref());
            assert_eq!(curve, Curve::constant(1.0), "非法输入应退化为恒等曲线");
            assert!(curve.is_identity_or_constant());
            for t in [0.0f32, 0.25, 0.5, 1.0] {
                assert!((curve.eval(t) - 1.0).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn appearance_without_curve_keys_is_identity() {
        let curves = StrokeCurves::from_appearance(&json!({"wetness": 0.5, "seed": 7}));
        assert_eq!(curves, StrokeCurves::default());
        assert_eq!(curves.size, Curve::constant(1.0));
        assert_eq!(curves.opacity, Curve::constant(1.0));
        assert_eq!(curves.pressure, Curve::constant(1.0));
        assert_eq!(
            StrokeCurves::from_appearance(&Value::Null),
            StrokeCurves::default()
        );
        let (radius, alpha) = curves.modulate(5.0, 0.4, 0.3);
        assert!((radius - 5.0).abs() < 1e-6);
        assert!((alpha - 0.4).abs() < 1e-6);
    }

    #[test]
    fn appearance_parses_all_three_curves() {
        let curves = StrokeCurves::from_appearance(&json!({
            "size_curve": [[0.0, 0.2], [0.5, 1.0], [1.0, 0.0]],
            "opacity_curve": [[0.0, 0.0], [1.0, 1.0]],
            "pressure_curve": [[0.0, 1.0], [1.0, 0.0]],
        }));
        assert_eq!(curves.size, three_point());
        assert!((curves.opacity.eval(0.25) - 0.25).abs() < 1e-6);
        assert!((curves.pressure.eval(0.25) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn modulate_combines_pressure_and_size_opacity_curves() {
        let curves = StrokeCurves::from_appearance(&json!({
            "size_curve": [[0.0, 0.5], [1.0, 1.0]],
            "opacity_curve": [[0.0, 0.0], [1.0, 1.0]],
            "pressure_curve": [[0.0, 1.0], [1.0, 0.0]],
        }));

        let (radius, alpha) = curves.modulate(12.0, 0.8, 0.25);
        assert!((radius - 10.5).abs() < 1e-6, "radius={radius}");
        assert!((alpha - 0.6).abs() < 1e-6, "alpha={alpha}");

        let (radius, alpha) = curves.modulate(12.0, 0.8, 1.0);
        assert!((radius - 6.0).abs() < 1e-6, "radius={radius}");
        assert!((alpha - 0.0).abs() < 1e-6, "alpha={alpha}");

        let (radius, alpha) = curves.modulate(12.0, 0.8, -0.5);
        assert!((radius - 12.0).abs() < 1e-6, "radius={radius}");
        assert!((alpha - 0.8).abs() < 1e-6, "alpha={alpha}");

        let (radius, alpha) = curves.modulate(12.0, 0.8, f64::NAN);
        assert!((radius - 12.0).abs() < 1e-6, "radius={radius}");
        assert!((alpha - 0.8).abs() < 1e-6, "alpha={alpha}");
    }

    #[test]
    fn modulate_clamps_radius_and_alpha() {
        let curves = StrokeCurves::default();
        let (radius, alpha) = curves.modulate(-4.0, 1.5, 1.0);
        assert!((radius - 0.0).abs() < 1e-6, "radius={radius}");
        assert!((alpha - 1.0).abs() < 1e-6, "alpha={alpha}");
        let (radius, alpha) = curves.modulate(4.0, -0.25, 1.0);
        assert!((radius - 4.0).abs() < 1e-6, "radius={radius}");
        assert!((alpha - 0.0).abs() < 1e-6, "alpha={alpha}");
        let zero_curves = StrokeCurves::from_appearance(&json!({
            "size_curve": [[0.0, -1.0], [1.0, -1.0]],
            "opacity_curve": [[0.0, -0.5], [1.0, -0.5]],
        }));
        let (radius, alpha) = zero_curves.modulate(8.0, 1.0, 0.5);
        assert!((radius - 0.0).abs() < 1e-6, "radius={radius}");
        assert!((alpha - 0.0).abs() < 1e-6, "alpha={alpha}");
    }

    /// PCHIP 前的旧线性求值（逐字复制旧实现），只供 N=2 逐位对照测试当参照。
    fn legacy_linear_eval(points: &[(f32, f32)], t: f32) -> f32 {
        let first = points[0];
        let last = points[points.len() - 1];
        if !t.is_finite() || t <= first.0 {
            return first.1;
        }
        if t >= last.0 {
            return last.1;
        }
        for window in points.windows(2) {
            let (t0, v0) = window[0];
            let (t1, v1) = window[1];
            if t >= t0 && t <= t1 {
                let span = t1 - t0;
                if span <= EPS {
                    return v1;
                }
                let k = (t - t0) / span;
                return normalize_unit(v0 + (v1 - v0) * k);
            }
        }
        last.1
    }

    #[test]
    fn pchip_preserves_monotonicity() {
        let rising = Curve::from_value(Some(&json!([
            [0.0, 0.0],
            [0.3, 0.1],
            [0.6, 0.9],
            [1.0, 1.0]
        ])));
        let mut previous = rising.eval(0.0);
        for i in 1..=1000 {
            let x = i as f32 / 1000.0;
            let value = rising.eval(x);
            assert!(
                value >= previous,
                "递增曲线在 x={x} 处回落：{previous} → {value}"
            );
            previous = value;
        }
        let falling = Curve::from_value(Some(&json!([
            [0.0, 1.0],
            [0.4, 0.85],
            [0.7, 0.2],
            [1.0, 0.0]
        ])));
        let mut previous = falling.eval(0.0);
        for i in 1..=1000 {
            let x = i as f32 / 1000.0;
            let value = falling.eval(x);
            assert!(
                value <= previous,
                "递减曲线在 x={x} 处回升：{previous} → {value}"
            );
            previous = value;
        }
        let plateau = Curve::from_value(Some(&json!([
            [0.0, 0.0],
            [0.3, 0.5],
            [0.6, 0.5],
            [1.0, 1.0]
        ])));
        let mut previous = plateau.eval(0.0);
        for i in 1..=1000 {
            let x = i as f32 / 1000.0;
            let value = plateau.eval(x);
            assert!(
                value >= previous,
                "平台曲线在 x={x} 处回落：{previous} → {value}"
            );
            previous = value;
        }
    }

    #[test]
    fn pchip_never_overshoots() {
        let mut state = 0x2545_f491u32;
        let mut next_unit = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state % 10_000) as f32 / 10_000.0
        };
        for case in 0..200 {
            let n = 3 + (next_unit() * 5.0) as usize; // 3..=7 个控制点
            let raw: Vec<[f32; 2]> = (0..n)
                .map(|i| {
                    let t = (i as f32 + next_unit() * 0.9) / n as f32;
                    [t, next_unit()]
                })
                .collect();
            let curve = Curve::from_value(Some(&json!(raw)));
            let points = curve.points.clone();
            for window in points.windows(2) {
                let (t0, v0) = window[0];
                let (t1, v1) = window[1];
                let (lo, hi) = (v0.min(v1), v0.max(v1));
                for s in 0..=20 {
                    let x = t0 + (t1 - t0) * (s as f32 / 20.0);
                    let value = curve.eval(x);
                    assert!(
                        value >= lo && value <= hi,
                        "case {case}：eval({x}) = {value} 越出区间值域 [{lo}, {hi}]"
                    );
                }
            }
        }
    }

    #[test]
    fn pchip_two_points_equals_legacy_linear() {
        for raw in [
            [(0.2f32, 0.15f32), (0.9, 0.85)],
            [(0.0, 1.0), (1.0, 0.0)],
            [(0.35, 0.5), (0.65, 0.5)],
        ] {
            let curve = Curve::from_value(Some(&json!(raw)));
            assert_eq!(curve.points.len(), 2);
            for i in 0..=100 {
                let t = i as f32 / 100.0;
                assert_eq!(
                    curve.eval(t).to_bits(),
                    legacy_linear_eval(&raw, t).to_bits(),
                    "N=2 曲线在 t={t} 与旧线性不一致"
                );
            }
        }
    }

    #[test]
    fn pchip_smooth_at_knots() {
        let curve = Curve::from_value(Some(&json!([[0.0, 0.0], [0.5, 1.0], [1.0, 0.0]])));
        let eps = 1e-3f32;
        let at = curve.eval(0.5);
        let left = (at - curve.eval(0.5 - eps)) / eps;
        let right = (curve.eval(0.5 + eps) - at) / eps;
        assert!(
            (left - right).abs() < 0.05,
            "控制点处左右导数差过大：left={left} right={right}"
        );
    }
}
