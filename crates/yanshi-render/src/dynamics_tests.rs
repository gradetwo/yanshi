#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 全关闭的外观（无 dynamics / seed / texture）。
    fn closed() -> Value {
        json!({})
    }

    /// 开启全部抖动的外观。
    fn wild() -> Value {
        json!({
            "seed": 1,
            "dynamics": {
                "jitter": 5.0,
                "scatter": 0.5,
                "size_variance": 0.25,
                "rotation": true,
                "angle_variance": 1.0,
                "spacing_variance": 0.5,
                "count": 4,
                "opacity_jitter": 0.5,
            },
        })
    }

    #[test]
    fn from_appearance_reads_every_key_and_seed() {
        let dynamics = Dynamics::from_appearance(&wild());
        assert_eq!(dynamics.seed, 1);
        assert_eq!(dynamics.jitter, 5.0);
        assert_eq!(dynamics.scatter, 0.5);
        assert_eq!(dynamics.size_variance, 0.25);
        assert!(dynamics.rotation);
        assert_eq!(dynamics.angle_variance, 1.0);
        assert_eq!(dynamics.spacing_variance, 0.5);
        assert_eq!(dynamics.count(), 4);
        assert_eq!(dynamics.opacity_jitter, 0.5);
        assert!(!dynamics.is_noop());
    }

    #[test]
    fn from_appearance_clamps_out_of_range_keys() {
        let dynamics = Dynamics::from_appearance(&json!({
            "seed": 9,
            "dynamics": {
                "jitter": -4.0,
                "scatter": 7.0,
                "size_variance": -1.0,
                "angle_variance": 9.0,
                "spacing_variance": -0.5,
                "count": 99,
                "opacity_jitter": 3.0,
            },
        }));
        assert_eq!(dynamics.jitter, 0.0);
        assert_eq!(dynamics.scatter, 1.0);
        assert_eq!(dynamics.size_variance, 0.0);
        assert_eq!(dynamics.angle_variance, std::f32::consts::PI);
        assert_eq!(dynamics.spacing_variance, 0.0);
        assert_eq!(dynamics.count(), 4);
        assert_eq!(dynamics.opacity_jitter, 1.0);
    }

    #[test]
    fn from_appearance_tolerates_garbage() {
        let dynamics = Dynamics::from_appearance(&json!("not an object"));
        assert!(dynamics.is_noop());
        assert_eq!(dynamics.seed, 0);
        assert_eq!(dynamics.count(), 1);
        assert!(dynamics.texture.is_identity());
        let dynamics = Dynamics::from_appearance(&json!({"dynamics": {"count": "many"}}));
        assert_eq!(dynamics.count(), 1);
    }

    #[test]
    fn closed_dynamics_is_identity() {
        let dynamics = Dynamics::from_appearance(&closed());
        assert!(dynamics.is_noop());
        let params = dynamics.stamp_params(7, 12.5, -3.25, 4.0, 0.75);
        assert_eq!(params.x, 12.5);
        assert_eq!(params.y, -3.25);
        assert_eq!(params.radius, 4.0);
        assert_eq!(params.alpha, 0.75);
        assert_eq!(params.rotation, 0.0);
        assert_eq!(dynamics.spacing_scale(7), 1.0);
        for index in 0..16 {
            let params = dynamics.stamp_params(index, 1.0, 2.0, 3.0, 0.5);
            assert_eq!(params, dynamics.stamp_params(index, 1.0, 2.0, 3.0, 0.5));
            assert_eq!(params.radius, 3.0);
            assert_eq!(params.alpha, 0.5);
        }
    }

    #[test]
    fn same_input_is_bit_identical_across_calls() {
        let dynamics = Dynamics::from_appearance(&wild());
        let first = dynamics.stamp_params(3, 100.0, 200.0, 8.0, 0.9);
        let second = dynamics.stamp_params(3, 100.0, 200.0, 8.0, 0.9);
        assert_eq!(first, second);
        assert_eq!(first.x.to_bits(), second.x.to_bits());
        assert_eq!(first.y.to_bits(), second.y.to_bits());
        assert_eq!(first.radius.to_bits(), second.radius.to_bits());
        assert_eq!(first.alpha.to_bits(), second.alpha.to_bits());
        assert_eq!(first.rotation.to_bits(), second.rotation.to_bits());
        let reparsed = Dynamics::from_appearance(&wild());
        assert_eq!(reparsed.stamp_params(3, 100.0, 200.0, 8.0, 0.9), first);
        assert_eq!(
            reparsed.spacing_scale(3).to_bits(),
            dynamics.spacing_scale(3).to_bits()
        );
    }

    #[test]
    fn different_indices_give_different_jitter() {
        let dynamics = Dynamics::from_appearance(&wild());
        let seen: Vec<StampParams> = (0..8)
            .map(|index| dynamics.stamp_params(index, 50.0, 50.0, 6.0, 1.0))
            .collect();
        assert!(
            seen.windows(2).any(|pair| pair[0] != pair[1]),
            "不同 index 必须给出不同抖动"
        );
        assert!(
            seen.iter()
                .any(|params| params.x != seen[0].x || params.radius != seen[0].radius),
            "抖动应体现在 x 或 radius 上"
        );
        let other = Dynamics::from_appearance(&json!({
            "seed": 2,
            "dynamics": {"jitter": 5.0, "scatter": 0.5, "size_variance": 0.25},
        }));
        assert_ne!(other.stamp_params(3, 50.0, 50.0, 6.0, 1.0), seen[3]);
    }

    #[test]
    fn pinned_values_for_seed_one_index_three() {
        let dynamics = Dynamics::from_appearance(&json!({
            "seed": 1,
            "dynamics": {"size_variance": 1.0},
        }));
        let params = dynamics.stamp_params(3, 0.0, 0.0, 10.0, 1.0);
        assert_eq!(params.radius, 7.201_895_713_806_152_f64);
        let other = dynamics.stamp_params(4, 0.0, 0.0, 10.0, 1.0).radius;
        assert_eq!(other, 15.411_670_207_977_295_f64);
        assert_ne!(other, 7.201_895_713_806_152_f64);
        assert_eq!(params.x, 0.0);
        assert_eq!(params.y, 0.0);
        assert_eq!(params.alpha, 1.0);
        assert_eq!(params.rotation, 0.0);
    }

    #[test]
    fn pinned_values_for_position_jitter() {
        let dynamics = Dynamics::from_appearance(&json!({
            "seed": 1,
            "dynamics": {"jitter": 5.0},
        }));
        let params = dynamics.stamp_params(3, 0.0, 0.0, 4.0, 1.0);
        assert_eq!(params.x, -1.989_521_503_448_486_3_f64);
        assert_eq!(params.y, 2.402_004_241_943_359_4_f64);
        assert!(libm::hypot(params.x, params.y) <= 5.0 + 1.0e-9);
    }

    #[test]
    fn jitter_is_pointwise_deterministic_for_every_index() {
        let dynamics = Dynamics::from_appearance(&json!({
            "seed": 987_654_321,
            "dynamics": {"jitter": 3.0, "scatter": 0.4, "opacity_jitter": 0.3, "rotation": true},
        }));
        for index in 0..64 {
            let a = dynamics.stamp_params(index, 3.5, -2.5, 9.0, 0.6);
            let b = dynamics.stamp_params(index, 3.5, -2.5, 9.0, 0.6);
            assert_eq!(a, b);
            assert!(a.radius >= 0.0);
            assert!((0.0..=1.0).contains(&a.alpha));
            assert!((0.0..std::f32::consts::TAU).contains(&a.rotation));
            let offset = libm::hypot(a.x - 3.5, a.y + 2.5);
            assert!(offset <= 3.0 + 1.0e-6, "offset={offset}");
        }
    }

    #[test]
    fn spacing_scale_is_deterministic_and_bounded() {
        let dynamics = Dynamics::from_appearance(&json!({
            "seed": 42,
            "dynamics": {"spacing_variance": 0.5},
        }));
        for index in 0..32 {
            let a = dynamics.spacing_scale(index);
            let b = dynamics.spacing_scale(index);
            assert_eq!(a.to_bits(), b.to_bits());
            assert!((0.5..=1.5).contains(&a), "scale={a}");
        }
        let closed = Dynamics::from_appearance(&closed());
        assert_eq!(closed.spacing_scale(3), 1.0);
    }

    #[test]
    fn extreme_inputs_are_clamped_without_panic() {
        let dynamics = Dynamics::from_appearance(&json!({
            "seed": u64::MAX,
            "dynamics": {
                "jitter": 1.0e30,
                "scatter": 1.0,
                "size_variance": 1.0,
                "rotation": true,
                "angle_variance": 3.0,
                "spacing_variance": 1.0,
                "count": 4,
                "opacity_jitter": 1.0,
            },
        }));
        let params = dynamics.stamp_params(u64::MAX, 0.0, 0.0, 0.0, 1.0);
        assert_eq!(params.radius, 0.0);
        assert!(params.alpha <= 1.0 && params.alpha >= 0.0);
        assert!(params.x.is_finite() && params.y.is_finite());
        assert!((0.0..std::f32::consts::TAU).contains(&params.rotation));
        let params = dynamics.stamp_params(1, 0.0, 0.0, 5.0, 4.0);
        assert_eq!(params.alpha, 1.0);
        let params = dynamics.stamp_params(1, 0.0, 0.0, 5.0, -3.0);
        assert_eq!(params.alpha, 0.0);
        let params = dynamics.stamp_params(2, 1.0, 1.0, -8.0, 0.5);
        assert_eq!(params.radius, 0.0);
        assert!(dynamics.spacing_scale(u64::MAX) >= 0.0);
    }

    #[test]
    fn texture_none_is_identity_modulation() {
        let texture = Texture::from_value(None);
        assert!(texture.is_identity());
        for (x, y, alpha) in [
            (0.0, 0.0, 0.0_f32),
            (1.5, 2.5, 0.25),
            (-100.0, 99.0, 0.5),
            (1.0e9, -1.0e9, 1.0),
        ] {
            assert_eq!(texture.modulate(x, y, alpha), alpha);
        }
        for value in [
            json!(null),
            json!("unknown"),
            json!({}),
            json!({"kind": "nope", "strength": 1.0}),
            json!({"kind": "noise", "strength": 0.0}),
        ] {
            let texture = Texture::from_value(Some(&value));
            assert!(texture.is_identity(), "value={value}");
            assert_eq!(texture.modulate(3.0, 4.0, 0.7), 0.7);
        }
        assert_eq!(
            Texture::from_value(Some(&json!("noise"))).kind,
            TextureKind::Noise
        );
        assert_eq!(
            Texture::from_value(Some(&json!("grain"))).kind,
            TextureKind::Grain
        );
    }

    #[test]
    fn noise_texture_is_constant_at_a_coordinate() {
        let texture = Texture::from_value(Some(&json!({
            "kind": "noise",
            "scale": 8.0,
            "strength": 1.0,
            "seed": 7,
        })));
        assert!(!texture.is_identity());
        for (x, y) in [
            (0.0, 0.0),
            (0.5, 0.5),
            (12.25, -3.75),
            (-1024.0, 2048.0),
            (1.0e6 + 0.5, 3.25),
        ] {
            let base = texture.sample(x, y);
            let again = texture.sample(x, y);
            assert_eq!(base.to_bits(), again.to_bits(), "坐标 ({x}, {y}) 必须恒定");
            assert!((0.0..=1.0).contains(&base), "noise={base}");
            assert_eq!(
                texture.modulate(x, y, 0.8).to_bits(),
                texture.modulate(x, y, 0.8).to_bits()
            );
        }
        let other = Texture::from_value(Some(&json!({
            "kind": "noise", "scale": 8.0, "strength": 1.0, "seed": 8,
        })));
        assert_ne!(texture.sample(12.25, -3.75), other.sample(12.25, -3.75));
        let grain = Texture::from_value(Some(&json!({
            "kind": "grain", "scale": 8.0, "strength": 1.0, "seed": 7,
        })));
        assert_ne!(texture.sample(12.25, -3.75), grain.sample(12.25, -3.75));
    }

    #[test]
    fn texture_modulation_stays_in_unit_range_and_uses_strength() {
        let texture = Texture::from_value(Some(&json!({
            "kind": "grain",
            "scale": 2.0,
            "strength": 0.5,
            "seed": 12345,
        })));
        let mut min = f32::MAX;
        let mut max = f32::MIN;
        for step in 0..4096 {
            let x = f64::from(step) * 0.37;
            let y = f64::from(step) * -0.11;
            let alpha = 1.0_f32;
            let out = texture.modulate(x, y, alpha);
            assert!((0.0..=1.0).contains(&out), "out={out}");
            assert!(out <= alpha, "纹理只能削弱，不能放大");
            assert!(out >= alpha * (1.0 - 0.5) - 1.0e-6);
            min = min.min(out);
            max = max.max(out);
        }
        assert!(max - min > 0.05, "纹理应有可见起伏：min={min} max={max}");
    }

    #[test]
    fn texture_extreme_values_do_not_panic() {
        let texture = Texture::from_value(Some(&json!({
            "kind": "noise",
            "scale": 1.0e30,
            "strength": 1.0e30,
            "seed": u64::MAX,
        })));
        assert!((0.0..=1.0).contains(&texture.modulate(0.0, 0.0, 0.5)));
        let texture = Texture::from_value(Some(&json!({
            "kind": "noise",
            "scale": -100.0,
            "strength": -5.0,
            "seed": 1,
        })));
        assert!(texture.is_identity());
        assert_eq!(texture.modulate(0.0, 0.0, 0.5), 0.5);
        let texture = Texture::from_value(Some(&json!({
            "kind": "grain", "scale": 4.0, "strength": 1.0, "seed": 3,
        })));
        for (x, y) in [
            (f64::MAX, f64::MIN),
            (1.0e300, -1.0e300),
            (f64::NAN, 0.0),
            (f64::INFINITY, f64::NEG_INFINITY),
        ] {
            let out = texture.modulate(x, y, 0.5);
            assert!((0.0..=1.0).contains(&out), "out={out}");
        }
    }

    #[test]
    fn texture_parse_uses_kind_defaults_and_seed() {
        let noise = Texture::from_value(Some(&json!({"kind": "noise"})));
        assert_eq!(noise.kind, TextureKind::Noise);
        assert_eq!(noise.scale, DEFAULT_NOISE_SCALE);
        assert_eq!(noise.strength, DEFAULT_STRENGTH);
        let grain = Texture::from_value(Some(&json!({"kind": "grain"})));
        assert_eq!(grain.scale, DEFAULT_NOISE_SCALE / GRAIN_FREQUENCY);
        let tiny = Texture::from_value(Some(
            &json!({"kind": "noise", "scale": 0.0, "strength": 1.0}),
        ));
        assert_eq!(tiny.scale, 0.5);
        assert_eq!(noise.seed, 0);
        assert_eq!(Texture::default(), Texture::none());
    }
}
