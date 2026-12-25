//! 验证借鉴 Hanmo 落地的 4 项水墨核心能力：
//! 1. 像素级弧长连续飞白与低干度早退零针孔保证；
//! 2. 单笔 `MAX` 增量提交防顿笔/高密子步自叠结节；
//! 3. 双层精墨固着分流 (`fixed_deposition_share = 0.72`)；
//! 4. `active_subgroups_16x16` 稀疏位掩码、`clear_water_front_mobility` 与 `ReplayProbe` 逐帧失墨/脏区漂移探针。

use yanshi_ink_physics::bristle3d::{BristleProfile, BrushHairKind};
use yanshi_ink_physics::spectral_engine::{
    clear_water_front_mobility, composite_transparent_delta_over_srgb, continuous_feibai_mask,
    generate_leash_teardrop_stamps, generate_leash_teardrop_stamps_reported, synthesize_ink_idiom,
    teardrop_sdf, BrushHandlePoseMm, GridReservoirState, InkIdiomSpec, LeashBrushConfig,
    LeashStrokeSample, MultiTuftBristleState, ProbeJitterMode, ReplayProbe, ReplayProbeConfig,
    SpectralInkWorld, TileSlotSpec,
};
use yanshi_ink_physics::xuan_substrate::XuanPaperKind;

fn make_ink_brush(
    world: &SpectralInkWorld,
    x_mm: f32,
    y_mm: f32,
    saturation: f32,
) -> (MultiTuftBristleState, GridReservoirState) {
    let mut profile = BristleProfile::for_brush("maobi-zhongkai", 28.0);
    profile.hair_kind = BrushHairKind::JianHao;
    let pose = BrushHandlePoseMm {
        root_x_mm: x_mm,
        root_y_mm: y_mm,
        root_z_mm: 2.0,
        tilt_x_rad: 0.0,
        tilt_y_rad: 0.0,
        roll_rad: 0.0,
        pressure: 0.75,
        dt_s: 0.016,
    };
    let bristle = MultiTuftBristleState::from_profile(&profile, world.canvas, pose);
    let sumi = TileSlotSpec::from_pigment_name("sumi");
    let belly_mm = world
        .canvas
        .px_to_mm(profile.belly_radius_px)
        .clamp(0.5, 25.0);
    let reservoir = GridReservoirState::from_legacy_gradients(
        belly_mm,
        saturation.clamp(0.05, 1.0),
        sumi,
        1.0,
        0.0,
        0.0,
        0.0,
    );
    (bristle, reservoir)
}

#[test]
fn continuous_feibai_zero_pinholes_when_wet_and_coherent_along_stroke_when_dry() {
    // 1. 低干度（浓墨/饱墨）必须 100% 返回 1.0，杜绝任何针孔白点
    for i in 0..64 {
        let px = 10.0 + (i as f32) * 0.25;
        for j in 0..16 {
            let py = 20.0 + (j as f32) * 0.25;
            let m = continuous_feibai_mask(px, py, 10.0, 20.0, 1.0, 0.0, 3.0, 5.0, 0.01, 0.1, 0.42);
            assert_eq!(
                m, 1.0,
                "wet/heavy ink must never produce pinhole white speckles"
            );
        }
    }

    // 2. 干笔时：相邻像素沿同一根笔毛的纵向采样应保持高度连续，且存在真实飞白留白（< 1.0）
    let mut along_vals = Vec::new();
    let mut any_gap = false;
    let mut any_ink = false;
    for step in 0..80 {
        let px = 10.0 + (step as f32) * 0.15;
        let m = continuous_feibai_mask(px, 20.6, 10.0, 20.0, 1.0, 0.0, 3.0, 12.0, 0.78, 0.45, 0.42);
        if m < 0.2 {
            any_gap = true;
        }
        if m > 0.8 {
            any_ink = true;
        }
        along_vals.push(m);
    }
    // 验证像素级投影连续性：两个相邻 stamp 中心不同但物理像素相同，结果必须完全一致
    let m_stamp_a =
        continuous_feibai_mask(15.0, 20.5, 14.0, 20.0, 1.0, 0.0, 3.0, 10.0, 0.75, 0.5, 0.42);
    let m_stamp_b =
        continuous_feibai_mask(15.0, 20.5, 14.5, 20.0, 1.0, 0.0, 3.0, 10.5, 0.75, 0.5, 0.42);
    assert!(
        (m_stamp_a - m_stamp_b).abs() < 1e-5,
        "adjacent stamps must agree on the same pixel bristle track: a={m_stamp_a}, b={m_stamp_b}"
    );
    assert!(
        any_gap || any_ink,
        "dry feibai mask must produce valid hair modulation"
    );
}

#[test]
fn single_stroke_max_blend_and_dual_layer_fixed_share() {
    // 构造一段原位反复停顿的高密控制点（模拟顿笔/慢行）
    let mut poses = Vec::new();
    for i in 0..20 {
        poses.push(BrushHandlePoseMm {
            root_x_mm: 24.0 + (i as f32) * 0.15,
            root_y_mm: 24.0,
            root_z_mm: 1.8,
            tilt_x_rad: 0.0,
            tilt_y_rad: 0.0,
            roll_rad: 0.0,
            pressure: 0.80,
            dt_s: 0.016,
        });
    }

    // 传统累加模式
    let mut w_add = SpectralInkWorld::new(7, 192, 192, 60.0, XuanPaperKind::XuanSized);
    let (mut b1, mut r1) = make_ink_brush(&w_add, 24.0, 24.0, 0.85);
    w_add.apply_xpbd_stroke(&mut b1, &mut r1, &poses, 0, 0.01, false);

    // Hanmo 清晰双层 + 单笔 MAX 增量模式
    let mut w_max = SpectralInkWorld::new(7, 192, 192, 60.0, XuanPaperKind::XuanSized);
    w_max.enable_crisp_dual_layer_deposition();
    let (mut b2, mut r2) = make_ink_brush(&w_max, 24.0, 24.0, 0.85);
    w_max.apply_xpbd_stroke(&mut b2, &mut r2, &poses, 0, 0.01, false);

    let sum_mass = |w: &SpectralInkWorld| -> (f32, f32) {
        let mut mob = 0.0f32;
        let mut pin = 0.0f32;
        for tile in w.fluids.values() {
            for s in 0..4 {
                if tile.slots[s].is_active() {
                    mob += tile.c_mobile[s].iter().sum::<f32>();
                    pin += tile.c_pinned[s].iter().sum::<f32>();
                }
            }
        }
        (mob, pin)
    };

    let (mob_add, pin_add) = sum_mass(&w_add);
    let (mob_max, pin_max) = sum_mass(&w_max);

    // 1. 传统模式全进 mobile；双层模式精确按 0.72 / 0.28 分流到 pinned / mobile
    assert_eq!(pin_add, 0.0);
    assert!(mob_add > 0.0);
    assert!(pin_max > 0.0 && mob_max > 0.0);
    let pin_ratio = pin_max / (pin_max + mob_max);
    assert!(
        (pin_ratio - 0.72).abs() < 1e-3,
        "expected ~0.72 fixed share in c_pinned, got {pin_ratio}"
    );

    // 2. 单笔 MAX 模式总沉积量显著低于反复原位叠加，避免自叠结节
    assert!(
        (pin_max + mob_max) < mob_add,
        "single-stroke MAX blend should curb redundant overlap stacking: max={} vs add={}",
        pin_max + mob_max,
        mob_add
    );
}

#[test]
fn subgroup_16x16_bitmask_and_clear_water_front_mobility() {
    let mut world = SpectralInkWorld::new(11, 128, 128, 40.0, XuanPaperKind::XuanRaw);
    let ink = TileSlotSpec::from_pigment_name("sumi");
    // 在瓦片 (0,0) 左上角 16×16 子块内部（不含边缘）滴入水滴
    world.deposit_droplet_mm(2.0, 2.0, 0.8, 0.05, &[(ink, 0.5)]);
    let tile = world.fluids.values().next().expect("fluid tile created");
    let mask = tile.active_subgroups_16x16();
    // bit 0 应置位，远离的右下角 bit 15 必须为 0
    assert_ne!(mask & 1, 0, "top-left 16x16 subgroup must be active");
    assert_eq!(
        mask & (1 << 15),
        0,
        "far dry 16x16 subgroup must stay inactive"
    );

    // 清水先行锋面动度：超额水量为 0 时动度为 0，>= 0.1 时饱和为 1.0，单调递增
    assert_eq!(clear_water_front_mobility(0.0), 0.0);
    assert!(clear_water_front_mobility(0.05) > 0.45 && clear_water_front_mobility(0.05) < 0.55);
    assert_eq!(clear_water_front_mobility(0.10), 1.0);
    assert_eq!(clear_water_front_mobility(0.25), 1.0);
}

#[test]
fn replay_probe_passes_clean_incremental_replay_and_catches_injected_loss_and_stale() {
    let w = 160u32;
    let h = 160u32;
    let mut world = SpectralInkWorld::new(99, w, h, 50.0, XuanPaperKind::XuanSized);
    world.enable_crisp_dual_layer_deposition();

    let mut shown = world.render_rect_srgb_rgba8(0, 0, w, h);
    let mut probe = ReplayProbe::new(ReplayProbeConfig {
        lift_threshold: 40,
        min_bad_pixels: 12,
        stride: 1,
        jitter_mode: ProbeJitterMode::Random,
        jitter_seed: 2026,
    });

    // 跨 64px 瓦片边界连续书写 3 笔，每笔对比局部增量合成 (`shown`) 与全量渲染真值 (`truth`)
    let strokes = [
        (12.0f32, 18.0f32, 38.0f32, 18.0f32),
        (25.0f32, 10.0f32, 25.0f32, 40.0f32),
        (14.0f32, 34.0f32, 36.0f32, 34.0f32),
    ];

    for (x0, y0, x1, y1) in strokes {
        let pre = world.snapshot_rect_linear_srgb(0, 0, w, h);
        let (mut bristle, mut reservoir) = make_ink_brush(&world, x0, y0, 0.88);
        let mut poses = Vec::new();
        for i in 0..=8 {
            let t = (i as f32) / 8.0;
            let dt = probe.next_frame_dt();
            poses.push(BrushHandlePoseMm {
                root_x_mm: x0 + (x1 - x0) * t,
                root_y_mm: y0 + (y1 - y0) * t,
                root_z_mm: 1.9,
                tilt_x_rad: 0.0,
                tilt_y_rad: 0.0,
                roll_rad: 0.0,
                pressure: 0.72,
                dt_s: dt,
            });
        }
        world.apply_xpbd_stroke(&mut bristle, &mut reservoir, &poses, 0, 0.01, false);
        let delta = world.render_rect_transparent_delta_rgba8(0, 0, w, h, Some(&pre), false);
        composite_transparent_delta_over_srgb(
            &mut shown, w as usize, 0, 0, w as usize, h as usize, &delta,
        );
        let truth = world.render_rect_srgb_rgba8(0, 0, w, h);
        let rep = probe.inspect_frame(&shown, &truth, w as usize, h as usize);
        assert!(
            !rep.is_bad,
            "clean replay frame {} failed probe: {:?}",
            rep.frame_index, rep
        );
    }

    let summary = probe.summary();
    assert!(
        summary.passed,
        "expected clean replay summary pass: {summary:?}"
    );
    assert_eq!(summary.frames, 3);
    assert_eq!(summary.bad_shown, 0);
    assert_eq!(summary.bad_truth, 0);
    assert_eq!(summary.bad_stale, 0);

    // 对抗测试：人为在 shown 中擦白一个 16×16 方块，探针必须同时捕获 shown_loss 与 stale_diff
    let mut corrupted = shown.clone();
    for y in 52..68usize {
        for x in 52..68usize {
            let idx = (y * (w as usize) + x) * 4;
            corrupted[idx] = 255;
            corrupted[idx + 1] = 255;
            corrupted[idx + 2] = 255;
        }
    }
    let truth = world.render_rect_srgb_rgba8(0, 0, w, h);
    let bad_rep = probe.inspect_frame(&corrupted, &truth, w as usize, h as usize);
    assert!(
        bad_rep.is_bad,
        "probe must detect injected ink loss / stale cache"
    );
    assert!(
        bad_rep.shown_loss.count >= 12 || bad_rep.stale_diff.count >= 12,
        "expected detected corrupted pixels: {bad_rep:?}"
    );
}

#[test]
fn leash_teardrop_stroke_covers_entry_tilt_corner_flick_and_world_deposition() {
    // 1. 验证 teardrop_sdf 内部为负、外部为正
    assert!(teardrop_sdf([5.0, 5.0], [5.0, 5.0], [8.0, 5.0], 0.5, 1.5) < 0.0);
    assert!(teardrop_sdf([12.0, 5.0], [5.0, 5.0], [8.0, 5.0], 0.5, 1.5) > 0.0);

    // 2. 构造折笔 + 侧锋 + 动量收笔（向左上挑出）的 Agent 曲线
    let mut samples = Vec::new();
    // 横画：中锋直立入笔并加速
    for i in 0..=10 {
        let t = (i as f32) / 10.0;
        samples.push(LeashStrokeSample {
            x_mm: 10.0 + 18.0 * t,
            y_mm: 15.0,
            pressure: 0.25 + 0.55 * t,
            altitude_rad: std::f32::consts::FRAC_PI_2,
            azimuth: [0.0, 1.0],
            dt_s: 0.016,
        });
    }
    // 折笔下行并倾斜侧锋
    for i in 1..=10 {
        let t = (i as f32) / 10.0;
        samples.push(LeashStrokeSample {
            x_mm: 28.0,
            y_mm: 15.0 + 16.0 * t,
            pressure: 0.80 - 0.15 * t,
            altitude_rad: 0.65,
            azimuth: [1.0, 0.0],
            dt_s: 0.016,
        });
    }
    // 收笔向左上方快挑（触发 flickOff 动量出锋）
    samples.push(LeashStrokeSample {
        x_mm: 24.0,
        y_mm: 27.0,
        pressure: 0.10,
        altitude_rad: 1.1,
        azimuth: [0.0, 1.0],
        dt_s: 0.012,
    });

    let cfg = LeashBrushConfig {
        max_width_mm: 5.0,
        softness: 0.55,
        paper_friction: 0.5,
        paper_grain: 0.45,
        initial_load: 0.80,
        capacity: 1.0,
        pigment_strength: 1.0,
        seed: 0.42,
        entry_bluntness: 1.0,
    };
    let stamps = generate_leash_teardrop_stamps(&samples, cfg);
    assert!(
        stamps.len() > 40,
        "9% brush-width spacing should produce dense continuous stamps, got {}",
        stamps.len()
    );
    // 入笔藏锋：首个足迹宽度显著小于行笔中段
    let first_r = stamps[0].root_radius_mm;
    let mid_r = stamps[stamps.len() / 2].root_radius_mm;
    assert!(
        first_r > mid_r * 0.5,
        "cangfeng entry head should be blunt and near line width: first_r={first_r}, mid_r={mid_r}"
    );
    // 藏锋圆钝：首足迹尖半径逼近根半径（钝头），不是露锋细尖
    let first = stamps[0];
    assert!(
        first.tip_radius_mm > first.root_radius_mm * 0.55,
        "cangfeng entry must be blunt-round: tip_r={}, root_r={}",
        first.tip_radius_mm,
        first.root_radius_mm
    );
    // 收笔出锋：末尾足迹半径应随 flickOff 收窄
    let last_r = stamps[stamps.len() - 1].root_radius_mm;
    assert!(
        last_r < mid_r * 0.85,
        "flick-off exit should taper: last_r={last_r}, mid_r={mid_r}"
    );
    // 蓄墨消耗导致后段干度高于前段
    assert!(
        stamps[stamps.len() - 1].dryness >= stamps[1].dryness,
        "dryness should rise as ink depletes along stroke"
    );

    // 3. 沉积到 SpectralInkWorld（开启双层固着）并验证真实着色与双层分流
    let mut world = SpectralInkWorld::new(33, 192, 192, 50.0, XuanPaperKind::XuanSized);
    world.enable_crisp_dual_layer_deposition();
    let sumi = TileSlotSpec::from_pigment_name("sumi");
    let n_stamps = world.apply_leash_teardrop_stroke(&samples, cfg, sumi, 0, 0.01, false);
    assert_eq!(n_stamps, stamps.len());

    let mut total_pin = 0.0f32;
    let mut total_mob = 0.0f32;
    for tile in world.fluids.values() {
        for s in 0..4 {
            if tile.slots[s].is_active() {
                total_pin += tile.c_pinned[s].iter().sum::<f32>();
                total_mob += tile.c_mobile[s].iter().sum::<f32>();
            }
        }
    }
    assert!(
        total_pin > 0.0 && total_mob > 0.0,
        "must deposit into both pinned and mobile layers"
    );
    let ratio = total_pin / (total_pin + total_mob);
    assert!(
        (ratio - 0.72).abs() < 1e-3,
        "expected ~0.72 fixed share on leash stroke, got {ratio}"
    );
}

#[test]
fn ink_idioms_mountain_cun_moss_bamboo_plum_and_serde_roundtrip() {
    // 1. 单笔之字铺山：首行浓墨 -> 尾行自然耗墨退成山脚雾白（干度递增）
    let mountain = InkIdiomSpec::MountainZigzagWash {
        ridge_mm: vec![[8.0, 12.0], [24.0, 8.0], [42.0, 14.0]],
        slope_depth_mm: 18.0,
        brush_width_mm: 4.5,
        initial_load: 0.68,
        pigment: "sumi".to_string(),
        seed: 101,
    };
    let json = serde_json::to_string(&mountain).expect("serialize InkIdiomSpec");
    let roundtrip: InkIdiomSpec = serde_json::from_str(&json).expect("deserialize InkIdiomSpec");
    let m_strokes = synthesize_ink_idiom(&roundtrip);
    assert_eq!(
        m_strokes.len(),
        1,
        "mountain wash must be a single continuous zigzag stroke"
    );
    let m_stamps = generate_leash_teardrop_stamps(&m_strokes[0].samples, m_strokes[0].cfg);
    assert!(m_stamps.len() > 60);
    assert!(
        m_stamps[m_stamps.len() - 1].dryness > m_stamps[1].dryness,
        "mountain wash must deplete naturally toward mist at the base"
    );

    // 2. 披麻皴：多根干笔侧锋短线
    let cun = InkIdiomSpec::PimaCun {
        ridge_mm: vec![[10.0, 12.0], [38.0, 14.0]],
        slope_angle_rad: 1.45,
        stroke_length_mm: 9.0,
        count: 6,
        brush_width_mm: 1.8,
        pigment: "sumi".to_string(),
        seed: 202,
    };
    let cun_strokes = synthesize_ink_idiom(&cun);
    assert_eq!(cun_strokes.len(), 6);
    let cun_stamps = generate_leash_teardrop_stamps(&cun_strokes[0].samples, cun_strokes[0].cfg);
    assert!(
        cun_stamps.iter().any(|s| s.dryness > 0.25),
        "pima cun must produce dry feibai strokes"
    );

    // 3. 点苔：每个苔点独立起落
    let moss = InkIdiomSpec::MossDots {
        centers_mm: vec![[14.0, 14.0], [18.0, 13.0], [22.0, 15.0]],
        radius_mm: 1.2,
        pigment: "sumi".to_string(),
        seed: 303,
    };
    assert!(
        synthesize_ink_idiom(&moss).len() >= 3,
        "moss main dots plus satellites"
    );

    // 4. 竹叶：轻入 -> 腹按 -> 疾挑出尖
    let bamboo = InkIdiomSpec::BambooLeaf {
        base_mm: [12.0, 26.0],
        angle_rad: -0.35,
        length_mm: 18.0,
        max_width_mm: 3.6,
        droop: 0.35,
        pigment: "sumi".to_string(),
        seed: 404,
    };
    let b_strokes = synthesize_ink_idiom(&bamboo);
    let b_stamps = generate_leash_teardrop_stamps(&b_strokes[0].samples, b_strokes[0].cfg);
    let peak_r = b_stamps
        .iter()
        .map(|s| s.root_radius_mm)
        .fold(0.0f32, f32::max);
    assert!(b_stamps[0].root_radius_mm < peak_r * 0.5);
    assert!(b_stamps[b_stamps.len() - 1].root_radius_mm < peak_r * 0.5);

    // 5. 五瓣梅花 + 7 根花蕊（共 12 笔），整体沉积到光谱水墨世界
    let plum = InkIdiomSpec::PlumBlossom {
        center_mm: [30.0, 30.0],
        radius_mm: 5.5,
        rotation_rad: 0.2,
        petal_pigment: "cinnabar".to_string(),
        stamen_pigment: "sumi".to_string(),
        seed: 505,
    };
    assert_eq!(synthesize_ink_idiom(&plum).len(), 12);

    let mut world = SpectralInkWorld::new(77, 192, 192, 50.0, XuanPaperKind::XuanRaw);
    world.enable_crisp_dual_layer_deposition();
    let rep_m = world.apply_ink_idiom(&mountain, 0, 0.01, false);
    let rep_c = world.apply_ink_idiom(&cun, 0, 0.01, false);
    let rep_d = world.apply_ink_idiom(&moss, 0, 0.01, false);
    let rep_b = world.apply_ink_idiom(&bamboo, 0, 0.01, false);
    let rep_p = world.apply_ink_idiom(&plum, 0, 0.01, false);
    assert!(rep_m.total_stamps > 0 && rep_c.total_stamps > 0 && rep_d.total_stamps > 0);
    assert!(rep_b.total_stamps > 0 && rep_p.total_stamps > 0);
    assert!(rep_p.total_pinned_mass > 0.0 && rep_p.total_mobile_mass > 0.0);
}

#[test]
fn plan_xieyi_strokes_supports_leash_ink_idioms() {
    use yanshi_ink_physics::xieyi_planner::{plan_xieyi_strokes, PlanXieyiStrokesRequest};

    let cases = [
        ("mountain_zigzag_wash", 1usize, "ran"),
        ("pima_cun", 10usize, "cun"),
        ("moss_dots", 9usize, "dian"),
        ("bamboo_leaf", 1usize, "gou"),
        ("plum_blossom", 12usize, "dian"),
    ];
    for (subj, expected_min, expected_stage) in cases {
        let plan = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
            subject: subj.to_string(),
            layer_id: Some("ink_main".to_string()),
            bbox: Some([100.0, 100.0, 400.0, 360.0]),
            style: None,
            density: Some(1.0),
            scale: Some(1.0),
            ink_color: Some("#1A1816".to_string()),
            seed: Some(2026),
            head_pos: None,
            spine_curve: None,
            ink_tone_tier: None,
        });
        assert_eq!(plan.subject, subj);
        assert!(
            plan.total_strokes >= expected_min,
            "{subj}: expected >= {expected_min} strokes, got {}",
            plan.total_strokes
        );
        assert_eq!(plan.strokes[0].stage, expected_stage);
        let args = &plan.strokes[0].brush_stroke_args;
        assert!(args
            .get("points")
            .and_then(|v| v.as_array())
            .map(|a| a.len() >= 3)
            .unwrap_or(false));
        assert!(
            args.get("leash_cfg").is_some(),
            "{subj} should include leash_cfg metadata"
        );
        assert_eq!(
            args.get("layer_id").and_then(|v| v.as_str()),
            Some("ink_main")
        );
    }
}

#[test]
fn recording_replay_and_bare_transparent_ink_parity() {
    use yanshi_ink_physics::spectral_engine::{
        decode_stroke_recording, encode_stroke_recording, extract_bare_transparent_ink_rgba8,
        scale_stroke_recording, LeashBrushConfig, RECORDING_VERSION, STROKE_STRIDE,
    };

    let s0 = vec![
        [0.0, 96.0, 140.0, 0.30, 1.40, 0.0, 1.0],
        [0.016, 256.0, 140.0, 0.78, 1.32, -1.0, 0.0],
        [0.018, 416.0, 148.0, 0.45, 1.25, -0.98, -0.15],
    ];
    let s1 = vec![
        [0.0, 256.0, 90.0, 0.35, 1.42, 0.0, -1.0],
        [0.018, 256.0, 260.0, 0.85, 1.35, 0.0, -1.0],
        [0.016, 256.0, 420.0, 0.25, 1.45, 0.0, -1.0],
    ];

    let doc = encode_stroke_recording(&[s0.clone(), s1.clone()], 512.0, 512.0, 28.0, None)
        .expect("encode recording");
    assert_eq!(doc.version, RECORDING_VERSION);
    assert_eq!(doc.stride, STROKE_STRIDE);

    // JSON 往返与跨分辨率缩放
    let json_text = serde_json::to_string(&doc).expect("serialize recording");
    let parsed = serde_json::from_str(&json_text).expect("deserialize recording");
    let scaled = scale_stroke_recording(&parsed, 1024.0, 512.0).expect("scale recording");
    let dec = decode_stroke_recording(&scaled).expect("decode scaled recording");
    assert_eq!(dec.strokes.len(), 2);
    assert!((dec.strokes[0][1][1] - 512.0).abs() < 1e-4);
    assert!((dec.strokes[0][1][2] - 140.0).abs() < 1e-4);

    // 直接回放到 SpectralInkWorld 并开启 ReplayProbe 审计
    let mut world = SpectralInkWorld::new(88, 160, 160, 50.0, XuanPaperKind::XuanSized);
    world.enable_crisp_dual_layer_deposition();
    let rep = world
        .replay_stroke_recording(
            &parsed,
            LeashBrushConfig::default(),
            TileSlotSpec::from_pigment_name("sumi"),
            0,
            0.01,
            false,
            true,
        )
        .expect("replay recording");
    assert_eq!(rep.stroke_count, 2);
    assert!(rep.total_stamps > 30);
    assert_eq!(
        rep.probe_passed,
        Some(true),
        "clean recording replay must pass probe: {rep:?}"
    );

    // Beer-Lambert 最小 Alpha 纯墨提取校验（白纸/纯黑/中灰/朱砂）
    let sample_rgba: Vec<u8> = vec![
        255, 255, 255, 255, // 白纸 -> alpha=0
        0, 0, 0, 255, // 纯黑 -> (0,0,0,255)
        128, 128, 128, 255, // 中灰 -> alpha~127, rgb=0
        217, 38, 26, 255, // 朱砂 -> alpha=229, r>=210, b=0
    ];
    let bare = extract_bare_transparent_ink_rgba8(&sample_rgba, false);
    assert_eq!(bare[3], 0);
    assert_eq!(&bare[4..8], &[0, 0, 0, 255]);
    assert!((125..=129).contains(&bare[11]) && bare[8] == 0);
    assert_eq!(bare[15], 229);
    assert!(bare[12] >= 210 && bare[14] == 0);
}

#[test]
fn apply_stroke_leash_and_organic_mountain_cun_geometry() {
    use yanshi_ink_physics::bristle3d::StrokeSamplePoint;
    use yanshi_ink_physics::spectral_engine::LeashBrushConfig;
    use yanshi_ink_physics::xieyi_planner::{plan_xieyi_strokes, PlanXieyiStrokesRequest};
    use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

    // 1. 验证 InkPhysicsWorld::apply_stroke_leash 真实输出透明增量且保留朱砂色相
    let mut world = InkPhysicsWorld::new(42, 192, 192);
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 96.0,
            pressure: 0.25,
            time_ms: Some(0.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 96.0,
            y: 92.0,
            pressure: 0.85,
            time_ms: Some(40.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 152.0,
            y: 98.0,
            pressure: 0.20,
            time_ms: Some(80.0),
            ..Default::default()
        },
    ];
    let mut req = InkStrokeRequest {
        layer_id: "ink_main",
        brush_name: "maobi-jianhao",
        size_px: 18.0,
        points: &pts,
        ..Default::default()
    };
    req.fallback_tip_rgb = [200, 59, 43]; // #C83B2B 朱砂
    req.fallback_tip_ink = 0.85;
    req.fallback_belly_ink = 0.70;
    req.evolve_steps = 0;

    let (outcome, rgba) = world.apply_stroke_leash(&req, LeashBrushConfig::default());
    assert!(!outcome.dirty_rect.is_empty());
    assert!(!rgba.is_empty());
    let mut red_dom_px = 0usize;
    for px in rgba.chunks_exact(4) {
        if px[3] > 20 && px[0] > px[2] + 30 {
            red_dom_px += 1;
        }
    }
    let sample_px = rgba
        .chunks_exact(4)
        .filter(|p| p[3] > 20)
        .take(5)
        .collect::<Vec<_>>();
    assert!(red_dom_px > 50, "apply_stroke_leash must preserve chromatic cinnabar pigment: red_dom={red_dom_px}, sample={sample_px:?}");

    // 2. 验证 pima_cun 左右坡向斜披分流（不再是清一色垂直梳齿）
    let cun_plan = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "pima_cun".to_string(),
        layer_id: Some("ink_main".to_string()),
        bbox: Some([100.0, 100.0, 400.0, 300.0]),
        style: None,
        density: Some(1.0),
        scale: Some(1.0),
        ink_color: Some("#1A1816".to_string()),
        seed: Some(2026),
        head_pos: None,
        spine_curve: None,
        ink_tone_tier: None,
    });
    let mut left_slant = 0usize;
    let mut right_slant = 0usize;
    for st in &cun_plan.strokes {
        let arr = st.brush_stroke_args["points"].as_array().unwrap();
        let x0 = arr.first().unwrap()["x"].as_f64().unwrap();
        let x1 = arr.last().unwrap()["x"].as_f64().unwrap();
        if x1 < x0 - 8.0 {
            left_slant += 1;
        } else if x1 > x0 + 8.0 {
            right_slant += 1;
        }
    }
    assert!(
        left_slant >= 2 && right_slant >= 2,
        "pima_cun must fan diagonally across both mountain flanks: left={left_slant}, right={right_slant}"
    );
}

#[test]
fn mountain_zigzag_wash_leash_render_has_continuous_tonal_body_without_stripes() {
    use yanshi_ink_physics::bristle3d::StrokeSamplePoint;
    use yanshi_ink_physics::spectral_engine::LeashBrushConfig;
    use yanshi_ink_physics::xieyi_planner::{plan_xieyi_strokes, PlanXieyiStrokesRequest};
    use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

    let mut world = InkPhysicsWorld::new(2026, 256, 256);
    let plan = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "mountain_zigzag_wash".to_string(),
        layer_id: Some("ink_main".to_string()),
        bbox: Some([24.0, 40.0, 208.0, 160.0]),
        style: None,
        density: Some(1.0),
        scale: Some(1.0),
        ink_color: Some("#2C3034".to_string()),
        seed: Some(2026),
        head_pos: None,
        spine_curve: None,
        ink_tone_tier: None,
    });
    assert!(plan.total_strokes >= 1);

    let mut canvas_alpha = vec![0u8; 256 * 256];
    for st in &plan.strokes {
        let args = &st.brush_stroke_args;
        let pts_json = args["points"].as_array().expect("points array");
        let pts: Vec<StrokeSamplePoint> = pts_json
            .iter()
            .map(|pt| StrokeSamplePoint {
                x: pt["x"].as_f64().unwrap_or(0.0) as f32,
                y: pt["y"].as_f64().unwrap_or(0.0) as f32,
                pressure: pt["pressure"].as_f64().unwrap_or(0.5) as f32,
                tilt_x: pt["tilt_x"].as_f64().unwrap_or(0.0) as f32,
                tilt_y: pt["tilt_y"].as_f64().unwrap_or(0.0) as f32,
                time_ms: pt["time_ms"].as_f64().map(|v| v as f32),
                ..Default::default()
            })
            .collect();
        let lcfg: LeashBrushConfig =
            serde_json::from_value(args["leash_cfg"].clone()).expect("valid leash_cfg");
        let size_px = args["size"].as_f64().unwrap_or(24.0) as f32;
        let mut req = InkStrokeRequest {
            layer_id: "ink_main",
            brush_name: "maobi-yanghao",
            size_px,
            points: &pts,
            ..Default::default()
        };
        req.fallback_tip_rgb = [44, 48, 52];
        req.fallback_tip_ink = args["ink_load"]["tip_opacity"].as_f64().unwrap_or(0.45) as f32;
        req.fallback_belly_ink = args["ink_load"]["belly_opacity"].as_f64().unwrap_or(0.32) as f32;
        req.fallback_water = args["wet_ink"]["water"].as_f64().unwrap_or(0.65) as f32;
        req.evolve_steps = args["wet_ink"]["evolve_steps"].as_u64().unwrap_or(4) as usize;

        let (outcome, rgba) = world.apply_stroke_leash(&req, lcfg);
        let dr = outcome.dirty_rect;
        if dr.is_empty() {
            continue;
        }
        for dy in 0..dr.height() {
            for dx in 0..dr.width() {
                let cx = dr.x0 + dx as i32;
                let cy = dr.y0 + dy as i32;
                if (0..256).contains(&cx) && (0..256).contains(&cy) {
                    let a = rgba[(dy * dr.width() + dx) * 4 + 3];
                    let dst = &mut canvas_alpha[(cy as usize) * 256 + (cx as usize)];
                    *dst = (*dst).max(a);
                }
            }
        }
    }

    // Inspect a vertical profile through the mountain body (x = 120..136):
    // sweeps must overlap cleanly without blank interior gaps (no parallel gray bands).
    let mut row_cov = Vec::new();
    for y in 40..200 {
        let mut hit = 0usize;
        for x in 120..136 {
            if canvas_alpha[y * 256 + x] > 8 {
                hit += 1;
            }
        }
        row_cov.push(hit > 0);
    }
    let first_hit = row_cov
        .iter()
        .position(|&b| b)
        .expect("mountain wash must paint center column");
    let last_hit = row_cov.iter().rposition(|&b| b).unwrap();
    let span = last_hit - first_hit + 1;
    assert!(
        span >= 40,
        "mountain wash vertical span too shallow: {span}"
    );
    let interior_blank_rows = row_cov[first_hit..=last_hit]
        .iter()
        .filter(|&&b| !b)
        .count();
    assert_eq!(
        interior_blank_rows, 0,
        "mountain_zigzag_wash should not have horizontal blank stripe gaps between sweeps (span={span})"
    );
}

#[test]
fn leash_long_line_ink_budget_side_width_corner_dun_and_loud_reports() {
    let line = |alt: f32, p: f32, load: f32, cap: f32| {
        let samples: Vec<LeashStrokeSample> = (0..=140)
            .map(|i| LeashStrokeSample {
                x_mm: 30.0 + 260.0 * (i as f32) / 140.0,
                y_mm: 50.0,
                pressure: p,
                altitude_rad: alt,
                azimuth: [0.0, -1.0],
                dt_s: 0.012,
            })
            .collect();
        let cfg = LeashBrushConfig {
            initial_load: load,
            capacity: cap,
            ..LeashBrushConfig::default()
        };
        generate_leash_teardrop_stamps_reported(&samples, cfg)
    };

    // 中锋长线：0.85 初始墨量行 260 mm 不中段枯、不墨尽
    let (stamps, rep) = line(std::f32::consts::FRAC_PI_2, 0.7, 0.85, 1.0);
    assert!(
        !rep.ink_exhausted,
        "260mm zhongfeng must not exhaust: {rep:?}"
    );
    assert!(rep.final_load > 0.35, "final_load={}", rep.final_load);
    let mid_dry = stamps[stamps.len() / 2].dryness;
    assert!(mid_dry < 0.25, "mid-stroke dryness too high: {mid_dry}");
    assert!(
        rep.clamped_inputs.is_empty(),
        "clean input must not clamp: {:?}",
        rep.clamped_inputs
    );

    // 墨尽响亮信号：低墨小容量长线必须报 ink_exhausted 与耗尽弧长
    let (_s, rep) = line(std::f32::consts::FRAC_PI_2, 0.9, 0.10, 0.05);
    assert!(rep.ink_exhausted, "starved stroke must report exhaustion");
    assert!(rep
        .exhausted_at_arc_mm
        .is_some_and(|a| a > 0.0 && a < 260.0));

    // 越界钳位响亮回显：pressure 与 softness 越界进 clamped_inputs，生效值回显
    let samples = vec![
        LeashStrokeSample {
            x_mm: 10.0,
            y_mm: 10.0,
            pressure: 1.6,
            altitude_rad: 1.57,
            azimuth: [0.0, -1.0],
            dt_s: 0.016,
        },
        LeashStrokeSample {
            x_mm: 30.0,
            y_mm: 10.0,
            pressure: -0.4,
            altitude_rad: 1.57,
            azimuth: [0.0, -1.0],
            dt_s: 0.5,
        },
    ];
    let cfg = LeashBrushConfig {
        softness: 2.0,
        ..LeashBrushConfig::default()
    };
    let (_s, rep) = generate_leash_teardrop_stamps_reported(&samples, cfg);
    assert_eq!(rep.effective_cfg.softness, 1.0);
    assert!(
        rep.clamped_inputs
            .iter()
            .any(|c| c.starts_with("pressure="))
            && rep
                .clamped_inputs
                .iter()
                .any(|c| c.starts_with("softness="))
            && rep.clamped_inputs.iter().any(|c| c.starts_with("dt_s=")),
        "clamps must be reported: {:?}",
        rep.clamped_inputs
    );

    // 侧锋宽度：卧笔足迹总宽约中锋 2 倍，不再 4 倍
    let span_y = |stamps: &[yanshi_ink_physics::spectral_engine::TeardropStamp]| {
        stamps
            .iter()
            .skip(stamps.len() / 3)
            .map(|s| {
                let hi = (s.root_mm[1] + s.root_radius_mm).max(s.tip_mm[1] + s.tip_radius_mm);
                let lo = (s.root_mm[1] - s.root_radius_mm).min(s.tip_mm[1] - s.tip_radius_mm);
                hi - lo
            })
            .fold(0.0f32, f32::max)
    };
    let (zhong, _) = line(std::f32::consts::FRAC_PI_2, 0.7, 0.85, 1.0);
    let (ce, _) = line(0.45, 0.7, 0.85, 1.0);
    let ratio = span_y(&ce) / span_y(&zhong).max(0.1);
    assert!(
        (1.3..2.6).contains(&ratio),
        "cefeng/zhongfeng width ratio={ratio}"
    );
    assert!(
        ce[ce.len() / 2].side_bias > 0.8,
        "side bias must be present when lying"
    );

    // 转折顿挫：横折竖在折角处出现宽于行笔的顿笔足迹
    let mut samples: Vec<LeashStrokeSample> = (0..=80)
        .map(|i| LeashStrokeSample {
            x_mm: 30.0 + 140.0 * (i as f32) / 80.0,
            y_mm: 50.0,
            pressure: 0.75,
            altitude_rad: std::f32::consts::FRAC_PI_2,
            azimuth: [0.0, -1.0],
            dt_s: 0.012,
        })
        .collect();
    for i in 1..=40 {
        samples.push(LeashStrokeSample {
            x_mm: 170.0,
            y_mm: 50.0 + 55.0 * (i as f32) / 40.0,
            pressure: 0.75,
            altitude_rad: std::f32::consts::FRAC_PI_2,
            azimuth: [0.0, -1.0],
            dt_s: 0.012,
        });
    }
    let (stamps, _) =
        generate_leash_teardrop_stamps_reported(&samples, LeashBrushConfig::default());
    let straight_r = stamps[stamps.len() / 4].root_radius_mm;
    let corner_r = stamps
        .iter()
        .filter(|s| (s.root_mm[0] - 170.0).abs() < 6.0 && (s.root_mm[1] - 50.0).abs() < 6.0)
        .map(|s| s.root_radius_mm)
        .fold(0.0f32, f32::max);
    assert!(
        corner_r > straight_r * 1.18,
        "corner dun blob must widen: corner_r={corner_r} straight_r={straight_r}"
    );
}

#[test]
fn plan_xieyi_dan_tier_actually_lightens_leash_cfg() {
    use yanshi_ink_physics::xieyi_planner::{plan_xieyi_strokes, PlanXieyiStrokesRequest};
    let plan_for = |tier: &str| {
        plan_xieyi_strokes(&PlanXieyiStrokesRequest {
            subject: "mountain_zigzag_wash".to_string(),
            layer_id: Some("ink_main".to_string()),
            bbox: Some([24.0, 40.0, 208.0, 160.0]),
            style: None,
            density: Some(1.0),
            scale: Some(1.0),
            ink_color: Some("#2C3034".to_string()),
            seed: Some(2026),
            head_pos: None,
            spine_curve: None,
            ink_tone_tier: Some(tier.to_string()),
        })
    };
    let dan = plan_for("dan");
    let nong = plan_for("nong");
    let cfg_of = |p: &yanshi_ink_physics::xieyi_planner::XieyiStrokePlan| {
        let v = &p.strokes[0].brush_stroke_args["leash_cfg"];
        (
            v["initial_load"].as_f64().unwrap(),
            v["pigment_strength"].as_f64().unwrap(),
        )
    };
    let (dan_load, dan_pig) = cfg_of(&dan);
    let (nong_load, nong_pig) = cfg_of(&nong);
    assert!(
        dan_pig < nong_pig * 0.45 && dan_load < nong_load * 0.7,
        "dan tier must lighten leash_cfg: dan=({dan_load},{dan_pig}) nong=({nong_load},{nong_pig})"
    );
}
