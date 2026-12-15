#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_endpoints_and_midpoint() {
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
        assert_eq!(linear_to_srgb(0.0), 0.0);
        assert!((linear_to_srgb(1.0) - 1.0).abs() < 1e-6);
        assert!((srgb_to_linear(0.5) - 0.214_041).abs() < 1e-4);
    }

    /// 扩展传递：[0,1] 内与钳制版逐位一致；域外不钳、保符号、往返恒等。
    #[test]
    fn extended_transfer_matches_clamped_inside_and_extends_outside() {
        for v in [0.0f32, 0.003_130_8, 0.040_45, 0.214_041, 0.5, 0.735_4, 1.0] {
            assert_eq!(srgb_encode_extended(v), linear_to_srgb(v), "enc {v}");
            assert_eq!(srgb_decode_extended(v), srgb_to_linear(v), "dec {v}");
        }
        let encoded = srgb_encode_extended(4.0);
        assert!(encoded > 1.7, "HDR 编码不得钳到 1：{encoded}");
        assert!((srgb_decode_extended(encoded) - 4.0).abs() < 1e-4);
        assert_eq!(srgb_encode_extended(-0.5), -srgb_encode_extended(0.5));
        assert!((srgb_decode_extended(-0.735_4) + 0.5).abs() < 1e-3);
        assert!((srgb_decode_extended(srgb_encode_extended(-2.5)) + 2.5).abs() < 1e-4);
    }

    #[test]
    fn transfer_function_round_trip_quantizes_to_same_byte() {
        for byte in 0..=255u8 {
            let linear = byte_to_linear(byte);
            assert_eq!(linear_to_byte(linear), byte, "byte={byte}");
        }
    }

    /// fix15 解码表**逐位等于**直接计算：表项就是 `srgb_to_linear` 的原值，查表只是省掉 `powf`。
    #[test]
    fn fix15_decode_table_is_bitwise_exact() {
        let table = srgb_decode_fix15_table();
        for value in 0..=32640u16 {
            assert_eq!(
                decode_fix15_with_table(table, value),
                srgb_to_linear(value as f32 / 32640.0),
                "fix15={value}"
            );
        }
        assert_eq!(
            decode_fix15_with_table(table, u16::MAX),
            srgb_to_linear(1.0)
        );
    }

    #[test]
    fn premultiply_round_trip() {
        let straight = [0.4f32, 0.2, 0.1, 0.5];
        let back = unpremultiply(premultiply(straight));
        for (a, b) in straight.iter().zip(back.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
        assert_eq!(unpremultiply([0.0, 0.0, 0.0, 0.0]), [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn u8_round_trip_is_exact_for_opaque_pixels() {
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(51) {
                for b in (0..=255).step_by(85) {
                    let pixel = [r as u8, g as u8, b as u8, 255];
                    let linear = u8x4_to_linear_premul(pixel);
                    assert_eq!(linear[3], 1.0);
                    assert_eq!(linear_premul_to_u8x4(linear), pixel);
                }
            }
        }
    }

    #[test]
    fn compositing_over_opaque_background_replaces_color() {
        let opaque_red = u8x4_to_linear_premul([255, 0, 0, 255]);
        let white = [255u8, 255, 255, 255];
        assert_eq!(
            composite_over_background(opaque_red, white),
            [255, 0, 0, 255]
        );
        assert_eq!(
            composite_over_background([0.0, 0.0, 0.0, 0.0], white),
            [255, 255, 255, 255]
        );
    }

    /// **核心判据**：解码表对**全部 256 个字节**都必须与直接计算**逐位相同**（D0）。
    #[test]
    fn decode_lut_is_bit_identical_to_direct_formula() {
        for byte in 0..=255u8 {
            let direct = srgb_to_linear(byte as f32 / 255.0);
            let tabled = byte_to_linear(byte);
            assert_eq!(
                tabled.to_bits(),
                direct.to_bits(),
                "byte={byte}：查表 {tabled:?} != 直接计算 {direct:?}（逐位比较）"
            );
        }
    }
}

#[cfg(test)]
mod spec_color_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn linear_and_byte_forms_are_equivalent() {
        let linear = parse_spec_color(&json!([0.5, 0.25, 0.0, 1.0])).unwrap();
        assert_eq!(linear, [0.5, 0.25, 0.0, 1.0]);

        let bytes = parse_spec_color(&json!([128, 64, 0, 255])).unwrap();
        let object = parse_spec_color(&json!({"r": 128, "g": 64, "b": 0, "a": 255})).unwrap();
        assert_eq!(bytes, object, "字节数组与对象写法必须等价");

        let green = parse_spec_color(&json!([40, 120, 60, 255])).unwrap();
        assert!((green[3] - 1.0).abs() < 1e-6, "alpha 应为 1：{green:?}");
        assert!(
            green[1] > green[0] && green[1] > green[2],
            "应仍是绿色：{green:?}"
        );
        assert!(green[0] < 0.1 && green[1] < 0.4, "不应饱和：{green:?}");
    }

    #[test]
    fn alpha_defaults_and_hex_forms() {
        assert_eq!(parse_spec_color(&json!([0.0, 0.0, 0.0])).unwrap()[3], 1.0);
        assert_eq!(
            parse_spec_color(&json!({"r": 255, "g": 0, "b": 0})).unwrap()[3],
            1.0
        );
        assert_eq!(
            parse_spec_color(&json!("#ff0000")).unwrap()[0..3],
            parse_spec_color(&json!({"r": 255, "g": 0, "b": 0, "a": 255})).unwrap()[0..3]
        );
        assert_eq!(
            parse_spec_color(&json!("#f00")).unwrap(),
            parse_spec_color(&json!("#ff0000")).unwrap()
        );
        let half = parse_spec_color(&json!("#00000080")).unwrap();
        assert!((half[3] - 128.0 / 255.0).abs() < 1e-3, "{half:?}");
    }

    /// **对象浮点域切换**（fill_region 对象色修）：对象分支与数组分支同一条规则——
    #[test]
    fn object_float_form_uses_linear_domain() {
        let mid = parse_spec_color(&json!({"r": 0.5, "g": 0.5, "b": 0.5})).unwrap();
        assert_eq!(mid, [0.5, 0.5, 0.5, 1.0]);
        assert_eq!(
            mid,
            parse_spec_color(&json!([0.5, 0.5, 0.5])).unwrap(),
            "对象浮点与数组浮点必须等价"
        );
        let with_alpha =
            parse_spec_color(&json!({"r": 0.5, "g": 0.25, "b": 0.0, "a": 1.0})).unwrap();
        assert_eq!(with_alpha, [0.5, 0.25, 0.0, 1.0]);
        let bytes = parse_spec_color(&json!({"r": 200, "g": 100, "b": 50, "a": 1.0})).unwrap();
        assert_eq!(
            bytes,
            parse_spec_color(&json!([200, 100, 50, 1])).unwrap(),
            "对象字节与数组字节必须等价"
        );
        assert!((bytes[3] - 1.0).abs() < 1e-6, "a=1.0 ⇒ 不透明：{bytes:?}");
        assert_eq!(
            parse_spec_color(&json!({"r": 0, "g": 0, "b": 0})).unwrap(),
            [0.0, 0.0, 0.0, 1.0]
        );
        assert!(parse_spec_color(&json!({"r": -0.5, "g": 0.0, "b": 0.0})).is_none());
    }

    #[test]
    fn malformed_colors_are_reported() {
        for bad in [
            json!([0.0, 0.0]),
            json!([1.0, 2.0, 3.0, 999.0]),
            json!({"r": -5, "g": 0, "b": 0}),
            json!({"r": "red"}),
            json!("#gg0000"),
            json!("#12345"),
            json!("red"),
            json!(null),
            json!(7),
        ] {
            assert!(parse_spec_color(&bad).is_none(), "{bad} 应被拒绝");
            assert!(color_error(&bad).is_some(), "{bad} 应给出错误说明");
        }
        assert!(color_error(&json!([30, 30, 40, 255])).is_none());
    }

    /// **C1：显式 `color_space` 的三路语义**（变异：把 `Srgb` 分支改成直通线性
    #[test]
    fn color_space_explicit_srgb_matches_bytes() {
        let srgb = parse_spec_color_with_space(&json!([0.45, 0.38, 0.30]), Some(ColorSpace::Srgb))
            .unwrap();
        let bytes = parse_spec_color(&json!([115, 97, 77])).unwrap();
        assert_eq!(
            srgb, bytes,
            "srgb 浮点臂必须与字节臂逐位相同：{srgb:?} vs {bytes:?}"
        );
        assert_eq!(
            parse_spec_color_with_space(&json!([115, 97, 77]), Some(ColorSpace::Srgb)).unwrap(),
            bytes,
            "srgb + 字节数组 ⇒ 就是字节分支"
        );
        let with_alpha =
            parse_spec_color_with_space(&json!([0.45, 0.38, 0.30, 1.0]), Some(ColorSpace::Srgb))
                .unwrap();
        assert!(
            (with_alpha[3] - 1.0).abs() < 1e-6,
            "srgb 4 元、a=1.0 ⇒ 不透明：{with_alpha:?}"
        );
    }

    #[test]
    fn color_space_explicit_linear_passes_through() {
        let linear =
            parse_spec_color_with_space(&json!([0.45, 0.38, 0.30]), Some(ColorSpace::Linear))
                .unwrap();
        assert_eq!(
            linear,
            parse_spec_color(&json!([0.45, 0.38, 0.30])).unwrap(),
            "linear + 浮点 ⇒ 就是既有线性分支"
        );
        let big =
            parse_spec_color_with_space(&json!([200.0, 100.0, 50.0]), Some(ColorSpace::Linear))
                .unwrap();
        assert_eq!(
            big[0..3],
            [200.0f32, 100.0, 50.0][..],
            "linear 大分量必须直通：{big:?}"
        );
        assert_ne!(
            big,
            parse_spec_color(&json!([200, 100, 50])).unwrap(),
            "linear 大分量绝不能等于字节分支的解码值"
        );
    }

    #[test]
    fn color_space_default_is_magnitude_switch() {
        for value in [
            json!([0.45, 0.38, 0.30]),
            json!([115, 97, 77]),
            json!({"r": 115, "g": 97, "b": 77}),
            json!("#73391F"),
        ] {
            assert_eq!(
                parse_spec_color_with_space(&value, None).unwrap(),
                parse_spec_color(&value).unwrap(),
                "不传 color_space ⇒ 与既有解析逐位相同：{value}"
            );
        }
    }

    #[test]
    fn color_space_leaves_object_and_hex_alone() {
        for space in [Some(ColorSpace::Srgb), Some(ColorSpace::Linear)] {
            assert_eq!(
                parse_spec_color_with_space(&json!({"r": 115, "g": 97, "b": 77}), space).unwrap(),
                parse_spec_color(&json!({"r": 115, "g": 97, "b": 77})).unwrap(),
                "对象式 + {space:?} ⇒ 仍是字节解释"
            );
            assert_eq!(
                parse_spec_color_with_space(&json!("#73391F"), space).unwrap(),
                parse_spec_color(&json!("#73391F")).unwrap(),
                "hex + {space:?} ⇒ 仍是字节解释"
            );
        }
    }

    #[test]
    fn color_space_rejects_bad_components() {
        assert!(
            parse_spec_color_with_space(&json!([-0.1, 0.5, 0.5]), Some(ColorSpace::Srgb)).is_none(),
            "srgb 负分量应被拒绝"
        );
        assert!(
            parse_spec_color_with_space(&json!([-0.1, 0.5, 0.5]), Some(ColorSpace::Linear))
                .is_none(),
            "linear 负分量应被拒绝"
        );
        assert!(
            parse_spec_color_with_space(&json!([0.0, 0.0]), Some(ColorSpace::Srgb)).is_none(),
            "srgb 2 元应被拒绝"
        );
    }
}

#[cfg(test)]
mod lut_tests {
    use super::*;

    /// 查找表与精确公式的差必须 ≤1 个 8 位台阶（设计 D1：±1 LSB）。
    #[test]
    fn encode_lut_stays_within_one_byte_step() {
        let mut worst = 0i32;
        let mut worst_input = 0.0f32;
        for step in 0..=20_000u32 {
            let value = step as f32 / 20_000.0;
            let delta = (linear_to_byte(value) as i32 - linear_to_byte_exact(value) as i32).abs();
            if delta > worst {
                worst = delta;
                worst_input = value;
            }
        }
        assert!(
            worst <= 1,
            "查找表误差 {worst} 个字节台阶 > 1 LSB（最差输入 {worst_input}）"
        );
    }

    /// 确定性：同一输入必得同一结果（分块/整幅、服务端/内核都依赖这一点）。
    #[test]
    fn encode_lut_is_deterministic() {
        for value in [0.0f32, 0.001, 0.01, 0.2, 0.5, 0.9, 0.999, 1.0] {
            assert_eq!(linear_to_byte(value), linear_to_byte(value));
            assert_eq!(
                linear_to_srgb_fast(value).to_bits(),
                linear_to_srgb_fast(value).to_bits()
            );
        }
    }
}

#[cfg(test)]
mod lab_delta_e_tests {
    use super::{delta_e_cie76, delta_e_linear_rgb, lab_to_linear, linear_to_lab};

    /// **Lab 往返恒等** ✓ —— `lab_to_linear` 是 `linear_to_lab` 的逆 ✓。
    #[test]
    fn lab_roundtrip_is_identity() {
        for color in [
            [0.2, 0.5, 0.8],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [0.18, 0.18, 0.18],
        ] {
            let back = lab_to_linear(linear_to_lab(color));
            for channel in 0..3 {
                assert!(
                    (back[channel] - color[channel]).abs() < 1e-4,
                    "{color:?} 往返：{back:?}"
                );
            }
        }
    }

    /// **同一颜色 ΔE = 0** ✓ —— 这是判据"自比必须≈0"那一侧的依据 ✓。
    #[test]
    fn identical_colours_have_zero_difference() {
        let lab = linear_to_lab([0.2, 0.5, 0.8]);
        assert!(delta_e_cie76(lab, lab).abs() < 1e-6);
        assert!(delta_e_linear_rgb([0.2, 0.5, 0.8], [0.2, 0.5, 0.8]).abs() < 1e-6);
    }

    /// **黑白的 ΔE ≈ 100** ✓ —— 已知量级 ⇒ 说明亮度轴落在**规范**尺度上 ✓（不是自造单位 ✓）。
    #[test]
    fn black_and_white_differ_by_about_one_hundred() {
        let d = delta_e_linear_rgb([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
        assert!((d - 100.0).abs() < 1.0, "黑白 ΔE 应为 ~100，实得 {d}");
    }

    /// **微小变化 ⇒ 小但非零** ✓ —— 判据另一侧"改色后必须 > 阈值"要的就是这个 ✓。
    #[test]
    fn a_small_change_is_small_but_not_zero() {
        let d = delta_e_linear_rgb([0.5, 0.5, 0.5], [0.6, 0.5, 0.5]);
        assert!(d > 0.5 && d < 30.0, "小幅变亮的 ΔE 应在小量级，实得 {d}");
    }

    /// 与 PWA `api-local.js::p2cDeltaELinearRgb([1, 0, 0], [0, 0, 0])` 逐位一致。
    #[test]
    fn delta_e_red_vs_black_matches_pwa_exact() {
        let d = delta_e_linear_rgb([1.0, 0.0, 0.0], [0.0, 0.0, 0.0]);
        assert_eq!(d.to_bits(), (117.344696_f32).to_bits(), "got {d}");
    }
}

#[cfg(test)]
mod pigment_mixing_tests {
    use super::{mix_colors, ColorMixing};

    fn spread(rgb: [u8; 3]) -> i32 {
        i32::from(*rgb.iter().max().expect("非空")) - i32::from(*rgb.iter().min().expect("非空"))
    }

    #[test]
    fn pigment_mode_makes_green_where_rgb_mode_makes_grey() {
        let yellow = [255, 255, 0];
        let blue = [0, 0, 255];
        let rgb = mix_colors(ColorMixing::Rgb, yellow, blue, 0.5);
        assert!(spread(rgb) <= 2, "rgb 模式必须是灰：{rgb:?}");
        let pigment = mix_colors(ColorMixing::Pigment, yellow, blue, 0.5);
        assert!(
            i32::from(pigment[1]) > i32::from(pigment[0]) + 30,
            "颜料模式必须明显偏绿（G 远高于 R）：{pigment:?}"
        );
        assert!(
            spread(pigment) > 40,
            "颜料模式必须**有色**（不是灰）：{pigment:?}；rgb 模式给 {rgb:?}"
        );
        assert_eq!(mix_colors(ColorMixing::Pigment, yellow, blue, 0.0), yellow);
        assert_eq!(mix_colors(ColorMixing::Pigment, yellow, blue, 1.0), blue);
        assert_eq!(
            mix_colors(ColorMixing::Pigment, yellow, blue, 0.5),
            pigment,
            "同输入必须逐位可复现"
        );
        assert_eq!(ColorMixing::parse("Pigment"), Some(ColorMixing::Pigment));
        assert_eq!(ColorMixing::parse("rgb"), Some(ColorMixing::Rgb));
        assert_eq!(ColorMixing::parse("mixbox"), None);
        assert_eq!(ColorMixing::Pigment.name(), "pigment");
    }
}

#[cfg(test)]
mod medium_gradient_mixing_tests {
    use super::{mix_colors, ColorMixing};

    #[test]
    fn the_medium_gradient_pair_differs_between_pigment_and_rgb() {
        let warm = [240_u8, 210, 60];
        let cool = [60_u8, 90, 210];
        let rgb = mix_colors(ColorMixing::Rgb, warm, cool, 0.5);
        let pigment = mix_colors(ColorMixing::Pigment, warm, cool, 0.5);
        assert_ne!(
            rgb, pigment,
            "中段颜色：pigment 与 rgb 不该相同（rgb={rgb:?} / pigment={pigment:?}）\
             —— 若相同，说明光谱路径在这对颜色上退化了（回落 rgb）"
        );
    }
}

#[cfg(test)]
mod mixed_domain_probe {
    use super::parse_spec_color;
    use serde_json::json;

    #[test]
    fn byte_array_alpha_and_magnitude_are_sane() {
        let a = parse_spec_color(&json!([200, 200, 200, 1])).unwrap();
        let b = parse_spec_color(&json!([100, 100, 100, 1])).unwrap();
        let c = parse_spec_color(&json!([40, 120, 60, 255])).unwrap();
        assert_eq!(a[3], 1.0, "a=1 在字节数组里必须是不透明");
        assert!(
            (a[0] - b[0]).abs() > 0.1,
            "200 与 100 必须不同：{:?} vs {:?}",
            a[0],
            b[0]
        );
        assert!(
            (a[0] - 0.5776).abs() < 0.02,
            "字节 200 反解 ≈ 0.5776，实测 {}",
            a[0]
        );
        assert!(
            (b[0] - 0.1274).abs() < 0.02,
            "字节 100 反解 ≈ 0.1274，实测 {}",
            b[0]
        );
        assert_eq!(c[3], 1.0, "a=255 必须不透明");
    }
}

#[cfg(test)]
mod linear_mixing_tests {
    //! **`ColorMixing::Linear` 的判据**（第 1291 轮；色彩体系规划 Phase 1）

    use super::{mix_colors, ColorMixing};

    /// **红 + 蓝各 50%**：线性空间给出更亮的结果（`(0.590, …, 0.590)` vs `(0.450, …, 0.450)`）。
    #[test]
    fn linear_mixing_differs_from_srgb_mixing_by_about_35_levels() {
        let red = [204u8, 25, 25]; // ≈ (0.8, 0.1, 0.1)
        let blue = [25u8, 25, 204]; // ≈ (0.1, 0.1, 0.8)

        let srgb = mix_colors(ColorMixing::Rgb, red, blue, 0.5);
        let linear = mix_colors(ColorMixing::Linear, red, blue, 0.5);

        assert!(
            linear[0] > srgb[0],
            "线性混色的红分量必须大于 sRGB：linear={linear:?} srgb={srgb:?}"
        );
        assert!(
            linear[2] > srgb[2],
            "线性混色的蓝分量必须大于 sRGB：linear={linear:?} srgb={srgb:?}"
        );

        let d = i32::from(linear[0]) - i32::from(srgb[0]);
        assert!(
            (29..=41).contains(&d),
            "线性与 sRGB 的红分量差应为 35±6 级（实测 {d}）"
        );
    }

    /// **端点必须精确**：`t=0` 给 `a`，`t=1` 给 `b`（两种模式都是 ⇒ 这条守住「共同的契约」）。
    #[test]
    fn linear_mixing_endpoints_are_exact() {
        let a = [10u8, 200, 30];
        let b = [250u8, 5, 240];
        assert_eq!(mix_colors(ColorMixing::Linear, a, b, 0.0), a);
        assert_eq!(mix_colors(ColorMixing::Linear, a, b, 1.0), b);
    }

    /// **与自身混合必须恒等**（`a == b` 时任何 `t` 都给 `a`）⇒ 线性往返不引入漂移。
    #[test]
    fn linear_mixing_self_is_identity() {
        let a = [137u8, 88, 201];
        for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            assert_eq!(mix_colors(ColorMixing::Linear, a, a, t), a, "t={t}");
        }
    }

    /// **`parse` / `name` 往返**（`"linear"` ⇒ `Linear` ⇒ `"linear"`）。
    #[test]
    fn linear_name_round_trips() {
        assert_eq!(ColorMixing::parse("linear"), Some(ColorMixing::Linear));
        assert_eq!(ColorMixing::Linear.name(), "linear");
    }
}
