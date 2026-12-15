#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod presence_validation_tests {
    use super::super::EffectKind;
    use super::validate_effect;
    use serde_json::json;

    #[test]
    fn presence_adjustments_pass_server_validation() {
        for name in ["dehaze", "clarity", "texture"] {
            assert!(
                validate_effect(EffectKind::Adjustment, name, &json!({"amount": 0.5})).is_ok(),
                "{name} amount=0.5 应通过服务端校验"
            );
            assert!(
                validate_effect(EffectKind::Adjustment, name, &json!({"amount": -1.0})).is_ok(),
                "{name} amount=-1 应通过（边界）"
            );
            assert!(
                validate_effect(EffectKind::Adjustment, name, &json!({"amount": 1.5})).is_err(),
                "{name} amount=1.5 应被服务端拒绝"
            );
        }
    }

    #[test]
    fn black_and_white_amount_is_validated_in_zero_to_one() {
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"weights": [0.2126, 0.7152, 0.0722], "amount": 0.5})
            )
            .is_ok(),
            "amount=0.5 应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"weights": [0.2126, 0.7152, 0.0722]})
            )
            .is_ok(),
            "无 amount 键（老文档 = 1.0）应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"weights": [0.2126, 0.7152, 0.0722], "amount": 1.5})
            )
            .is_err(),
            "amount=1.5 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"weights": [0.2126, 0.7152, 0.0722], "amount": "half"})
            )
            .is_err(),
            "amount 非数字应被拒绝"
        );
    }

    #[test]
    fn bw_ranges_unknown_key_rejected() {
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"rose": 1.0}})
            )
            .is_err(),
            "未知档名 rose 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": "high"}})
            )
            .is_err(),
            "非数字档值应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": 2.5}})
            )
            .is_err(),
            "档值 2.5 超出 [0,2] 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": -0.5}})
            )
            .is_err(),
            "档值 -0.5 超出 [0,2] 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": 1.5, "greens": 0.5}})
            )
            .is_ok(),
            "合法 ranges 应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "black_and_white",
                &json!({"ranges": {"reds": 2.0}})
            )
            .is_ok(),
            "边界值 2.0 应通过"
        );
    }

    #[test]
    fn hsl_ranges_unknown_key_rejected() {
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "hsl",
                &json!({"ranges": {"rose": {"saturation": 10}}})
            )
            .is_err(),
            "未知档名 rose 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "hsl",
                &json!({"ranges": {"reds": {"sat": 10}}})
            )
            .is_err(),
            "未知键 sat 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "hsl",
                &json!({"ranges": {"reds": {"saturation": 150}}})
            )
            .is_err(),
            "饱和度 150 超出 [-100,100] 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "hsl",
                &json!({"ranges": {"reds": {"saturation": 50}}})
            )
            .is_ok(),
            "合法 ranges 应通过"
        );
    }

    #[test]
    fn hsl_scalar_bounds_align_with_renderer() {
        for (params, what) in [
            (json!({"hue": 270.0}), "hue 270 应通过（渲染器钳 ±360）"),
            (json!({"hue": -360.0}), "hue -360 应通过（边界）"),
            (
                json!({"saturation": 6.0}),
                "saturation 6 应通过（渲染器钳 0..8）",
            ),
            (json!({"saturation": 8.0}), "saturation 8 应通过（边界）"),
            (
                json!({"lightness": 1.0}),
                "lightness 1 应通过（边界，未动）",
            ),
        ] {
            assert!(
                validate_effect(EffectKind::Adjustment, "hsl", &params).is_ok(),
                "{what}"
            );
        }
        for (params, what) in [
            (json!({"hue": 361.0}), "hue 361 应被拒绝"),
            (json!({"saturation": 8.1}), "saturation 8.1 应被拒绝"),
            (json!({"saturation": -0.1}), "saturation -0.1 应被拒绝"),
            (json!({"lightness": 1.1}), "lightness 1.1 应被拒绝"),
        ] {
            assert!(
                validate_effect(EffectKind::Adjustment, "hsl", &params).is_err(),
                "{what}"
            );
        }
    }

    #[test]
    fn adjustment_dehaze_does_not_require_air_but_filter_dehaze_does() {
        assert!(
            validate_effect(EffectKind::Adjustment, "dehaze", &json!({"amount": 0.5})).is_ok(),
            "调整版 dehaze 不应要求 air"
        );
        assert!(
            validate_effect(EffectKind::Filter, "dehaze", &json!({})).is_err(),
            "滤镜版 dehaze 仍应要求 air"
        );
        assert!(
            validate_effect(
                EffectKind::Filter,
                "dehaze",
                &json!({"air": [0.85, 0.88, 0.9]})
            )
            .is_ok(),
            "滤镜版 dehaze 给了 air 应通过"
        );
    }

    #[test]
    fn calibrate_primaries_params_are_validated_in_minus_100_to_100() {
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "calibrate_primaries",
                &json!({"red_hue": 25.0, "blue_hue": -100.0})
            )
            .is_ok(),
            "合法参数应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "calibrate_primaries",
                &json!({"red_sat": 100.0, "green_sat": -100.0})
            )
            .is_ok(),
            "边界 ±100 应通过"
        );
        assert!(
            validate_effect(EffectKind::Adjustment, "calibrate_primaries", &json!({})).is_ok(),
            "无参数（全缺省 0）应通过"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "calibrate_primaries",
                &json!({"blue_hue": 100.5})
            )
            .is_err(),
            "blue_hue=100.5 超出 [-100,100] 应被拒绝"
        );
        assert!(
            validate_effect(
                EffectKind::Adjustment,
                "calibrate_primaries",
                &json!({"red_sat": "high"})
            )
            .is_err(),
            "red_sat 非数字应被拒绝"
        );
    }

    #[test]
    fn relief_height_source_validation() {
        for name in ["relief", "emboss", "impasto"] {
            assert!(
                validate_effect(EffectKind::Filter, name, &json!({})).is_ok(),
                "{name} 缺省 height_source 应放行"
            );
            assert!(
                validate_effect(
                    EffectKind::Filter,
                    name,
                    &json!({"height_source": "luminance"})
                )
                .is_ok(),
                "{name} height_source=luminance 应放行"
            );
            assert!(
                validate_effect(EffectKind::Filter, name, &json!({"height_source": "alpha"}))
                    .is_ok(),
                "{name} height_source=alpha 应放行"
            );
            assert!(
                validate_effect(EffectKind::Filter, name, &json!({"height_source": "depth"}))
                    .is_err(),
                "{name} height_source=depth 必须报错，不许静默回落"
            );
            assert!(
                validate_effect(EffectKind::Filter, name, &json!({"height_source": 1})).is_err(),
                "{name} 非字符串 height_source 必须报错"
            );
        }
    }
}
